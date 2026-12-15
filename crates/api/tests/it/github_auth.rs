use axum::http::{Method, StatusCode};
use serde_json::json;
use sqlx::PgPool;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{API_TOKEN, send, test_app};

#[sqlx::test(migrations = "../../migrations")]
async fn auth_routes_require_the_api_token(pool: PgPool) {
    let app = test_app(pool).await;

    for (verb, uri) in [
        (Method::GET, "/auth/github"),
        (Method::POST, "/auth/github/login"),
        (Method::DELETE, "/auth/github"),
    ] {
        let (status, _) = send(&app.router, verb.clone(), uri, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{verb} {uri}");

        let (status, _) = send(&app.router, verb.clone(), uri, Some("wrong")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{verb} {uri} wrong token");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_login_goes_from_pending_to_connected_and_can_be_disconnected(pool: PgPool) {
    let app = test_app(pool.clone()).await;
    Mock::given(method("POST"))
        .and(path("/login/device/code"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "device-secret",
            "user_code": "WDJB-MJHT",
            "verification_uri": "https://github.com/login/device",
            "expires_in": 900,
            "interval": 5
        })))
        .mount(&app.mock)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "gho_access-secret",
            "token_type": "bearer",
            "scope": "repo",
            "expires_in": 28800,
            "refresh_token": "ghr_refresh-secret",
            "refresh_token_expires_in": 15897600
        })))
        .mount(&app.mock)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"login": "octocat"})))
        .mount(&app.mock)
        .await;

    let (status, body) = send(
        &app.router,
        Method::POST,
        "/auth/github/login",
        Some(API_TOKEN),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["user_code"], "WDJB-MJHT");

    app.github.advance_login().await;

    let (_, body) = send(&app.router, Method::GET, "/auth/github", Some(API_TOKEN)).await;
    assert_eq!(body["status"], "connected");
    assert_eq!(body["login"], "octocat");
    assert_eq!(
        app.github.access_token().await.unwrap().expose(),
        "gho_access-secret"
    );
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT sealed_state FROM github_auth_state")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!sealed.windows(10).any(|part| part == b"access-sec"));

    let (status, _) = send(&app.router, Method::DELETE, "/auth/github", Some(API_TOKEN)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = send(&app.router, Method::GET, "/auth/github", Some(API_TOKEN)).await;
    assert_eq!(body["status"], "disconnected");
}
