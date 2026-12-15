use time::Duration;
use tokio::sync::Mutex;

use crate::domain::{
    AccessToken, AuthError, AuthState, LoginProgress, PendingLogin, PollOutcome, RefreshError,
    Session, Status, TokenGrant,
};
use crate::ports::{AuthStateStore, Clock, GithubOAuth};

const REFRESH_MARGIN: Duration = Duration::minutes(5);
const IDLE_WAIT: Duration = Duration::seconds(5);
const SLOW_DOWN_STEP: Duration = Duration::seconds(5);

pub struct GithubAuthService<O, S, C> {
    oauth: O,
    store: S,
    clock: C,
    refresh_gate: Mutex<()>,
}

impl<O: GithubOAuth, S: AuthStateStore, C: Clock> GithubAuthService<O, S, C> {
    pub fn new(oauth: O, store: S, clock: C) -> Self {
        Self {
            oauth,
            store,
            clock,
            refresh_gate: Mutex::new(()),
        }
    }

    pub async fn status(&self) -> Result<Status, AuthError> {
        Ok(match self.store.load().await? {
            AuthState::Disconnected => Status::Disconnected,
            AuthState::Pending(pending) => Status::Pending {
                user_code: pending.user_code,
                verification_uri: pending.verification_uri,
                expires_at: pending.expires_at,
            },
            AuthState::Connected(session) => Status::Connected {
                login: session.login,
            },
            AuthState::ReauthenticationRequired { login } => {
                Status::ReauthenticationRequired { login }
            }
        })
    }

    pub async fn start_login(&self, scope: &str) -> Result<Status, AuthError> {
        let authorization = self.oauth.request_device_code(scope).await?;
        let pending = PendingLogin {
            device_code: authorization.device_code,
            user_code: authorization.user_code,
            verification_uri: authorization.verification_uri,
            expires_at: self.clock.now() + authorization.expires_in,
            interval: authorization.interval,
        };
        self.store.save(&AuthState::Pending(pending)).await?;
        self.status().await
    }

    pub async fn poll_login(&self) -> Result<LoginProgress, AuthError> {
        let AuthState::Pending(pending) = self.store.load().await? else {
            return Err(AuthError::LoginNotPending);
        };
        if self.clock.now() >= pending.expires_at {
            self.store.save(&AuthState::Disconnected).await?;
            return Ok(LoginProgress::Expired);
        }
        match self.oauth.poll_device_code(&pending.device_code).await? {
            PollOutcome::Pending => Ok(LoginProgress::Pending {
                next_poll_in: pending.interval,
            }),
            PollOutcome::SlowDown => {
                let interval = pending.interval + SLOW_DOWN_STEP;
                self.store
                    .save(&AuthState::Pending(PendingLogin {
                        interval,
                        ..pending
                    }))
                    .await?;
                Ok(LoginProgress::Pending {
                    next_poll_in: interval,
                })
            }
            PollOutcome::Authorized(grant) => {
                let login = self.oauth.fetch_login(&grant.access_token).await?;
                let session = self.session_from(login.clone(), grant);
                self.store.save(&AuthState::Connected(session)).await?;
                Ok(LoginProgress::Connected(login))
            }
            PollOutcome::Denied => {
                self.store.save(&AuthState::Disconnected).await?;
                Ok(LoginProgress::Denied)
            }
            PollOutcome::Expired => {
                self.store.save(&AuthState::Disconnected).await?;
                Ok(LoginProgress::Expired)
            }
        }
    }

    pub async fn advance_login(&self) -> Duration {
        match self.poll_login().await {
            Ok(LoginProgress::Pending { next_poll_in }) => next_poll_in,
            Ok(_) | Err(AuthError::LoginNotPending) => IDLE_WAIT,
            Err(error) => {
                tracing::warn!(?error, "github login poll failed");
                IDLE_WAIT
            }
        }
    }

    pub async fn access_token(&self) -> Result<AccessToken, AuthError> {
        if let Some(token) = self.fresh_token().await? {
            return Ok(token);
        }
        let _gate = self.refresh_gate.lock().await;
        if let Some(token) = self.fresh_token().await? {
            return Ok(token);
        }
        let session = match self.store.load().await? {
            AuthState::Connected(session) => session,
            AuthState::ReauthenticationRequired { .. } => {
                return Err(AuthError::ReauthenticationRequired);
            }
            AuthState::Disconnected | AuthState::Pending(_) => return Err(AuthError::NotConnected),
        };
        if self.clock.now() >= session.refresh_expires_at {
            return self.require_reauthentication(session).await;
        }
        match self.oauth.refresh(&session.refresh_token).await {
            Ok(grant) => {
                let renewed = self.session_from(session.login, grant);
                let token = renewed.access_token.clone();
                self.store.save(&AuthState::Connected(renewed)).await?;
                Ok(token)
            }
            Err(RefreshError::Revoked) => self.require_reauthentication(session).await,
            Err(RefreshError::Failed(source)) => Err(AuthError::Unavailable(source)),
        }
    }

    pub async fn disconnect(&self) -> Result<(), AuthError> {
        self.store.save(&AuthState::Disconnected).await
    }

    async fn fresh_token(&self) -> Result<Option<AccessToken>, AuthError> {
        match self.store.load().await? {
            AuthState::Connected(session)
                if session.access_expires_at - REFRESH_MARGIN > self.clock.now() =>
            {
                Ok(Some(session.access_token))
            }
            AuthState::Connected(_) => Ok(None),
            AuthState::ReauthenticationRequired { .. } => Err(AuthError::ReauthenticationRequired),
            AuthState::Disconnected | AuthState::Pending(_) => Err(AuthError::NotConnected),
        }
    }

    async fn require_reauthentication(&self, session: Session) -> Result<AccessToken, AuthError> {
        self.store
            .save(&AuthState::ReauthenticationRequired {
                login: session.login,
            })
            .await?;
        Err(AuthError::ReauthenticationRequired)
    }

    fn session_from(&self, login: crate::domain::GithubLogin, grant: TokenGrant) -> Session {
        let now = self.clock.now();
        Session {
            login,
            access_token: grant.access_token,
            access_expires_at: now + grant.expires_in,
            refresh_token: grant.refresh_token,
            refresh_expires_at: now + grant.refresh_expires_in,
        }
    }
}
