use github_auth::domain::{
    AccessToken, AuthState, DeviceCode, GithubLogin, PendingLogin, RefreshToken, Session,
};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StoredState {
    Pending {
        device_code: String,
        user_code: String,
        verification_uri: String,
        #[serde(with = "time::serde::rfc3339")]
        expires_at: OffsetDateTime,
        interval_seconds: i64,
    },
    Connected {
        login: String,
        access_token: String,
        #[serde(with = "time::serde::rfc3339")]
        access_expires_at: OffsetDateTime,
        refresh_token: String,
        #[serde(with = "time::serde::rfc3339")]
        refresh_expires_at: OffsetDateTime,
    },
    ReauthenticationRequired {
        login: String,
    },
}

impl StoredState {
    pub fn from_state(state: &AuthState) -> Option<Self> {
        match state {
            AuthState::Disconnected => None,
            AuthState::Pending(pending) => Some(Self::Pending {
                device_code: pending.device_code.expose().to_owned(),
                user_code: pending.user_code.clone(),
                verification_uri: pending.verification_uri.clone(),
                expires_at: pending.expires_at,
                interval_seconds: pending.interval.whole_seconds(),
            }),
            AuthState::Connected(session) => Some(Self::Connected {
                login: session.login.0.clone(),
                access_token: session.access_token.expose().to_owned(),
                access_expires_at: session.access_expires_at,
                refresh_token: session.refresh_token.expose().to_owned(),
                refresh_expires_at: session.refresh_expires_at,
            }),
            AuthState::ReauthenticationRequired { login } => Some(Self::ReauthenticationRequired {
                login: login.0.clone(),
            }),
        }
    }
}

impl TryFrom<StoredState> for AuthState {
    type Error = anyhow::Error;

    fn try_from(stored: StoredState) -> anyhow::Result<Self> {
        Ok(match stored {
            StoredState::Pending {
                device_code,
                user_code,
                verification_uri,
                expires_at,
                interval_seconds,
            } => Self::Pending(PendingLogin {
                device_code: DeviceCode::new(device_code),
                user_code,
                verification_uri,
                expires_at,
                interval: Duration::seconds(interval_seconds),
            }),
            StoredState::Connected {
                login,
                access_token,
                access_expires_at,
                refresh_token,
                refresh_expires_at,
            } => Self::Connected(Session {
                login: GithubLogin(login),
                access_token: AccessToken::new(access_token),
                access_expires_at,
                refresh_token: RefreshToken::new(refresh_token),
                refresh_expires_at,
            }),
            StoredState::ReauthenticationRequired { login } => Self::ReauthenticationRequired {
                login: GithubLogin(login),
            },
        })
    }
}
