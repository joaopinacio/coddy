use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use github_auth::domain::{
    AccessToken, AuthError, AuthState, DeviceAuthorization, DeviceCode, GithubLogin, PollOutcome,
    RefreshError, RefreshToken, Session, TokenGrant,
};
use github_auth::ports::{AuthStateStore, Clock, GithubOAuth};
use github_auth::service::GithubAuthService;
use time::{Duration, OffsetDateTime};
use tower::ServiceExt;

pub fn now() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::days(20_000)
}

pub fn login() -> GithubLogin {
    GithubLogin("octocat".to_owned())
}

pub fn connected() -> AuthState {
    AuthState::Connected(Session {
        login: login(),
        access_token: AccessToken::new("access-secret".to_owned()),
        access_expires_at: now() + Duration::hours(8),
        refresh_token: RefreshToken::new("refresh-secret".to_owned()),
        refresh_expires_at: now() + Duration::days(180),
    })
}

pub struct FakeOAuth;

impl GithubOAuth for FakeOAuth {
    async fn request_device_code(&self, _scope: &str) -> Result<DeviceAuthorization, AuthError> {
        Ok(DeviceAuthorization {
            device_code: DeviceCode::new("device-secret".to_owned()),
            user_code: "WDJB-MJHT".to_owned(),
            verification_uri: "https://github.com/login/device".to_owned(),
            expires_in: Duration::minutes(15),
            interval: Duration::seconds(5),
        })
    }

    async fn poll_device_code(&self, _code: &DeviceCode) -> Result<PollOutcome, AuthError> {
        Ok(PollOutcome::Pending)
    }

    async fn refresh(&self, _token: &RefreshToken) -> Result<TokenGrant, RefreshError> {
        Err(RefreshError::Revoked)
    }

    async fn fetch_login(&self, _token: &AccessToken) -> Result<GithubLogin, AuthError> {
        Ok(login())
    }
}

pub struct MemoryStore {
    state: Arc<Mutex<AuthState>>,
    failing: bool,
}

impl AuthStateStore for MemoryStore {
    async fn load(&self) -> Result<AuthState, AuthError> {
        if self.failing {
            return Err(AuthError::Unexpected(anyhow::anyhow!(
                "connection string postgres://user:password@host leaked"
            )));
        }
        Ok(self.state.lock().expect("state lock").clone())
    }

    async fn save(&self, state: &AuthState) -> Result<(), AuthError> {
        *self.state.lock().expect("state lock") = state.clone();
        Ok(())
    }
}

#[derive(Clone)]
pub struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> OffsetDateTime {
        now()
    }
}

pub fn app_with(state: AuthState, failing: bool) -> Router {
    let store = MemoryStore {
        state: Arc::new(Mutex::new(state)),
        failing,
    };
    github_auth_http::router(Arc::new(GithubAuthService::new(
        FakeOAuth, store, FixedClock,
    )))
}

pub fn app(state: AuthState) -> Router {
    app_with(state, false)
}

pub async fn send(app: &Router, method: Method, uri: &str) -> (StatusCode, serde_json::Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .expect("request builds");
    let response = app.clone().oneshot(request).await.expect("router answers");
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
