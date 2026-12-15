use axum::http::{Method, StatusCode};
use sqlx::PgPool;

use crate::support::{send, test_app};

#[sqlx::test(migrations = "../../migrations")]
async fn health_endpoint_reports_up_without_a_token(pool: PgPool) {
    let app = test_app(pool).await;

    let (status, body) = send(&app.router, Method::GET, "/health", None).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "up");
}
