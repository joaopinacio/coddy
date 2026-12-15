use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use platform::problem::problem;
use pull_requests::domain::PullRequestError;

pub enum ApiError {
    InvalidQuery,
    InvalidRepository,
    InvalidCursor,
    InvalidLimit,
    PullRequests(PullRequestError),
}

impl From<PullRequestError> for ApiError {
    fn from(error: PullRequestError) -> Self {
        Self::PullRequests(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::InvalidQuery => problem(StatusCode::BAD_REQUEST, "invalid_query"),
            Self::InvalidRepository => problem(StatusCode::BAD_REQUEST, "invalid_repository"),
            Self::InvalidCursor => problem(StatusCode::BAD_REQUEST, "invalid_cursor"),
            Self::InvalidLimit => problem(StatusCode::BAD_REQUEST, "invalid_limit"),
            Self::PullRequests(PullRequestError::RepositoryGone) => {
                problem(StatusCode::NOT_FOUND, "repository_not_found")
            }
            Self::PullRequests(error) => {
                tracing::error!(%error, "reading pull requests failed");
                problem(StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
            }
        }
    }
}
