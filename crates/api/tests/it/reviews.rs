use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use api::PgTaskService;
use api::server::Shutdown;
use jobs::domain::{ClaimedJob, JobId, JobKind};
use jobs::handler::{HandlerError, JobHandler, JobRegistry};
use jobs::retry::Backoff;
use jobs::worker::WorkerConfig;
use platform::auth::ApiToken;
use provider::{Invocation, Limits as Limits_, Output, Provider, ProviderError};
use provider_fake::{Behavior, FakeProvider};
use pull_requests::domain::RepositoryRef;
use pull_requests::ports::PollScheduler;
use pull_requests::tasks::PollTask;
use pull_requests::tasks::REVIEW_JOB_KIND;
use repo_cache::domain::{AccessToken, CacheError, CommitSha, RepoKey, TokenError};
use repo_cache::ports::{RepoCache, TokenSource};
use repo_cache_git::{GitCacheConfig, GitRepoCache};
use repositories::domain::{Owner, RepoName, Repository, RepositoryId};
use repositories::ports::RepositoryStore;
use repositories_postgres::PgRepositoryStore;
use reviews::domain::{
    AgentFailure, ExecutionState, InconclusiveReason, ReviewDetail, ReviewId, ReviewQuery,
    ReviewStatus,
};
use reviews::ports::ReviewStore;
use reviews::settings::ReviewSettings;
use runner::config::RunnerToken;
use runner::http_backend::HttpBackend;
use runner::{ProviderName, Providers, Runner};
use serde_json::{Value, json};
use snapshots::domain::Limits;
use sqlx::PgPool;
use tempfile::TempDir;
use time::OffsetDateTime;
use tokio::net::TcpListener;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{TestApp, sign_in, test_app};

const REPO_ID: i64 = 7;
const RUNNER_TOKEN: &str = "fedcba9876543210fedcba9876543210";

const BASE_LIB: &str = "fn add(a: i32, b: i32) -> i32 {\n    a - b\n}\n";
const HEAD_LIB: &str = "fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn danger(input: &str) {\n    run(input);\n}\n";
const NEXT_LIB: &str = "fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn danger(input: &str) {\n    run(input);\n}\n\nfn tail() {}\n";

struct NoToken;

impl TokenSource for NoToken {
    async fn token(&self) -> Result<AccessToken, TokenError> {
        Err(TokenError::NotConnected)
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

struct Remote {
    _remotes: TempDir,
    bare: std::path::PathBuf,
    work: TempDir,
    base: String,
}

impl Remote {
    fn new(extra_files: usize) -> Self {
        let remotes = TempDir::new().unwrap();
        let bare = remotes.path().join("octocat/hello.git");
        std::fs::create_dir_all(&bare).unwrap();
        git(
            &bare,
            &["init", "--quiet", "--bare", "--initial-branch=main"],
        );
        let work = TempDir::new().unwrap();
        git(work.path(), &["init", "--quiet", "--initial-branch=main"]);
        std::fs::create_dir_all(work.path().join("src")).unwrap();
        std::fs::write(work.path().join("src/lib.rs"), BASE_LIB).unwrap();
        for index in 0..extra_files {
            std::fs::write(work.path().join(format!("file{index}.txt")), "x\n").unwrap();
        }
        git(work.path(), &["add", "-A"]);
        git(
            work.path(),
            &["commit", "--quiet", "--no-gpg-sign", "-m", "base"],
        );
        let base = git(work.path(), &["rev-parse", "HEAD"]);
        git(work.path(), &["checkout", "--quiet", "-b", "feature"]);
        Self {
            _remotes: remotes,
            bare,
            work,
            base,
        }
    }

    fn url(&self) -> String {
        format!("file://{}", self._remotes.path().display())
    }

    fn commit(&self, content: &str, message: &str) -> String {
        std::fs::write(self.work.path().join("src/lib.rs"), content).unwrap();
        git(self.work.path(), &["add", "-A"]);
        git(
            self.work.path(),
            &["commit", "--quiet", "--no-gpg-sign", "-m", message],
        );
        let head = git(self.work.path(), &["rev-parse", "HEAD"]);
        git(
            self.work.path(),
            &[
                "push",
                "--quiet",
                "--force",
                self.bare.to_str().unwrap(),
                "main:refs/heads/main",
                "feature:refs/heads/feature",
            ],
        );
        head
    }
}

fn pull(number: i64, base: &str, head: &str) -> Value {
    json!({
        "id": 1000 + number,
        "number": number,
        "state": "open",
        "title": format!("change {number}"),
        "draft": false,
        "user": { "login": "hubot" },
        "head": { "ref": "feature", "sha": head, "repo": { "id": REPO_ID } },
        "base": { "ref": "main", "sha": base, "repo": { "id": REPO_ID } }
    })
}

struct Pipeline {
    app: TestApp,
    remote: Remote,
    snapshot_dir: TempDir,
    _cache_dir: TempDir,
    shutdown: Shutdown,
    tasks: Arc<PgTaskService>,
    store: reviews_postgres::PgReviewStore,
    next_bucket: i64,
    next_etag: i64,
    handles: Vec<tokio::task::JoinHandle<()>>,
}

struct Options {
    behavior: Behavior,
    runner: RunnerKind,
    limits: Limits,
    extra_files: usize,
    settings: fn(&mut ReviewSettings),
}

impl Default for Options {
    fn default() -> Self {
        Self {
            behavior: Behavior::Finder,
            runner: RunnerKind::Claude,
            limits: Limits::default(),
            extra_files: 0,
            settings: |_| {},
        }
    }
}

#[derive(Clone, Copy)]
enum RunnerKind {
    Claude,
    Cursor,
}

struct CursorShaped(FakeProvider);

impl Provider for CursorShaped {
    fn run(
        &self,
        invocation: &Invocation,
        limits: &Limits_,
    ) -> impl std::future::Future<Output = Result<Output, ProviderError>> + Send {
        let inner = self.0.run(invocation, limits);
        async move {
            let Output(text) = inner.await?;
            let envelope: Value = serde_json::from_str(&text)
                .map_err(|error| ProviderError::Malformed(error.to_string()))?;
            let answer = envelope
                .get("structured_output")
                .map(Value::to_string)
                .ok_or_else(|| ProviderError::Malformed("no structured output".to_owned()))?;
            Ok(Output(
                json!({
                    "type": "result",
                    "subtype": "success",
                    "is_error": false,
                    "duration_ms": 777,
                    "duration_api_ms": 700,
                    "result": answer,
                    "session_id": "s",
                    "request_id": "r",
                    "usage": {"inputTokens": 50, "outputTokens": 60, "cacheReadTokens": 70, "cacheWriteTokens": 80}
                })
                .to_string(),
            ))
        }
    }
}

fn worker_config() -> WorkerConfig {
    WorkerConfig {
        concurrency: std::num::NonZeroUsize::new(2).unwrap(),
        lease: time::Duration::seconds(120),
        poll_interval: Duration::from_millis(20),
        backoff: Backoff {
            base: time::Duration::milliseconds(10),
            max: time::Duration::milliseconds(100),
        },
    }
}

impl Pipeline {
    async fn start(pool: PgPool, options: Options) -> Self {
        let app = test_app(pool.clone()).await;
        sign_in(&app).await;
        PgRepositoryStore::new(pool.clone())
            .select(
                &Repository {
                    id: RepositoryId(REPO_ID),
                    owner: Owner::parse("octocat").unwrap(),
                    name: RepoName::parse("hello").unwrap(),
                    default_branch: "main".to_owned(),
                    private: false,
                    fork: false,
                },
                OffsetDateTime::now_utc(),
            )
            .await
            .unwrap();
        let remote = Remote::new(options.extra_files);
        let cache_dir = TempDir::new().unwrap();
        let snapshot_dir = TempDir::new().unwrap();
        let cache = Arc::new(GitRepoCache::new(
            GitCacheConfig::new(cache_dir.path(), &remote.url(), Duration::from_secs(30)).unwrap(),
            NoToken,
        ));
        let snapshots = Arc::new(api::snapshots(
            cache.clone(),
            snapshot_dir.path().to_path_buf(),
            options.limits,
            Duration::from_secs(30),
        ));
        let tasks = api::task_service(pool.clone(), Duration::from_secs(30)).unwrap();
        let mut settings = ReviewSettings::new(finder_prompt::PROMPT_ID);
        settings.agent_deadline = time::Duration::seconds(60);
        settings.retry_base = time::Duration::milliseconds(20);
        settings.retry_max = time::Duration::milliseconds(100);
        settings.max_attempts = std::num::NonZeroU32::new(2).unwrap();
        (options.settings)(&mut settings);
        let registry = api::register_poll_job(
            JobRegistry::new(),
            api::poll_job(
                pool.clone(),
                api::github_client(app.github.clone(), app.mock.uri()).unwrap(),
            ),
        );
        let registry = api::register_review_job(
            registry,
            api::review_job(
                pool.clone(),
                cache,
                snapshots.clone(),
                tasks.clone(),
                settings.clone(),
            ),
        );
        let worker = api::worker(pool.clone(), registry, worker_config());
        let reconciler = api::review_reconciler(
            pool.clone(),
            snapshots,
            tasks.clone(),
            snapshot_dir.path().to_path_buf(),
            settings,
        );
        let shutdown = Shutdown::new();
        let mut handles = Vec::new();
        handles.push(tokio::spawn({
            let stop = shutdown.signal();
            async move { worker.run(stop).await }
        }));
        handles.push(tokio::spawn(api::run_review_reconciler(
            reconciler,
            Duration::from_millis(30),
            shutdown.signal(),
        )));
        let runner_router = api::runner_app(
            tasks.clone(),
            ApiToken::parse(RUNNER_TOKEN).unwrap(),
            Duration::from_secs(5),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        handles.push(tokio::spawn({
            let stop = shutdown.signal();
            async move {
                let _ = api::server::serve(listener, runner_router, stop).await;
            }
        }));
        let backend = HttpBackend::new(
            format!("http://{address}"),
            RunnerToken::parse(RUNNER_TOKEN).unwrap(),
            "runner-1".to_owned(),
        )
        .unwrap();
        let runner = Arc::new(Runner::new(
            backend,
            match options.runner {
                RunnerKind::Claude => {
                    Providers::single(ProviderName::Claude, FakeProvider::new(options.behavior))
                }
                RunnerKind::Cursor => Providers::single(
                    ProviderName::Cursor,
                    CursorShaped(FakeProvider::new(options.behavior)),
                ),
            },
            std::path::absolute(snapshot_dir.path()).unwrap(),
            Duration::from_millis(30),
            1024 * 1024,
        ));
        handles.push(tokio::spawn({
            let stop = shutdown.signal();
            async move { runner.run(stop).await }
        }));
        let store = api::review_store(pool);
        Self {
            app,
            remote,
            snapshot_dir,
            _cache_dir: cache_dir,
            shutdown,
            tasks,
            store,
            next_bucket: 1,
            next_etag: 1,
            handles,
        }
    }

    async fn serve_pulls(&mut self, pulls: Value) {
        let etag = format!("\"e{}\"", self.next_etag);
        self.next_etag += 1;
        Mock::given(method("GET"))
            .and(path("/repos/octocat/hello/pulls"))
            .and(query_param("state", "open"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("etag", etag.as_str())
                    .set_body_json(pulls),
            )
            .up_to_n_times(1)
            .mount(&self.app.mock)
            .await;
    }

    async fn serve_not_modified(&self) {
        Mock::given(method("GET"))
            .and(path("/repos/octocat/hello/pulls"))
            .and(header(
                "if-none-match",
                format!("\"e{}\"", self.next_etag - 1).as_str(),
            ))
            .respond_with(ResponseTemplate::new(304))
            .up_to_n_times(1)
            .mount(&self.app.mock)
            .await;
    }

    async fn poll(&mut self) {
        let queue = Arc::new(jobs_postgres::PgJobQueue::new(self.app.pool.clone()));
        let task = PollTask {
            repository: RepositoryRef::parse(REPO_ID, "octocat", "hello").unwrap(),
            bucket: self.next_bucket,
        };
        self.next_bucket += 1;
        api::PollJobs::new(queue)
            .schedule(&task, OffsetDateTime::now_utc())
            .await
            .unwrap();
    }

    async fn reviews(&self) -> Vec<reviews::domain::ReviewSummary> {
        let mut found = self.store.list(&ReviewQuery::latest(100)).await.unwrap();
        found.reverse();
        found
    }

    async fn wait_for_reviews(&self, count: usize) {
        eventually(&format!("{count} review(s) to exist"), || async {
            self.reviews().await.len() == count
        })
        .await;
    }

    async fn finished(&self, id: ReviewId) -> ReviewDetail {
        eventually("the review to finish", || async {
            self.store
                .get(id)
                .await
                .unwrap()
                .is_some_and(|detail| detail.review.status.is_final())
        })
        .await;
        self.store.get(id).await.unwrap().unwrap()
    }

    async fn only_review(&self) -> ReviewDetail {
        self.wait_for_reviews(1).await;
        let id = self.reviews().await[0].review.id;
        self.finished(id).await
    }

    async fn settle_snapshots(&self) {
        let root = self.snapshot_dir.path().to_path_buf();
        eventually("the snapshot directory to be empty", || async {
            std::fs::read_dir(&root)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name() != ".incoming")
                .count()
                == 0
        })
        .await;
    }

    async fn stop(self) {
        self.shutdown.trigger();
        for handle in self.handles.into_iter().rev() {
            if handle.is_finished() {
                continue;
            }
            tokio::time::timeout(Duration::from_secs(10), handle)
                .await
                .expect("a background loop stops on shutdown")
                .unwrap();
        }
    }

    async fn task_count(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM agent_tasks")
            .fetch_one(&self.app.pool)
            .await
            .unwrap()
    }

    async fn only_reads_reached_github(&self) {
        let requests = self.app.mock.received_requests().await.unwrap();
        let repo_calls: Vec<_> = requests
            .iter()
            .filter(|request| request.url.path().starts_with("/repos"))
            .collect();
        assert!(!repo_calls.is_empty());
        for request in &requests {
            let login = request.url.path().starts_with("/login");
            assert!(
                login || request.method.as_str() == "GET",
                "{} {} is not a read",
                request.method,
                request.url.path()
            );
        }
        let _ = &self.tasks;
    }
}

async fn eventually<F: std::future::Future<Output = bool>>(
    what: &str,
    mut check: impl FnMut() -> F,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    panic!("timed out waiting for {what}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_pull_request_is_reviewed_end_to_end_and_nothing_is_written_to_github(pool: PgPool) {
    let mut pipeline = Pipeline::start(pool, Options::default()).await;
    let head = pipeline.remote.commit(HEAD_LIB, "head");
    let base = pipeline.remote.base.clone();
    pipeline.serve_pulls(json!([pull(1, &base, &head)])).await;

    pipeline.poll().await;
    let detail = pipeline.only_review().await;

    assert_eq!(detail.review.status, ReviewStatus::Completed);
    assert_eq!(detail.review.base.sha.as_str(), base);
    assert_eq!(detail.review.head.sha.as_str(), head);
    assert_eq!(detail.review.merge_base.as_ref().unwrap().as_str(), base);
    assert_eq!(detail.review.number.get(), 1);
    assert!(detail.review.shadow);
    assert!(detail.review.completed_at.is_some());
    let round = &detail.rounds[0];
    assert_eq!(round.findings.len(), 1);
    let finding = &round.findings[0];
    assert_eq!(finding.file, "src/lib.rs");
    assert_eq!(finding.line, 2);
    assert_eq!(finding.evidence, "a + b");
    assert!(HEAD_LIB.lines().nth(1).unwrap().contains(&finding.evidence));
    let execution = &round.executions[0];
    assert_eq!(execution.state, ExecutionState::Succeeded);
    assert_eq!(execution.prompt_id, finder_prompt::PROMPT_ID);
    assert_eq!(execution.model.as_deref(), Some("fake-model"));
    assert_eq!(execution.usage.input_tokens, 1200);
    assert_eq!(execution.turns, Some(3));
    assert_eq!(execution.invalid_findings, 0);
    pipeline.settle_snapshots().await;
    pipeline.only_reads_reached_github().await;
    pipeline.stop().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn polling_again_creates_no_second_review_and_a_new_commit_creates_one(pool: PgPool) {
    let mut pipeline = Pipeline::start(pool, Options::default()).await;
    let first_head = pipeline.remote.commit(HEAD_LIB, "head");
    let base = pipeline.remote.base.clone();
    pipeline
        .serve_pulls(json!([pull(1, &base, &first_head)]))
        .await;
    pipeline.poll().await;
    let first = pipeline.only_review().await;
    assert_eq!(first.review.status, ReviewStatus::Completed);

    pipeline.serve_not_modified().await;
    pipeline.poll().await;
    pipeline
        .serve_pulls(json!([pull(1, &base, &first_head)]))
        .await;
    pipeline.poll().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(pipeline.reviews().await.len(), 1);
    assert_eq!(pipeline.task_count().await, 1);

    let second_head = pipeline.remote.commit(NEXT_LIB, "next");
    pipeline
        .serve_pulls(json!([pull(1, &base, &second_head)]))
        .await;
    pipeline.poll().await;
    pipeline.wait_for_reviews(2).await;
    let second_id = pipeline.reviews().await[1].review.id;
    let second = pipeline.finished(second_id).await;

    assert_eq!(second.review.status, ReviewStatus::Completed);
    assert_eq!(second.review.head.sha.as_str(), second_head);
    assert_eq!(second.review.base.sha.as_str(), base);
    assert_ne!(second.review.id, first.review.id);
    assert_eq!(first.review.head.sha.as_str(), first_head);
    assert_eq!(
        pipeline
            .store
            .get(first.review.id)
            .await
            .unwrap()
            .unwrap()
            .review
            .status,
        ReviewStatus::Completed
    );
    pipeline.settle_snapshots().await;
    pipeline.only_reads_reached_github().await;
    pipeline.stop().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_fabricated_finding_is_dropped_and_counted_while_the_real_one_is_kept(pool: PgPool) {
    let mut pipeline = Pipeline::start(
        pool,
        Options {
            behavior: Behavior::FinderFabricated,
            ..Options::default()
        },
    )
    .await;
    let head = pipeline.remote.commit(HEAD_LIB, "head");
    let base = pipeline.remote.base.clone();
    pipeline.serve_pulls(json!([pull(1, &base, &head)])).await;

    pipeline.poll().await;
    let detail = pipeline.only_review().await;

    assert_eq!(detail.review.status, ReviewStatus::Completed);
    let round = &detail.rounds[0];
    assert_eq!(round.findings.len(), 1);
    assert_eq!(round.findings[0].line, 2);
    assert_eq!(round.executions[0].invalid_findings, 1);
    pipeline.settle_snapshots().await;
    pipeline.stop().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_answer_that_is_not_json_makes_the_review_inconclusive_never_clean(pool: PgPool) {
    let mut pipeline = Pipeline::start(
        pool,
        Options {
            behavior: Behavior::FinderInvalid,
            ..Options::default()
        },
    )
    .await;
    let head = pipeline.remote.commit(HEAD_LIB, "head");
    let base = pipeline.remote.base.clone();
    pipeline.serve_pulls(json!([pull(1, &base, &head)])).await;

    pipeline.poll().await;
    let detail = pipeline.only_review().await;

    assert_eq!(
        detail.review.status,
        ReviewStatus::Inconclusive(InconclusiveReason::Agent(AgentFailure::InvalidOutput))
    );
    assert!(detail.rounds[0].findings.is_empty());
    assert_eq!(
        detail.rounds[0].executions[0].state,
        ExecutionState::Failed(AgentFailure::InvalidOutput)
    );
    pipeline.settle_snapshots().await;
    pipeline.stop().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_crashing_agent_is_retried_then_the_review_is_inconclusive_with_the_reason(pool: PgPool) {
    let mut pipeline = Pipeline::start(
        pool,
        Options {
            behavior: Behavior::Crash,
            ..Options::default()
        },
    )
    .await;
    let head = pipeline.remote.commit(HEAD_LIB, "head");
    let base = pipeline.remote.base.clone();
    pipeline.serve_pulls(json!([pull(1, &base, &head)])).await;

    pipeline.poll().await;
    let detail = pipeline.only_review().await;

    assert_eq!(
        detail.review.status,
        ReviewStatus::Inconclusive(InconclusiveReason::Agent(AgentFailure::Crashed))
    );
    assert!(detail.rounds[0].findings.is_empty());
    let executions = &detail.rounds[0].executions;
    assert_eq!(executions.len(), 2);
    assert!(
        executions
            .iter()
            .all(|execution| execution.state == ExecutionState::Failed(AgentFailure::Crashed))
    );
    assert_eq!(pipeline.task_count().await, 2);
    pipeline.settle_snapshots().await;
    pipeline.stop().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_pull_request_too_large_to_snapshot_is_inconclusive_without_asking_the_agent(
    pool: PgPool,
) {
    let mut pipeline = Pipeline::start(
        pool,
        Options {
            limits: Limits {
                max_files: 2,
                ..Limits::default()
            },
            extra_files: 3,
            ..Options::default()
        },
    )
    .await;
    let head = pipeline.remote.commit(HEAD_LIB, "head");
    let base = pipeline.remote.base.clone();
    pipeline.serve_pulls(json!([pull(1, &base, &head)])).await;

    pipeline.poll().await;
    let detail = pipeline.only_review().await;

    assert_eq!(
        detail.review.status,
        ReviewStatus::Inconclusive(InconclusiveReason::SnapshotTooLarge)
    );
    assert!(detail.rounds.is_empty());
    assert_eq!(pipeline.task_count().await, 0);
    pipeline.settle_snapshots().await;
    pipeline.stop().await;
}

struct DownCache;

impl RepoCache for DownCache {
    async fn sync(&self, _repo: &RepoKey) -> Result<PathBuf, CacheError> {
        Err(CacheError::Unavailable(anyhow::anyhow!(
            "the remote is down"
        )))
    }

    async fn has_commit(&self, _repo: &RepoKey, _sha: &CommitSha) -> Result<bool, CacheError> {
        Err(CacheError::Unavailable(anyhow::anyhow!(
            "the remote is down"
        )))
    }

    fn path(&self, _repo: &RepoKey) -> PathBuf {
        PathBuf::from("/nowhere")
    }
}

fn claimed(payload: Value, attempt: u32) -> ClaimedJob {
    ClaimedJob {
        id: JobId(1),
        kind: JobKind::new(REVIEW_JOB_KIND),
        payload,
        attempt,
        max_attempts: NonZeroU32::new(5).unwrap(),
    }
}

fn review_payload(head: &str) -> Value {
    json!({
        "repository_id": REPO_ID,
        "owner": "octocat",
        "name": "hello",
        "number": 1,
        "base_ref": "main",
        "base_sha": "b".repeat(40),
        "head_ref": "feature",
        "head_sha": head,
    })
}

fn handler_with_down_cache(pool: PgPool, snapshot_dir: &Path) -> impl JobHandler {
    let cache = Arc::new(DownCache);
    let snapshots = Arc::new(api::snapshots(
        cache.clone(),
        snapshot_dir.to_path_buf(),
        Limits::default(),
        Duration::from_secs(5),
    ));
    let tasks = api::task_service(pool.clone(), Duration::from_secs(30)).unwrap();
    api::review_job(
        pool,
        cache,
        snapshots,
        tasks,
        ReviewSettings::new(finder_prompt::PROMPT_ID),
    )
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_review_job_with_a_bad_payload_is_permanent_and_stores_nothing(pool: PgPool) {
    let dir = TempDir::new().unwrap();
    let handler = handler_with_down_cache(pool.clone(), dir.path());
    let mut bad_number = review_payload(&"a".repeat(40));
    bad_number["number"] = json!(0);
    let mut bad_owner = review_payload(&"a".repeat(40));
    bad_owner["owner"] = json!("../etc");

    for payload in [
        json!(null),
        json!({}),
        review_payload("not-a-sha"),
        bad_number,
        bad_owner,
    ] {
        let outcome = handler.handle(&claimed(payload.clone(), 1)).await;

        assert!(
            matches!(outcome, Err(HandlerError::Permanent(_))),
            "{payload}: {outcome:?}"
        );
    }
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM reviews")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cache_that_stays_down_keeps_the_review_queued_until_the_last_attempt_then_inconclusive(
    pool: PgPool,
) {
    let dir = TempDir::new().unwrap();
    let handler = handler_with_down_cache(pool.clone(), dir.path());
    let payload = review_payload(&"a".repeat(40));

    let first = handler.handle(&claimed(payload.clone(), 1)).await;

    assert!(
        matches!(first, Err(HandlerError::Transient(_))),
        "{first:?}"
    );
    let store = api::review_store(pool.clone());
    let listed = store.list(&ReviewQuery::latest(10)).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].review.status, ReviewStatus::Queued);

    handler.handle(&claimed(payload.clone(), 5)).await.unwrap();

    let after = store.get(listed[0].review.id).await.unwrap().unwrap();
    assert_eq!(
        after.review.status,
        ReviewStatus::Inconclusive(InconclusiveReason::CommitUnavailable)
    );
    assert!(after.rounds.is_empty());
    handler.handle(&claimed(payload, 1)).await.unwrap();
    assert_eq!(store.list(&ReviewQuery::latest(10)).await.unwrap().len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_review_set_to_cursor_runs_on_a_cursor_runner_and_is_stored_like_any_other(pool: PgPool) {
    let mut pipeline = Pipeline::start(
        pool,
        Options {
            runner: RunnerKind::Cursor,
            settings: |settings| settings.provider = reviews::domain::AgentProvider::Cursor,
            ..Options::default()
        },
    )
    .await;
    let head = pipeline.remote.commit(HEAD_LIB, "head");
    let base = pipeline.remote.base.clone();
    pipeline.serve_pulls(json!([pull(1, &base, &head)])).await;

    pipeline.poll().await;
    let detail = pipeline.only_review().await;

    assert_eq!(detail.review.status, ReviewStatus::Completed);
    let round = &detail.rounds[0];
    assert_eq!(round.findings.len(), 1);
    assert_eq!(round.findings[0].line, 2);
    assert_eq!(round.findings[0].evidence, "a + b");
    let execution = &round.executions[0];
    assert_eq!(execution.state, ExecutionState::Succeeded);
    assert_eq!(execution.usage.input_tokens, 50);
    assert_eq!(execution.usage.cache_creation_input_tokens, 80);
    assert_eq!(execution.model, None);
    let provider: String = sqlx::query_scalar("SELECT provider FROM agent_tasks")
        .fetch_one(&pipeline.app.pool)
        .await
        .unwrap();
    assert_eq!(provider, "cursor");
    pipeline.settle_snapshots().await;
    pipeline.stop().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_claude_only_runner_never_takes_a_review_set_to_cursor(pool: PgPool) {
    let mut pipeline = Pipeline::start(
        pool,
        Options {
            runner: RunnerKind::Claude,
            settings: |settings| settings.provider = reviews::domain::AgentProvider::Cursor,
            ..Options::default()
        },
    )
    .await;
    let head = pipeline.remote.commit(HEAD_LIB, "head");
    let base = pipeline.remote.base.clone();
    pipeline.serve_pulls(json!([pull(1, &base, &head)])).await;

    pipeline.poll().await;
    pipeline.wait_for_reviews(1).await;
    eventually("the task to be queued", || async {
        pipeline.task_count().await == 1
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;

    let state: String = sqlx::query_scalar("SELECT state FROM agent_tasks")
        .fetch_one(&pipeline.app.pool)
        .await
        .unwrap();
    assert_eq!(state, "queued");
    assert_eq!(
        pipeline.reviews().await[0].review.status,
        ReviewStatus::Running
    );
    pipeline.stop().await;
}
