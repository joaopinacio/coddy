use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use platform::problem::problem;
use repositories::domain::{InvalidRepositoryName, RepositoryError};

pub enum ApiError {
    InvalidName,
    Repository(RepositoryError),
}

impl From<InvalidRepositoryName> for ApiError {
    fn from(_: InvalidRepositoryName) -> Self {
        Self::InvalidName
    }
}

impl From<RepositoryError> for ApiError {
    fn from(error: RepositoryError) -> Self {
        Self::Repository(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::InvalidName => problem(StatusCode::BAD_REQUEST, "invalid_repository"),
            Self::Repository(error) => match error {
                RepositoryError::NotConnected => {
                    problem(StatusCode::NOT_FOUND, "github_not_connected")
                }
                RepositoryError::ReauthenticationRequired => {
                    problem(StatusCode::CONFLICT, "reauthentication_required")
                }
                RepositoryError::NotFound => problem(StatusCode::NOT_FOUND, "repository_not_found"),
                RepositoryError::Unavailable(error) => {
                    tracing::warn!(?error, "github is unavailable");
                    problem(StatusCode::SERVICE_UNAVAILABLE, "github_unavailable")
                }
                RepositoryError::Unexpected(error) => {
                    tracing::error!(?error, "request failed");
                    problem(StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
                }
            },
        }
    }
}
