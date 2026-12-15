use std::collections::HashMap;
use std::sync::Mutex;

use github_api::domain::{Etag, Fetched, GithubError, LimitKind, RateLimit, Resource, Response};
use github_api::ports::GithubApi;
use repositories::domain::{RepoRef, Repository};
use repositories::ports::GithubRepositories;
use repositories_github::GithubRepositoryClient;
use serde_json::{Value, json};

pub const FIRST_PAGE: &str =
    "/user/repos?per_page=100&sort=full_name&affiliation=owner,collaborator,organization_member";

pub enum Answer {
    Page {
        body: Value,
        next: Option<&'static str>,
    },
    Fail(fn() -> GithubError),
}

#[derive(Default)]
pub struct FakeApi {
    answers: Mutex<HashMap<String, Answer>>,
}

impl FakeApi {
    pub fn with(mut self, resource: &str, answer: Answer) -> Self {
        self.answers
            .get_mut()
            .unwrap()
            .insert(resource.to_owned(), answer);
        self
    }
}

impl GithubApi for FakeApi {
    async fn get(&self, resource: &Resource, _etag: Option<&Etag>) -> Result<Fetched, GithubError> {
        let answers = self.answers.lock().unwrap();
        match answers.get(resource.as_str()) {
            None => Err(GithubError::NotFound),
            Some(Answer::Fail(failure)) => Err(failure()),
            Some(Answer::Page { body, next }) => Ok(Fetched::Modified(Response {
                body: serde_json::to_vec(body).unwrap(),
                etag: None,
                next: next.map(Resource::path),
                rate_limit: RateLimit::default(),
                poll_interval: None,
            })),
        }
    }
}

pub fn client(api: FakeApi) -> GithubRepositoryClient<FakeApi> {
    GithubRepositoryClient::new(api)
}

pub fn github_repo(id: i64, owner: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "full_name": format!("{owner}/{name}"),
        "private": false,
        "fork": false,
        "default_branch": "main",
        "archived": false,
        "owner": { "login": owner, "id": 1 },
        "permissions": { "admin": false, "push": false, "pull": true }
    })
}

pub fn page(body: Value) -> Answer {
    Answer::Page { body, next: None }
}

pub fn rate_limited() -> GithubError {
    GithubError::RateLimited {
        kind: LimitKind::Primary,
        retry_after: None,
        reset_at: None,
    }
}

pub async fn list(api: FakeApi) -> Result<Vec<Repository>, repositories::domain::RepositoryError> {
    client(api).list_accessible().await
}

pub async fn get(
    api: FakeApi,
    owner: &str,
    name: &str,
) -> Result<Repository, repositories::domain::RepositoryError> {
    client(api).get(&RepoRef::parse(owner, name).unwrap()).await
}
