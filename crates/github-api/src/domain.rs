use std::fmt;

use serde::de::DeserializeOwned;
use time::{Duration, OffsetDateTime};

#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Etag(String);

impl Etag {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource(String);

impl Resource {
    pub fn path(path: impl Into<String>) -> Self {
        Self(path.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RateLimit {
    pub remaining: Option<u32>,
    pub reset_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone)]
pub struct Response {
    pub body: Vec<u8>,
    pub etag: Option<Etag>,
    pub next: Option<Resource>,
    pub rate_limit: RateLimit,
    pub poll_interval: Option<Duration>,
}

impl Response {
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, GithubError> {
        serde_json::from_slice(&self.body)
            .map_err(|error| GithubError::Unexpected(anyhow::Error::new(error)))
    }
}

#[derive(Debug, Clone)]
pub enum Fetched {
    Modified(Response),
    NotModified {
        rate_limit: RateLimit,
        poll_interval: Option<Duration>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitKind {
    Primary,
    Secondary,
}

#[derive(Debug, thiserror::Error)]
pub enum GithubError {
    #[error("github is not connected")]
    NotConnected,
    #[error("github authorization was revoked or expired, sign in again")]
    ReauthenticationRequired,
    #[error("github rejected the access token")]
    Unauthorized,
    #[error("github refused the request")]
    Forbidden,
    #[error("github resource not found")]
    NotFound,
    #[error("github rate limit exceeded ({kind:?})")]
    RateLimited {
        kind: LimitKind,
        retry_after: Option<Duration>,
        reset_at: Option<OffsetDateTime>,
    },
    #[error("github answered status {0}")]
    Status(u16),
    #[error("github is unreachable")]
    Transport(#[source] anyhow::Error),
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}
