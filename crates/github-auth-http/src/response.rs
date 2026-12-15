use github_auth::domain::Status;
use serde::Serialize;
use time::OffsetDateTime;

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum StatusResponse {
    Disconnected,
    Pending {
        user_code: String,
        verification_uri: String,
        #[serde(with = "time::serde::rfc3339")]
        expires_at: OffsetDateTime,
    },
    Connected {
        login: String,
    },
    ReauthenticationRequired {
        login: String,
    },
}

impl From<Status> for StatusResponse {
    fn from(status: Status) -> Self {
        match status {
            Status::Disconnected => Self::Disconnected,
            Status::Pending {
                user_code,
                verification_uri,
                expires_at,
            } => Self::Pending {
                user_code,
                verification_uri,
                expires_at,
            },
            Status::Connected { login } => Self::Connected { login: login.0 },
            Status::ReauthenticationRequired { login } => {
                Self::ReauthenticationRequired { login: login.0 }
            }
        }
    }
}
