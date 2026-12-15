use github_auth::domain::{RefreshError, RefreshToken};
use github_auth::ports::GithubOAuth;
use serde_json::json;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{CLIENT_ID, client, server};

fn token() -> RefreshToken {
    RefreshToken::new("ghr_old".to_owned())
}

#[tokio::test]
async fn refreshing_sends_no_client_secret_and_returns_the_rotated_pair() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .and(header("accept", "application/json"))
        .and(body_string_contains(format!("client_id={CLIENT_ID}")))
        .and(body_string_contains("grant_type=refresh_token"))
        .and(body_string_contains("refresh_token=ghr_old"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "gho_new",
            "token_type": "bearer",
            "scope": "repo",
            "expires_in": 28800,
            "refresh_token": "ghr_new",
            "refresh_token_expires_in": 15897600
        })))
        .expect(1)
        .mount(&server)
        .await;

    let grant = client(&server).refresh(&token()).await.unwrap();

    assert_eq!(grant.access_token.expose(), "gho_new");
    assert_eq!(grant.refresh_token.expose(), "ghr_new");
    let requests = server.received_requests().await.unwrap();
    let body = String::from_utf8_lossy(&requests[0].body).into_owned();
    assert!(!body.contains("client_secret"));
}

#[tokio::test]
async fn a_bad_refresh_token_means_the_login_was_revoked() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "error": "bad_refresh_token",
            "error_description": "The refresh token passed is incorrect or expired."
        })))
        .mount(&server)
        .await;

    let result = client(&server).refresh(&token()).await;

    assert!(matches!(result, Err(RefreshError::Revoked)));
}

#[tokio::test]
async fn a_server_error_during_refresh_is_a_retryable_failure() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;

    let result = client(&server).refresh(&token()).await;

    assert!(matches!(result, Err(RefreshError::Failed(_))));
}

#[tokio::test]
async fn an_unknown_refresh_error_is_a_retryable_failure_not_a_revocation() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"error": "unknown_thing"})))
        .mount(&server)
        .await;

    let result = client(&server).refresh(&token()).await;

    assert!(matches!(result, Err(RefreshError::Failed(_))));
}
