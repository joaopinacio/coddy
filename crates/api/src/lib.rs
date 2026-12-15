pub mod config;
pub mod server;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use github_api::domain::{GithubError, Token};
use github_api::ports::TokenSource;
use github_api_github::GithubClient;
use github_auth::domain::AuthError;
use github_auth::ports::Clock;
use github_auth::service::GithubAuthService;
use github_auth_github::{GithubOAuthClient, GithubUrls};
use github_auth_postgres::PgAuthStateStore;
use health::service::HealthService;
use health_postgres::PgDatabaseProbe;
use jobs::domain::{DedupKey, JobKind, NewJob};
use jobs::ports::{JobQueue, QueueError};
use jobs_postgres::PgJobQueue;
use platform::auth::{ApiToken, require_bearer};
use platform::secrets::{SecretBox, SecretKey};
use repositories::clone_task::{CLONE_JOB_KIND, CloneTask};
use repositories::domain::RepositoryError;
use repositories::ports::CloneScheduler;
use repositories::service::RepositoryService;
use repositories_github::GithubRepositoryClient;
use repositories_postgres::PgRepositoryStore;
use sqlx::PgPool;
use time::OffsetDateTime;

const GITHUB_TIMEOUT: Duration = Duration::from_secs(15);

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }
}

impl jobs::ports::Clock for SystemClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }
}

impl repositories::ports::Clock for SystemClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }
}

pub type GithubAuth = GithubAuthService<GithubOAuthClient, PgAuthStateStore, SystemClock>;

pub struct AuthTokens(Arc<GithubAuth>);

impl TokenSource for AuthTokens {
    async fn token(&self) -> Result<Token, GithubError> {
        match self.0.access_token().await {
            Ok(token) => Ok(Token::new(token.expose().to_owned())),
            Err(AuthError::NotConnected) => Err(GithubError::NotConnected),
            Err(AuthError::ReauthenticationRequired) => Err(GithubError::ReauthenticationRequired),
            Err(AuthError::Unavailable(source)) => Err(GithubError::Transport(source)),
            Err(error) => Err(GithubError::Unexpected(error.into())),
        }
    }
}

pub struct CloneJobs<Q>(Arc<Q>);

impl<Q: JobQueue> CloneScheduler for CloneJobs<Q> {
    async fn schedule(&self, task: &CloneTask, now: OffsetDateTime) -> Result<(), RepositoryError> {
        let job = NewJob::new(
            JobKind::new(CLONE_JOB_KIND),
            DedupKey::new(task.dedup_key()),
            task.payload(),
        );
        self.0
            .enqueue(job, now)
            .await
            .map(|_| ())
            .map_err(|error| match error {
                QueueError::LeaseLost => {
                    RepositoryError::Unexpected(anyhow::anyhow!("enqueue lost a lease"))
                }
                QueueError::Unexpected(source) => RepositoryError::Unexpected(source),
            })
    }
}

pub fn github_client(
    github: Arc<GithubAuth>,
    api_url: String,
) -> anyhow::Result<GithubClient<AuthTokens>> {
    GithubClient::new(api_url, AuthTokens(github), GITHUB_TIMEOUT)
}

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
    github_api_url: String,
    api_token: ApiToken,
    timeout: Duration,
) -> anyhow::Result<Router> {
    let client = github_client(github.clone(), github_api_url)?;
    let queue = Arc::new(PgJobQueue::new(pool.clone()));
    let health = Arc::new(HealthService::new(PgDatabaseProbe::new(pool.clone())));
    let repositories = Arc::new(RepositoryService::new(
        GithubRepositoryClient::new(client),
        PgRepositoryStore::new(pool),
        CloneJobs(queue),
        SystemClock,
    ));
    let protected = require_bearer(
        github_auth_http::router(github).merge(repositories_http::router(repositories)),
        api_token,
    );
    Ok(platform::http::with_layers(
        health_http::router(health).merge(protected),
        timeout,
    ))
}

pub async fn poll_github_login(github: Arc<GithubAuth>) {
    loop {
        let wait = github.advance_login().await;
        tokio::time::sleep(wait.unsigned_abs()).await;
    }
}
