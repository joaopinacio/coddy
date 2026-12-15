use crate::clone_task::CloneTask;
use crate::domain::{AvailableRepository, MonitoredRepository, RepoRef, RepositoryError};
use crate::ports::{Clock, CloneScheduler, GithubRepositories, RepositoryStore};

pub struct RepositoryService<G, S, K, C> {
    github: G,
    store: S,
    scheduler: K,
    clock: C,
}

impl<G: GithubRepositories, S: RepositoryStore, K: CloneScheduler, C: Clock>
    RepositoryService<G, S, K, C>
{
    pub fn new(github: G, store: S, scheduler: K, clock: C) -> Self {
        Self {
            github,
            store,
            scheduler,
            clock,
        }
    }

    pub async fn available(&self) -> Result<Vec<AvailableRepository>, RepositoryError> {
        let accessible = self.github.list_accessible().await?;
        let monitored = self.store.monitored_ids().await?;
        Ok(accessible
            .into_iter()
            .map(|repository| AvailableRepository {
                monitored: monitored.contains(&repository.id),
                repository,
            })
            .collect())
    }

    pub async fn select(
        &self,
        repository: &RepoRef,
    ) -> Result<MonitoredRepository, RepositoryError> {
        let found = self.github.get(repository).await?;
        let now = self.clock.now();
        let monitored = self.store.select(&found, now).await?;
        self.scheduler
            .schedule(&CloneTask::for_repository(&monitored.repository), now)
            .await?;
        Ok(monitored)
    }

    pub async fn unselect(&self, repository: &RepoRef) -> Result<(), RepositoryError> {
        self.store.unselect(repository).await
    }
}
