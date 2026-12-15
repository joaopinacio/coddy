use std::sync::Arc;
use std::time::Duration;

use jobs::domain::{DedupKey, Disposition, JobKind, NewJob};
use jobs::ports::JobQueue;
use jobs_postgres::PgJobQueue;
use pull_requests::tasks::REVIEW_JOB_KIND;
use repo_cache::domain::{AccessToken, TokenError};
use repo_cache::ports::TokenSource;
use repo_cache_git::{GitCacheConfig, GitRepoCache};
use reviews::domain::{
    Branch, InconclusiveReason, PullNumber, RepositoryRef, ReviewId, ReviewRequest, ReviewStatus,
};
use reviews::ports::{ReviewStore, ReviewWriter};
use reviews::settings::ReviewSettings;
use snapshots::domain::Limits;
use sqlx::PgPool;
use tempfile::TempDir;
use time::OffsetDateTime;

struct NoToken;

impl TokenSource for NoToken {
    async fn token(&self) -> Result<AccessToken, TokenError> {
        Err(TokenError::NotConnected)
    }
}

const NUMBER: i64 = 3;

fn request() -> ReviewRequest {
    ReviewRequest {
        repository: RepositoryRef::parse(7, "octocat", "hello").unwrap(),
        number: PullNumber::new(NUMBER).unwrap(),
        base: Branch::new("main", &"b".repeat(40)).unwrap(),
        head: Branch::new("feature", &"a".repeat(40)).unwrap(),
    }
}

fn job_key() -> String {
    format!("review:7:{NUMBER}:{}", "a".repeat(40))
}

struct Sweep {
    pool: PgPool,
    _dirs: (TempDir, TempDir),
    reconciler: api::PgReviewReconciler<
        snapshots_git::GitSnapshots<api::SnapshotPaths<GitRepoCache<NoToken>>>,
    >,
}

impl Sweep {
    fn new(pool: PgPool) -> Self {
        let cache_dir = TempDir::new().unwrap();
        let snapshot_dir = TempDir::new().unwrap();
        let cache = Arc::new(GitRepoCache::new(
            GitCacheConfig::new(
                cache_dir.path(),
                "file:///nonexistent",
                Duration::from_secs(5),
            )
            .unwrap(),
            NoToken,
        ));
        let snapshots = Arc::new(api::snapshots(
            cache,
            snapshot_dir.path().to_path_buf(),
            Limits::default(),
            Duration::from_secs(5),
        ));
        let tasks = api::task_service(pool.clone(), Duration::from_secs(30)).unwrap();
        let reconciler = api::review_reconciler(
            pool.clone(),
            snapshots,
            tasks,
            snapshot_dir.path().to_path_buf(),
            ReviewSettings::new(finder_prompt::PROMPT_ID),
        );
        Self {
            pool,
            _dirs: (cache_dir, snapshot_dir),
            reconciler,
        }
    }

    async fn queued_since(&self, age: time::Duration) -> ReviewId {
        api::review_store(self.pool.clone())
            .open(&request(), OffsetDateTime::now_utc() - age)
            .await
            .unwrap()
            .review
            .id
    }

    async fn status(&self, id: ReviewId) -> ReviewStatus {
        api::review_store(self.pool.clone())
            .get(id)
            .await
            .unwrap()
            .unwrap()
            .review
            .status
    }

    async fn enqueue_job(&self) {
        PgJobQueue::new(self.pool.clone())
            .enqueue(
                NewJob::new(
                    JobKind::new(REVIEW_JOB_KIND),
                    DedupKey::new(job_key()),
                    serde_json::json!({}),
                ),
                OffsetDateTime::now_utc(),
            )
            .await
            .unwrap();
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_review_queued_for_hours_with_no_job_is_concluded_as_internal_error(pool: PgPool) {
    let sweep = Sweep::new(pool);
    let id = sweep.queued_since(time::Duration::hours(3)).await;

    let report = sweep.reconciler.tick().await;

    assert_eq!(report.stuck_concluded, 1);
    assert_eq!(
        sweep.status(id).await,
        ReviewStatus::Inconclusive(InconclusiveReason::Internal)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_recent_queued_review_is_left_alone(pool: PgPool) {
    let sweep = Sweep::new(pool);
    let id = sweep.queued_since(time::Duration::minutes(5)).await;

    sweep.reconciler.tick().await;

    assert_eq!(sweep.status(id).await, ReviewStatus::Queued);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_old_queued_review_whose_job_is_still_queued_is_left_alone(pool: PgPool) {
    let sweep = Sweep::new(pool);
    let id = sweep.queued_since(time::Duration::hours(3)).await;
    sweep.enqueue_job().await;

    sweep.reconciler.tick().await;

    assert_eq!(sweep.status(id).await, ReviewStatus::Queued);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_old_queued_review_whose_job_died_is_concluded(pool: PgPool) {
    let sweep = Sweep::new(pool.clone());
    let id = sweep.queued_since(time::Duration::hours(3)).await;
    sweep.enqueue_job().await;
    let queue = PgJobQueue::new(pool);
    let claimed = queue
        .claim(
            &[JobKind::new(REVIEW_JOB_KIND)],
            OffsetDateTime::now_utc(),
            time::Duration::minutes(1),
        )
        .await
        .unwrap()
        .unwrap();
    queue
        .fail(&claimed, Disposition::Dead, "lease expired")
        .await
        .unwrap();

    sweep.reconciler.tick().await;

    assert_eq!(
        sweep.status(id).await,
        ReviewStatus::Inconclusive(InconclusiveReason::Internal)
    );
}
