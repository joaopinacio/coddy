use github_auth::domain::{AuthError, AuthState, LoginProgress, PollOutcome, Status};
use time::Duration;

use crate::support::{FakeOAuth, grant, harness, login, pending, start};

#[tokio::test]
async fn start_login_stores_a_pending_login_and_shows_the_user_code() {
    let h = harness(FakeOAuth::new(), AuthState::Disconnected);

    let status = h.service.start_login("repo").await.unwrap();

    assert_eq!(
        status,
        Status::Pending {
            user_code: "ABCD-1234".to_owned(),
            verification_uri: "https://github.com/login/device".to_owned(),
            expires_at: start() + Duration::minutes(15),
        }
    );
    assert!(matches!(h.store.state(), AuthState::Pending(_)));
}

#[tokio::test]
async fn polling_without_a_pending_login_is_an_error() {
    let h = harness(FakeOAuth::new(), AuthState::Disconnected);

    let result = h.service.poll_login().await;

    assert!(matches!(result, Err(AuthError::LoginNotPending)));
}

#[tokio::test]
async fn polling_keeps_waiting_while_the_user_has_not_authorized() {
    let h = harness(
        FakeOAuth::new().with_poll(PollOutcome::Pending),
        AuthState::Pending(pending(Duration::minutes(15))),
    );

    let progress = h.service.poll_login().await.unwrap();

    assert_eq!(
        progress,
        LoginProgress::Pending {
            next_poll_in: Duration::seconds(5)
        }
    );
    assert!(matches!(h.store.state(), AuthState::Pending(_)));
}

#[tokio::test]
async fn slow_down_widens_the_polling_interval() {
    let h = harness(
        FakeOAuth::new().with_poll(PollOutcome::SlowDown),
        AuthState::Pending(pending(Duration::minutes(15))),
    );

    let progress = h.service.poll_login().await.unwrap();

    assert_eq!(
        progress,
        LoginProgress::Pending {
            next_poll_in: Duration::seconds(10)
        }
    );
    let AuthState::Pending(stored) = h.store.state() else {
        panic!("login should still be pending");
    };
    assert_eq!(stored.interval, Duration::seconds(10));
}

#[tokio::test]
async fn authorization_connects_the_account_and_stores_the_session() {
    let h = harness(
        FakeOAuth::new().with_poll(PollOutcome::Authorized(grant("access-1", "refresh-1"))),
        AuthState::Pending(pending(Duration::minutes(15))),
    );

    let progress = h.service.poll_login().await.unwrap();

    assert_eq!(progress, LoginProgress::Connected(login()));
    assert_eq!(
        h.service.status().await.unwrap(),
        Status::Connected { login: login() }
    );
    let AuthState::Connected(session) = h.store.state() else {
        panic!("account should be connected");
    };
    assert_eq!(session.access_token.expose(), "access-1");
    assert_eq!(session.refresh_token.expose(), "refresh-1");
    assert_eq!(session.access_expires_at, start() + Duration::hours(8));
    assert_eq!(session.refresh_expires_at, start() + Duration::days(180));
}

#[tokio::test]
async fn denied_authorization_clears_the_pending_login() {
    let h = harness(
        FakeOAuth::new().with_poll(PollOutcome::Denied),
        AuthState::Pending(pending(Duration::minutes(15))),
    );

    let progress = h.service.poll_login().await.unwrap();

    assert_eq!(progress, LoginProgress::Denied);
    assert_eq!(h.service.status().await.unwrap(), Status::Disconnected);
}

#[tokio::test]
async fn an_expired_device_code_clears_the_pending_login() {
    let h = harness(
        FakeOAuth::new().with_poll(PollOutcome::Expired),
        AuthState::Pending(pending(Duration::minutes(15))),
    );

    let progress = h.service.poll_login().await.unwrap();

    assert_eq!(progress, LoginProgress::Expired);
    assert_eq!(h.service.status().await.unwrap(), Status::Disconnected);
}

#[tokio::test]
async fn a_login_past_its_deadline_expires_without_asking_github() {
    let h = harness(
        FakeOAuth::new().with_poll(PollOutcome::Authorized(grant("late", "late"))),
        AuthState::Pending(pending(Duration::seconds(-1))),
    );

    let progress = h.service.poll_login().await.unwrap();

    assert_eq!(progress, LoginProgress::Expired);
    assert_eq!(h.service.status().await.unwrap(), Status::Disconnected);
}

#[tokio::test]
async fn disconnect_forgets_the_session() {
    let h = harness(
        FakeOAuth::new(),
        AuthState::Connected(crate::support::session(
            Duration::hours(8),
            Duration::days(180),
        )),
    );

    h.service.disconnect().await.unwrap();

    assert_eq!(h.service.status().await.unwrap(), Status::Disconnected);
}

#[tokio::test]
async fn advancing_without_a_pending_login_waits_before_looking_again() {
    let h = harness(FakeOAuth::new(), AuthState::Disconnected);

    let wait = h.service.advance_login().await;

    assert_eq!(wait, Duration::seconds(5));
}

#[tokio::test]
async fn advancing_a_pending_login_waits_the_polling_interval() {
    let h = harness(
        FakeOAuth::new().with_poll(PollOutcome::SlowDown),
        AuthState::Pending(pending(Duration::minutes(15))),
    );

    let wait = h.service.advance_login().await;

    assert_eq!(wait, Duration::seconds(10));
}

#[tokio::test]
async fn advancing_connects_the_account_once_authorized() {
    let h = harness(
        FakeOAuth::new().with_poll(PollOutcome::Authorized(grant("access-1", "refresh-1"))),
        AuthState::Pending(pending(Duration::minutes(15))),
    );

    h.service.advance_login().await;

    assert_eq!(
        h.service.status().await.unwrap(),
        Status::Connected { login: login() }
    );
}

#[tokio::test]
async fn advancing_keeps_the_login_pending_when_github_fails() {
    let h = harness(
        FakeOAuth::new().with_poll_error(AuthError::Unavailable(anyhow::anyhow!("timeout"))),
        AuthState::Pending(pending(Duration::minutes(15))),
    );

    let wait = h.service.advance_login().await;

    assert_eq!(wait, Duration::seconds(5));
    assert!(matches!(h.store.state(), AuthState::Pending(_)));
}
