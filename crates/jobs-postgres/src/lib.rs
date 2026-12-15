mod stored;

use std::num::NonZeroU32;

use anyhow::Context;
use jobs::domain::{ClaimedJob, DedupKey, Disposition, Enqueued, Job, JobId, JobKind, NewJob};
use jobs::ports::{JobQueue, QueueError};
use sqlx::{PgPool, Row};
use time::{Duration, OffsetDateTime};

use crate::stored::StoredJob;

pub struct PgJobQueue {
    pool: PgPool,
}

impl PgJobQueue {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn unexpected(error: impl Into<anyhow::Error>, action: &'static str) -> QueueError {
    QueueError::Unexpected(error.into().context(action))
}

fn claimed(row: &sqlx::postgres::PgRow) -> anyhow::Result<ClaimedJob> {
    let attempt: i32 = row.try_get("attempt")?;
    let max_attempts: i32 = row.try_get("max_attempts")?;
    Ok(ClaimedJob {
        id: JobId(row.try_get("id")?),
        kind: JobKind::new(row.try_get::<String, _>("kind")?),
        payload: row.try_get("payload")?,
        attempt: u32::try_from(attempt).context("negative attempt")?,
        max_attempts: u32::try_from(max_attempts)
            .ok()
            .and_then(NonZeroU32::new)
            .context("max_attempts must be positive")?,
    })
}

impl JobQueue for PgJobQueue {
    async fn enqueue(&self, job: NewJob, now: OffsetDateTime) -> Result<Enqueued, QueueError> {
        let max_attempts = i32::try_from(job.max_attempts.get())
            .map_err(|error| unexpected(error, "max_attempts out of range"))?;
        let inserted: Option<i64> = sqlx::query_scalar(
            "INSERT INTO jobs (kind, dedup_key, payload, state, max_attempts, run_at) \
             VALUES ($1, $2, $3, 'queued', $4, $5) \
             ON CONFLICT (kind, dedup_key) DO NOTHING \
             RETURNING id",
        )
        .bind(job.kind.as_str())
        .bind(job.dedup_key.as_str())
        .bind(&job.payload)
        .bind(max_attempts)
        .bind(now)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| unexpected(error, "enqueue job"))?;
        if let Some(id) = inserted {
            return Ok(Enqueued::Created(JobId(id)));
        }
        let existing: i64 =
            sqlx::query_scalar("SELECT id FROM jobs WHERE kind = $1 AND dedup_key = $2")
                .bind(job.kind.as_str())
                .bind(job.dedup_key.as_str())
                .fetch_one(&self.pool)
                .await
                .map_err(|error| unexpected(error, "find duplicate job"))?;
        Ok(Enqueued::Duplicate(JobId(existing)))
    }

    async fn claim(
        &self,
        kinds: &[JobKind],
        now: OffsetDateTime,
        lease: Duration,
    ) -> Result<Option<ClaimedJob>, QueueError> {
        let kinds: Vec<&str> = kinds.iter().map(JobKind::as_str).collect();
        sqlx::query(
            "UPDATE jobs SET state = 'dead', lease_expires_at = NULL, updated_at = now(), \
                 last_error = 'lease expired on the last attempt' \
             WHERE kind = ANY($1) AND state = 'running' AND lease_expires_at <= $2 \
                 AND attempt >= max_attempts",
        )
        .bind(&kinds)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(|error| unexpected(error, "bury exhausted jobs"))?;
        let row = sqlx::query(
            "WITH next AS ( \
                 SELECT id FROM jobs \
                 WHERE kind = ANY($1) \
                     AND ((state = 'queued' AND run_at <= $2) \
                         OR (state = 'running' AND lease_expires_at <= $2)) \
                 ORDER BY run_at, id \
                 FOR UPDATE SKIP LOCKED \
                 LIMIT 1) \
             UPDATE jobs SET state = 'running', attempt = attempt + 1, \
                 lease_expires_at = $3, updated_at = now() \
             FROM next WHERE jobs.id = next.id \
             RETURNING jobs.id, jobs.kind, jobs.payload, jobs.attempt, jobs.max_attempts",
        )
        .bind(&kinds)
        .bind(now)
        .bind(now + lease)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| unexpected(error, "claim job"))?;
        row.as_ref()
            .map(claimed)
            .transpose()
            .map_err(|error| unexpected(error, "read claimed job"))
    }

    async fn complete(&self, job: &ClaimedJob) -> Result<(), QueueError> {
        let done = sqlx::query(
            "UPDATE jobs SET state = 'succeeded', lease_expires_at = NULL, updated_at = now() \
             WHERE id = $1 AND state = 'running' AND attempt = $2",
        )
        .bind(job.id.0)
        .bind(
            i32::try_from(job.attempt)
                .map_err(|error| unexpected(error, "attempt out of range"))?,
        )
        .execute(&self.pool)
        .await
        .map_err(|error| unexpected(error, "complete job"))?;
        lease_held(done.rows_affected())
    }

    async fn fail(
        &self,
        job: &ClaimedJob,
        disposition: Disposition,
        error: &str,
    ) -> Result<(), QueueError> {
        let (state, run_at) = match disposition {
            Disposition::Retry { run_at } => ("queued", Some(run_at)),
            Disposition::Dead => ("dead", None),
        };
        let done = sqlx::query(
            "UPDATE jobs SET state = $3, run_at = coalesce($4, run_at), lease_expires_at = NULL, \
                 last_error = $5, updated_at = now() \
             WHERE id = $1 AND state = 'running' AND attempt = $2",
        )
        .bind(job.id.0)
        .bind(
            i32::try_from(job.attempt)
                .map_err(|error| unexpected(error, "attempt out of range"))?,
        )
        .bind(state)
        .bind(run_at)
        .bind(error)
        .execute(&self.pool)
        .await
        .map_err(|error| unexpected(error, "fail job"))?;
        lease_held(done.rows_affected())
    }

    async fn find(&self, id: JobId) -> Result<Option<Job>, QueueError> {
        let row = sqlx::query(
            "SELECT id, kind, dedup_key, state, attempt, max_attempts, run_at, \
                 lease_expires_at, last_error \
             FROM jobs WHERE id = $1",
        )
        .bind(id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| unexpected(error, "find job"))?;
        row.map(|row| StoredJob::try_from(row).map(|stored| stored.0))
            .transpose()
            .map_err(|error| unexpected(error, "read job"))
    }

    async fn find_by_key(
        &self,
        kind: &JobKind,
        dedup_key: &DedupKey,
    ) -> Result<Option<Job>, QueueError> {
        let row = sqlx::query(
            "SELECT id, kind, dedup_key, state, attempt, max_attempts, run_at, \
                 lease_expires_at, last_error \
             FROM jobs WHERE kind = $1 AND dedup_key = $2",
        )
        .bind(kind.as_str())
        .bind(dedup_key.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| unexpected(error, "find job by key"))?;
        row.map(|row| StoredJob::try_from(row).map(|stored| stored.0))
            .transpose()
            .map_err(|error| unexpected(error, "read job"))
    }
}

fn lease_held(rows_affected: u64) -> Result<(), QueueError> {
    if rows_affected == 0 {
        Err(QueueError::LeaseLost)
    } else {
        Ok(())
    }
}
