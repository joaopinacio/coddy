use std::collections::BTreeSet;
use std::future::Future;

use time::OffsetDateTime;

use crate::domain::{
    AgentFailure, AgentProvider, ExecutionId, Finding, InconclusiveReason, Opened, PullNumber,
    RepositoryId, RepositoryRef, ReviewDetail, ReviewError, ReviewHead, ReviewId, ReviewQuery,
    ReviewRequest, ReviewSummary, RoundId, Sha, SnapshotSpec, TaskRef, Usage,
};
use crate::validate::{FinderOutput, Material};

pub trait ReviewStore: Send + Sync + 'static {
    fn get(
        &self,
        id: ReviewId,
    ) -> impl Future<Output = Result<Option<ReviewDetail>, ReviewError>> + Send;

    fn list(
        &self,
        query: &ReviewQuery,
    ) -> impl Future<Output = Result<Vec<ReviewSummary>, ReviewError>> + Send;

    fn for_heads(
        &self,
        heads: &[ReviewHead],
    ) -> impl Future<Output = Result<Vec<ReviewSummary>, ReviewError>> + Send;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewExecution {
    pub attempt: u32,
    pub task: TaskRef,
    pub prompt_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartRound {
    pub review: ReviewId,
    pub merge_base: Sha,
    pub snapshot_path: String,
    pub first: NewExecution,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningExecution {
    pub execution: ExecutionId,
    pub round: RoundId,
    pub review: ReviewId,
    pub attempt: u32,
    pub task: TaskRef,
    pub snapshot_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueRetry {
    pub round: RoundId,
    pub review: ReviewId,
    pub next_attempt: u32,
    pub snapshot_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotCleanup {
    pub round: RoundId,
    pub spec: SnapshotSpec,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StuckReview {
    pub review: ReviewId,
    pub repository: RepositoryId,
    pub number: PullNumber,
    pub head: Sha,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    pub review: ReviewId,
    pub round: RoundId,
    pub execution: ExecutionId,
    pub summary: String,
    pub findings: Vec<Finding>,
    pub invalid_findings: u32,
    pub model: Option<String>,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<u64>,
    pub turns: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    RetryAt(OffsetDateTime),
    Conclude(InconclusiveReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedExecution {
    pub review: ReviewId,
    pub round: RoundId,
    pub execution: ExecutionId,
    pub failure: AgentFailure,
    pub detail: Option<String>,
    pub verdict: Verdict,
}

pub trait ReviewWriter: Send + Sync + 'static {
    fn open(
        &self,
        request: &ReviewRequest,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<Opened, ReviewError>> + Send;

    fn start_round(
        &self,
        start: &StartRound,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<(), ReviewError>> + Send;

    fn conclude(
        &self,
        review: ReviewId,
        reason: InconclusiveReason,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<(), ReviewError>> + Send;

    fn complete(
        &self,
        completion: &Completion,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<(), ReviewError>> + Send;

    fn fail_execution(
        &self,
        failed: &FailedExecution,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<(), ReviewError>> + Send;

    fn start_attempt(
        &self,
        round: RoundId,
        execution: &NewExecution,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<(), ReviewError>> + Send;

    fn running_executions(
        &self,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<RunningExecution>, ReviewError>> + Send;

    fn due_retries(
        &self,
        now: OffsetDateTime,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<DueRetry>, ReviewError>> + Send;

    fn snapshots_to_remove(
        &self,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<SnapshotCleanup>, ReviewError>> + Send;

    fn snapshot_removed(
        &self,
        round: RoundId,
    ) -> impl Future<Output = Result<(), ReviewError>> + Send;

    fn stuck_queued(
        &self,
        created_before: OffsetDateTime,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<StuckReview>, ReviewError>> + Send;
}

pub trait ReviewJobs: Send + Sync + 'static {
    fn is_live(
        &self,
        review: &StuckReview,
    ) -> impl Future<Output = Result<bool, ReviewError>> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum CacheFailure {
    #[error("the repository is gone or refuses the credentials")]
    Gone,
    #[error("the repository cache is unavailable")]
    Unavailable(#[source] anyhow::Error),
}

pub trait CommitCache: Send + Sync + 'static {
    fn has_commit(
        &self,
        repository: &RepositoryRef,
        sha: &Sha,
    ) -> impl Future<Output = Result<bool, CacheFailure>> + Send;

    fn sync(
        &self,
        repository: &RepositoryRef,
    ) -> impl Future<Output = Result<(), CacheFailure>> + Send;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedSnapshot {
    pub path: String,
    pub merge_base: Sha,
}

#[derive(Debug, thiserror::Error)]
pub enum SnapshotFailure {
    #[error("the repository cache does not have a commit")]
    MissingCommit,
    #[error("the base and the head share no history")]
    NoMergeBase,
    #[error("the pull request is too large to snapshot")]
    TooLarge,
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}

pub trait SnapshotWorkspace: Send + Sync + 'static {
    fn create(
        &self,
        spec: &SnapshotSpec,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<PreparedSnapshot, SnapshotFailure>> + Send;

    fn remove(
        &self,
        spec: &SnapshotSpec,
    ) -> impl Future<Output = Result<(), SnapshotFailure>> + Send;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentJob {
    pub key: String,
    pub snapshot_path: String,
    pub prompt_id: String,
    pub provider: AgentProvider,
    pub deadline: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskStatus {
    Pending,
    Succeeded {
        output: String,
        provider: AgentProvider,
    },
    Failed {
        failure: AgentFailure,
        message: String,
    },
    Missing,
}

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("the deadline has already passed")]
    DeadlinePassed,
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}

pub trait AgentTasks: Send + Sync + 'static {
    fn submit(&self, job: &AgentJob) -> impl Future<Output = Result<TaskRef, AgentError>> + Send;

    fn status(&self, task: TaskRef) -> impl Future<Output = Result<TaskStatus, AgentError>> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum MaterialError {
    #[error("the snapshot is missing or unreadable")]
    Unreadable(#[source] anyhow::Error),
}

pub trait SnapshotReader: Send + Sync + 'static {
    fn load(
        &self,
        snapshot_path: &str,
        cited: &BTreeSet<String>,
    ) -> impl Future<Output = Result<Material, MaterialError>> + Send;
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentReport {
    pub output: FinderOutput,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<u64>,
    pub turns: Option<u32>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the agent output is not a usable result: {0}")]
pub struct OutputError(pub String);

pub trait OutputParser: Send + Sync + 'static {
    fn parse(&self, provider: AgentProvider, output: &str) -> Result<AgentReport, OutputError>;
}

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> OffsetDateTime;
}
