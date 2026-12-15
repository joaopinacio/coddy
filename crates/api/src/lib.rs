pub mod clone_job;
pub mod config;
pub mod heads;
pub mod pipeline;
pub mod polling;
pub mod server;

pub use pipeline::{
    ProviderOutputParser, ReviewCache, ReviewJob, ReviewJobLiveness, ReviewSnapshots, ReviewTasks,
    run_review_reconciler,
};
pub use polling::{MonitoredRepos, PollJob, PollJobs, ReviewJobs, run_poll_scheduler};

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use agent_tasks::service::TaskService;
use agent_tasks_postgres::PgTaskStore;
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
use jobs::handler::JobRegistry;
use jobs::ports::{JobQueue, QueueError};
use jobs::retry::Backoff;
use jobs::worker::{Worker, WorkerConfig};
use jobs_postgres::PgJobQueue;
use platform::auth::{ApiToken, require_bearer};
use platform::secrets::{SecretBox, SecretKey};
use pull_requests::planner::PollPlanner;
use pull_requests::poll::PollService;
use pull_requests::queries::PullRequestQueries;
use pull_requests::tasks::{POLL_JOB_KIND, REVIEW_JOB_KIND};
use pull_requests_github::GithubPullRequestClient;
use pull_requests_postgres::PgPullRequestStore;
use repo_cache::domain::{AccessToken, RepoKey, TokenError};
use repo_cache::ports::{RepoCache, TokenSource as CacheTokenSource};
use repo_cache_git::{GitCacheConfig, GitRepoCache};
use repositories::clone_task::{CLONE_JOB_KIND, CloneTask};
use repositories::domain::RepositoryError;
use repositories::ports::CloneScheduler;
use repositories::service::RepositoryService;
use repositories_github::GithubRepositoryClient;
use repositories_postgres::PgRepositoryStore;
use reviews::reconcile::{Collaborators, ReviewReconciler};
use reviews::settings::ReviewSettings;
use reviews::start::ReviewStarter;
use reviews_fs::FsSnapshotReader;
use reviews_postgres::PgReviewStore;
use snapshots::domain::{Limits, Repository};
use snapshots::ports::{RepositoryPaths, Snapshots};
use snapshots_git::{GitSnapshots, GitSnapshotsConfig};
use sqlx::PgPool;
use time::OffsetDateTime;

const GITHUB_TIMEOUT: Duration = Duration::from_secs(15);
const WORKER_POLL_INTERVAL: Duration = Duration::from_secs(2);
const LEASE_MARGIN: Duration = Duration::from_secs(60);
const RETRY_BASE: time::Duration = time::Duration::seconds(30);
const RETRY_MAX: time::Duration = time::Duration::minutes(15);
pub const GITHUB_GIT_URL: &str = "https://github.com";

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

impl agent_tasks::ports::Clock for SystemClock {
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

pub struct CacheTokens(Arc<GithubAuth>);

impl CacheTokens {
    pub fn new(github: Arc<GithubAuth>) -> Self {
        Self(github)
    }
}

impl CacheTokenSource for CacheTokens {
    async fn token(&self) -> Result<AccessToken, TokenError> {
        match self.0.access_token().await {
            Ok(token) => Ok(AccessToken::new(token.expose().to_owned())),
            Err(AuthError::NotConnected) => Err(TokenError::NotConnected),
            Err(AuthError::ReauthenticationRequired) => Err(TokenError::ReauthenticationRequired),
            Err(AuthError::Unavailable(source)) => Err(TokenError::Unavailable(source)),
            Err(error) => Err(TokenError::Unexpected(error.into())),
        }
    }
}

pub fn repo_cache(
    github: Arc<GithubAuth>,
    root: PathBuf,
    git_timeout: Duration,
) -> anyhow::Result<GitRepoCache<CacheTokens>> {
    let config = GitCacheConfig::new(root, GITHUB_GIT_URL, git_timeout)?;
    Ok(GitRepoCache::new(config, CacheTokens::new(github)))
}

pub struct SnapshotPaths<C>(Arc<C>);

impl<C> SnapshotPaths<C> {
    pub fn new(cache: Arc<C>) -> Self {
        Self(cache)
    }
}

impl<C: RepoCache> RepositoryPaths for SnapshotPaths<C> {
    fn git_dir(&self, repository: &Repository) -> Option<PathBuf> {
        RepoKey::parse(repository.owner(), repository.name())
            .ok()
            .map(|key| self.0.path(&key))
    }
}

pub fn snapshots<C: RepoCache>(
    cache: Arc<C>,
    root: PathBuf,
    limits: Limits,
    timeout: Duration,
) -> GitSnapshots<SnapshotPaths<C>> {
    GitSnapshots::new(
        GitSnapshotsConfig::new(root, limits, timeout),
        SnapshotPaths::new(cache),
    )
}

pub async fn sweep_snapshots<S: Snapshots>(snapshots: &S, max_age: Duration) {
    let cutoff = time::Duration::try_from(max_age)
        .ok()
        .and_then(|age| OffsetDateTime::now_utc().checked_sub(age));
    let Some(cutoff) = cutoff else {
        return;
    };
    match snapshots.sweep(cutoff).await {
        Ok(removed) => tracing::info!(removed, "old snapshots swept"),
        Err(error) => tracing::warn!(%error, "sweeping old snapshots failed"),
    }
}

pub struct CloneJobs<Q>(Arc<Q>);

impl<Q> CloneJobs<Q> {
    pub fn new(queue: Arc<Q>) -> Self {
        Self(queue)
    }
}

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
        PgRepositoryStore::new(pool.clone()),
        CloneJobs(queue),
        SystemClock,
    ));
    let reviews = Arc::new(PgReviewStore::new(pool.clone()));
    let pulls = Arc::new(PullRequestQueries::new(
        PgPullRequestStore::new(pool),
        heads::ReviewHeads::new(reviews.clone()),
    ));
    let protected = require_bearer(
        github_auth_http::router(github)
            .merge(repositories_http::router(repositories))
            .merge(reviews_http::router(reviews))
            .merge(pull_requests_http::router(pulls)),
        api_token,
    );
    Ok(platform::http::with_layers(
        health_http::router(health).merge(protected),
        timeout,
    ))
}

pub type PgTaskService = TaskService<PgTaskStore, SystemClock>;

pub fn task_service(pool: PgPool, lease: Duration) -> anyhow::Result<Arc<PgTaskService>> {
    let lease = time::Duration::try_from(lease)?;
    Ok(Arc::new(TaskService::new(
        PgTaskStore::new(pool),
        SystemClock,
        lease,
    )))
}

pub fn runner_app(tasks: Arc<PgTaskService>, runner_token: ApiToken, timeout: Duration) -> Router {
    platform::http::with_layers(
        require_bearer(agent_tasks_http::router(tasks), runner_token),
        timeout,
    )
}

pub fn worker_config(concurrency: NonZeroUsize, git_timeout: Duration) -> WorkerConfig {
    WorkerConfig {
        concurrency,
        lease: time::Duration::try_from(git_timeout + LEASE_MARGIN)
            .unwrap_or(time::Duration::hours(1)),
        poll_interval: WORKER_POLL_INTERVAL,
        backoff: Backoff {
            base: RETRY_BASE,
            max: RETRY_MAX,
        },
    }
}

pub fn register_clone_job<C: RepoCache>(registry: JobRegistry, cache: Arc<C>) -> JobRegistry {
    registry.register(
        JobKind::new(CLONE_JOB_KIND),
        clone_job::CloneHandler::new(cache),
    )
}

pub type PullRequestPollJob = PollJob<
    GithubPullRequestClient<GithubClient<AuthTokens>>,
    PgPullRequestStore,
    ReviewJobs<PgJobQueue>,
    SystemClock,
>;

pub fn poll_job(pool: PgPool, client: GithubClient<AuthTokens>) -> PullRequestPollJob {
    PollJob::new(PollService::new(
        GithubPullRequestClient::new(client),
        PgPullRequestStore::new(pool.clone()),
        ReviewJobs::new(Arc::new(PgJobQueue::new(pool))),
        SystemClock,
    ))
}

pub fn register_poll_job(registry: JobRegistry, job: PullRequestPollJob) -> JobRegistry {
    registry.register(JobKind::new(POLL_JOB_KIND), job)
}

pub type PullRequestPollPlanner =
    PollPlanner<MonitoredRepos<PgRepositoryStore>, PollJobs<PgJobQueue>, SystemClock>;

pub fn poll_planner(pool: PgPool) -> PullRequestPollPlanner {
    PollPlanner::new(
        MonitoredRepos::new(PgRepositoryStore::new(pool.clone())),
        PollJobs::new(Arc::new(PgJobQueue::new(pool))),
        SystemClock,
    )
}

pub fn worker(
    pool: PgPool,
    registry: JobRegistry,
    config: WorkerConfig,
) -> Worker<PgJobQueue, SystemClock> {
    Worker::new(
        Arc::new(PgJobQueue::new(pool)),
        Arc::new(SystemClock),
        registry,
        config,
    )
}

pub async fn poll_github_login(github: Arc<GithubAuth>) {
    loop {
        let wait = github.advance_login().await;
        tokio::time::sleep(wait.unsigned_abs()).await;
    }
}

pub type PgReviewJob<C, S> =
    ReviewJob<PgReviewStore, ReviewCache<C>, ReviewSnapshots<S>, ReviewTasks>;

pub fn review_job<C: RepoCache, S: Snapshots>(
    pool: PgPool,
    cache: Arc<C>,
    snapshots: Arc<S>,
    tasks: Arc<PgTaskService>,
    settings: ReviewSettings,
) -> PgReviewJob<C, S> {
    ReviewJob::new(ReviewStarter::new(
        PgReviewStore::new(pool),
        ReviewCache::new(cache),
        ReviewSnapshots::new(snapshots),
        ReviewTasks::new(tasks),
        SystemClock,
        settings,
    ))
}

pub fn register_review_job<C: RepoCache, S: Snapshots>(
    registry: JobRegistry,
    job: PgReviewJob<C, S>,
) -> JobRegistry {
    registry.register(JobKind::new(REVIEW_JOB_KIND), job)
}

pub type PgReviewReconciler<S> = ReviewReconciler<
    PgReviewStore,
    ReviewTasks,
    FsSnapshotReader,
    ProviderOutputParser,
    ReviewSnapshots<S>,
    ReviewJobLiveness<PgJobQueue>,
    SystemClock,
>;

pub fn review_reconciler<S: Snapshots>(
    pool: PgPool,
    snapshots: Arc<S>,
    tasks: Arc<PgTaskService>,
    snapshot_dir: PathBuf,
    settings: ReviewSettings,
) -> PgReviewReconciler<S> {
    ReviewReconciler::new(
        Collaborators {
            writer: PgReviewStore::new(pool.clone()),
            agents: ReviewTasks::new(tasks),
            reader: FsSnapshotReader::new(snapshot_dir),
            parser: ProviderOutputParser::default(),
            snapshots: ReviewSnapshots::new(snapshots),
            jobs: ReviewJobLiveness::new(Arc::new(PgJobQueue::new(pool))),
        },
        SystemClock,
        settings,
    )
}

pub fn review_store(pool: PgPool) -> PgReviewStore {
    PgReviewStore::new(pool)
}
