use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use health::domain::Health;
use health::ports::DatabaseProbe;
use health::service::HealthService;
use serde::Serialize;

pub fn router<D: DatabaseProbe>(service: Arc<HealthService<D>>) -> Router {
    Router::new()
        .route("/health", get(show::<D>))
        .with_state(service)
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

async fn show<D: DatabaseProbe>(
    State(service): State<Arc<HealthService<D>>>,
) -> (StatusCode, Json<HealthResponse>) {
    match service.check().await {
        Health::Up => (StatusCode::OK, Json(HealthResponse { status: "up" })),
        Health::Degraded => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(HealthResponse { status: "degraded" }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use health::domain::HealthError;
    use health::ports::DatabaseProbe;
    use health::service::HealthService;
    use tower::ServiceExt;

    use super::router;

    struct Reachable;
    struct Unreachable;

    impl DatabaseProbe for Reachable {
        async fn ping(&self) -> Result<(), HealthError> {
            Ok(())
        }
    }

    impl DatabaseProbe for Unreachable {
        async fn ping(&self) -> Result<(), HealthError> {
            Err(HealthError::Unexpected(
                std::io::Error::other("connection refused").into(),
            ))
        }
    }

    async fn get_health<D: DatabaseProbe>(probe: D) -> (StatusCode, serde_json::Value) {
        let app = router(Arc::new(HealthService::new(probe)));
        let request = Request::get("/health").body(Body::empty()).unwrap();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn answers_200_when_the_database_is_up() {
        let (status, body) = get_health(Reachable).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "up");
    }

    #[tokio::test]
    async fn answers_503_when_the_database_is_down() {
        let (status, body) = get_health(Unreachable).await;

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["status"], "degraded");
    }
}
