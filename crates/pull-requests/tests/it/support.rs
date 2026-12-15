use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use pull_requests::domain::{
    Branch, ListEtag, Listing, PollState, PullNumber, PullRequest, PullRequestError, PullRequestId,
    PullState, RepositoryId, RepositoryRef, Scheduled,
};
use pull_requests::ports::{
    Clock, GithubPullRequests, MonitoredRepositories, PollScheduler, PullRequestStore,
    ReviewScheduler,
};
use pull_requests::tasks::{PollTask, ReviewTask};
use time::{Duration, OffsetDateTime};

pub fn t0() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::days(20_000)
}

pub fn sha(seed: char) -> String {
    seed.to_string().repeat(40)
}

pub fn repository() -> RepositoryRef {
    RepositoryRef::parse(7, "octocat", "hello").unwrap()
}

pub fn pull(number: i64, head: char) -> PullRequest {
    PullRequest {
        id: PullRequestId(1000 + number),
        number: PullNumber::new(number).unwrap(),
        repository_id: RepositoryId(7),
        title: format!("change {number}"),
        author: Some("hubot".to_owned()),
        base: Branch::new("main", &sha('b')).unwrap(),
        head: Branch::new("feature", &sha(head)).unwrap(),
        head_repository_id: Some(RepositoryId(7)),
        state: PullState::Open,
        draft: false,
    }
}

pub fn changed(pull_requests: Vec<PullRequest>, etag: &str) -> Listing {
    Listing::Changed {
        pull_requests,
        etag: Some(ListEtag::new(etag.to_owned())),
        poll_interval: None,
    }
}

type Answer = Result<Listing, PullRequestError>;

#[derive(Clone, Default)]
pub struct FakeGithub {
    answers: Arc<Mutex<VecDeque<Answer>>>,
    etags: Arc<Mutex<Vec<Option<String>>>>,
}

impl FakeGithub {
    pub fn push(&self, answer: Answer) {
        self.answers.lock().unwrap().push_back(answer);
    }

    pub fn etags_sent(&self) -> Vec<Option<String>> {
        self.etags.lock().unwrap().clone()
    }
}

impl GithubPullRequests for FakeGithub {
    async fn list_open(
        &self,
        _repository: &RepositoryRef,
        etag: Option<&ListEtag>,
    ) -> Result<Listing, PullRequestError> {
        self.etags
            .lock()
            .unwrap()
            .push(etag.map(|etag| etag.as_str().to_owned()));
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("an answer was queued")
    }
}

#[derive(Default)]
struct StoreInner {
    states: HashMap<RepositoryId, PollState>,
    listings: Vec<Vec<PullRequest>>,
    gone: bool,
}

#[derive(Clone, Default)]
pub struct FakeStore(Arc<Mutex<StoreInner>>);

impl FakeStore {
    pub fn state(&self) -> PollState {
        self.0
            .lock()
            .unwrap()
            .states
            .get(&RepositoryId(7))
            .cloned()
            .unwrap_or_default()
    }

    pub fn listings(&self) -> Vec<Vec<PullRequest>> {
        self.0.lock().unwrap().listings.clone()
    }

    pub fn vanish(&self) {
        self.0.lock().unwrap().gone = true;
    }
}

impl PullRequestStore for FakeStore {
    async fn poll_state(&self, repository: RepositoryId) -> Result<PollState, PullRequestError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .states
            .get(&repository)
            .cloned()
            .unwrap_or_default())
    }

    async fn record_listing(
        &self,
        repository: RepositoryId,
        pull_requests: &[PullRequest],
        state: &PollState,
        _now: OffsetDateTime,
    ) -> Result<(), PullRequestError> {
        let mut inner = self.0.lock().unwrap();
        if inner.gone {
            return Err(PullRequestError::RepositoryGone);
        }
        inner.listings.push(pull_requests.to_vec());
        inner.states.insert(repository, state.clone());
        Ok(())
    }

    async fn defer(
        &self,
        repository: RepositoryId,
        not_before: Option<OffsetDateTime>,
        _now: OffsetDateTime,
    ) -> Result<(), PullRequestError> {
        let mut inner = self.0.lock().unwrap();
        inner.states.entry(repository).or_default().not_before = not_before;
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct FakeReviews {
    keys: Arc<Mutex<HashSet<String>>>,
    tasks: Arc<Mutex<Vec<ReviewTask>>>,
    fail: Arc<Mutex<bool>>,
}

impl FakeReviews {
    pub fn tasks(&self) -> Vec<ReviewTask> {
        self.tasks.lock().unwrap().clone()
    }

    pub fn fail(&self) {
        *self.fail.lock().unwrap() = true;
    }
}

impl ReviewScheduler for FakeReviews {
    async fn schedule(
        &self,
        task: &ReviewTask,
        _now: OffsetDateTime,
    ) -> Result<Scheduled, PullRequestError> {
        if *self.fail.lock().unwrap() {
            return Err(PullRequestError::Unexpected(anyhow::anyhow!("queue down")));
        }
        if self.keys.lock().unwrap().insert(task.dedup_key()) {
            self.tasks.lock().unwrap().push(task.clone());
            Ok(Scheduled::New)
        } else {
            Ok(Scheduled::Existing)
        }
    }
}

#[derive(Clone, Default)]
pub struct FakePolls {
    keys: Arc<Mutex<HashSet<String>>>,
    tasks: Arc<Mutex<Vec<PollTask>>>,
}

impl FakePolls {
    pub fn tasks(&self) -> Vec<PollTask> {
        self.tasks.lock().unwrap().clone()
    }
}

impl PollScheduler for FakePolls {
    async fn schedule(
        &self,
        task: &PollTask,
        _now: OffsetDateTime,
    ) -> Result<Scheduled, PullRequestError> {
        if self.keys.lock().unwrap().insert(task.dedup_key()) {
            self.tasks.lock().unwrap().push(task.clone());
            Ok(Scheduled::New)
        } else {
            Ok(Scheduled::Existing)
        }
    }
}

#[derive(Clone)]
pub struct FakeRepositories(pub Vec<RepositoryRef>);

impl MonitoredRepositories for FakeRepositories {
    async fn list(&self) -> Result<Vec<RepositoryRef>, PullRequestError> {
        Ok(self.0.clone())
    }
}

#[derive(Clone)]
pub struct FakeClock(Arc<Mutex<OffsetDateTime>>);

impl FakeClock {
    pub fn at(now: OffsetDateTime) -> Self {
        Self(Arc::new(Mutex::new(now)))
    }

    pub fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> OffsetDateTime {
        *self.0.lock().unwrap()
    }
}
