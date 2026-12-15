use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use repositories::clone_task::CloneTask;
use repositories::domain::{
    MonitoredRepository, Owner, RepoName, RepoRef, Repository, RepositoryError, RepositoryId,
};
use repositories::ports::{Clock, CloneScheduler, GithubRepositories, RepositoryStore};
use repositories::service::RepositoryService;
use time::{Duration, OffsetDateTime};

pub fn now() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::days(20_000)
}

pub fn repository(id: i64, owner: &str, name: &str) -> Repository {
    Repository {
        id: RepositoryId(id),
        owner: Owner::parse(owner).unwrap(),
        name: RepoName::parse(name).unwrap(),
        default_branch: "main".to_owned(),
        private: false,
        fork: false,
    }
}

pub fn reference(owner: &str, name: &str) -> RepoRef {
    RepoRef::parse(owner, name).unwrap()
}

type Failure = fn() -> RepositoryError;

#[derive(Clone, Default)]
pub struct FakeGithub {
    repositories: Arc<Mutex<Vec<Repository>>>,
    failure: Arc<Mutex<Option<Failure>>>,
}

impl FakeGithub {
    pub fn with(repositories: Vec<Repository>) -> Self {
        Self {
            repositories: Arc::new(Mutex::new(repositories)),
            failure: Arc::default(),
        }
    }

    pub fn fail_with(&self, failure: Failure) {
        *self.failure.lock().unwrap() = Some(failure);
    }

    fn check(&self) -> Result<(), RepositoryError> {
        match *self.failure.lock().unwrap() {
            Some(failure) => Err(failure()),
            None => Ok(()),
        }
    }
}

impl GithubRepositories for FakeGithub {
    async fn list_accessible(&self) -> Result<Vec<Repository>, RepositoryError> {
        self.check()?;
        Ok(self.repositories.lock().unwrap().clone())
    }

    async fn get(&self, wanted: &RepoRef) -> Result<Repository, RepositoryError> {
        self.check()?;
        self.repositories
            .lock()
            .unwrap()
            .iter()
            .find(|found| found.owner == wanted.owner && found.name == wanted.name)
            .cloned()
            .ok_or(RepositoryError::NotFound)
    }
}

#[derive(Clone, Default)]
pub struct MemoryStore {
    rows: Arc<Mutex<BTreeMap<RepositoryId, MonitoredRepository>>>,
}

impl RepositoryStore for MemoryStore {
    async fn select(
        &self,
        repository: &Repository,
        now: OffsetDateTime,
    ) -> Result<MonitoredRepository, RepositoryError> {
        let mut rows = self.rows.lock().unwrap();
        let selected_at = rows.get(&repository.id).map_or(now, |row| row.selected_at);
        let row = MonitoredRepository {
            repository: repository.clone(),
            selected_at,
        };
        rows.insert(repository.id, row.clone());
        Ok(row)
    }

    async fn unselect(&self, wanted: &RepoRef) -> Result<(), RepositoryError> {
        self.rows.lock().unwrap().retain(|_, row| {
            !(row.repository.owner == wanted.owner && row.repository.name == wanted.name)
        });
        Ok(())
    }

    async fn monitored_ids(&self) -> Result<HashSet<RepositoryId>, RepositoryError> {
        Ok(self.rows.lock().unwrap().keys().copied().collect())
    }

    async fn list(&self) -> Result<Vec<MonitoredRepository>, RepositoryError> {
        Ok(self.rows.lock().unwrap().values().cloned().collect())
    }
}

#[derive(Clone, Default)]
pub struct MemoryScheduler {
    keys: Arc<Mutex<HashSet<String>>>,
    scheduled: Arc<Mutex<Vec<CloneTask>>>,
    failing: Arc<Mutex<bool>>,
}

impl MemoryScheduler {
    pub fn scheduled(&self) -> Vec<CloneTask> {
        self.scheduled.lock().unwrap().clone()
    }

    pub fn fail(&self) {
        *self.failing.lock().unwrap() = true;
    }
}

impl CloneScheduler for MemoryScheduler {
    async fn schedule(
        &self,
        task: &CloneTask,
        _now: OffsetDateTime,
    ) -> Result<(), RepositoryError> {
        if *self.failing.lock().unwrap() {
            return Err(RepositoryError::Unexpected(anyhow::anyhow!("queue down")));
        }
        if self.keys.lock().unwrap().insert(task.dedup_key()) {
            self.scheduled.lock().unwrap().push(task.clone());
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> OffsetDateTime {
        now()
    }
}

pub type TestService = RepositoryService<FakeGithub, MemoryStore, MemoryScheduler, FixedClock>;

pub struct Harness {
    pub service: TestService,
    pub github: FakeGithub,
    pub store: MemoryStore,
    pub scheduler: MemoryScheduler,
}

pub fn harness(accessible: Vec<Repository>) -> Harness {
    let github = FakeGithub::with(accessible);
    let store = MemoryStore::default();
    let scheduler = MemoryScheduler::default();
    Harness {
        service: RepositoryService::new(
            github.clone(),
            store.clone(),
            scheduler.clone(),
            FixedClock,
        ),
        github,
        store,
        scheduler,
    }
}
