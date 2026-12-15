use github_api::domain::{Fetched, GithubError, Resource};
use github_api::ports::GithubApi;
use serde_json::json;
use sqlx::PgPool;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::test_app;

async fn mount_login(app: &crate::support::TestApp) {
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

#[sqlx::test(migrations = "../../migrations")]
async fn an_expiring_token_is_refreshed_before_the_call(pool: PgPool) {
    let app = test_app(pool).await;
    mount_login(&app).await;
    app.github
        .start_login(github_auth::LOGIN_SCOPE)
        .await
        .unwrap();
    app.github.advance_login().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", "Bearer gho_second"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"login": "octocat"})))
        .expect(1)
        .mount(&app.mock)
        .await;
    let client = api::github_client(app.github.clone(), app.mock.uri()).unwrap();

    let fetched = client.get(&Resource::path("/user"), None).await.unwrap();

    let Fetched::Modified(response) = fetched else {
        panic!("expected a modified response");
    };
    assert_eq!(
        response.json::<serde_json::Value>().unwrap()["login"],
        "octocat"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_disconnected_account_fails_before_any_request(pool: PgPool) {
    let app = test_app(pool).await;
    let client = api::github_client(app.github.clone(), app.mock.uri()).unwrap();

    let result = client.get(&Resource::path("/user"), None).await;

    assert!(matches!(result, Err(GithubError::NotConnected)));
    assert!(app.mock.received_requests().await.unwrap().is_empty());
}
