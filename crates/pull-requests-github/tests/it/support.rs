use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use github_api::domain::{Etag, Fetched, GithubError, RateLimit, Resource, Response};
use github_api::ports::GithubApi;
use pull_requests::domain::{ListEtag, Listing, PullRequestError, RepositoryRef};
use pull_requests::ports::GithubPullRequests;
use pull_requests_github::GithubPullRequestClient;
use serde_json::{Value, json};
use time::Duration;

pub const FIRST_PAGE: &str =
    "/repos/octocat/hello/pulls?state=open&sort=updated&direction=desc&per_page=100";

pub fn sha(seed: char) -> String {
    seed.to_string().repeat(40)
}

pub struct Page {
    pub body: Value,
    pub next: Option<&'static str>,
    pub etag: Option<&'static str>,
    pub poll_interval: Option<Duration>,
}

pub fn page(body: Value) -> Page {
    Page {
        body,
        next: None,
        etag: None,
        poll_interval: None,
    }
}

type Answer = Result<Fetched, GithubError>;
type Call = (String, Option<String>);

#[derive(Clone, Default)]
pub struct FakeApi {
    answers: Arc<Mutex<VecDeque<Answer>>>,
    calls: Arc<Mutex<Vec<Call>>>,
}

impl FakeApi {
    pub fn page(self, page: Page) -> Self {
        self.answers
            .lock()
            .unwrap()
            .push_back(Ok(Fetched::Modified(Response {
                body: serde_json::to_vec(&page.body).unwrap(),
                etag: page.etag.map(|etag| Etag::new(etag.to_owned())),
                next: page.next.map(Resource::path),
                rate_limit: RateLimit::default(),
                poll_interval: page.poll_interval,
            })));
        self
    }

    pub fn not_modified(self, poll_interval: Option<Duration>) -> Self {
        self.answers
            .lock()
            .unwrap()
            .push_back(Ok(Fetched::NotModified {
                rate_limit: RateLimit::default(),
                poll_interval,
            }));
        self
    }

    pub fn fail(self, error: GithubError) -> Self {
        self.answers.lock().unwrap().push_back(Err(error));
        self
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
}

impl GithubApi for FakeApi {
    async fn get(&self, resource: &Resource, etag: Option<&Etag>) -> Answer {
        self.calls.lock().unwrap().push((
            resource.as_str().to_owned(),
            etag.map(|etag| etag.as_str().to_owned()),
        ));
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("an answer was queued")
    }
}

pub fn repository() -> RepositoryRef {
    RepositoryRef::parse(7, "octocat", "hello").unwrap()
}

pub async fn list(api: &FakeApi, etag: Option<&str>) -> Result<Listing, PullRequestError> {
    GithubPullRequestClient::new(api.clone())
        .list_open(
            &repository(),
            etag.map(|etag| ListEtag::new(etag.to_owned())).as_ref(),
        )
        .await
}

pub fn pull(number: i64, head: char) -> Value {
    json!({
        "id": 1000 + number,
        "number": number,
        "state": "open",
        "title": format!("change {number}"),
        "draft": false,
        "user": { "login": "hubot", "id": 2 },
        "head": {
            "ref": "feature",
            "sha": sha(head),
            "repo": { "id": 7, "name": "hello" }
        },
        "base": {
            "ref": "main",
            "sha": sha('b'),
            "repo": { "id": 7, "name": "hello" }
        }
    })
}
