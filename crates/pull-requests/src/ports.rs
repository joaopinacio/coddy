use std::future::Future;

use time::OffsetDateTime;

use crate::domain::{
    HeadKey, HeadReviewEntry, ListEtag, Listing, Owner, PollState, PullListQuery, PullRequest,
    PullRequestError, RepoName, RepositoryId, RepositoryRef, Scheduled, StoredPullRequests,
};
use crate::tasks::{PollTask, ReviewTask};

pub trait GithubPullRequests: Send + Sync + 'static {
    fn list_open(
        &self,
        repository: &RepositoryRef,
        etag: Option<&ListEtag>,
    ) -> impl Future<Output = Result<Listing, PullRequestError>> + Send;
}

pub trait PullRequestStore: Send + Sync + 'static {
    fn poll_state(
        &self,
        repository: RepositoryId,
    ) -> impl Future<Output = Result<PollState, PullRequestError>> + Send;

    fn record_listing(
        &self,
        repository: RepositoryId,
        pull_requests: &[PullRequest],
        state: &PollState,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<(), PullRequestError>> + Send;

    fn defer(
        &self,
        repository: RepositoryId,
        not_before: Option<OffsetDateTime>,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<(), PullRequestError>> + Send;
}

pub trait PullRequestReader: Send + Sync + 'static {
    fn list(
        &self,
        owner: &Owner,
        name: &RepoName,
        query: &PullListQuery,
    ) -> impl Future<Output = Result<StoredPullRequests, PullRequestError>> + Send;
}

pub trait HeadReviews: Send + Sync + 'static {
    fn latest(
        &self,
        heads: &[HeadKey],
    ) -> impl Future<Output = Result<Vec<HeadReviewEntry>, PullRequestError>> + Send;
}

pub trait MonitoredRepositories: Send + Sync + 'static {
    fn list(&self) -> impl Future<Output = Result<Vec<RepositoryRef>, PullRequestError>> + Send;
}

pub trait PollScheduler: Send + Sync + 'static {
    fn schedule(
        &self,
        task: &PollTask,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<Scheduled, PullRequestError>> + Send;
}

pub trait ReviewScheduler: Send + Sync + 'static {
    fn schedule(
        &self,
        task: &ReviewTask,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<Scheduled, PullRequestError>> + Send;
}

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> OffsetDateTime;
}
