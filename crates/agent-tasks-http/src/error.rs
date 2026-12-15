use agent_tasks::domain::{InvalidName, OutputTooLarge};
use agent_tasks::ports::TaskError;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use platform::problem::problem;

pub enum ApiError {
    InvalidRunnerId,
    OutputTooLarge,
    Task(TaskError),
}

impl From<InvalidName> for ApiError {
    fn from(_: InvalidName) -> Self {
        Self::InvalidRunnerId
    }
}

impl From<OutputTooLarge> for ApiError {
    fn from(_: OutputTooLarge) -> Self {
        Self::OutputTooLarge
    }
}

impl From<TaskError> for ApiError {
    fn from(error: TaskError) -> Self {
        Self::Task(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            Self::InvalidRunnerId => problem(StatusCode::BAD_REQUEST, "invalid_runner_id"),
            Self::OutputTooLarge | Self::Task(TaskError::OutputTooLarge) => {
                problem(StatusCode::PAYLOAD_TOO_LARGE, "output_too_large")
            }
            Self::Task(TaskError::LeaseLost) => problem(StatusCode::CONFLICT, "lease_lost"),
            Self::Task(TaskError::DeadlinePassed) => {
                problem(StatusCode::BAD_REQUEST, "deadline_passed")
            }
            Self::Task(TaskError::Unexpected(error)) => {
                tracing::error!(?error, "runner request failed");
                problem(StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
            }
        }
    }
}
