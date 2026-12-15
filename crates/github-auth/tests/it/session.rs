use github_auth::domain::{AccessToken, AuthError, AuthState, RefreshError, Status};
use time::Duration;

use crate::support::{FakeOAuth, grant, harness, login, session};

fn connected(access_in: Duration, refresh_in: Duration) -> AuthState {
    AuthState::Connected(session(access_in, refresh_in))
}

#[tokio::test]
async fn returns_the_stored_token_while_it_is_fresh() {
    let h = harness(
        FakeOAuth::new(),
        connected(Duration::hours(1), Duration::days(180)),
    );

    let token = h.service.access_token().await.unwrap();

    assert_eq!(token, AccessToken::new("access-1".to_owned()));
    assert_eq!(h.oauth.refresh_calls(), 0);
}

#[tokio::test]
async fn refreshes_a_token_that_is_about_to_expire_and_stores_the_rotated_pair() {
    let h = harness(
        FakeOAuth::new().with_refresh(Ok(grant("access-2", "refresh-2"))),
        connected(Duration::minutes(1), Duration::days(180)),
    );

    let token = h.service.access_token().await.unwrap();

    assert_eq!(token.expose(), "access-2");
    let AuthState::Connected(stored) = h.store.state() else {
        panic!("account should stay connected");
    };
    assert_eq!(stored.access_token.expose(), "access-2");
    assert_eq!(stored.refresh_token.expose(), "refresh-2");
    assert_eq!(stored.login, login());
}

#[tokio::test]
async fn concurrent_callers_share_one_refresh() {
    let h = harness(
        FakeOAuth::new().with_refresh(Ok(grant("access-2", "refresh-2"))),
        connected(Duration::minutes(1), Duration::days(180)),
    );

    let (first, second) = tokio::join!(h.service.access_token(), h.service.access_token());

    assert_eq!(first.unwrap().expose(), "access-2");
    assert_eq!(second.unwrap().expose(), "access-2");
    assert_eq!(h.oauth.refresh_calls(), 1);
}

#[tokio::test]
async fn a_revoked_refresh_token_requires_a_new_login() {
    let h = harness(
        FakeOAuth::new().with_refresh(Err(RefreshError::Revoked)),
        connected(Duration::minutes(1), Duration::days(180)),
    );

    let result = h.service.access_token().await;

    assert!(matches!(result, Err(AuthError::ReauthenticationRequired)));
    assert_eq!(
        h.service.status().await.unwrap(),
        Status::ReauthenticationRequired { login: login() }
    );
}

#[tokio::test]
async fn an_expired_refresh_token_requires_a_new_login_without_asking_github() {
    let h = harness(
        FakeOAuth::new().with_refresh(Ok(grant("never", "never"))),
        connected(Duration::minutes(1), Duration::seconds(-1)),
    );

    let result = h.service.access_token().await;

    assert!(matches!(result, Err(AuthError::ReauthenticationRequired)));
    assert_eq!(h.oauth.refresh_calls(), 0);
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_session_for_a_later_retry() {
    let h = harness(
        FakeOAuth::new().with_refresh(Err(RefreshError::Failed(anyhow::anyhow!("timeout")))),
        connected(Duration::minutes(1), Duration::days(180)),
    );

    let result = h.service.access_token().await;

    assert!(matches!(result, Err(AuthError::Unavailable(_))));
    assert_eq!(
        h.service.status().await.unwrap(),
        Status::Connected { login: login() }
    );
}

#[tokio::test]
async fn once_reauthentication_is_required_no_refresh_is_attempted() {
    let h = harness(
        FakeOAuth::new(),
        AuthState::ReauthenticationRequired { login: login() },
    );

    let result = h.service.access_token().await;

    assert!(matches!(result, Err(AuthError::ReauthenticationRequired)));
    assert_eq!(h.oauth.refresh_calls(), 0);
}

#[tokio::test]
async fn a_disconnected_account_has_no_token() {
    let h = harness(FakeOAuth::new(), AuthState::Disconnected);

    let result = h.service.access_token().await;

    assert!(matches!(result, Err(AuthError::NotConnected)));
}

#[test]
fn secrets_are_redacted_in_debug_output() {
    let token = AccessToken::new("super-secret".to_owned());

    assert!(!format!("{token:?}").contains("super-secret"));
}
