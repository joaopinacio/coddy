use axum::http::{Method, StatusCode};
use github_auth::domain::AuthState;

use crate::support::{app, app_with, connected, login, send};

#[tokio::test]
async fn status_is_disconnected_before_any_login() {
    let (status, body) = send(&app(AuthState::Disconnected), Method::GET, "/auth/github").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "disconnected");
}

#[tokio::test]
async fn starting_a_login_returns_the_code_the_user_must_enter() {
    let app = app(AuthState::Disconnected);

    let (status, body) = send(&app, Method::POST, "/auth/github/login").await;

    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(body["status"], "pending");
    assert_eq!(body["user_code"], "WDJB-MJHT");
    assert_eq!(body["verification_uri"], "https://github.com/login/device");
    assert!(body["expires_at"].is_string());
    assert!(!body.to_string().contains("device-secret"));
}

#[tokio::test]
async fn status_reports_the_pending_login_after_it_starts() {
    let app = app(AuthState::Disconnected);
    send(&app, Method::POST, "/auth/github/login").await;

    let (_, body) = send(&app, Method::GET, "/auth/github").await;

    assert_eq!(body["status"], "pending");
    assert_eq!(body["user_code"], "WDJB-MJHT");
}

#[tokio::test]
async fn status_shows_the_login_but_never_a_token() {
    let (status, body) = send(&app(connected()), Method::GET, "/auth/github").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "connected");
    assert_eq!(body["login"], login().0);
    let text = body.to_string();
    assert!(!text.contains("access-secret"));
    assert!(!text.contains("refresh-secret"));
}

#[tokio::test]
async fn status_reports_when_a_new_login_is_required() {
    let state = AuthState::ReauthenticationRequired { login: login() };

    let (_, body) = send(&app(state), Method::GET, "/auth/github").await;

    assert_eq!(body["status"], "reauthentication_required");
    assert_eq!(body["login"], login().0);
}

#[tokio::test]
async fn disconnecting_forgets_the_account() {
    let app = app(connected());

    let (status, _) = send(&app, Method::DELETE, "/auth/github").await;
    let (_, body) = send(&app, Method::GET, "/auth/github").await;

    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(body["status"], "disconnected");
}

#[tokio::test]
async fn an_internal_failure_hides_its_details() {
    let app = app_with(AuthState::Disconnected, true);

    let (status, body) = send(&app, Method::GET, "/auth/github").await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["code"], "internal_error");
    assert!(!body.to_string().contains("password"));
}
