mod stored;

use std::num::NonZeroU32;

use agent_tasks::domain::{
    Claimed, Enqueued, Failure, FailureReason, Lease, NewTask, Output, PromptId, RunnerId,
    SnapshotPath, Task, TaskId, TaskProvider,
};
use agent_tasks::ports::{TaskError, TaskStore};
use anyhow::Context;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use time::{Duration, OffsetDateTime};

use crate::stored::StoredTask;

pub struct PgTaskStore {
    pool: PgPool,
}

impl PgTaskStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn unexpected(error: impl Into<anyhow::Error>, action: &'static str) -> TaskError {
    TaskError::Unexpected(error.into().context(action))
}

fn attempt_column(attempt: u32) -> Result<i32, TaskError> {
    i32::try_from(attempt).map_err(|error| unexpected(error, "attempt out of range"))
}

fn lease_held(rows_affected: u64) -> Result<(), TaskError> {
    if rows_affected == 0 {
        Err(TaskError::LeaseLost)
    } else {
        Ok(())
    }
}

pub(crate) fn provider_of(value: &str) -> anyhow::Result<TaskProvider> {
    TaskProvider::parse(value).with_context(|| format!("unknown task provider {value:?}"))
}

fn claimed(row: &PgRow) -> anyhow::Result<Claimed> {
    let attempt: i32 = row.try_get("attempt")?;
    let max_attempts: i32 = row.try_get("max_attempts")?;
    Ok(Claimed {
        lease: Lease {
            id: TaskId(row.try_get("id")?),
            attempt: u32::try_from(attempt).context("negative attempt")?,
        },
        snapshot_path: SnapshotPath::parse(&row.try_get::<String, _>("snapshot_path")?)?,
        prompt_id: PromptId::parse(&row.try_get::<String, _>("prompt_id")?)?,
        provider: provider_of(&row.try_get::<String, _>("provider")?)?,
        deadline: row.try_get("deadline")?,
        max_attempts: u32::try_from(max_attempts)
            .ok()
            .and_then(NonZeroU32::new)
            .context("max_attempts must be positive")?,
    })
}

impl TaskStore for PgTaskStore {
    async fn enqueue(&self, task: NewTask, now: OffsetDateTime) -> Result<Enqueued, TaskError> {
        let max_attempts = i32::try_from(task.max_attempts.get())
            .map_err(|error| unexpected(error, "max_attempts out of range"))?;
        let snapshot_path = task
            .snapshot_path
            .as_path()
            .to_str()
            .context("snapshot path is not UTF-8")
            .map_err(|error| unexpected(error, "encode snapshot path"))?;
        let inserted: Option<i64> = sqlx::query_scalar(
            "INSERT INTO agent_tasks \
                 (dedup_key, snapshot_path, prompt_id, provider, deadline, state, max_attempts, created_at, updated_at) \
             VALUES ($1, $2, $3, $7, $4, 'queued', $5, $6, $6) \
             ON CONFLICT (dedup_key) DO NOTHING \
             RETURNING id",
        )
        .bind(task.dedup_key.as_str())
        .bind(snapshot_path)
        .bind(task.prompt_id.as_str())
        .bind(task.deadline)
        .bind(max_attempts)
        .bind(now)
        .bind(task.provider.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| unexpected(error, "enqueue task"))?;
        if let Some(id) = inserted {
            return Ok(Enqueued::Created(TaskId(id)));
        }
        let existing: i64 = sqlx::query_scalar("SELECT id FROM agent_tasks WHERE dedup_key = $1")
            .bind(task.dedup_key.as_str())
            .fetch_one(&self.pool)
            .await
            .map_err(|error| unexpected(error, "find duplicate task"))?;
        Ok(Enqueued::Duplicate(TaskId(existing)))
    }

    async fn claim(
        &self,
        runner: &RunnerId,
        providers: &[TaskProvider],
        now: OffsetDateTime,
        lease: Duration,
    ) -> Result<Option<Claimed>, TaskError> {
        let served: Vec<&str> = providers.iter().map(|provider| provider.as_str()).collect();
        let row = sqlx::query(
            "WITH next AS ( \
                 SELECT id FROM agent_tasks \
                 WHERE deadline > $1 AND provider = ANY($4) \
                     AND (state = 'queued' \
                         OR (state = 'running' AND lease_expires_at <= $1 AND attempt < max_attempts)) \
                 ORDER BY id \
                 FOR UPDATE SKIP LOCKED \
                 LIMIT 1) \
             UPDATE agent_tasks SET state = 'running', attempt = attempt + 1, runner_id = $2, \
                 lease_expires_at = $3, updated_at = $1 \
             FROM next WHERE agent_tasks.id = next.id \
             RETURNING agent_tasks.id, agent_tasks.attempt, agent_tasks.max_attempts, \
                 agent_tasks.snapshot_path, agent_tasks.prompt_id, agent_tasks.provider, \
                 agent_tasks.deadline",
        )
        .bind(now)
        .bind(runner.as_str())
        .bind(now + lease)
        .bind(&served)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| unexpected(error, "claim task"))?;
        row.as_ref()
            .map(claimed)
            .transpose()
            .map_err(|error| unexpected(error, "read claimed task"))
    }

    async fn heartbeat(
        &self,
        lease: Lease,
        now: OffsetDateTime,
        extend: Duration,
    ) -> Result<(), TaskError> {
        let done = sqlx::query(
            "UPDATE agent_tasks SET lease_expires_at = $3, updated_at = $4 \
             WHERE id = $1 AND state = 'running' AND attempt = $2 AND deadline > $4",
        )
        .bind(lease.id.0)
        .bind(attempt_column(lease.attempt)?)
        .bind(now + extend)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(|error| unexpected(error, "extend task lease"))?;
        lease_held(done.rows_affected())
    }

    async fn succeed(&self, lease: Lease, output: &Output) -> Result<(), TaskError> {
        let done = sqlx::query(
            "UPDATE agent_tasks SET state = 'succeeded', output = $3, runner_id = NULL, \
                 lease_expires_at = NULL, updated_at = now() \
             WHERE id = $1 AND state = 'running' AND attempt = $2",
        )
        .bind(lease.id.0)
        .bind(attempt_column(lease.attempt)?)
        .bind(output.as_str())
        .execute(&self.pool)
        .await
        .map_err(|error| unexpected(error, "store task result"))?;
        lease_held(done.rows_affected())
    }

    async fn fail(&self, lease: Lease, failure: &Failure) -> Result<(), TaskError> {
        let done = sqlx::query(
            "UPDATE agent_tasks SET state = 'failed', failure_reason = $3, failure_message = $4, \
                 runner_id = NULL, lease_expires_at = NULL, updated_at = now() \
             WHERE id = $1 AND state = 'running' AND attempt = $2",
        )
        .bind(lease.id.0)
        .bind(attempt_column(lease.attempt)?)
        .bind(failure.reason.as_str())
        .bind(&failure.message)
        .execute(&self.pool)
        .await
        .map_err(|error| unexpected(error, "store task failure"))?;
        lease_held(done.rows_affected())
    }

    async fn expire_overdue(&self, now: OffsetDateTime) -> Result<u64, TaskError> {
        let late = sqlx::query(
            "UPDATE agent_tasks SET state = 'failed', failure_reason = $2, \
                 failure_message = 'the deadline passed before the task finished', \
                 runner_id = NULL, lease_expires_at = NULL, updated_at = $1 \
             WHERE deadline <= $1 \
                 AND (state = 'queued' OR (state = 'running' AND lease_expires_at <= $1))",
        )
        .bind(now)
        .bind(FailureReason::DeadlineExceeded.as_str())
        .execute(&self.pool)
        .await
        .map_err(|error| unexpected(error, "expire late tasks"))?;
        let exhausted = sqlx::query(
            "UPDATE agent_tasks SET state = 'failed', failure_reason = $2, \
                 failure_message = 'the lease expired on the last attempt', \
                 runner_id = NULL, lease_expires_at = NULL, updated_at = $1 \
             WHERE state = 'running' AND lease_expires_at <= $1 AND attempt >= max_attempts",
        )
        .bind(now)
        .bind(FailureReason::LeaseExpired.as_str())
        .execute(&self.pool)
        .await
        .map_err(|error| unexpected(error, "expire exhausted tasks"))?;
        Ok(late.rows_affected() + exhausted.rows_affected())
    }

    async fn find(&self, id: TaskId) -> Result<Option<Task>, TaskError> {
        let row = sqlx::query(
            "SELECT id, dedup_key, snapshot_path, prompt_id, provider, deadline, state, attempt, \
                 max_attempts, runner_id, lease_expires_at, output, failure_reason, failure_message \
             FROM agent_tasks WHERE id = $1",
        )
        .bind(id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| unexpected(error, "find task"))?;
        row.map(|row| StoredTask::try_from(row).map(|stored| stored.0))
            .transpose()
            .map_err(|error| unexpected(error, "read task"))
    }
}
