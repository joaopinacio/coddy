use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use agent_tasks::domain::{
    DedupKey, FailureReason, NewTask, PromptId, SnapshotPath, TaskId, TaskProvider, TaskState,
};
use agent_tasks::ports::TaskError;
use jobs::domain::ClaimedJob;
use jobs::domain::{DedupKey as JobDedupKey, JobKind, JobState};
use jobs::handler::{BoxFuture, HandlerError, JobHandler};
use jobs::ports::JobQueue;
use pull_requests::domain::{
    PullNumber as PullRequestNumber, RepositoryId as PullRepositoryId, Sha as PullSha,
};
use pull_requests::tasks::{REVIEW_JOB_KIND, ReviewTask, review_dedup_key};
use repo_cache::domain::{CacheError, CommitSha as CacheSha, RepoKey};
use repo_cache::ports::RepoCache;
use reviews::domain::{
    AgentFailure, AgentProvider, Branch, PullNumber, RepositoryRef, ReviewError, ReviewRequest,
    SnapshotSpec, TaskRef,
};
use reviews::ports::{
    AgentError, AgentJob, AgentTasks, CacheFailure, Clock, CommitCache, PreparedSnapshot,
    ReviewJobs, ReviewWriter, SnapshotFailure, SnapshotReader, SnapshotWorkspace, StuckReview,
    TaskStatus,
};
use reviews::reconcile::ReviewReconciler;
use reviews::start::{ReviewStarter, Started};
use reviews_claude::ClaudeOutputParser;
use reviews_cursor::CursorOutputParser;
use snapshots::domain::{
    CommitSha as SnapshotSha, Repository, Snapshot, SnapshotError, SnapshotId, SnapshotRequest,
};
use snapshots::ports::Snapshots;
use time::OffsetDateTime;

use crate::{PgTaskService, SystemClock};

impl Clock for SystemClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }
}

pub struct ReviewCache<C>(Arc<C>);

impl<C> ReviewCache<C> {
    pub fn new(cache: Arc<C>) -> Self {
        Self(cache)
    }
}

fn repo_key(repository: &RepositoryRef) -> Result<RepoKey, CacheFailure> {
    RepoKey::parse(repository.owner.as_str(), repository.name.as_str())
        .map_err(|error| CacheFailure::Unavailable(error.into()))
}

fn cache_failure(error: CacheError) -> CacheFailure {
    match error {
        CacheError::NotFound | CacheError::Unauthorized => CacheFailure::Gone,
        CacheError::Unavailable(source) | CacheError::Unexpected(source) => {
            CacheFailure::Unavailable(source)
        }
    }
}

impl<C: RepoCache> CommitCache for ReviewCache<C> {
    async fn has_commit(
        &self,
        repository: &RepositoryRef,
        sha: &reviews::domain::Sha,
    ) -> Result<bool, CacheFailure> {
        let key = repo_key(repository)?;
        let sha = CacheSha::parse(sha.as_str())
            .map_err(|error| CacheFailure::Unavailable(error.into()))?;
        self.0.has_commit(&key, &sha).await.map_err(cache_failure)
    }

    async fn sync(&self, repository: &RepositoryRef) -> Result<(), CacheFailure> {
        let key = repo_key(repository)?;
        self.0.sync(&key).await.map(|_| ()).map_err(cache_failure)
    }
}

pub struct ReviewSnapshots<S>(Arc<S>);

impl<S> ReviewSnapshots<S> {
    pub fn new(snapshots: Arc<S>) -> Self {
        Self(snapshots)
    }
}

fn snapshot_request(spec: &SnapshotSpec) -> Result<SnapshotRequest, SnapshotFailure> {
    let invalid = |error: anyhow::Error| SnapshotFailure::Unexpected(error);
    Ok(SnapshotRequest {
        repository: Repository::parse(spec.owner.as_str(), spec.name.as_str())
            .map_err(|error| invalid(error.into()))?,
        base: SnapshotSha::parse(spec.base.as_str()).map_err(|error| invalid(error.into()))?,
        head: SnapshotSha::parse(spec.head.as_str()).map_err(|error| invalid(error.into()))?,
    })
}

impl<S: Snapshots> SnapshotWorkspace for ReviewSnapshots<S> {
    async fn create(
        &self,
        spec: &SnapshotSpec,
        now: OffsetDateTime,
    ) -> Result<PreparedSnapshot, SnapshotFailure> {
        let request = snapshot_request(spec)?;
        let snapshot = self
            .0
            .create(&request, now)
            .await
            .map_err(|error| match error {
                SnapshotError::MissingCommit(_) => SnapshotFailure::MissingCommit,
                SnapshotError::NoMergeBase => SnapshotFailure::NoMergeBase,
                SnapshotError::TooLarge(_) => SnapshotFailure::TooLarge,
                SnapshotError::Unexpected(source) => SnapshotFailure::Unexpected(source),
            })?;
        let path = snapshot
            .path
            .to_str()
            .ok_or_else(|| {
                SnapshotFailure::Unexpected(anyhow::anyhow!("snapshot path is not UTF-8"))
            })?
            .to_owned();
        let merge_base = reviews::domain::Sha::parse(snapshot.merge_base.as_str())
            .map_err(|error| SnapshotFailure::Unexpected(error.into()))?;
        Ok(PreparedSnapshot { path, merge_base })
    }

    async fn remove(&self, spec: &SnapshotSpec) -> Result<(), SnapshotFailure> {
        let request = snapshot_request(spec)?;
        let snapshot = Snapshot {
            id: SnapshotId::for_request(&request),
            path: std::path::PathBuf::new(),
            merge_base: request.head.clone(),
            created_at: OffsetDateTime::now_utc(),
            changed_files: Vec::new(),
            skipped: Vec::new(),
            repository: request.repository,
            base: request.base,
            head: request.head,
        };
        self.0.remove(&snapshot).await.map_err(|error| match error {
            SnapshotError::Unexpected(source) => SnapshotFailure::Unexpected(source),
            other => SnapshotFailure::Unexpected(other.into()),
        })
    }
}

pub struct ReviewTasks(Arc<PgTaskService>);

impl ReviewTasks {
    pub fn new(tasks: Arc<PgTaskService>) -> Self {
        Self(tasks)
    }
}

fn agent_failure(reason: FailureReason) -> AgentFailure {
    match reason {
        FailureReason::Timeout => AgentFailure::Timeout,
        FailureReason::Crashed => AgentFailure::Crashed,
        FailureReason::OutputTooLarge => AgentFailure::OutputTooLarge,
        FailureReason::ProviderError => AgentFailure::ProviderError,
        FailureReason::AuthFailed => AgentFailure::AuthFailed,
        FailureReason::RateLimited => AgentFailure::RateLimited,
        FailureReason::Overloaded => AgentFailure::Overloaded,
        FailureReason::LeaseExpired => AgentFailure::LeaseExpired,
        FailureReason::DeadlineExceeded => AgentFailure::DeadlineExceeded,
    }
}

fn task_provider(provider: AgentProvider) -> TaskProvider {
    match provider {
        AgentProvider::Claude => TaskProvider::Claude,
        AgentProvider::Cursor => TaskProvider::Cursor,
    }
}

fn agent_provider(provider: TaskProvider) -> AgentProvider {
    match provider {
        TaskProvider::Claude => AgentProvider::Claude,
        TaskProvider::Cursor => AgentProvider::Cursor,
    }
}

fn agent_error(error: TaskError) -> AgentError {
    match error {
        TaskError::DeadlinePassed => AgentError::DeadlinePassed,
        other => AgentError::Unexpected(other.into()),
    }
}

impl AgentTasks for ReviewTasks {
    async fn submit(&self, job: &AgentJob) -> Result<TaskRef, AgentError> {
        let invalid = |error: agent_tasks::domain::InvalidName| {
            AgentError::Unexpected(anyhow::Error::new(error))
        };
        let task = NewTask::new(
            DedupKey::new(job.key.clone()),
            SnapshotPath::parse(&job.snapshot_path).map_err(invalid)?,
            PromptId::parse(&job.prompt_id).map_err(invalid)?,
            job.deadline,
        )
        .with_provider(task_provider(job.provider));
        let enqueued = self.0.enqueue(task).await.map_err(agent_error)?;
        Ok(TaskRef(enqueued.id().0))
    }

    async fn status(&self, task: TaskRef) -> Result<TaskStatus, AgentError> {
        let found = self.0.find(TaskId(task.0)).await.map_err(agent_error)?;
        let Some(found) = found else {
            return Ok(TaskStatus::Missing);
        };
        Ok(match found.state {
            TaskState::Queued | TaskState::Running { .. } => TaskStatus::Pending,
            TaskState::Succeeded { output } => TaskStatus::Succeeded {
                output: output.into_string(),
                provider: agent_provider(found.provider),
            },
            TaskState::Failed(failure) => TaskStatus::Failed {
                failure: agent_failure(failure.reason),
                message: failure.message,
            },
        })
    }
}

pub struct ReviewJobLiveness<Q>(Arc<Q>);

impl<Q> ReviewJobLiveness<Q> {
    pub fn new(queue: Arc<Q>) -> Self {
        Self(queue)
    }
}

impl<Q: JobQueue> ReviewJobs for ReviewJobLiveness<Q> {
    async fn is_live(&self, review: &StuckReview) -> Result<bool, ReviewError> {
        let key = pull_requests_key(review)?;
        let job = self
            .0
            .find_by_key(&JobKind::new(REVIEW_JOB_KIND), &JobDedupKey::new(key))
            .await
            .map_err(|error| ReviewError::Unexpected(error.into()))?;
        Ok(job.is_some_and(|job| {
            matches!(
                job.state,
                JobState::Queued { .. } | JobState::Running { .. }
            )
        }))
    }
}

fn pull_requests_key(review: &StuckReview) -> Result<String, ReviewError> {
    let invalid =
        |error: pull_requests::domain::InvalidValue| ReviewError::Unexpected(error.into());
    Ok(review_dedup_key(
        PullRepositoryId(review.repository.0),
        PullRequestNumber::new(review.number.get()).map_err(invalid)?,
        &PullSha::parse(review.head.as_str()).map_err(invalid)?,
    ))
}

fn review_request(task: &ReviewTask) -> Result<ReviewRequest, anyhow::Error> {
    Ok(ReviewRequest {
        repository: RepositoryRef::parse(
            task.repository.id.0,
            task.repository.owner.as_str(),
            task.repository.name.as_str(),
        )?,
        number: PullNumber::new(task.number.get())?,
        base: Branch::new(&task.base.name, task.base.sha.as_str())?,
        head: Branch::new(&task.head.name, task.head.sha.as_str())?,
    })
}

pub struct ReviewJob<W, C, S, A>(ReviewStarter<W, C, S, A, SystemClock>);

impl<W, C, S, A> ReviewJob<W, C, S, A> {
    pub fn new(starter: ReviewStarter<W, C, S, A, SystemClock>) -> Self {
        Self(starter)
    }
}

impl<W, C, S, A> JobHandler for ReviewJob<W, C, S, A>
where
    W: ReviewWriter,
    C: CommitCache,
    S: SnapshotWorkspace,
    A: AgentTasks,
{
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> BoxFuture<'a, Result<(), HandlerError>> {
        Box::pin(async move {
            let task = ReviewTask::from_payload(&job.payload).map_err(HandlerError::Permanent)?;
            let request = review_request(&task).map_err(HandlerError::Permanent)?;
            let label = format!(
                "{}/{}#{}",
                request.repository.owner.as_str(),
                request.repository.name.as_str(),
                request.number.get()
            );
            match self.0.start(&request, job.is_last_attempt()).await {
                Ok(Started::Launched(review)) => {
                    tracing::info!(%label, review = review.0, "review started");
                    Ok(())
                }
                Ok(Started::Skipped(status)) => {
                    tracing::debug!(%label, status = status.name(), "review already handled");
                    Ok(())
                }
                Ok(Started::Inconclusive(reason)) => {
                    tracing::warn!(%label, %reason, "review is inconclusive");
                    Ok(())
                }
                Err(error) => Err(HandlerError::Transient(
                    anyhow::Error::new(error).context(label),
                )),
            }
        })
    }
}

pub async fn run_review_reconciler<W, A, R, P, S, J>(
    reconciler: ReviewReconciler<W, A, R, P, S, J, SystemClock>,
    interval: Duration,
    shutdown: impl std::future::Future<Output = ()>,
) where
    W: ReviewWriter,
    A: AgentTasks,
    R: SnapshotReader,
    P: reviews::ports::OutputParser,
    S: SnapshotWorkspace,
    J: ReviewJobs,
{
    let mut shutdown = pin!(shutdown);
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            () = &mut shutdown => break,
            _ = ticker.tick() => {}
        }
        let report = reconciler.tick().await;
        if report.completed
            + report.failed
            + report.retries_started
            + report.snapshots_removed
            + report.stuck_concluded
            + report.errors
            > 0
        {
            tracing::info!(?report, "reconciled reviews");
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ProviderOutputParser {
    claude: ClaudeOutputParser,
    cursor: CursorOutputParser,
}

impl reviews::ports::OutputParser for ProviderOutputParser {
    fn parse(
        &self,
        provider: AgentProvider,
        output: &str,
    ) -> Result<reviews::ports::AgentReport, reviews::ports::OutputError> {
        match provider {
            AgentProvider::Claude => self.claude.parse(provider, output),
            AgentProvider::Cursor => self.cursor.parse(provider, output),
        }
    }
}
