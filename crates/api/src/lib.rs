pub mod config;
pub mod server;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use health::service::HealthService;
use health_postgres::PgDatabaseProbe;
use sqlx::PgPool;

pub fn app(pool: PgPool, timeout: Duration) -> Router {
    let health = Arc::new(HealthService::new(PgDatabaseProbe::new(pool)));
    platform::http::with_layers(health_http::router(health), timeout)
}
