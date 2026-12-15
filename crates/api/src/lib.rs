pub mod config;
pub mod server;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use github_auth::ports::Clock;
use github_auth::service::GithubAuthService;
use github_auth_github::{GithubOAuthClient, GithubUrls};
use github_auth_postgres::PgAuthStateStore;
use health::service::HealthService;
use health_postgres::PgDatabaseProbe;
use platform::auth::{ApiToken, require_bearer};
use platform::secrets::{SecretBox, SecretKey};
use sqlx::PgPool;
use time::OffsetDateTime;

const GITHUB_TIMEOUT: Duration = Duration::from_secs(15);

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }
}

pub type GithubAuth = GithubAuthService<GithubOAuthClient, PgAuthStateStore, SystemClock>;

pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!("../../migrations").run(pool).await
}

pub fn github_auth(
    pool: PgPool,
    secret_key: &SecretKey,
    client_id: String,
    urls: GithubUrls,
) -> anyhow::Result<Arc<GithubAuth>> {
    let oauth = GithubOAuthClient::new(client_id, urls, GITHUB_TIMEOUT)?;
    let store = PgAuthStateStore::new(pool, SecretBox::new(secret_key));
    Ok(Arc::new(GithubAuthService::new(oauth, store, SystemClock)))
}

pub fn app(
    pool: PgPool,
    github: Arc<GithubAuth>,
    api_token: ApiToken,
    timeout: Duration,
) -> Router {
    let health = Arc::new(HealthService::new(PgDatabaseProbe::new(pool)));
    let protected = require_bearer(github_auth_http::router(github), api_token);
    platform::http::with_layers(health_http::router(health).merge(protected), timeout)
}

pub async fn poll_github_login(github: Arc<GithubAuth>) {
    loop {
        let wait = github.advance_login().await;
        tokio::time::sleep(wait.unsigned_abs()).await;
    }
}
