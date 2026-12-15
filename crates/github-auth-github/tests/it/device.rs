use std::time::Duration;

use github_auth::domain::{AuthError, DeviceCode, PollOutcome};
use github_auth::ports::GithubOAuth;
use serde_json::json;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{CLIENT_ID, client, client_with_timeout, server};

fn code() -> DeviceCode {
    DeviceCode::new("device-secret".to_owned())
}

#[tokio::test]
async fn requests_a_device_code_with_the_client_id_and_scope() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/login/device/code"))
        .and(header("accept", "application/json"))
        .and(body_string_contains(format!("client_id={CLIENT_ID}")))
        .and(body_string_contains("scope=repo"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "device-secret",
            "user_code": "WDJB-MJHT",
            "verification_uri": "https://github.com/login/device",
            "expires_in": 900,
            "interval": 5
        })))
        .expect(1)
        .mount(&server)
        .await;

    let authorization = client(&server).request_device_code("repo").await.unwrap();

    assert_eq!(authorization.device_code.expose(), "device-secret");
    assert_eq!(authorization.user_code, "WDJB-MJHT");
    assert_eq!(
        authorization.verification_uri,
        "https://github.com/login/device"
    );
    assert_eq!(authorization.expires_in, time::Duration::seconds(900));
    assert_eq!(authorization.interval, time::Duration::seconds(5));
}

#[tokio::test]
async fn a_disabled_device_flow_is_reported_as_an_error() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/login/device/code"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "error": "device_flow_disabled",
            "error_description": "Device Flow must be explicitly enabled for this App"
        })))
        .mount(&server)
        .await;

    let result = client(&server).request_device_code("repo").await;

    assert!(matches!(result, Err(AuthError::Unexpected(_))));
}

async fn poll_with(body: serde_json::Value) -> Result<PollOutcome, AuthError> {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .and(header("accept", "application/json"))
        .and(body_string_contains(format!("client_id={CLIENT_ID}")))
        .and(body_string_contains("device_code=device-secret"))
        .and(body_string_contains(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    client(&server).poll_device_code(&code()).await
}

#[tokio::test]
async fn polling_reports_pending_while_the_user_has_not_authorized() {
    let outcome = poll_with(json!({"error": "authorization_pending"})).await;

    assert!(matches!(outcome, Ok(PollOutcome::Pending)));
}

#[tokio::test]
async fn polling_reports_slow_down() {
    let outcome = poll_with(json!({"error": "slow_down", "interval": 10})).await;

    assert!(matches!(outcome, Ok(PollOutcome::SlowDown)));
}

#[tokio::test]
async fn polling_reports_an_expired_device_code() {
    let outcome = poll_with(json!({"error": "expired_token"})).await;

    assert!(matches!(outcome, Ok(PollOutcome::Expired)));
}

#[tokio::test]
async fn polling_reports_a_denied_authorization() {
    let outcome = poll_with(json!({"error": "access_denied"})).await;

    assert!(matches!(outcome, Ok(PollOutcome::Denied)));
}

#[tokio::test]
async fn polling_treats_other_errors_as_unexpected() {
    let outcome = poll_with(json!({"error": "incorrect_client_credentials"})).await;

    assert!(matches!(outcome, Err(AuthError::Unexpected(_))));
}

#[tokio::test]
async fn polling_returns_the_expiring_token_pair_once_authorized() {
    let outcome = poll_with(json!({
        "access_token": "gho_access",
        "token_type": "bearer",
        "scope": "repo",
        "expires_in": 28800,
        "refresh_token": "ghr_refresh",
        "refresh_token_expires_in": 15897600
    }))
    .await;

    let Ok(PollOutcome::Authorized(grant)) = outcome else {
        panic!("expected an authorized grant");
    };
    assert_eq!(grant.access_token.expose(), "gho_access");
    assert_eq!(grant.refresh_token.expose(), "ghr_refresh");
    assert_eq!(grant.expires_in, time::Duration::seconds(28_800));
    assert_eq!(
        grant.refresh_expires_in,
        time::Duration::seconds(15_897_600)
    );
}

#[tokio::test]
async fn a_token_without_a_refresh_token_is_rejected() {
    let outcome = poll_with(json!({
        "access_token": "gho_access",
        "token_type": "bearer",
        "scope": "repo"
    }))
    .await;

    assert!(matches!(outcome, Err(AuthError::Unexpected(_))));
}

#[tokio::test]
async fn a_slow_server_is_reported_as_unavailable() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"error": "authorization_pending"}))
                .set_delay(Duration::from_millis(500)),
        )
        .mount(&server)
        .await;

    let outcome = client_with_timeout(&server, Duration::from_millis(100))
        .poll_device_code(&code())
        .await;

    assert!(matches!(outcome, Err(AuthError::Unavailable(_))));
}

#[tokio::test]
async fn a_server_error_is_reported_as_unavailable() {
    let server = server().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&server)
        .await;

    let outcome = client(&server).poll_device_code(&code()).await;

    assert!(matches!(outcome, Err(AuthError::Unavailable(_))));
}
