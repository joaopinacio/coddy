use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

#[derive(Serialize)]
struct Problem {
    code: &'static str,
}

pub fn problem(status: StatusCode, code: &'static str) -> Response {
    (status, Json(Problem { code })).into_response()
}
