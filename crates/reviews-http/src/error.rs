use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use platform::problem::problem;
use reviews::domain::ReviewError;

pub enum ApiError {
    InvalidQuery,
    InvalidRepository,
    InvalidPull,
    InvalidCursor,
    InvalidLimit,
    InvalidReviewId,
    NotFound,
    Review(ReviewError),
}

impl From<ReviewError> for ApiError {
    fn from(error: ReviewError) -> Self {
        Self::Review(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::InvalidQuery => problem(StatusCode::BAD_REQUEST, "invalid_query"),
            Self::InvalidRepository => problem(StatusCode::BAD_REQUEST, "invalid_repository"),
            Self::InvalidPull => problem(StatusCode::BAD_REQUEST, "invalid_pull"),
            Self::InvalidCursor => problem(StatusCode::BAD_REQUEST, "invalid_cursor"),
            Self::InvalidLimit => problem(StatusCode::BAD_REQUEST, "invalid_limit"),
            Self::InvalidReviewId => problem(StatusCode::BAD_REQUEST, "invalid_review_id"),
            Self::NotFound => problem(StatusCode::NOT_FOUND, "review_not_found"),
            Self::Review(error) => {
                tracing::error!(%error, "reading reviews failed");
                problem(StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
            }
        }
    }
}
