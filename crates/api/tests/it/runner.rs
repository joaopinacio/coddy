use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_tasks::domain::{
    DedupKey, Failure, FailureReason, NewTask, PromptId, RunnerId, SnapshotPath, TaskId,
    TaskProvider, TaskState,
};
use api::PgTaskService;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use platform::auth::ApiToken;
use provider::{Invocation, Limits, Output, Provider, ProviderError};
use provider_fake::{Behavior, FakeProvider};
use runner::config::RunnerToken;
use runner::http_backend::HttpBackend;
use runner::{ProviderName, Providers, Runner};
use serde_json::{Value, json};
use sqlx::PgPool;
use tempfile::TempDir;
use time::OffsetDateTime;
use tokio::net::TcpListener;
use tower::ServiceExt;

use crate::support::{API_TOKEN, send, test_app};

const RUNNER_TOKEN: &str = "fedcba9876543210fedcba9876543210";

struct Harness {
    router: Router,
    tasks: Arc<PgTaskService>,
    snapshots: TempDir,
}

impl Harness {
    fn new(pool: PgPool, lease: Duration) -> Self {
        let tasks = api::task_service(pool, lease).unwrap();
        let router = api::runner_app(
            tasks.clone(),
            ApiToken::parse(RUNNER_TOKEN).unwrap(),
            Duration::from_secs(5),
        );
        Self {
            router,
            tasks,
            snapshots: TempDir::new().unwrap(),
        }
    }

    fn snapshot(&self, name: &str) -> String {
        let path = self.snapshots.path().join("snapshots").join(name);
        std::fs::create_dir_all(path.join("head")).unwrap();
        std::fs::write(path.join("meta.json"), "{}").unwrap();
        path.to_str().unwrap().to_owned()
    }

    fn root(&self) -> std::path::PathBuf {
        self.snapshots.path().join("snapshots")
    }

    async fn enqueue(&self, key: &str, prompt: &str, deadline_secs: i64) -> TaskId {
        self.enqueue_for(key, prompt, deadline_secs, TaskProvider::Claude)
            .await
    }

    async fn enqueue_for(
        &self,
        key: &str,
        prompt: &str,
        deadline_secs: i64,
        provider: TaskProvider,
    ) -> TaskId {
        let path = self.snapshot(&format!("snap-{key}"));
        self.tasks
            .enqueue(
                NewTask::new(
                    DedupKey::new(key),
                    SnapshotPath::parse(&path).unwrap(),
                    PromptId::parse(prompt).unwrap(),
                    OffsetDateTime::now_utc() + time::Duration::seconds(deadline_secs),
                )
                .with_provider(provider),
            )
            .await
            .unwrap()
            .id()
    }

    async fn state(&self, id: TaskId) -> TaskState {
        self.tasks.find(id).await.unwrap().unwrap().state
    }

    async fn serve(&self) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(api::server::serve(
            listener,
            self.router.clone(),
            std::future::pending(),
        ));
        format!("http://{address}")
    }

    fn runner<P: Provider>(&self, url: &str, name: &str, provider: P) -> Arc<Runner<HttpBackend>> {
        let backend = HttpBackend::new(
            url.to_owned(),
            RunnerToken::parse(RUNNER_TOKEN).unwrap(),
            name.to_owned(),
        )
        .unwrap();
        Arc::new(Runner::new(
            backend,
            Providers::single(ProviderName::Claude, provider),
            self.root(),
            Duration::from_millis(50),
            4096,
        ))
    }
}

fn spawn_runner(runner: &Arc<Runner<HttpBackend>>) -> tokio::task::JoinHandle<()> {
    let runner = Arc::clone(runner);
    tokio::spawn(async move { runner.run(std::future::pending()).await })
}

async fn call(router: &Router, uri: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, body)
}

async fn eventually<F: std::future::Future<Output = bool>>(
    what: &str,
    mut check: impl FnMut() -> F,
) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

struct Sleepy(Duration);

impl Provider for Sleepy {
    fn run(
        &self,
        _invocation: &Invocation,
        _limits: &Limits,
    ) -> impl std::future::Future<Output = Result<Output, ProviderError>> + Send {
        let sleep = self.0;
        async move {
            tokio::time::sleep(sleep).await;
            Ok(Output("slow but alive".to_owned()))
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_runner_api_refuses_a_missing_or_wrong_token(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(60));
    let routes = [
        ("/runner/v1/claims", json!({"runner_id": "r1"})),
        ("/runner/v1/tasks/1/heartbeat", json!({"attempt": 1})),
        (
            "/runner/v1/tasks/1/result",
            json!({"attempt": 1, "output": ""}),
        ),
        (
            "/runner/v1/tasks/1/failure",
            json!({"attempt": 1, "kind": "crashed", "message": ""}),
        ),
    ];
    for (uri, body) in routes {
        for token in [
            None,
            Some("not-the-runner-token-not-the-runner-token"),
            Some(API_TOKEN),
        ] {
            let (status, _) = call(&harness.router, uri, token, body.clone()).await;

            assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri} with {token:?}");
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_runner_token_cannot_call_the_user_api_and_the_user_token_cannot_call_the_runner_api(
    pool: PgPool,
) {
    let user = test_app(pool.clone()).await;
    let harness = Harness::new(pool, Duration::from_secs(60));

    let (runner_on_user, _) = send(
        &user.router,
        Method::GET,
        "/repositories/available",
        Some(RUNNER_TOKEN),
    )
    .await;
    let (user_on_user, _) = send(
        &user.router,
        Method::GET,
        "/repositories/available",
        Some(API_TOKEN),
    )
    .await;
    let (user_on_runner, _) = call(
        &harness.router,
        "/runner/v1/claims",
        Some(API_TOKEN),
        json!({"runner_id": "r1"}),
    )
    .await;
    let (runner_on_runner, _) = call(
        &harness.router,
        "/runner/v1/claims",
        Some(RUNNER_TOKEN),
        json!({"runner_id": "r1"}),
    )
    .await;
    let (runner_route_on_user, _) = send(
        &user.router,
        Method::POST,
        "/runner/v1/claims",
        Some(API_TOKEN),
    )
    .await;

    assert_eq!(runner_on_user, StatusCode::UNAUTHORIZED);
    assert_ne!(user_on_user, StatusCode::UNAUTHORIZED);
    assert_eq!(user_on_runner, StatusCode::UNAUTHORIZED);
    assert_eq!(runner_on_runner, StatusCode::NO_CONTENT);
    assert_eq!(runner_route_on_user, StatusCode::NOT_FOUND);
}

async fn claim_as(harness: &Harness, runner: &str, providers: Value) -> (StatusCode, Value) {
    call(
        &harness.router,
        "/runner/v1/claims",
        Some(RUNNER_TOKEN),
        json!({"runner_id": runner, "providers": providers}),
    )
    .await
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_claim_over_http_only_returns_tasks_of_the_providers_the_runner_serves(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(60));
    let claude = harness.enqueue("for-claude", "finder", 3600).await;
    let cursor = harness
        .enqueue_for("for-cursor", "finder", 3600, TaskProvider::Cursor)
        .await;

    let (nothing, _) = claim_as(&harness, "idle", json!([])).await;
    let (cursor_status, cursor_claim) =
        claim_as(&harness, "cursor-runner", json!(["cursor"])).await;
    let (cursor_again, _) = claim_as(&harness, "cursor-runner", json!(["cursor"])).await;
    let (claude_status, claude_claim) =
        claim_as(&harness, "claude-runner", json!(["claude"])).await;

    assert_eq!(nothing, StatusCode::NO_CONTENT);
    assert_eq!(cursor_status, StatusCode::OK);
    assert_eq!(cursor_claim["id"], cursor.0);
    assert_eq!(cursor_claim["provider"], "cursor");
    assert_eq!(cursor_again, StatusCode::NO_CONTENT);
    assert_eq!(claude_status, StatusCode::OK);
    assert_eq!(claude_claim["id"], claude.0);
    assert_eq!(claude_claim["provider"], "claude");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_claim_without_providers_from_an_older_runner_gets_claude_tasks_only(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(60));
    harness
        .enqueue_for("for-cursor", "finder", 3600, TaskProvider::Cursor)
        .await;

    let (before, _) = call(
        &harness.router,
        "/runner/v1/claims",
        Some(RUNNER_TOKEN),
        json!({"runner_id": "old"}),
    )
    .await;
    harness.enqueue("for-claude", "finder", 3600).await;
    let (after, claimed) = call(
        &harness.router,
        "/runner/v1/claims",
        Some(RUNNER_TOKEN),
        json!({"runner_id": "old"}),
    )
    .await;

    assert_eq!(before, StatusCode::NO_CONTENT);
    assert_eq!(after, StatusCode::OK);
    assert_eq!(claimed["provider"], "claude");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unknown_provider_in_a_claim_is_a_client_error(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(60));

    let (status, _) = claim_as(&harness, "runner-a", json!(["gpt"])).await;

    assert!(status.is_client_error(), "{status}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_claim_heartbeat_result_protocol_works_over_http(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(60));
    let id = harness.enqueue("one", "finder", 3600).await;

    let (status, claimed) = call(
        &harness.router,
        "/runner/v1/claims",
        Some(RUNNER_TOKEN),
        json!({"runner_id": "runner-a"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(claimed["id"], id.0);
    assert_eq!(claimed["attempt"], 1);
    assert_eq!(claimed["prompt_id"], "finder");
    assert_eq!(claimed["lease_secs"], 60);
    assert!(
        claimed["snapshot_path"]
            .as_str()
            .unwrap()
            .ends_with("snap-one")
    );
    assert!(claimed["timeout_secs"].as_u64().unwrap() > 3500);
    let uri = |action: &str| format!("/runner/v1/tasks/{}/{action}", id.0);
    let (beat, _) = call(
        &harness.router,
        &uri("heartbeat"),
        Some(RUNNER_TOKEN),
        json!({"attempt": 1}),
    )
    .await;
    let (stale, stale_body) = call(
        &harness.router,
        &uri("result"),
        Some(RUNNER_TOKEN),
        json!({"attempt": 2, "output": "wrong attempt"}),
    )
    .await;
    let (done, _) = call(
        &harness.router,
        &uri("result"),
        Some(RUNNER_TOKEN),
        json!({"attempt": 1, "output": "{\"findings\":[]}"}),
    )
    .await;
    let (again, _) = call(
        &harness.router,
        &uri("failure"),
        Some(RUNNER_TOKEN),
        json!({"attempt": 1, "kind": "crashed", "message": "late"}),
    )
    .await;

    assert_eq!(beat, StatusCode::NO_CONTENT);
    assert_eq!(stale, StatusCode::CONFLICT);
    assert_eq!(stale_body["code"], "lease_lost");
    assert_eq!(done, StatusCode::NO_CONTENT);
    assert_eq!(again, StatusCode::CONFLICT);
    assert!(matches!(
        harness.state(id).await,
        TaskState::Succeeded { output } if output.as_str() == "{\"findings\":[]}"
    ));
}

#[sqlx::test(migrations = "../../migrations")]
async fn invalid_requests_get_precise_errors(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(60));
    harness.enqueue("one", "finder", 3600).await;
    let (_, claimed) = call(
        &harness.router,
        "/runner/v1/claims",
        Some(RUNNER_TOKEN),
        json!({"runner_id": "runner-a"}),
    )
    .await;
    let id = claimed["id"].as_i64().unwrap();

    let (bad_runner, bad_runner_body) = call(
        &harness.router,
        "/runner/v1/claims",
        Some(RUNNER_TOKEN),
        json!({"runner_id": "bad runner!"}),
    )
    .await;
    let (too_large, too_large_body) = call(
        &harness.router,
        &format!("/runner/v1/tasks/{id}/result"),
        Some(RUNNER_TOKEN),
        json!({"attempt": 1, "output": "x".repeat(1024 * 1024 + 1)}),
    )
    .await;
    let (backend_only_reason, _) = call(
        &harness.router,
        &format!("/runner/v1/tasks/{id}/failure"),
        Some(RUNNER_TOKEN),
        json!({"attempt": 1, "kind": "lease_expired", "message": ""}),
    )
    .await;

    assert_eq!(bad_runner, StatusCode::BAD_REQUEST);
    assert_eq!(bad_runner_body["code"], "invalid_runner_id");
    assert_eq!(too_large, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(too_large_body["code"], "output_too_large");
    assert_eq!(backend_only_reason, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_runners_over_http_never_run_the_same_task(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(60));
    let url = harness.serve().await;
    let mut ids = Vec::new();
    for index in 0..8 {
        ids.push(
            harness
                .enqueue(&format!("task-{index}"), "finder", 3600)
                .await,
        );
    }
    let first = harness.runner(&url, "runner-a", FakeProvider::new(Behavior::Ok));
    let second = harness.runner(&url, "runner-b", FakeProvider::new(Behavior::Ok));
    let handles = [spawn_runner(&first), spawn_runner(&second)];

    for id in &ids {
        eventually("every task to succeed", || async {
            matches!(harness.state(*id).await, TaskState::Succeeded { .. })
        })
        .await;
    }
    for handle in handles {
        handle.abort();
    }

    for id in ids {
        let task = harness.tasks.find(id).await.unwrap().unwrap();
        assert_eq!(task.attempt, 1, "task {id:?} was claimed more than once");
        assert!(matches!(
            task.state,
            TaskState::Succeeded { ref output } if output.as_str().starts_with("fake-review prompt=finder")
        ));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_crashing_and_a_slow_provider_end_as_failed_tasks(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(60));
    let url = harness.serve().await;
    let crash = harness.enqueue("crash", "fake-crash", 3600).await;
    let slow = harness.enqueue("slow", "fake-slow", 2).await;
    let runner = harness.runner(&url, "runner-a", FakeProvider::new(Behavior::Ok));
    let handle = spawn_runner(&runner);

    eventually("both tasks to fail", || async {
        matches!(harness.state(crash).await, TaskState::Failed(_))
            && matches!(harness.state(slow).await, TaskState::Failed(_))
    })
    .await;
    handle.abort();

    assert!(matches!(
        harness.state(crash).await,
        TaskState::Failed(Failure { reason: FailureReason::Crashed, ref message })
            if message.contains("exit code 70")
    ));
    assert!(matches!(
        harness.state(slow).await,
        TaskState::Failed(Failure {
            reason: FailureReason::Timeout,
            ..
        })
    ));
}

struct Rejected(ProviderError);

impl Provider for Rejected {
    fn run(
        &self,
        _invocation: &Invocation,
        _limits: &Limits,
    ) -> impl std::future::Future<Output = Result<Output, ProviderError>> + Send {
        let error = self.0.clone();
        async move { Err(error) }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_provider_rejection_class_is_stored_as_the_failure_reason(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(60));
    let url = harness.serve().await;
    let cases = [
        (
            "auth",
            ProviderError::AuthFailed("token".to_owned()),
            FailureReason::AuthFailed,
        ),
        (
            "rate",
            ProviderError::RateLimited("limit".to_owned()),
            FailureReason::RateLimited,
        ),
        (
            "busy",
            ProviderError::Overloaded("529".to_owned()),
            FailureReason::Overloaded,
        ),
    ];
    for (key, error, expected) in cases {
        let id = harness.enqueue(key, "finder", 3600).await;
        let message = error.to_string();
        let runner = harness.runner(&url, "runner-a", Rejected(error));
        let handle = spawn_runner(&runner);

        eventually("the task to fail", || async {
            matches!(harness.state(id).await, TaskState::Failed(_))
        })
        .await;
        handle.abort();

        assert!(
            matches!(
                harness.state(id).await,
                TaskState::Failed(Failure { reason, message: ref stored }) if reason == expected && *stored == message
            ),
            "{key}"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_task_whose_runner_died_is_reclaimed_and_finished_by_another(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(1));
    let url = harness.serve().await;
    let id = harness.enqueue("one", "finder", 3600).await;
    let dead = harness
        .tasks
        .claim(&RunnerId::parse("dead-runner").unwrap(), &TaskProvider::ALL)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(dead.lease.attempt, 1);
    let runner = harness.runner(&url, "runner-b", FakeProvider::new(Behavior::Ok));
    let handle = spawn_runner(&runner);

    eventually("the reclaimed task to succeed", || async {
        matches!(harness.state(id).await, TaskState::Succeeded { .. })
    })
    .await;
    handle.abort();

    let task = harness.tasks.find(id).await.unwrap().unwrap();
    assert_eq!(task.attempt, 2);
    let late = harness
        .tasks
        .succeed(
            dead.lease,
            &agent_tasks::domain::Output::new("late".to_owned()).unwrap(),
        )
        .await;
    assert!(matches!(
        late,
        Err(agent_tasks::ports::TaskError::LeaseLost)
    ));
}

#[sqlx::test(migrations = "../../migrations")]
async fn heartbeats_keep_a_long_task_from_being_reclaimed(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(1));
    let url = harness.serve().await;
    let id = harness.enqueue("one", "finder", 3600).await;
    let slow = harness.runner(&url, "runner-a", Sleepy(Duration::from_millis(2500)));
    let eager = harness.runner(&url, "runner-b", FakeProvider::new(Behavior::Crash));
    let first = spawn_runner(&slow);
    eventually("the first runner to take the task", || async {
        matches!(harness.state(id).await, TaskState::Running { .. })
    })
    .await;
    let second = spawn_runner(&eager);

    eventually("the long task to succeed", || async {
        matches!(harness.state(id).await, TaskState::Succeeded { .. })
    })
    .await;
    first.abort();
    second.abort();

    let task = harness.tasks.find(id).await.unwrap().unwrap();
    assert_eq!(task.attempt, 1);
    assert!(matches!(
        task.state,
        TaskState::Succeeded { ref output } if output.as_str() == "slow but alive"
    ));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_wrong_runner_token_never_gets_a_task(pool: PgPool) {
    let harness = Harness::new(pool, Duration::from_secs(60));
    let url = harness.serve().await;
    let id = harness.enqueue("one", "finder", 3600).await;
    let backend = HttpBackend::new(
        url,
        RunnerToken::parse(API_TOKEN).unwrap(),
        "intruder".to_owned(),
    )
    .unwrap();
    let runner = Arc::new(Runner::new(
        backend,
        Providers::single(ProviderName::Claude, Sleepy(Duration::ZERO)),
        harness.root(),
        Duration::from_millis(50),
        4096,
    ));
    let handle = spawn_runner(&runner);

    tokio::time::sleep(Duration::from_millis(500)).await;
    handle.abort();

    assert_eq!(harness.state(id).await, TaskState::Queued);
}
