use std::num::NonZeroU32;
use std::time::Duration;

use api::server::Shutdown;
use jobs::domain::{ClaimedJob, JobId, JobKind};
use jobs::handler::{HandlerError, JobHandler, JobRegistry};
use jobs::retry::Backoff;
use jobs::worker::WorkerConfig;
use pull_requests::ports::ReviewScheduler;
use pull_requests::tasks::{POLL_JOB_KIND, PollTask, REVIEW_JOB_KIND, ReviewTask};
use repositories::domain::{Owner, RepoName, Repository, RepositoryId};
use repositories::ports::RepositoryStore;
use repositories_postgres::PgRepositoryStore;
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{TestApp, sign_in, test_app};

const REPO_ID: i64 = 7;

fn sha(seed: char) -> String {
    seed.to_string().repeat(40)
}

async fn monitor(app: &TestApp, id: i64, owner: &str, name: &str) {
    PgRepositoryStore::new(app.pool.clone())
        .select(
            &Repository {
                id: RepositoryId(id),
                owner: Owner::parse(owner).unwrap(),
                name: RepoName::parse(name).unwrap(),
                default_branch: "main".to_owned(),
                private: false,
                fork: false,
            },
            OffsetDateTime::now_utc(),
        )
        .await
        .unwrap();
}

fn pull(number: i64, head: char) -> Value {
    json!({
        "id": 1000 + number,
        "number": number,
        "state": "open",
        "title": format!("change {number}"),
        "draft": false,
        "user": { "login": "hubot" },
        "head": { "ref": "feature", "sha": sha(head), "repo": { "id": REPO_ID } },
        "base": { "ref": "main", "sha": sha('b'), "repo": { "id": REPO_ID } }
    })
}

async fn serve_pulls(app: &TestApp, body: Value, etag: &str) {
    Mock::given(method("GET"))
        .and(path("/repos/octocat/hello/pulls"))
        .and(query_param("state", "open"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", etag)
                .set_body_json(body),
        )
        .up_to_n_times(1)
        .mount(&app.mock)
        .await;
}

async fn serve_not_modified(app: &TestApp, etag: &str) {
    Mock::given(method("GET"))
        .and(path("/repos/octocat/hello/pulls"))
        .and(header("if-none-match", etag))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&app.mock)
        .await;
}

fn handler(app: &TestApp) -> impl JobHandler {
    let client = api::github_client(app.github.clone(), app.mock.uri()).unwrap();
    api::poll_job(app.pool.clone(), client)
}

fn claimed(kind: &str, payload: Value) -> ClaimedJob {
    ClaimedJob {
        id: JobId(1),
        kind: JobKind::new(kind),
        payload,
        attempt: 1,
        max_attempts: NonZeroU32::new(5).unwrap(),
    }
}

async fn poll(handler: &impl JobHandler, bucket: i64) -> Result<(), HandlerError> {
    let task = PollTask {
        repository: pull_requests::domain::RepositoryRef::parse(REPO_ID, "octocat", "hello")
            .unwrap(),
        bucket,
    };
    handler
        .handle(&claimed(POLL_JOB_KIND, task.payload()))
        .await
}

async fn review_jobs(app: &TestApp) -> Vec<(String, Value)> {
    sqlx::query_as("SELECT dedup_key, payload FROM jobs WHERE kind = $1 ORDER BY id")
        .bind(REVIEW_JOB_KIND)
        .fetch_all(&app.pool)
        .await
        .unwrap()
}

async fn ready_app(pool: PgPool) -> TestApp {
    let app = test_app(pool).await;
    sign_in(&app).await;
    monitor(&app, REPO_ID, "octocat", "hello").await;
    app
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_poll_enqueues_one_review_for_each_eligible_pull_request_only(pool: PgPool) {
    let app = ready_app(pool).await;
    let mut draft = pull(2, 'a');
    draft["draft"] = json!(true);
    let mut fork = pull(3, 'a');
    fork["head"]["repo"] = json!({ "id": 99 });
    let mut deleted = pull(4, 'a');
    deleted["head"]["repo"] = json!(null);
    serve_pulls(&app, json!([pull(1, 'a'), draft, fork, deleted]), "\"e1\"").await;

    poll(&handler(&app), 1).await.unwrap();

    let reviews = review_jobs(&app).await;
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].0, format!("review:7:1:{}", sha('a')));
    assert_eq!(
        reviews[0].1,
        json!({
            "repository_id": 7,
            "owner": "octocat",
            "name": "hello",
            "number": 1,
            "base_ref": "main",
            "base_sha": sha('b'),
            "head_ref": "feature",
            "head_sha": sha('a'),
        })
    );
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM pull_requests")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(stored, 4);
    ReviewTask::from_payload(&reviews[0].1).unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn polling_again_with_nothing_changed_sends_the_etag_and_enqueues_nothing(pool: PgPool) {
    let app = ready_app(pool).await;
    let handler = handler(&app);
    serve_pulls(&app, json!([pull(1, 'a')]), "\"e1\"").await;
    poll(&handler, 1).await.unwrap();
    serve_not_modified(&app, "\"e1\"").await;

    poll(&handler, 2).await.unwrap();

    assert_eq!(review_jobs(&app).await.len(), 1);
    app.mock.verify().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_commit_enqueues_exactly_one_more_review_and_repeating_it_none(pool: PgPool) {
    let app = ready_app(pool).await;
    let handler = handler(&app);
    serve_pulls(&app, json!([pull(1, 'a'), pull(2, 'a')]), "\"e1\"").await;
    poll(&handler, 1).await.unwrap();
    assert_eq!(review_jobs(&app).await.len(), 2);

    serve_pulls(&app, json!([pull(1, 'c'), pull(2, 'a')]), "\"e2\"").await;
    poll(&handler, 2).await.unwrap();
    let keys: Vec<String> = review_jobs(&app)
        .await
        .into_iter()
        .map(|job| job.0)
        .collect();
    assert_eq!(
        keys,
        [
            format!("review:7:1:{}", sha('a')),
            format!("review:7:2:{}", sha('a')),
            format!("review:7:1:{}", sha('c')),
        ]
    );

    serve_pulls(&app, json!([pull(1, 'c'), pull(2, 'a')]), "\"e3\"").await;
    poll(&handler, 3).await.unwrap();
    assert_eq!(review_jobs(&app).await.len(), 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_draft_turning_ready_starts_reviewing(pool: PgPool) {
    let app = ready_app(pool).await;
    let handler = handler(&app);
    let mut draft = pull(1, 'a');
    draft["draft"] = json!(true);
    serve_pulls(&app, json!([draft]), "\"e1\"").await;
    poll(&handler, 1).await.unwrap();
    assert!(review_jobs(&app).await.is_empty());

    serve_pulls(&app, json!([pull(1, 'a')]), "\"e2\"").await;
    poll(&handler, 2).await.unwrap();

    assert_eq!(review_jobs(&app).await.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_rate_limited_poll_is_transient_and_the_retry_waits_for_the_reset(pool: PgPool) {
    let app = ready_app(pool).await;
    let handler = handler(&app);
    let reset = (OffsetDateTime::now_utc() + time::Duration::minutes(10)).unix_timestamp();
    Mock::given(method("GET"))
        .and(path("/repos/octocat/hello/pulls"))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("x-ratelimit-remaining", "0")
                .insert_header("x-ratelimit-reset", reset.to_string().as_str())
                .set_body_json(json!({"message": "API rate limit exceeded"})),
        )
        .expect(1)
        .mount(&app.mock)
        .await;

    let first = poll(&handler, 1).await;
    let retry = poll(&handler, 1).await;

    assert!(
        matches!(first, Err(HandlerError::Transient(_))),
        "{first:?}"
    );
    assert!(retry.is_ok());
    app.mock.verify().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_poll_interval_header_holds_the_next_poll_back(pool: PgPool) {
    let app = ready_app(pool).await;
    let handler = handler(&app);
    Mock::given(method("GET"))
        .and(path("/repos/octocat/hello/pulls"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"e1\"")
                .insert_header("x-poll-interval", "3600")
                .set_body_json(json!([])),
        )
        .expect(1)
        .mount(&app.mock)
        .await;

    poll(&handler, 1).await.unwrap();
    poll(&handler, 2).await.unwrap();

    app.mock.verify().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_missing_repository_is_permanent_and_a_bad_payload_too(pool: PgPool) {
    let app = ready_app(pool).await;
    let handler = handler(&app);
    Mock::given(method("GET"))
        .and(path("/repos/octocat/hello/pulls"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&app.mock)
        .await;

    let missing = poll(&handler, 1).await;
    let malformed = handler
        .handle(&claimed(POLL_JOB_KIND, json!({"owner": "../x"})))
        .await;

    assert!(
        matches!(missing, Err(HandlerError::Permanent(_))),
        "{missing:?}"
    );
    assert!(matches!(malformed, Err(HandlerError::Permanent(_))));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repository_unselected_before_the_poll_ends_quietly(pool: PgPool) {
    let app = ready_app(pool).await;
    let handler = handler(&app);
    serve_pulls(&app, json!([pull(1, 'a')]), "\"e1\"").await;
    sqlx::query("DELETE FROM monitored_repositories")
        .execute(&app.pool)
        .await
        .unwrap();

    poll(&handler, 1).await.unwrap();

    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM pull_requests")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(stored, 0);
}

fn worker_config() -> WorkerConfig {
    WorkerConfig {
        concurrency: std::num::NonZeroUsize::new(2).unwrap(),
        lease: time::Duration::seconds(60),
        poll_interval: Duration::from_millis(20),
        backoff: Backoff {
            base: time::Duration::milliseconds(10),
            max: time::Duration::milliseconds(100),
        },
    }
}

async fn eventually<F: AsyncFn() -> bool>(what: &str, check: F) {
    for _ in 0..200 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{what} never happened");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_scheduler_feeds_the_worker_and_a_review_job_appears_unclaimed(pool: PgPool) {
    let app = ready_app(pool).await;
    serve_pulls(&app, json!([pull(1, 'a')]), "\"e1\"").await;
    let client = api::github_client(app.github.clone(), app.mock.uri()).unwrap();
    let registry =
        api::register_poll_job(JobRegistry::new(), api::poll_job(app.pool.clone(), client));
    let worker = api::worker(app.pool.clone(), registry, worker_config());
    let shutdown = Shutdown::new();
    let scheduler = tokio::spawn(api::run_poll_scheduler(
        api::poll_planner(app.pool.clone()),
        Duration::from_secs(3600),
        shutdown.signal(),
    ));
    let working = tokio::spawn({
        let stop = shutdown.signal();
        async move { worker.run(stop).await }
    });

    eventually("the review job is enqueued", async || {
        !review_jobs(&app).await.is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    shutdown.trigger();
    tokio::time::timeout(Duration::from_secs(5), scheduler)
        .await
        .expect("the scheduler stops on shutdown")
        .unwrap();
    working.await.unwrap();

    let jobs: Vec<(String, String, i32)> =
        sqlx::query_as("SELECT kind, state, attempt FROM jobs ORDER BY id")
            .fetch_all(&app.pool)
            .await
            .unwrap();
    assert_eq!(
        jobs,
        [
            (POLL_JOB_KIND.to_owned(), "succeeded".to_owned(), 1),
            (REVIEW_JOB_KIND.to_owned(), "queued".to_owned(), 0),
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_planner_enqueues_one_poll_per_monitored_repository_and_bucket(pool: PgPool) {
    let app = ready_app(pool).await;
    monitor(&app, 8, "acme", "api").await;
    let planner = api::poll_planner(app.pool.clone());

    let first = planner
        .plan(Duration::from_secs(86_400 * 365))
        .await
        .unwrap();
    let again = planner
        .plan(Duration::from_secs(86_400 * 365))
        .await
        .unwrap();

    assert_eq!(first, 2);
    assert_eq!(again, 0);
    let keys: Vec<String> =
        sqlx::query_scalar("SELECT dedup_key FROM jobs WHERE kind = $1 ORDER BY dedup_key")
            .bind(POLL_JOB_KIND)
            .fetch_all(&app.pool)
            .await
            .unwrap();
    assert_eq!(keys.len(), 2);
    assert!(
        keys[0].starts_with("poll:7:") && keys[1].starts_with("poll:8:"),
        "{keys:?}"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_review_job_is_not_claimed_when_no_handler_serves_its_kind(pool: PgPool) {
    let app = ready_app(pool).await;
    let queue = jobs_postgres::PgJobQueue::new(app.pool.clone());
    let task = ReviewTask::from_payload(&json!({
        "repository_id": 7, "owner": "octocat", "name": "hello", "number": 1,
        "base_ref": "main", "base_sha": sha('b'), "head_ref": "f", "head_sha": sha('a'),
    }))
    .unwrap();
    api::ReviewJobs::new(std::sync::Arc::new(queue))
        .schedule(&task, OffsetDateTime::now_utc())
        .await
        .unwrap();
    let registry = api::register_poll_job(
        JobRegistry::new(),
        api::poll_job(
            app.pool.clone(),
            api::github_client(app.github.clone(), app.mock.uri()).unwrap(),
        ),
    );
    let worker = api::worker(app.pool.clone(), registry, worker_config());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(async move {
        worker
            .run(async move {
                let _ = stopped.await;
            })
            .await;
    });

    tokio::time::sleep(Duration::from_millis(400)).await;
    stop.send(()).unwrap();
    running.await.unwrap();

    let (state, attempt): (String, i32) =
        sqlx::query_as("SELECT state, attempt FROM jobs WHERE kind = $1")
            .bind(REVIEW_JOB_KIND)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!((state.as_str(), attempt), ("queued", 0));
}
