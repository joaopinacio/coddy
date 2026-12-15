use time::Duration;

use crate::domain::{
    Claimed, Enqueued, Failure, Lease, NewTask, Output, RunnerId, Task, TaskId, TaskProvider,
};
use crate::ports::{Clock, TaskError, TaskStore};

pub struct TaskService<S, C> {
    store: S,
    clock: C,
    lease: Duration,
}

impl<S: TaskStore, C: Clock> TaskService<S, C> {
    pub fn new(store: S, clock: C, lease: Duration) -> Self {
        Self {
            store,
            clock,
            lease,
        }
    }

    pub fn lease(&self) -> Duration {
        self.lease
    }

    pub fn now(&self) -> time::OffsetDateTime {
        self.clock.now()
    }

    pub async fn enqueue(&self, task: NewTask) -> Result<Enqueued, TaskError> {
        let now = self.clock.now();
        if task.deadline <= now {
            return Err(TaskError::DeadlinePassed);
        }
        self.store.enqueue(task, now).await
    }

    pub async fn claim(
        &self,
        runner: &RunnerId,
        providers: &[TaskProvider],
    ) -> Result<Option<Claimed>, TaskError> {
        let now = self.clock.now();
        self.store.expire_overdue(now).await?;
        self.store.claim(runner, providers, now, self.lease).await
    }

    pub async fn heartbeat(&self, lease: Lease) -> Result<(), TaskError> {
        self.store
            .heartbeat(lease, self.clock.now(), self.lease)
            .await
    }

    pub async fn succeed(&self, lease: Lease, output: &Output) -> Result<(), TaskError> {
        self.store.succeed(lease, output).await
    }

    pub async fn fail(&self, lease: Lease, failure: &Failure) -> Result<(), TaskError> {
        self.store.fail(lease, failure).await
    }

    pub async fn find(&self, id: TaskId) -> Result<Option<Task>, TaskError> {
        self.store.expire_overdue(self.clock.now()).await?;
        self.store.find(id).await
    }
}
