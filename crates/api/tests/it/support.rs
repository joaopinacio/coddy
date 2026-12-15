use std::sync::Arc;
use std::time::Duration;

use api::GithubAuth;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use github_auth_github::GithubUrls;
use platform::auth::ApiToken;
use platform::secrets::SecretKey;
use sqlx::PgPool;
use tower::ServiceExt;
use wiremock::MockServer;

pub const API_TOKEN: &str = "0123456789abcdef0123456789abcdef";

pub struct TestApp {
    pub router: Router,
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
        pool,
        github.clone(),
        ApiToken::parse(API_TOKEN).expect("test token is valid"),
        Duration::from_secs(5),
    );
    TestApp {
        router,
        github,
        mock,
    }
}

pub async fn send(
    router: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
) -> (StatusCode, serde_json::Value) {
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
    let bytes = to_bytes(response.into_body(), 4096)
        .await
        .expect("body reads");
    let body = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("body is json")
    };
    (status, body)
}
