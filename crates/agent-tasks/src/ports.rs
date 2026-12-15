use std::future::Future;

use time::{Duration, OffsetDateTime};

use crate::domain::{
    Claimed, Enqueued, Failure, Lease, NewTask, Output, RunnerId, Task, TaskId, TaskProvider,
};

#[derive(Debug, thiserror::Error)]
pub enum TaskError {
    #[error("the lease on the task is gone")]
    LeaseLost,
    #[error("the task deadline has already passed")]
    DeadlinePassed,
    #[error("the task output is over the size cap")]
    OutputTooLarge,
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}

pub trait TaskStore: Send + Sync + 'static {
    fn enqueue(
        &self,
        task: NewTask,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<Enqueued, TaskError>> + Send;

    fn claim(
        &self,
        runner: &RunnerId,
        providers: &[TaskProvider],
        now: OffsetDateTime,
        lease: Duration,
    ) -> impl Future<Output = Result<Option<Claimed>, TaskError>> + Send;

    fn heartbeat(
        &self,
        lease: Lease,
        now: OffsetDateTime,
        extend: Duration,
    ) -> impl Future<Output = Result<(), TaskError>> + Send;

    fn succeed(
        &self,
        lease: Lease,
        output: &Output,
    ) -> impl Future<Output = Result<(), TaskError>> + Send;

    fn fail(
        &self,
        lease: Lease,
        failure: &Failure,
    ) -> impl Future<Output = Result<(), TaskError>> + Send;

    fn expire_overdue(
        &self,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<u64, TaskError>> + Send;

    fn find(&self, id: TaskId) -> impl Future<Output = Result<Option<Task>, TaskError>> + Send;
}

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> OffsetDateTime;
}
