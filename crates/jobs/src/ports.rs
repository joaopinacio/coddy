use std::future::Future;

use time::{Duration, OffsetDateTime};

use crate::domain::{ClaimedJob, DedupKey, Disposition, Enqueued, Job, JobId, JobKind, NewJob};

#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error("the lease on the job is gone")]
    LeaseLost,
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}

pub trait JobQueue: Send + Sync + 'static {
    fn enqueue(
        &self,
        job: NewJob,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<Enqueued, QueueError>> + Send;

    fn claim(
        &self,
        kinds: &[JobKind],
        now: OffsetDateTime,
        lease: Duration,
    ) -> impl Future<Output = Result<Option<ClaimedJob>, QueueError>> + Send;

    fn complete(&self, job: &ClaimedJob) -> impl Future<Output = Result<(), QueueError>> + Send;

    fn fail(
        &self,
        job: &ClaimedJob,
        disposition: Disposition,
        error: &str,
    ) -> impl Future<Output = Result<(), QueueError>> + Send;

    fn find(&self, id: JobId) -> impl Future<Output = Result<Option<Job>, QueueError>> + Send;

    fn find_by_key(
        &self,
        kind: &JobKind,
        dedup_key: &DedupKey,
    ) -> impl Future<Output = Result<Option<Job>, QueueError>> + Send;
}

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> OffsetDateTime;
}
