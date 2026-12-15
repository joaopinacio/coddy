use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::time::Duration;

use provider::{Invocation, Limits, ProviderError};
use runner_protocol::{ClaimedTask, FailureKind};

use crate::backend::{Backend, BackendError};
use crate::providers::Providers;
use crate::snapshot::{self, SnapshotError};

const MIN_HEARTBEAT: Duration = Duration::from_millis(100);
const REPORT_ATTEMPTS: u32 = 3;
const REPORT_RETRY_DELAY: Duration = Duration::from_secs(2);

enum Outcome {
    Finished(Result<String, (FailureKind, String)>),
    LeaseLost,
}

pub struct Runner<B> {
    backend: B,
    providers: Providers,
    snapshot_root: PathBuf,
    poll_interval: Duration,
    max_output_bytes: usize,
}

impl<B: Backend> Runner<B> {
    pub fn new(
        backend: B,
        providers: Providers,
        snapshot_root: PathBuf,
        poll_interval: Duration,
        max_output_bytes: usize,
    ) -> Self {
        Self {
            backend,
            providers,
            snapshot_root,
            poll_interval,
            max_output_bytes,
        }
    }

    pub async fn run(&self, shutdown: impl Future<Output = ()>) {
        let mut shutdown = pin!(shutdown);
        let served = self.providers.names();
        loop {
            let claimed = tokio::select! {
                () = &mut shutdown => return,
                claimed = self.backend.claim(&served) => claimed,
            };
            match claimed {
                Ok(Some(task)) => {
                    tokio::select! {
                        () = &mut shutdown => {
                            tracing::info!(task = task.id, "stopping, the lease will expire");
                            return;
                        }
                        () = self.handle(&task) => {}
                    }
                    continue;
                }
                Ok(None) => {}
                Err(BackendError::Unauthorized) => {
                    tracing::error!("the backend refused the runner token");
                }
                Err(error) => tracing::warn!(%error, "claiming a task failed"),
            }
            tokio::select! {
                () = &mut shutdown => return,
                () = tokio::time::sleep(self.poll_interval) => {}
            }
        }
    }

    pub async fn handle(&self, task: &ClaimedTask) {
        tracing::info!(task = task.id, attempt = task.attempt, "task claimed");
        match self.execute(task).await {
            Outcome::LeaseLost => {
                tracing::warn!(task = task.id, "lease lost, the provider was stopped");
            }
            Outcome::Finished(Ok(output)) => {
                self.report(task, |backend| backend.report_result(task, output.clone()))
                    .await;
            }
            Outcome::Finished(Err((kind, message))) => {
                tracing::warn!(task = task.id, ?kind, "task failed");
                self.report(task, |backend| {
                    backend.report_failure(task, kind, message.clone())
                })
                .await;
            }
        }
    }

    async fn execute(&self, task: &ClaimedTask) -> Outcome {
        let snapshot = match snapshot::resolve(&self.snapshot_root, &task.snapshot_path).await {
            Ok(path) => path,
            Err(error) => {
                let kind = match error {
                    SnapshotError::Outside | SnapshotError::Missing => FailureKind::ProviderError,
                };
                return Outcome::Finished(Err((kind, error.to_string())));
            }
        };
        let invocation = Invocation {
            snapshot,
            prompt_id: task.prompt_id.clone(),
        };
        let limits = Limits {
            timeout: Duration::from_secs(task.timeout_secs.max(1)),
            max_output_bytes: self.max_output_bytes,
        };
        let beat = Duration::from_secs(task.lease_secs)
            .div_f64(3.0)
            .max(MIN_HEARTBEAT);
        let mut provider = pin!(self.providers.run(task.provider, &invocation, &limits));
        let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + beat, beat);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                finished = &mut provider => return Outcome::Finished(finished.map(|output| output.0).map_err(failure_of)),
                _ = ticks.tick() => match self.backend.heartbeat(task).await {
                    Ok(()) => {}
                    Err(BackendError::LeaseLost) => return Outcome::LeaseLost,
                    Err(error) => tracing::warn!(task = task.id, %error, "heartbeat failed"),
                },
            }
        }
    }

    async fn report<'a, F, Fut>(&'a self, task: &ClaimedTask, send: F)
    where
        F: Fn(&'a B) -> Fut,
        Fut: Future<Output = Result<(), BackendError>>,
    {
        for attempt in 1..=REPORT_ATTEMPTS {
            match send(&self.backend).await {
                Ok(()) => return,
                Err(BackendError::LeaseLost) => {
                    tracing::warn!(task = task.id, "the backend no longer accepts this report");
                    return;
                }
                Err(error) => {
                    tracing::warn!(task = task.id, attempt, %error, "reporting failed");
                    if attempt < REPORT_ATTEMPTS {
                        tokio::time::sleep(REPORT_RETRY_DELAY).await;
                    }
                }
            }
        }
    }
}

fn failure_of(error: ProviderError) -> (FailureKind, String) {
    let kind = match &error {
        ProviderError::Timeout => FailureKind::Timeout,
        ProviderError::Crashed(_) => FailureKind::Crashed,
        ProviderError::OutputTooLarge { .. } => FailureKind::OutputTooLarge,
        ProviderError::Failed(_) | ProviderError::Malformed(_) => FailureKind::ProviderError,
        ProviderError::AuthFailed(_) => FailureKind::AuthFailed,
        ProviderError::RateLimited(_) => FailureKind::RateLimited,
        ProviderError::Overloaded(_) => FailureKind::Overloaded,
    };
    (kind, error.to_string())
}
