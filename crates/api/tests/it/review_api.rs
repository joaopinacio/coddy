use axum::http::{Method, StatusCode};
use repositories::domain::{Owner, RepoName, Repository, RepositoryId};
use repositories::ports::RepositoryStore;
use repositories_postgres::PgRepositoryStore;
use reviews::domain::{
    AgentFailure, Branch, Finding, InconclusiveReason, PullNumber, RepositoryRef, ReviewId,
    ReviewRequest, Severity, TaskRef, Usage,
};
use reviews::ports::{
    Completion, FailedExecution, NewExecution, ReviewWriter, StartRound, Verdict,
};
use serde_json::Value;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};

use crate::support::{API_TOKEN, TestApp, send, send_text, test_app};

const SNAPSHOT_SECRET: &str = "/var/lib/coddy/snapshots/octocat+hello+very-secret";
const AGENT_SECRET: &str = "RAW-AGENT-OUTPUT-SECRET";

fn sha(seed: char) -> String {
    seed.to_string().repeat(40)
}

fn t0() -> OffsetDateTime {
    OffsetDateTime::now_utc() - Duration::hours(2)
}

fn request(repository: (i64, &str, &str), number: i64, head: char) -> ReviewRequest {
    ReviewRequest {
        repository: RepositoryRef::parse(repository.0, repository.1, repository.2).unwrap(),
        number: PullNumber::new(number).unwrap(),
        base: Branch::new("main", &sha('b')).unwrap(),
        head: Branch::new("feature", &sha(head)).unwrap(),
    }
}

const HELLO: (i64, &str, &str) = (7, "octocat", "hello");
const OTHER: (i64, &str, &str) = (8, "Hubot", "Widgets");

fn finding(line: u32) -> Finding {
    Finding {
        file: "src/lib.rs".to_owned(),
        line,
        end_line: Some(line + 1),
        severity: Severity::High,
        title: format!("problem at {line}"),
        explanation: "because".to_owned(),
        evidence: "let x = 1;".to_owned(),
        suggestion: Some("do better".to_owned()),
    }
}

struct Seed {
    store: reviews_postgres::PgReviewStore,
}

impl Seed {
    fn new(app: &TestApp) -> Self {
        Self {
            store: api::review_store(app.pool.clone()),
        }
    }

    async fn open(&self, request: &ReviewRequest, at: OffsetDateTime) -> ReviewId {
        self.store.open(request, at).await.unwrap().review.id
    }

    async fn run(&self, request: &ReviewRequest, at: OffsetDateTime) -> (ReviewId, i64, i64) {
        let review = self.open(request, at).await;
        self.store
            .start_round(
                &StartRound {
                    review,
                    merge_base: reviews::domain::Sha::parse(&sha('e')).unwrap(),
                    snapshot_path: SNAPSHOT_SECRET.to_owned(),
                    first: NewExecution {
                        attempt: 1,
                        task: TaskRef(4242),
                        prompt_id: "review-finder-v1".to_owned(),
                    },
                },
                at,
            )
            .await
            .unwrap();
        let running = self.store.running_executions(1000).await.unwrap();
        let found = running.iter().find(|row| row.review == review).unwrap();
        (review, found.round.0, found.execution.0)
    }

    async fn complete(
        &self,
        request: &ReviewRequest,
        findings: Vec<Finding>,
        at: OffsetDateTime,
    ) -> ReviewId {
        let (review, round, execution) = self.run(request, at).await;
        self.store
            .complete(
                &Completion {
                    review,
                    round: reviews::domain::RoundId(round),
                    execution: reviews::domain::ExecutionId(execution),
                    summary: "adds things".to_owned(),
                    findings,
                    invalid_findings: 2,
                    model: Some("claude-test".to_owned()),
                    usage: Usage {
                        input_tokens: 100,
                        output_tokens: 50,
                        cache_creation_input_tokens: 7,
                        cache_read_input_tokens: 9,
                    },
                    cost_usd: Some(0.125),
                    duration_ms: Some(4200),
                    turns: Some(6),
                },
                at + Duration::minutes(1),
            )
            .await
            .unwrap();
        review
    }

    async fn fail(&self, request: &ReviewRequest, at: OffsetDateTime) -> ReviewId {
        let (review, round, execution) = self.run(request, at).await;
        self.store
            .fail_execution(
                &FailedExecution {
                    review,
                    round: reviews::domain::RoundId(round),
                    execution: reviews::domain::ExecutionId(execution),
                    failure: AgentFailure::InvalidOutput,
                    detail: Some(AGENT_SECRET.to_owned()),
                    verdict: Verdict::Conclude(InconclusiveReason::Agent(
                        AgentFailure::InvalidOutput,
                    )),
                },
                at + Duration::minutes(1),
            )
            .await
            .unwrap();
        review
    }
}

async fn get(app: &TestApp, uri: &str) -> (StatusCode, Value) {
    send(&app.router, Method::GET, uri, Some(API_TOKEN)).await
}

async fn monitor(app: &TestApp, repository: (i64, &str, &str)) {
    PgRepositoryStore::new(app.pool.clone())
        .select(
            &Repository {
                id: RepositoryId(repository.0),
                owner: Owner::parse(repository.1).unwrap(),
                name: RepoName::parse(repository.2).unwrap(),
                default_branch: "main".to_owned(),
                private: false,
                fork: false,
            },
            OffsetDateTime::now_utc(),
        )
        .await
        .unwrap();
}

async fn store_pull(
    app: &TestApp,
    repository: i64,
    number: i64,
    head: char,
    state: &str,
    draft: bool,
) {
    sqlx::query(
        "INSERT INTO pull_requests (github_id, repository_id, number, title, author_login, \
            base_ref, base_sha, head_ref, head_sha, head_repository_id, state, draft, last_seen_at) \
         VALUES ($1, $2, $3, $4, 'hubot', 'main', $5, 'feature', $6, $2, $7, $8, $9)",
    )
    .bind(repository * 1000 + number)
    .bind(repository)
    .bind(number)
    .bind(format!("change {number}"))
    .bind(sha('b'))
    .bind(sha(head))
    .bind(state)
    .bind(draft)
    .bind(OffsetDateTime::now_utc())
    .execute(&app.pool)
    .await
    .unwrap();
}

fn ids(page: &Value) -> Vec<i64> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_i64().unwrap())
        .collect()
}

fn numbers(page: &Value) -> Vec<i64> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["number"].as_i64().unwrap())
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_review_read_route_needs_the_bearer_token(pool: PgPool) {
    let app = test_app(pool).await;
    for uri in [
        "/reviews",
        "/reviews/1",
        "/repositories/octocat/hello/pulls",
    ] {
        let (status, body) = send(&app.router, Method::GET, uri, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        assert_eq!(body["code"], "unauthorized", "{uri}");

        let (status, _) = send(&app.router, Method::GET, uri, Some("wrong-token")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri} with a wrong token");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_empty_database_lists_no_reviews(pool: PgPool) {
    let app = test_app(pool).await;

    let (status, body) = get(&app, "/reviews").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"], serde_json::json!([]));
    assert_eq!(body["next_before"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_list_is_newest_first_and_each_item_has_the_documented_shape(pool: PgPool) {
    let app = test_app(pool).await;
    let seed = Seed::new(&app);
    let completed = seed
        .complete(&request(HELLO, 1, 'a'), vec![finding(3), finding(8)], t0())
        .await;
    let inconclusive = seed.fail(&request(HELLO, 2, 'a'), t0()).await;
    let queued = seed.open(&request(HELLO, 3, 'a'), t0()).await;

    let (status, body) = get(&app, "/reviews").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(ids(&body), [queued.0, inconclusive.0, completed.0]);
    assert_eq!(body["next_before"], Value::Null);
    let [queued_item, inconclusive_item, completed_item] = &body["items"].as_array().unwrap()[..]
    else {
        panic!("three items expected");
    };
    assert_eq!(completed_item["id"], completed.0);
    assert_eq!(completed_item["repository"], "octocat/hello");
    assert_eq!(completed_item["pull_number"], 1);
    assert_eq!(completed_item["base_sha"], sha('b'));
    assert_eq!(completed_item["head_sha"], sha('a'));
    assert_eq!(completed_item["status"], "completed");
    assert_eq!(completed_item["inconclusive_reason"], Value::Null);
    assert_eq!(completed_item["shadow"], true);
    assert_eq!(completed_item["finding_count"], 2);
    for field in ["created_at", "completed_at"] {
        let text = completed_item[field].as_str().unwrap();
        time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
            .unwrap_or_else(|error| panic!("{field} {text:?} is not RFC 3339: {error}"));
    }
    assert_eq!(inconclusive_item["status"], "inconclusive");
    assert_eq!(inconclusive_item["inconclusive_reason"], "invalid_output");
    assert_eq!(inconclusive_item["finding_count"], 0);
    assert_eq!(queued_item["status"], "queued");
    assert_eq!(queued_item["completed_at"], Value::Null);
    assert_eq!(queued_item["inconclusive_reason"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_list_filters_by_repository_ignoring_case_and_by_pull_request(pool: PgPool) {
    let app = test_app(pool).await;
    let seed = Seed::new(&app);
    let first = seed.open(&request(HELLO, 1, 'a'), t0()).await;
    let second = seed.open(&request(HELLO, 2, 'a'), t0()).await;
    let other = seed.open(&request(OTHER, 1, 'a'), t0()).await;
    let new_head = seed.open(&request(HELLO, 1, 'c'), t0()).await;

    let (_, hello) = get(&app, "/reviews?repository=OCTOCAT/Hello").await;
    let (_, widgets) = get(&app, "/reviews?repository=hubot/widgets").await;
    let (_, pull_one) = get(&app, "/reviews?repository=octocat/hello&pull=1").await;
    let (_, any_pull_one) = get(&app, "/reviews?pull=1").await;
    let (_, none) = get(&app, "/reviews?repository=octocat/missing").await;

    assert_eq!(ids(&hello), [new_head.0, second.0, first.0]);
    assert_eq!(ids(&widgets), [other.0]);
    assert_eq!(ids(&pull_one), [new_head.0, first.0]);
    assert_eq!(ids(&any_pull_one), [new_head.0, other.0, first.0]);
    assert_eq!(ids(&none), Vec::<i64>::new());
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_cursor_walks_every_review_once_and_ends_with_a_null_next_before(pool: PgPool) {
    let app = test_app(pool).await;
    let seed = Seed::new(&app);
    let mut created = Vec::new();
    for number in 1..=5 {
        created.push(seed.open(&request(HELLO, number, 'a'), t0()).await.0);
    }
    created.reverse();

    let (_, first) = get(&app, "/reviews?limit=2").await;
    assert_eq!(ids(&first), created[0..2]);
    assert_eq!(first["next_before"], created[1]);

    let (_, second) = get(&app, &format!("/reviews?limit=2&before={}", created[1])).await;
    assert_eq!(ids(&second), created[2..4]);
    assert_eq!(second["next_before"], created[3]);

    let (_, last) = get(&app, &format!("/reviews?limit=2&before={}", created[3])).await;
    assert_eq!(ids(&last), created[4..5]);
    assert_eq!(last["next_before"], Value::Null);

    let (_, exact) = get(&app, "/reviews?limit=5").await;
    assert_eq!(ids(&exact), created);
    assert_eq!(exact["next_before"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_default_page_has_twenty_items_and_the_largest_has_one_hundred(pool: PgPool) {
    let app = test_app(pool).await;
    sqlx::query(
        "INSERT INTO reviews (repository_id, owner, name, pull_number, base_ref, base_sha, \
            head_ref, head_sha, status, created_at) \
         SELECT 7, 'octocat', 'hello', n, 'main', repeat('b', 40), 'feature', repeat('a', 40), \
            'queued', now() FROM generate_series(1, 101) AS n",
    )
    .execute(&app.pool)
    .await
    .unwrap();

    let (_, default) = get(&app, "/reviews").await;
    let (_, largest) = get(&app, "/reviews?limit=100").await;
    let (_, smallest) = get(&app, "/reviews?limit=1").await;

    assert_eq!(default["items"].as_array().unwrap().len(), 20);
    assert!(default["next_before"].is_i64());
    assert_eq!(largest["items"].as_array().unwrap().len(), 100);
    assert!(largest["next_before"].is_i64());
    assert_eq!(smallest["items"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_bad_query_is_a_400_problem_and_names_the_input(pool: PgPool) {
    let app = test_app(pool).await;
    for (query, code) in [
        ("repository=nothing", "invalid_repository"),
        ("repository=octocat/", "invalid_repository"),
        ("repository=/hello", "invalid_repository"),
        ("repository=octocat/hello/extra", "invalid_repository"),
        ("repository=octocat/..", "invalid_repository"),
        ("repository=..%2F..%2Fetc/passwd", "invalid_repository"),
        ("repository=-bad/hello", "invalid_repository"),
        ("repository=oct%20cat/hello", "invalid_repository"),
        ("pull=0", "invalid_pull"),
        ("pull=-3", "invalid_pull"),
        ("pull=abc", "invalid_pull"),
        ("pull=", "invalid_pull"),
        ("pull=99999999999999999999", "invalid_pull"),
        ("before=abc", "invalid_cursor"),
        ("before=0", "invalid_cursor"),
        ("before=-1", "invalid_cursor"),
        ("limit=0", "invalid_limit"),
        ("limit=101", "invalid_limit"),
        ("limit=-1", "invalid_limit"),
        ("limit=many", "invalid_limit"),
        ("limit=", "invalid_limit"),
    ] {
        let (status, body) = get(&app, &format!("/reviews?{query}")).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(body["code"], code, "{query}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_completed_review_returns_its_shas_status_findings_rounds_and_executions(pool: PgPool) {
    let app = test_app(pool).await;
    let seed = Seed::new(&app);
    let id = seed
        .complete(&request(HELLO, 1, 'a'), vec![finding(3), finding(8)], t0())
        .await;

    let (status, body) = get(&app, &format!("/reviews/{id}", id = id.0)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], id.0);
    assert_eq!(body["repository"], "octocat/hello");
    assert_eq!(body["pull_number"], 1);
    assert_eq!(body["base_sha"], sha('b'));
    assert_eq!(body["head_sha"], sha('a'));
    assert_eq!(body["merge_base"], sha('e'));
    assert_eq!(body["status"], "completed");
    assert_eq!(body["inconclusive_reason"], Value::Null);
    assert_eq!(body["shadow"], true);
    assert_eq!(body["finding_count"], 2);
    assert!(body["created_at"].is_string());
    assert!(body["completed_at"].is_string());
    let findings = body["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0]["file"], "src/lib.rs");
    assert_eq!(findings[0]["line"], 3);
    assert_eq!(findings[0]["end_line"], 4);
    assert_eq!(findings[0]["severity"], "high");
    assert_eq!(findings[0]["title"], "problem at 3");
    assert_eq!(findings[0]["explanation"], "because");
    assert_eq!(findings[0]["evidence"], "let x = 1;");
    assert_eq!(findings[0]["suggestion"], "do better");
    assert_eq!(findings[1]["line"], 8);
    let rounds = body["rounds"].as_array().unwrap();
    assert_eq!(rounds.len(), 1);
    assert_eq!(rounds[0]["number"], 1);
    assert_eq!(rounds[0]["summary"], "adds things");
    assert!(rounds[0]["started_at"].is_string());
    assert!(rounds[0]["concluded_at"].is_string());
    let executions = rounds[0]["executions"].as_array().unwrap();
    assert_eq!(executions.len(), 1);
    let execution = &executions[0];
    assert_eq!(execution["attempt"], 1);
    assert_eq!(execution["prompt_id"], "review-finder-v1");
    assert_eq!(execution["model"], "claude-test");
    assert_eq!(execution["state"], "succeeded");
    assert_eq!(execution["failure_reason"], Value::Null);
    assert_eq!(execution["usage"]["input_tokens"], 100);
    assert_eq!(execution["usage"]["output_tokens"], 50);
    assert_eq!(execution["usage"]["cache_creation_input_tokens"], 7);
    assert_eq!(execution["usage"]["cache_read_input_tokens"], 9);
    assert_eq!(execution["cost_usd"], 0.125);
    assert_eq!(execution["duration_ms"], 4200);
    assert_eq!(execution["turns"], 6);
    assert_eq!(execution["invalid_findings"], 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_inconclusive_review_names_its_reason_and_the_failed_execution(pool: PgPool) {
    let app = test_app(pool).await;
    let id = Seed::new(&app).fail(&request(HELLO, 1, 'a'), t0()).await;

    let (status, body) = get(&app, &format!("/reviews/{}", id.0)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "inconclusive");
    assert_eq!(body["inconclusive_reason"], "invalid_output");
    assert_eq!(body["findings"], serde_json::json!([]));
    let execution = &body["rounds"][0]["executions"][0];
    assert_eq!(execution["state"], "failed");
    assert_eq!(execution["failure_reason"], "invalid_output");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_queued_review_has_no_rounds_and_no_merge_base(pool: PgPool) {
    let app = test_app(pool).await;
    let id = Seed::new(&app).open(&request(HELLO, 1, 'a'), t0()).await;

    let (status, body) = get(&app, &format!("/reviews/{}", id.0)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "queued");
    assert_eq!(body["merge_base"], Value::Null);
    assert_eq!(body["rounds"], serde_json::json!([]));
    assert_eq!(body["findings"], serde_json::json!([]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unknown_review_is_a_404_problem(pool: PgPool) {
    let app = test_app(pool).await;

    let (status, body) = get(&app, "/reviews/12345").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "review_not_found");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_review_id_that_is_not_a_positive_number_is_a_400_problem(pool: PgPool) {
    let app = test_app(pool).await;
    for id in [
        "abc",
        "0",
        "-1",
        "1.5",
        "99999999999999999999",
        "1%20OR%201",
    ] {
        let (status, body) = get(&app, &format!("/reviews/{id}")).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{id}");
        assert_eq!(body["code"], "invalid_review_id", "{id}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn no_review_response_leaks_snapshot_paths_task_ids_or_raw_agent_output(pool: PgPool) {
    let app = test_app(pool).await;
    let seed = Seed::new(&app);
    let completed = seed
        .complete(&request(HELLO, 1, 'a'), vec![finding(3)], t0())
        .await;
    let failed = seed.fail(&request(HELLO, 2, 'a'), t0()).await;

    for uri in [
        "/reviews".to_owned(),
        format!("/reviews/{}", completed.0),
        format!("/reviews/{}", failed.0),
    ] {
        let (status, response) = send_text(&app.router, Method::GET, &uri, Some(API_TOKEN)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");

        for forbidden in [
            "snapshot",
            "/var/lib",
            "very-secret",
            AGENT_SECRET,
            "4242",
            "task",
            "runner",
        ] {
            assert!(
                !response.contains(forbidden),
                "{uri} leaks {forbidden:?}: {response}"
            );
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn pulls_of_a_repository_that_is_not_monitored_are_a_404_problem(pool: PgPool) {
    let app = test_app(pool).await;
    monitor(&app, HELLO).await;

    let (status, body) = get(&app, "/repositories/octocat/missing/pulls").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "repository_not_found");
}

#[sqlx::test(migrations = "../../migrations")]
async fn pulls_reject_unsafe_repository_names_before_touching_the_database(pool: PgPool) {
    let app = test_app(pool).await;
    for uri in [
        "/repositories/octocat/../pulls",
        "/repositories/octocat/..%2F..%2Fetc/pulls",
        "/repositories/octocat/.%2E/pulls",
        "/repositories/-octocat/hello/pulls",
        "/repositories/oct%20cat/hello/pulls",
        "/repositories/octocat/he%00llo/pulls",
    ] {
        let (status, body) = get(&app, uri).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(body["code"], "invalid_repository", "{uri}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_monitored_repository_without_pull_requests_lists_nothing(pool: PgPool) {
    let app = test_app(pool).await;
    monitor(&app, HELLO).await;

    let (status, body) = get(&app, "/repositories/octocat/hello/pulls").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"], serde_json::json!([]));
    assert_eq!(body["next_before"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn pulls_list_stored_pull_requests_newest_number_first_with_their_latest_review(
    pool: PgPool,
) {
    let app = test_app(pool).await;
    monitor(&app, HELLO).await;
    monitor(&app, OTHER).await;
    store_pull(&app, 7, 1, 'a', "open", false).await;
    store_pull(&app, 7, 2, 'c', "open", true).await;
    store_pull(&app, 7, 3, 'd', "closed", false).await;
    store_pull(&app, 8, 1, 'a', "open", false).await;
    let seed = Seed::new(&app);
    let old_head = seed
        .complete(&request(HELLO, 1, 'f'), vec![finding(3)], t0())
        .await;
    let current = seed
        .complete(&request(HELLO, 1, 'a'), vec![finding(3)], t0())
        .await;
    let running = seed.run(&request(HELLO, 3, 'd'), t0()).await.0;
    let other_repository = seed.open(&request(OTHER, 1, 'a'), t0()).await;

    let (status, body) = get(&app, "/repositories/OCTOCAT/Hello/pulls").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(numbers(&body), [3, 2, 1]);
    assert_eq!(body["next_before"], Value::Null);
    let items = body["items"].as_array().unwrap();
    assert_eq!(items[0]["title"], "change 3");
    assert_eq!(items[0]["author"], "hubot");
    assert_eq!(items[0]["state"], "closed");
    assert_eq!(items[0]["draft"], false);
    assert_eq!(items[0]["base_ref"], "main");
    assert_eq!(items[0]["base_sha"], sha('b'));
    assert_eq!(items[0]["head_ref"], "feature");
    assert_eq!(items[0]["head_sha"], sha('d'));
    assert!(items[0]["last_seen_at"].is_string());
    assert_eq!(items[0]["latest_review"]["id"], running.0);
    assert_eq!(items[0]["latest_review"]["status"], "running");
    assert_eq!(items[1]["draft"], true);
    assert_eq!(items[1]["state"], "open");
    assert_eq!(items[1]["latest_review"], Value::Null);
    assert_eq!(items[2]["latest_review"]["id"], current.0);
    assert_eq!(items[2]["latest_review"]["status"], "completed");
    assert_ne!(items[2]["latest_review"]["id"], old_head.0);
    assert_ne!(items[2]["latest_review"]["id"], other_repository.0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn pulls_page_with_a_number_cursor(pool: PgPool) {
    let app = test_app(pool).await;
    monitor(&app, HELLO).await;
    for number in 1..=5 {
        store_pull(&app, 7, number, 'a', "open", false).await;
    }

    let (_, first) = get(&app, "/repositories/octocat/hello/pulls?limit=2").await;
    let (_, second) = get(&app, "/repositories/octocat/hello/pulls?limit=2&before=4").await;
    let (_, last) = get(&app, "/repositories/octocat/hello/pulls?limit=2&before=2").await;
    let (status, bad) = get(&app, "/repositories/octocat/hello/pulls?limit=500").await;

    assert_eq!(numbers(&first), [5, 4]);
    assert_eq!(first["next_before"], 4);
    assert_eq!(numbers(&second), [3, 2]);
    assert_eq!(second["next_before"], 2);
    assert_eq!(numbers(&last), [1]);
    assert_eq!(last["next_before"], Value::Null);
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(bad["code"], "invalid_limit");
}
