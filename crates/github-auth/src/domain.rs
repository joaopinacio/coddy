use std::fmt;

use time::{Duration, OffsetDateTime};

macro_rules! secret {
    ($name:ident) => {
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: String) -> Self {
                Self(value)
            }

            pub fn expose(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(<redacted>)"))
            }
        }
    };
}

secret!(AccessToken);
secret!(RefreshToken);
secret!(DeviceCode);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubLogin(pub String);

#[derive(Debug, Clone)]
pub struct DeviceAuthorization {
    pub device_code: DeviceCode,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: Duration,
    pub interval: Duration,
}

#[derive(Debug, Clone)]
pub struct TokenGrant {
    pub access_token: AccessToken,
    pub refresh_token: RefreshToken,
    pub expires_in: Duration,
    pub refresh_expires_in: Duration,
}

#[derive(Debug)]
pub enum PollOutcome {
    Pending,
    SlowDown,
    Authorized(TokenGrant),
    Denied,
    Expired,
}

#[derive(Debug, Clone)]
pub struct PendingLogin {
    pub device_code: DeviceCode,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_at: OffsetDateTime,
    pub interval: Duration,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub login: GithubLogin,
    pub access_token: AccessToken,
    pub access_expires_at: OffsetDateTime,
    pub refresh_token: RefreshToken,
    pub refresh_expires_at: OffsetDateTime,
}

#[derive(Debug, Clone)]
pub enum AuthState {
    Disconnected,
    Pending(PendingLogin),
    Connected(Session),
    ReauthenticationRequired { login: GithubLogin },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Disconnected,
    Pending {
        user_code: String,
        verification_uri: String,
        expires_at: OffsetDateTime,
    },
    Connected {
        login: GithubLogin,
    },
    ReauthenticationRequired {
        login: GithubLogin,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginProgress {
    Pending { next_poll_in: Duration },
    Connected(GithubLogin),
    Denied,
    Expired,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("github is not connected")]
    NotConnected,
    #[error("no login is waiting for authorization")]
    LoginNotPending,
    #[error("github authorization was revoked or expired, sign in again")]
    ReauthenticationRequired,
    #[error("github is unavailable")]
    Unavailable(#[source] anyhow::Error),
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum RefreshError {
    #[error("refresh token was revoked or expired")]
    Revoked,
    #[error("refresh failed")]
    Failed(#[source] anyhow::Error),
}
