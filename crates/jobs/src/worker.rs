use std::future::Future;
use std::num::NonZeroUsize;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;

use crate::domain::{ClaimedJob, Disposition};
use crate::handler::{HandlerError, JobHandler, JobRegistry};
use crate::ports::{Clock, JobQueue};
use crate::retry::Backoff;

#[derive(Debug, Clone, Copy)]
pub struct WorkerConfig {
    pub concurrency: NonZeroUsize,
    pub lease: Duration,
    pub poll_interval: StdDuration,
    pub backoff: Backoff,
}

pub struct Worker<Q, C> {
    queue: Arc<Q>,
    clock: Arc<C>,
    registry: JobRegistry,
    config: WorkerConfig,
}

impl<Q: JobQueue, C: Clock> Worker<Q, C> {
    pub fn new(queue: Arc<Q>, clock: Arc<C>, registry: JobRegistry, config: WorkerConfig) -> Self {
        Self {
            queue,
            clock,
            registry,
            config,
        }
    }

    pub async fn run(&self, shutdown: impl Future<Output = ()>) {
        let mut shutdown = pin!(shutdown);
        let kinds = self.registry.kinds();
        let permits = Arc::new(Semaphore::new(self.config.concurrency.get()));
        let mut tasks = JoinSet::new();
        loop {
            let permit = tokio::select! {
                () = &mut shutdown => break,
                permit = Arc::clone(&permits).acquire_owned() => match permit {
                    Ok(permit) => permit,
                    Err(_) => break,
                },
            };
            while let Some(joined) = tasks.try_join_next() {
                log_join(joined);
            }
            let claimed = if kinds.is_empty() {
                Ok(None)
            } else {
                self.queue
                    .claim(&kinds, self.clock.now(), self.config.lease)
                    .await
            };
            match claimed {
                Ok(Some(job)) => match self.registry.get(&job.kind) {
                    Some(handler) => {
                        tasks.spawn(execute(
                            Arc::clone(&self.queue),
                            Arc::clone(&self.clock),
                            handler,
                            job,
                            self.config,
                            permit,
                        ));
                    }
                    None => tracing::error!(
                        job = job.id.0,
                        kind = job.kind.as_str(),
                        "claimed a job without a handler"
                    ),
                },
                Ok(None) => {
                    drop(permit);
                    if idle(&mut shutdown, self.config.poll_interval).await {
                        break;
                    }
                }
                Err(error) => {
                    drop(permit);
                    tracing::error!(%error, "claiming a job failed");
                    if idle(&mut shutdown, self.config.poll_interval).await {
                        break;
                    }
                }
            }
        }
        while let Some(joined) = tasks.join_next().await {
            log_join(joined);
        }
    }
}

async fn idle(shutdown: &mut (impl Future<Output = ()> + Unpin), wait: StdDuration) -> bool {
    tokio::select! {
        () = shutdown => true,
        () = tokio::time::sleep(wait) => false,
    }
}

fn log_join(joined: Result<(), tokio::task::JoinError>) {
    if let Err(error) = joined {
        tracing::error!(%error, "job task did not complete");
    }
}

async fn execute<Q: JobQueue, C: Clock>(
    queue: Arc<Q>,
    clock: Arc<C>,
    handler: Arc<dyn JobHandler>,
    job: ClaimedJob,
    config: WorkerConfig,
    _permit: OwnedSemaphorePermit,
) {
    let outcome = tokio::time::timeout(config.lease.unsigned_abs(), handler.handle(&job)).await;
    let settled = match outcome {
        Ok(Ok(())) => queue.complete(&job).await,
        Ok(Err(error)) => {
            let permanent = matches!(error, HandlerError::Permanent(_));
            let disposition = disposition(&job, permanent, config.backoff, clock.now());
            tracing::warn!(job = job.id.0, attempt = job.attempt, %error, "job failed");
            queue.fail(&job, disposition, &error.to_string()).await
        }
        Err(_) => {
            let disposition = disposition(&job, false, config.backoff, clock.now());
            tracing::warn!(
                job = job.id.0,
                attempt = job.attempt,
                "job outlived its lease"
            );
            queue
                .fail(&job, disposition, "handler outlived the lease")
                .await
        }
    };
    if let Err(error) = settled {
        tracing::error!(job = job.id.0, %error, "recording the job outcome failed");
    }
}

fn disposition(
    job: &ClaimedJob,
    permanent: bool,
    backoff: Backoff,
    now: time::OffsetDateTime,
) -> Disposition {
    if permanent || job.is_last_attempt() {
        Disposition::Dead
    } else {
        Disposition::Retry {
            run_at: now + backoff.delay(job.attempt),
        }
    }
}
