use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use jobs::domain::{ClaimedJob, DedupKey, JobKind, NewJob};
use jobs::handler::{BoxFuture, HandlerError, JobHandler};
use jobs::ports::{JobQueue, QueueError};
use pull_requests::domain::{PullRequestError, RepositoryRef, Scheduled};
use pull_requests::planner::PollPlanner;
use pull_requests::poll::{PollOutcome, PollService};
use pull_requests::ports::{
    Clock, GithubPullRequests, MonitoredRepositories, PollScheduler, PullRequestStore,
    ReviewScheduler,
};
use pull_requests::tasks::{POLL_JOB_KIND, PollTask, REVIEW_JOB_KIND, ReviewTask};
use repositories::ports::RepositoryStore;
use time::OffsetDateTime;

use crate::SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }
}

fn queue_error(error: QueueError) -> PullRequestError {
    match error {
        QueueError::LeaseLost => {
            PullRequestError::Unexpected(anyhow::anyhow!("enqueue lost a lease"))
        }
        QueueError::Unexpected(source) => PullRequestError::Unexpected(source),
    }
}

async fn enqueue<Q: JobQueue>(
    queue: &Q,
    job: NewJob,
    now: OffsetDateTime,
) -> Result<Scheduled, PullRequestError> {
    match queue.enqueue(job, now).await.map_err(queue_error)? {
        jobs::domain::Enqueued::Created(_) => Ok(Scheduled::New),
        jobs::domain::Enqueued::Duplicate(_) => Ok(Scheduled::Existing),
    }
}

pub struct PollJobs<Q>(Arc<Q>);

impl<Q> PollJobs<Q> {
    pub fn new(queue: Arc<Q>) -> Self {
        Self(queue)
    }
}

impl<Q: JobQueue> PollScheduler for PollJobs<Q> {
    async fn schedule(
        &self,
        task: &PollTask,
        now: OffsetDateTime,
    ) -> Result<Scheduled, PullRequestError> {
        let job = NewJob::new(
            JobKind::new(POLL_JOB_KIND),
            DedupKey::new(task.dedup_key()),
            task.payload(),
        );
        enqueue(&*self.0, job, now).await
    }
}

pub struct ReviewJobs<Q>(Arc<Q>);

impl<Q> ReviewJobs<Q> {
    pub fn new(queue: Arc<Q>) -> Self {
        Self(queue)
    }
}

impl<Q: JobQueue> ReviewScheduler for ReviewJobs<Q> {
    async fn schedule(
        &self,
        task: &ReviewTask,
        now: OffsetDateTime,
    ) -> Result<Scheduled, PullRequestError> {
        let job = NewJob::new(
            JobKind::new(REVIEW_JOB_KIND),
            DedupKey::new(task.dedup_key()),
            task.payload(),
        );
        enqueue(&*self.0, job, now).await
    }
}

pub struct MonitoredRepos<S>(S);

impl<S> MonitoredRepos<S> {
    pub fn new(store: S) -> Self {
        Self(store)
    }
}

impl<S: RepositoryStore> MonitoredRepositories for MonitoredRepos<S> {
    async fn list(&self) -> Result<Vec<RepositoryRef>, PullRequestError> {
        let monitored = self
            .0
            .list()
            .await
            .map_err(|error| PullRequestError::Unexpected(error.into()))?;
        Ok(monitored
            .into_iter()
            .filter_map(|monitored| {
                let repository = monitored.repository;
                let full_name = format!("{}/{}", repository.owner.as_str(), repository.name.as_str());
                match RepositoryRef::parse(
                    repository.id.0,
                    repository.owner.as_str(),
                    repository.name.as_str(),
                ) {
                    Ok(reference) => Some(reference),
                    Err(error) => {
                        tracing::warn!(%full_name, %error, "not polling a repository with an unsupported name");
                        None
                    }
                }
            })
            .collect())
    }
}

pub struct PollJob<G, S, R, C>(PollService<G, S, R, C>);

impl<G, S, R, C> PollJob<G, S, R, C> {
    pub fn new(service: PollService<G, S, R, C>) -> Self {
        Self(service)
    }
}

impl<G: GithubPullRequests, S: PullRequestStore, R: ReviewScheduler, C: Clock> JobHandler
    for PollJob<G, S, R, C>
{
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> BoxFuture<'a, Result<(), HandlerError>> {
        Box::pin(async move {
            let task = PollTask::from_payload(&job.payload).map_err(HandlerError::Permanent)?;
            let repository = format!(
                "{}/{}",
                task.repository.owner.as_str(),
                task.repository.name.as_str()
            );
            match self.0.poll(&task).await {
                Ok(outcome) => {
                    log_outcome(&repository, outcome);
                    Ok(())
                }
                Err(PullRequestError::NotFound) => Err(HandlerError::Permanent(
                    anyhow::Error::new(PullRequestError::NotFound).context(repository),
                )),
                Err(error) => Err(HandlerError::Transient(
                    anyhow::Error::new(error).context(repository),
                )),
            }
        })
    }
}

fn log_outcome(repository: &str, outcome: PollOutcome) {
    match outcome {
        PollOutcome::Listed {
            open,
            reviews_enqueued,
        } => tracing::info!(repository, open, reviews_enqueued, "polled pull requests"),
        PollOutcome::Unchanged => tracing::debug!(repository, "pull requests unchanged"),
        PollOutcome::NotDue { until } => {
            tracing::debug!(repository, %until, "polling is deferred");
        }
        PollOutcome::RepositoryGone => {
            tracing::info!(repository, "repository was unselected during the poll");
        }
    }
}

pub async fn run_poll_scheduler<M: MonitoredRepositories, P: PollScheduler, C: Clock>(
    planner: PollPlanner<M, P, C>,
    interval: Duration,
    shutdown: impl std::future::Future<Output = ()>,
) {
    let mut shutdown = pin!(shutdown);
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            () = &mut shutdown => break,
            _ = ticker.tick() => {}
        }
        match planner.plan(interval).await {
            Ok(scheduled) => tracing::debug!(scheduled, "planned pull request polls"),
            Err(error) => tracing::error!(%error, "planning pull request polls failed"),
        }
    }
}
