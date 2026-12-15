use std::sync::Arc;
use std::time::Duration;

use api::GithubAuth;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use github_auth_github::GithubUrls;
use platform::auth::ApiToken;
use platform::secrets::SecretKey;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub const API_TOKEN: &str = "0123456789abcdef0123456789abcdef";

pub struct TestApp {
    pub router: Router,
    pub pool: PgPool,
    pub github: Arc<GithubAuth>,
    pub mock: MockServer,
}

pub async fn test_app(pool: PgPool) -> TestApp {
    let mock = MockServer::start().await;
    let key = SecretKey::from_hex(&"ab".repeat(32)).expect("test key is valid hex");
    let github = api::github_auth(
        pool.clone(),
        &key,
        "test-client".to_owned(),
        GithubUrls {
            web: mock.uri(),
            api: mock.uri(),
        },
    )
    .expect("github client builds");
    let router = api::app(
        pool.clone(),
        github.clone(),
        mock.uri(),
        ApiToken::parse(API_TOKEN).expect("test token is valid"),
        Duration::from_secs(5),
    )
    .expect("app builds");
    TestApp {
        router,
        pool,
        github,
        mock,
    }
}

pub async fn mount_login(app: &TestApp) {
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
            "access_token": "gho_first",
            "token_type": "bearer",
            "scope": "repo",
            "expires_in": 60,
            "refresh_token": "ghr_first",
            "refresh_token_expires_in": 15897600
        })))
        .up_to_n_times(1)
        .mount(&app.mock)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "gho_second",
            "token_type": "bearer",
            "scope": "repo",
            "expires_in": 28800,
            "refresh_token": "ghr_second",
            "refresh_token_expires_in": 15897600
        })))
        .mount(&app.mock)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", "Bearer gho_first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"login": "octocat"})))
        .mount(&app.mock)
        .await;
}

pub async fn sign_in(app: &TestApp) {
    mount_login(app).await;
    app.github
        .start_login(github_auth::LOGIN_SCOPE)
        .await
        .expect("login starts");
    app.github.advance_login().await;
}

pub async fn send(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let (status, bytes) = send_bytes(router, method, uri, token).await;
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("body is json")
    };
    (status, body)
}

pub async fn send_text(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
) -> (StatusCode, String) {
    let (status, bytes) = send_bytes(router, method, uri, token).await;
    (status, String::from_utf8(bytes).expect("body is text"))
}

async fn send_bytes(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
) -> (StatusCode, Vec<u8>) {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).expect("request builds"))
        .await
        .expect("router answers");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body reads");
    (status, bytes.to_vec())
}
