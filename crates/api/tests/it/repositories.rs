use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{API_TOKEN, TestApp, send, sign_in, test_app};

fn github_repo(id: i64, owner: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "full_name": format!("{owner}/{name}"),
        "private": false,
        "fork": false,
        "default_branch": "main",
        "owner": { "login": owner },
        "permissions": { "admin": false, "push": false, "pull": true }
    })
}

async fn mount_repo(app: &TestApp, id: i64, owner: &str, name: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{owner}/{name}")))
        .and(header("authorization", "Bearer gho_second"))
        .respond_with(ResponseTemplate::new(200).set_body_json(github_repo(id, owner, name)))
        .mount(&app.mock)
        .await;
}

async fn jobs(app: &TestApp) -> Vec<(String, String, Value)> {
    sqlx::query_as("SELECT kind, dedup_key, payload FROM jobs ORDER BY id")
        .fetch_all(&app.pool)
        .await
        .expect("jobs read")
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_repository_route_needs_the_bearer_token(pool: PgPool) {
    let app = test_app(pool).await;
    for (verb, uri) in [
        (Method::GET, "/repositories/available"),
        (Method::PUT, "/repositories/octocat/hello"),
        (Method::DELETE, "/repositories/octocat/hello"),
    ] {
        let (status, body) = send(&app.router, verb.clone(), uri, None).await;

        assert_eq!(status, StatusCode::UNAUTHORIZED, "{verb} {uri}");
        assert_eq!(body["code"], "unauthorized");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn selecting_before_signing_in_is_a_problem_and_stores_nothing(pool: PgPool) {
    let app = test_app(pool).await;

    let (status, body) = send(
        &app.router,
        Method::PUT,
        "/repositories/octocat/hello",
        Some(API_TOKEN),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "github_not_connected");
    assert!(jobs(&app).await.is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn selecting_persists_the_repository_and_enqueues_one_clone_job(pool: PgPool) {
    let app = test_app(pool).await;
    sign_in(&app).await;
    mount_repo(&app, 1296269, "octocat", "hello").await;

    let (status, body) = send(
        &app.router,
        Method::PUT,
        "/repositories/octocat/hello",
        Some(API_TOKEN),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], 1296269);
    let rows: Vec<(i64, String, String, String, bool)> = sqlx::query_as(
        "SELECT github_id, owner, name, default_branch, fork FROM monitored_repositories",
    )
    .fetch_all(&app.pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![(
            1296269,
            "octocat".into(),
            "hello".into(),
            "main".into(),
            false
        )]
    );
    let queued = jobs(&app).await;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].0, "repository.clone");
    assert_eq!(queued[0].1, "repository:1296269");
    assert_eq!(
        queued[0].2,
        json!({"repository_id": 1296269, "owner": "octocat", "name": "hello"})
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn selecting_twice_keeps_one_row_and_one_job(pool: PgPool) {
    let app = test_app(pool).await;
    sign_in(&app).await;
    mount_repo(&app, 5, "octocat", "hello").await;
    let put = || {
        send(
            &app.router,
            Method::PUT,
            "/repositories/octocat/hello",
            Some(API_TOKEN),
        )
    };

    let first = put().await;
    let second = put().await;

    assert_eq!(first, second);
    assert_eq!(jobs(&app).await.len(), 1);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM monitored_repositories")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn selecting_an_inaccessible_repository_is_404_and_stores_nothing(pool: PgPool) {
    let app = test_app(pool).await;
    sign_in(&app).await;
    Mock::given(method("GET"))
        .and(path("/repos/octocat/secret"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})))
        .mount(&app.mock)
        .await;

    let (status, body) = send(
        &app.router,
        Method::PUT,
        "/repositories/octocat/secret",
        Some(API_TOKEN),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "repository_not_found");
    assert!(jobs(&app).await.is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_fork_is_selected_with_the_flag_recorded(pool: PgPool) {
    let app = test_app(pool).await;
    sign_in(&app).await;
    let mut fork = github_repo(9, "octocat", "forked");
    fork["fork"] = json!(true);
    Mock::given(method("GET"))
        .and(path("/repos/octocat/forked"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fork))
        .mount(&app.mock)
        .await;

    let (status, body) = send(
        &app.router,
        Method::PUT,
        "/repositories/octocat/forked",
        Some(API_TOKEN),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["fork"], true);
}

#[sqlx::test(migrations = "../../migrations")]
async fn available_asks_github_for_every_affiliation_and_flags_monitored(pool: PgPool) {
    let app = test_app(pool).await;
    sign_in(&app).await;
    mount_repo(&app, 2, "octocat", "two").await;
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .and(query_param("per_page", "100"))
        .and(query_param(
            "affiliation",
            "owner,collaborator,organization_member",
        ))
        .and(header("authorization", "Bearer gho_second"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            github_repo(1, "octocat", "one"),
            github_repo(2, "octocat", "two")
        ])))
        .expect(1)
        .mount(&app.mock)
        .await;
    send(
        &app.router,
        Method::PUT,
        "/repositories/octocat/two",
        Some(API_TOKEN),
    )
    .await;

    let (status, body) = send(
        &app.router,
        Method::GET,
        "/repositories/available",
        Some(API_TOKEN),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    let flags: Vec<(i64, bool)> = body["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["id"].as_i64().unwrap(),
                item["monitored"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(flags, vec![(1, false), (2, true)]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn unselecting_removes_the_row_and_is_idempotent(pool: PgPool) {
    let app = test_app(pool).await;
    sign_in(&app).await;
    mount_repo(&app, 3, "octocat", "hello").await;
    send(
        &app.router,
        Method::PUT,
        "/repositories/octocat/hello",
        Some(API_TOKEN),
    )
    .await;

    for _ in 0..2 {
        let (status, _) = send(
            &app.router,
            Method::DELETE,
            "/repositories/octocat/hello",
            Some(API_TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM monitored_repositories")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unsafe_name_never_reaches_github(pool: PgPool) {
    let app = test_app(pool).await;
    sign_in(&app).await;
    let before = app.mock.received_requests().await.unwrap().len();

    let (status, body) = send(
        &app.router,
        Method::PUT,
        "/repositories/octocat/%2E%2E",
        Some(API_TOKEN),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "invalid_repository");
    assert_eq!(app.mock.received_requests().await.unwrap().len(), before);
}
