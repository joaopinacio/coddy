use anyhow::anyhow;

use crate::domain::{
    InconclusiveReason, RepositoryRef, ReviewError, ReviewId, ReviewRequest, ReviewStatus,
    SnapshotSpec,
};
use crate::ports::{
    AgentError, AgentJob, AgentTasks, CacheFailure, Clock, CommitCache, NewExecution,
    PreparedSnapshot, ReviewWriter, SnapshotFailure, SnapshotWorkspace, StartRound,
};
use crate::settings::ReviewSettings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Started {
    Launched(ReviewId),
    Skipped(ReviewStatus),
    Inconclusive(InconclusiveReason),
}

#[derive(Debug, thiserror::Error)]
#[error("starting the review failed, try again later")]
pub struct StartError(#[source] pub anyhow::Error);

enum Setback {
    Final(InconclusiveReason),
    Transient(InconclusiveReason, anyhow::Error),
}

pub struct ReviewStarter<W, C, S, A, K> {
    writer: W,
    cache: C,
    snapshots: S,
    agents: A,
    clock: K,
    settings: ReviewSettings,
}

impl<W, C, S, A, K> ReviewStarter<W, C, S, A, K>
where
    W: ReviewWriter,
    C: CommitCache,
    S: SnapshotWorkspace,
    A: AgentTasks,
    K: Clock,
{
    pub fn new(
        writer: W,
        cache: C,
        snapshots: S,
        agents: A,
        clock: K,
        settings: ReviewSettings,
    ) -> Self {
        Self {
            writer,
            cache,
            snapshots,
            agents,
            clock,
            settings,
        }
    }

    pub async fn start(
        &self,
        request: &ReviewRequest,
        last_attempt: bool,
    ) -> Result<Started, StartError> {
        let now = self.clock.now();
        let opened = self
            .writer
            .open(request, now)
            .await
            .map_err(|error| StartError(error.into()))?;
        let review = opened.review;
        if review.status != ReviewStatus::Queued {
            return Ok(Started::Skipped(review.status));
        }
        let reason = match self.prepare(request, review.id).await {
            Ok(started) => return Ok(started),
            Err(Setback::Final(reason)) => reason,
            Err(Setback::Transient(reason, error)) if last_attempt => {
                tracing::warn!(review = review.id.0, %error, "giving up on starting the review");
                reason
            }
            Err(Setback::Transient(_, error)) => return Err(StartError(error)),
        };
        self.writer
            .conclude(review.id, reason, self.clock.now())
            .await
            .map_err(|error| StartError(error.into()))?;
        Ok(Started::Inconclusive(reason))
    }

    async fn prepare(&self, request: &ReviewRequest, review: ReviewId) -> Result<Started, Setback> {
        self.ensure_commits(request).await?;
        let spec = request.snapshot_spec();
        let snapshot = self.snapshot(&request.repository, &spec).await?;
        let now = self.clock.now();
        let job = AgentJob {
            key: ReviewSettings::job_key(review, 1),
            snapshot_path: snapshot.path.clone(),
            prompt_id: self.settings.prompt_id.clone(),
            provider: self.settings.provider,
            deadline: now + self.settings.agent_deadline,
        };
        let task = self.agents.submit(&job).await.map_err(|error| {
            let error = match error {
                AgentError::DeadlinePassed => anyhow!("the agent deadline had passed"),
                AgentError::Unexpected(source) => source,
            };
            Setback::Transient(InconclusiveReason::Internal, error)
        })?;
        let start = StartRound {
            review,
            merge_base: snapshot.merge_base,
            snapshot_path: snapshot.path,
            first: NewExecution {
                attempt: 1,
                task,
                prompt_id: self.settings.prompt_id.clone(),
            },
        };
        match self.writer.start_round(&start, now).await {
            Ok(()) => Ok(Started::Launched(review)),
            Err(ReviewError::Stale) => Ok(Started::Skipped(ReviewStatus::Running)),
            Err(ReviewError::Unexpected(error)) => {
                Err(Setback::Transient(InconclusiveReason::Internal, error))
            }
        }
    }

    async fn ensure_commits(&self, request: &ReviewRequest) -> Result<(), Setback> {
        let repository = &request.repository;
        let mut present = true;
        for sha in [&request.head.sha, &request.base.sha] {
            present &= self
                .cache
                .has_commit(repository, sha)
                .await
                .map_err(cache_setback)?;
        }
        if present {
            return Ok(());
        }
        self.cache.sync(repository).await.map_err(cache_setback)
    }

    async fn snapshot(
        &self,
        repository: &RepositoryRef,
        spec: &SnapshotSpec,
    ) -> Result<PreparedSnapshot, Setback> {
        match self.snapshots.create(spec, self.clock.now()).await {
            Err(SnapshotFailure::MissingCommit) => {
                self.cache.sync(repository).await.map_err(cache_setback)?;
                self.snapshots
                    .create(spec, self.clock.now())
                    .await
                    .map_err(snapshot_setback)
            }
            other => other.map_err(snapshot_setback),
        }
    }
}

fn cache_setback(failure: CacheFailure) -> Setback {
    match failure {
        CacheFailure::Gone => Setback::Final(InconclusiveReason::CommitUnavailable),
        CacheFailure::Unavailable(error) => {
            Setback::Transient(InconclusiveReason::CommitUnavailable, error)
        }
    }
}

fn snapshot_setback(failure: SnapshotFailure) -> Setback {
    match failure {
        SnapshotFailure::MissingCommit => Setback::Final(InconclusiveReason::CommitUnavailable),
        SnapshotFailure::NoMergeBase => Setback::Final(InconclusiveReason::NoMergeBase),
        SnapshotFailure::TooLarge => Setback::Final(InconclusiveReason::SnapshotTooLarge),
        SnapshotFailure::Unexpected(error) => {
            Setback::Transient(InconclusiveReason::Internal, error)
        }
    }
}
