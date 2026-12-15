use std::future::Future;

use runner_protocol::{ClaimedTask, FailureKind, ProviderName};

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("the lease on the task is gone")]
    LeaseLost,
    #[error("the backend refused the runner token")]
    Unauthorized,
    #[error("the backend is unavailable: {0}")]
    Unavailable(String),
}

pub trait Backend: Send + Sync + 'static {
    fn claim(
        &self,
        providers: &[ProviderName],
    ) -> impl Future<Output = Result<Option<ClaimedTask>, BackendError>> + Send;

    fn heartbeat(
        &self,
        task: &ClaimedTask,
    ) -> impl Future<Output = Result<(), BackendError>> + Send;

    fn report_result(
        &self,
        task: &ClaimedTask,
        output: String,
    ) -> impl Future<Output = Result<(), BackendError>> + Send;

    fn report_failure(
        &self,
        task: &ClaimedTask,
        kind: FailureKind,
        message: String,
    ) -> impl Future<Output = Result<(), BackendError>> + Send;
}
