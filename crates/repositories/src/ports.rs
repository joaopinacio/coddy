use std::collections::HashSet;
use std::future::Future;

use time::OffsetDateTime;

use crate::clone_task::CloneTask;
use crate::domain::{MonitoredRepository, RepoRef, Repository, RepositoryError, RepositoryId};

pub trait GithubRepositories: Send + Sync + 'static {
    fn list_accessible(
        &self,
    ) -> impl Future<Output = Result<Vec<Repository>, RepositoryError>> + Send;

    fn get(
        &self,
        repository: &RepoRef,
    ) -> impl Future<Output = Result<Repository, RepositoryError>> + Send;
}

pub trait RepositoryStore: Send + Sync + 'static {
    fn select(
        &self,
        repository: &Repository,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<MonitoredRepository, RepositoryError>> + Send;

    fn unselect(
        &self,
        repository: &RepoRef,
    ) -> impl Future<Output = Result<(), RepositoryError>> + Send;

    fn monitored_ids(
        &self,
    ) -> impl Future<Output = Result<HashSet<RepositoryId>, RepositoryError>> + Send;

    fn list(
        &self,
    ) -> impl Future<Output = Result<Vec<MonitoredRepository>, RepositoryError>> + Send;
}

pub trait CloneScheduler: Send + Sync + 'static {
    fn schedule(
        &self,
        task: &CloneTask,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<(), RepositoryError>> + Send;
}

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> OffsetDateTime;
}
