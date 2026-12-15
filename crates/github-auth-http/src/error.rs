use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use github_auth::domain::AuthError;
use platform::problem::problem;

pub struct ApiError(AuthError);

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        Self(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self.0 {
            AuthError::NotConnected => problem(StatusCode::NOT_FOUND, "github_not_connected"),
            AuthError::LoginNotPending => problem(StatusCode::CONFLICT, "login_not_pending"),
            AuthError::ReauthenticationRequired => {
                problem(StatusCode::CONFLICT, "reauthentication_required")
            }
            AuthError::Unavailable(error) => {
                tracing::warn!(?error, "github is unavailable");
                problem(StatusCode::SERVICE_UNAVAILABLE, "github_unavailable")
            }
            AuthError::Unexpected(error) => {
                tracing::error!(?error, "request failed");
                problem(StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
            }
        }
    }
}
