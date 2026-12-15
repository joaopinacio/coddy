pub mod process;

use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Invocation {
    pub snapshot: PathBuf,
    pub prompt_id: String,
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub timeout: Duration,
    pub max_output_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output(pub String);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProviderError {
    #[error("the provider ran out of time")]
    Timeout,
    #[error("the provider crashed: {0}")]
    Crashed(String),
    #[error("the provider wrote more than {limit} bytes")]
    OutputTooLarge { limit: usize },
    #[error("the provider failed: {0}")]
    Failed(String),
}

pub trait Provider: Send + Sync + 'static {
    fn run(
        &self,
        invocation: &Invocation,
        limits: &Limits,
    ) -> impl Future<Output = Result<Output, ProviderError>> + Send;
}
