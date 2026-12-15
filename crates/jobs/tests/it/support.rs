use std::future::Future;
use std::sync::{Arc, Mutex};

use jobs::domain::{
    ClaimedJob, DedupKey, Disposition, Enqueued, Job, JobId, JobKind, JobState, NewJob,
};
use jobs::handler::{BoxFuture, HandlerError, JobHandler};
use jobs::ports::{Clock, JobQueue, QueueError};
use jobs::retry::Backoff;
use jobs::worker::WorkerConfig;
use time::{Duration, OffsetDateTime};
use tokio::time::Instant;

pub struct TokioClock {
    origin: Instant,
}

impl TokioClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Clock for TokioClock {
    fn now(&self) -> OffsetDateTime {
        let elapsed = Duration::try_from(self.origin.elapsed()).expect("elapsed fits");
        OffsetDateTime::UNIX_EPOCH + Duration::days(20_000) + elapsed
    }
}

struct Row {
    job: Job,
    payload: serde_json::Value,
}

#[derive(Default)]
pub struct InMemoryQueue {
    rows: Mutex<Vec<Row>>,
}

impl JobQueue for InMemoryQueue {
    async fn enqueue(&self, job: NewJob, now: OffsetDateTime) -> Result<Enqueued, QueueError> {
        let mut rows = self.rows.lock().expect("rows lock");
        if let Some(row) = rows
            .iter()
            .find(|row| row.job.kind == job.kind && row.job.dedup_key == job.dedup_key)
        {
            return Ok(Enqueued::Duplicate(row.job.id));
        }
        let id = JobId(i64::try_from(rows.len()).expect("row count fits") + 1);
        rows.push(Row {
            job: Job {
                id,
                kind: job.kind,
                dedup_key: job.dedup_key,
                state: JobState::Queued { run_at: now },
                attempt: 0,
                max_attempts: job.max_attempts,
                last_error: None,
            },
            payload: job.payload,
        });
        Ok(Enqueued::Created(id))
    }

    async fn claim(
        &self,
        kinds: &[JobKind],
        now: OffsetDateTime,
        lease: Duration,
    ) -> Result<Option<ClaimedJob>, QueueError> {
        let mut rows = self.rows.lock().expect("rows lock");
        let claimable = rows.iter_mut().find(|row| {
            kinds.contains(&row.job.kind)
                && match row.job.state {
                    JobState::Queued { run_at } => run_at <= now,
                    JobState::Running { lease_expires_at } => lease_expires_at <= now,
                    JobState::Succeeded | JobState::Dead => false,
                }
        });
        let Some(row) = claimable else {
            return Ok(None);
        };
        row.job.attempt += 1;
        row.job.state = JobState::Running {
            lease_expires_at: now + lease,
        };
        Ok(Some(ClaimedJob {
            id: row.job.id,
            kind: row.job.kind.clone(),
            payload: row.payload.clone(),
            attempt: row.job.attempt,
            max_attempts: row.job.max_attempts,
        }))
    }

    async fn complete(&self, job: &ClaimedJob) -> Result<(), QueueError> {
        self.settle(job, |row| row.job.state = JobState::Succeeded)
    }

    async fn fail(
        &self,
        job: &ClaimedJob,
        disposition: Disposition,
        error: &str,
    ) -> Result<(), QueueError> {
        self.settle(job, |row| {
            row.job.last_error = Some(error.to_owned());
            row.job.state = match disposition {
                Disposition::Retry { run_at } => JobState::Queued { run_at },
                Disposition::Dead => JobState::Dead,
            };
        })
    }

    async fn find(&self, id: JobId) -> Result<Option<Job>, QueueError> {
        let rows = self.rows.lock().expect("rows lock");
        Ok(rows
            .iter()
            .find(|row| row.job.id == id)
            .map(|row| row.job.clone()))
    }

    async fn find_by_key(
        &self,
        kind: &JobKind,
        dedup_key: &DedupKey,
    ) -> Result<Option<Job>, QueueError> {
        let rows = self.rows.lock().expect("rows lock");
        Ok(rows
            .iter()
            .find(|row| &row.job.kind == kind && &row.job.dedup_key == dedup_key)
            .map(|row| row.job.clone()))
    }
}

impl InMemoryQueue {
    fn settle(&self, job: &ClaimedJob, apply: impl FnOnce(&mut Row)) -> Result<(), QueueError> {
        let mut rows = self.rows.lock().expect("rows lock");
        let row = rows
            .iter_mut()
            .find(|row| {
                row.job.id == job.id
                    && row.job.attempt == job.attempt
                    && matches!(row.job.state, JobState::Running { .. })
            })
            .ok_or(QueueError::LeaseLost)?;
        apply(row);
        Ok(())
    }
}

pub fn kind() -> JobKind {
    JobKind::new("review")
}

pub fn new_job(key: &str) -> NewJob {
    NewJob::new(
        kind(),
        DedupKey::new(key),
        serde_json::json!({ "key": key }),
    )
}

pub fn config(concurrency: usize) -> WorkerConfig {
    WorkerConfig {
        concurrency: concurrency.try_into().expect("concurrency is positive"),
        lease: Duration::minutes(5),
        poll_interval: std::time::Duration::from_millis(100),
        backoff: Backoff {
            base: Duration::seconds(1),
            max: Duration::minutes(1),
        },
    }
}

pub fn shared<T>(value: T) -> Arc<T> {
    Arc::new(value)
}

pub struct FnHandler<F>(pub F);

impl<F, Fut> JobHandler for FnHandler<F>
where
    F: Fn(ClaimedJob) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<(), HandlerError>> + Send + 'static,
{
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> BoxFuture<'a, Result<(), HandlerError>> {
        Box::pin((self.0)(job.clone()))
    }
}
