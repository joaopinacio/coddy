use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use github_auth::domain::{
    AccessToken, AuthError, AuthState, DeviceAuthorization, DeviceCode, GithubLogin, PendingLogin,
    PollOutcome, RefreshError, RefreshToken, Session, TokenGrant,
};
use github_auth::ports::{AuthStateStore, Clock, GithubOAuth};
use github_auth::service::GithubAuthService;
use time::{Duration, OffsetDateTime};

pub fn start() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::days(20_000)
}

pub fn grant(access: &str, refresh: &str) -> TokenGrant {
    TokenGrant {
        access_token: AccessToken::new(access.to_owned()),
        refresh_token: RefreshToken::new(refresh.to_owned()),
        expires_in: Duration::hours(8),
        refresh_expires_in: Duration::days(180),
    }
}

pub fn device_authorization() -> DeviceAuthorization {
    DeviceAuthorization {
        device_code: DeviceCode::new("device-secret".to_owned()),
        user_code: "ABCD-1234".to_owned(),
        verification_uri: "https://github.com/login/device".to_owned(),
        expires_in: Duration::minutes(15),
        interval: Duration::seconds(5),
    }
}

pub fn login() -> GithubLogin {
    GithubLogin("octocat".to_owned())
}

pub fn session(access_expires_in: Duration, refresh_expires_in: Duration) -> Session {
    Session {
        login: login(),
        access_token: AccessToken::new("access-1".to_owned()),
        access_expires_at: start() + access_expires_in,
        refresh_token: RefreshToken::new("refresh-1".to_owned()),
        refresh_expires_at: start() + refresh_expires_in,
    }
}

pub fn pending(expires_in: Duration) -> PendingLogin {
    let authorization = device_authorization();
    PendingLogin {
        device_code: authorization.device_code,
        user_code: authorization.user_code,
        verification_uri: authorization.verification_uri,
        expires_at: start() + expires_in,
        interval: authorization.interval,
    }
}

#[derive(Default)]
struct OAuthScript {
    polls: VecDeque<Result<PollOutcome, AuthError>>,
    refreshes: VecDeque<Result<TokenGrant, RefreshError>>,
}

#[derive(Clone, Default)]
pub struct FakeOAuth {
    script: Arc<Mutex<OAuthScript>>,
    refresh_calls: Arc<AtomicUsize>,
}

impl FakeOAuth {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_poll(self, outcome: PollOutcome) -> Self {
        self.script
            .lock()
            .expect("script lock")
            .polls
            .push_back(Ok(outcome));
        self
    }

    pub fn with_poll_error(self, error: AuthError) -> Self {
        self.script
            .lock()
            .expect("script lock")
            .polls
            .push_back(Err(error));
        self
    }

    pub fn with_refresh(self, outcome: Result<TokenGrant, RefreshError>) -> Self {
        self.script
            .lock()
            .expect("script lock")
            .refreshes
            .push_back(outcome);
        self
    }

    pub fn refresh_calls(&self) -> usize {
        self.refresh_calls.load(Ordering::SeqCst)
    }
}

impl GithubOAuth for FakeOAuth {
    async fn request_device_code(&self, _scope: &str) -> Result<DeviceAuthorization, AuthError> {
        Ok(device_authorization())
    }

    async fn poll_device_code(&self, _device_code: &DeviceCode) -> Result<PollOutcome, AuthError> {
        let next = self.script.lock().expect("script lock").polls.pop_front();
        next.unwrap_or(Ok(PollOutcome::Pending))
    }

    async fn refresh(&self, _refresh_token: &RefreshToken) -> Result<TokenGrant, RefreshError> {
        self.refresh_calls.fetch_add(1, Ordering::SeqCst);
        for _ in 0..3 {
            tokio::task::yield_now().await;
        }
        let next = self
            .script
            .lock()
            .expect("script lock")
            .refreshes
            .pop_front();
        next.unwrap_or(Err(RefreshError::Revoked))
    }

    async fn fetch_login(&self, _access_token: &AccessToken) -> Result<GithubLogin, AuthError> {
        Ok(login())
    }
}

#[derive(Clone)]
pub struct InMemoryStore(Arc<Mutex<AuthState>>);

impl InMemoryStore {
    pub fn holding(state: AuthState) -> Self {
        Self(Arc::new(Mutex::new(state)))
    }

    pub fn state(&self) -> AuthState {
        self.0.lock().expect("store lock").clone()
    }
}

impl AuthStateStore for InMemoryStore {
    async fn load(&self) -> Result<AuthState, AuthError> {
        Ok(self.state())
    }

    async fn save(&self, state: &AuthState) -> Result<(), AuthError> {
        *self.0.lock().expect("store lock") = state.clone();
        Ok(())
    }
}

#[derive(Clone)]
pub struct FixedClock(Arc<Mutex<OffsetDateTime>>);

impl FixedClock {
    pub fn at(now: OffsetDateTime) -> Self {
        Self(Arc::new(Mutex::new(now)))
    }
}

impl Clock for FixedClock {
    fn now(&self) -> OffsetDateTime {
        *self.0.lock().expect("clock lock")
    }
}

pub type Service = GithubAuthService<FakeOAuth, InMemoryStore, FixedClock>;

pub struct Harness {
    pub oauth: FakeOAuth,
    pub store: InMemoryStore,
    pub service: Service,
}

pub fn harness(oauth: FakeOAuth, state: AuthState) -> Harness {
    let store = InMemoryStore::holding(state);
    let clock = FixedClock::at(start());
    Harness {
        oauth: oauth.clone(),
        store: store.clone(),
        service: GithubAuthService::new(oauth, store, clock),
    }
}
