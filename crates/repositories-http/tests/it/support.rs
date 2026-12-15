use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use repositories::clone_task::CloneTask;
use repositories::domain::{
    MonitoredRepository, Owner, RepoName, RepoRef, Repository, RepositoryError, RepositoryId,
};
use repositories::ports::{Clock, CloneScheduler, GithubRepositories, RepositoryStore};
use repositories::service::RepositoryService;
use time::{Duration, OffsetDateTime};
use tower::ServiceExt;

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

#[derive(Clone, Default)]
pub struct FakeGithub {
    repositories: Vec<Repository>,
    failure: Option<fn() -> RepositoryError>,
}

impl GithubRepositories for FakeGithub {
    async fn list_accessible(&self) -> Result<Vec<Repository>, RepositoryError> {
        if let Some(failure) = self.failure {
            return Err(failure());
        }
        Ok(self.repositories.clone())
    }

    async fn get(&self, wanted: &RepoRef) -> Result<Repository, RepositoryError> {
        if let Some(failure) = self.failure {
            return Err(failure());
        }
        self.repositories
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
    scheduled: Arc<Mutex<HashSet<String>>>,
}

impl MemoryScheduler {
    pub fn count(&self) -> usize {
        self.scheduled.lock().unwrap().len()
    }
}

impl CloneScheduler for MemoryScheduler {
    async fn schedule(
        &self,
        task: &CloneTask,
        _now: OffsetDateTime,
    ) -> Result<(), RepositoryError> {
        self.scheduled.lock().unwrap().insert(task.dedup_key());
        Ok(())
    }
}

pub struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> OffsetDateTime {
        now()
    }
}

pub struct App {
    pub router: Router,
    pub scheduler: MemoryScheduler,
}

pub fn app_with(github: FakeGithub) -> App {
    let scheduler = MemoryScheduler::default();
    let service = RepositoryService::new(
        github,
        MemoryStore::default(),
        scheduler.clone(),
        FixedClock,
    );
    App {
        router: repositories_http::router(Arc::new(service)),
        scheduler,
    }
}

pub fn app(accessible: Vec<Repository>) -> App {
    app_with(FakeGithub {
        repositories: accessible,
        failure: None,
    })
}

pub fn failing_app(failure: fn() -> RepositoryError) -> App {
    app_with(FakeGithub {
        repositories: vec![],
        failure: Some(failure),
    })
}

pub async fn send(router: &Router, method: Method, uri: &str) -> (StatusCode, serde_json::Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .expect("request builds");
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("router answers");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 65536)
        .await
        .expect("body reads");
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("body is json")
    };
    (status, body)
}
