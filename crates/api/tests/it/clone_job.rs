use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api::clone_job::CloneHandler;
use jobs::domain::{ClaimedJob, JobId, JobKind, JobState};
use jobs::handler::{HandlerError, JobHandler};
use jobs::ports::JobQueue;
use jobs::retry::Backoff;
use jobs::worker::WorkerConfig;
use repo_cache::domain::{AccessToken, CacheError, CommitSha, RepoKey, TokenError};
use repo_cache::ports::{RepoCache, TokenSource};
use repo_cache_git::{GitCacheConfig, GitRepoCache};
use repositories::clone_task::{CLONE_JOB_KIND, CloneTask};
use repositories::domain::{Owner, RepoName, RepositoryId};
use repositories::ports::CloneScheduler;
use serde_json::json;
use sqlx::PgPool;
use tempfile::TempDir;
use time::OffsetDateTime;

type Outcome = fn() -> Result<PathBuf, CacheError>;

struct FakeCache {
    synced: Mutex<Vec<String>>,
    outcome: Outcome,
}

impl FakeCache {
    fn new(outcome: Outcome) -> Arc<Self> {
        Arc::new(Self {
            synced: Mutex::new(Vec::new()),
            outcome,
        })
    }

    fn synced(&self) -> Vec<String> {
        self.synced.lock().unwrap().clone()
    }
}

impl RepoCache for FakeCache {
    async fn sync(&self, repo: &RepoKey) -> Result<PathBuf, CacheError> {
        self.synced.lock().unwrap().push(repo.to_string());
        (self.outcome)()
    }

    async fn has_commit(&self, _repo: &RepoKey, _sha: &CommitSha) -> Result<bool, CacheError> {
        Ok(false)
    }

    fn path(&self, _repo: &RepoKey) -> PathBuf {
        PathBuf::new()
    }
}

struct NoToken;

impl TokenSource for NoToken {
    async fn token(&self) -> Result<AccessToken, TokenError> {
        Err(TokenError::NotConnected)
    }
}

fn job(payload: serde_json::Value) -> ClaimedJob {
    ClaimedJob {
        id: JobId(1),
        kind: JobKind::new(CLONE_JOB_KIND),
        payload,
        attempt: 1,
        max_attempts: NonZeroU32::new(5).unwrap(),
    }
}

fn payload(owner: &str, name: &str) -> serde_json::Value {
    json!({"repository_id": 7, "owner": owner, "name": name})
}

#[tokio::test]
async fn a_clone_job_syncs_the_repository_named_in_its_payload() {
    let cache = FakeCache::new(|| Ok(PathBuf::from("/cache/octocat/hello.git")));
    let handler = CloneHandler::new(Arc::clone(&cache));

    handler
        .handle(&job(payload("octocat", "hello")))
        .await
        .unwrap();

    assert_eq!(cache.synced(), ["octocat/hello"]);
}

#[tokio::test]
async fn a_payload_naming_a_path_outside_the_cache_is_permanent_and_never_reaches_it() {
    let cache = FakeCache::new(|| Ok(PathBuf::new()));
    let handler = CloneHandler::new(Arc::clone(&cache));

    for (owner, name) in [
        ("..", "hello"),
        ("octocat", ".."),
        ("../../etc", "passwd"),
        ("octocat", "../../x"),
        ("octocat", "--upload-pack=touch /tmp/pwn"),
        ("octo/cat", "hello"),
    ] {
        let outcome = handler.handle(&job(payload(owner, name))).await;

        assert!(
            matches!(outcome, Err(HandlerError::Permanent(_))),
            "{owner}/{name}: {outcome:?}"
        );
    }
    assert!(cache.synced().is_empty());
}

#[tokio::test]
async fn a_malformed_payload_is_permanent() {
    let cache = FakeCache::new(|| Ok(PathBuf::new()));
    let handler = CloneHandler::new(Arc::clone(&cache));

    for bad in [json!(null), json!({}), json!({"owner": "a"}), json!("text")] {
        let outcome = handler.handle(&job(bad.clone())).await;

        assert!(
            matches!(outcome, Err(HandlerError::Permanent(_))),
            "{bad}: {outcome:?}"
        );
    }
    assert!(cache.synced().is_empty());
}

#[tokio::test]
async fn cache_failures_retry_only_when_a_retry_can_help() {
    let cases: [(Outcome, bool); 4] = [
        (|| Err(CacheError::NotFound), true),
        (|| Err(CacheError::Unauthorized), true),
        (
            || Err(CacheError::Unavailable(anyhow::anyhow!("down"))),
            false,
        ),
        (
            || Err(CacheError::Unexpected(anyhow::anyhow!("disk"))),
            false,
        ),
    ];

    for (outcome, permanent) in cases {
        let handler = CloneHandler::new(FakeCache::new(outcome));

        let result = handler.handle(&job(payload("octocat", "hello"))).await;

        match result {
            Err(HandlerError::Permanent(_)) => assert!(permanent, "{result:?}"),
            Err(HandlerError::Transient(_)) => assert!(!permanent, "{result:?}"),
            Ok(()) => panic!("a failing cache must fail the job"),
        }
    }
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn schedule_input(id: i64, owner: &str, name: &str) -> CloneTask {
    CloneTask {
        repository_id: RepositoryId(id),
        owner: Owner::parse(owner).unwrap(),
        name: RepoName::parse(name).unwrap(),
    }
}

async fn job_id(pool: &PgPool, name: &str) -> JobId {
    let id: i64 = sqlx::query_scalar("SELECT id FROM jobs WHERE payload->>'name' = $1")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
    JobId(id)
}

async fn settled(queue: &jobs_postgres::PgJobQueue, id: JobId) -> JobState {
    for _ in 0..200 {
        let found = queue.find(id).await.unwrap().unwrap();
        if matches!(found.state, JobState::Succeeded | JobState::Dead) {
            return found.state;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the job never settled");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_queued_clone_job_fills_the_cache_through_the_worker(pool: PgPool) {
    let remotes = TempDir::new().unwrap();
    let bare = remotes.path().join("octocat/hello.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(
        &bare,
        &["init", "--quiet", "--bare", "--initial-branch=main"],
    );
    let work = TempDir::new().unwrap();
    git(work.path(), &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(work.path().join("a.txt"), "one").unwrap();
    git(work.path(), &["add", "a.txt"]);
    git(
        work.path(),
        &["commit", "--quiet", "--no-gpg-sign", "-m", "one"],
    );
    git(
        work.path(),
        &[
            "push",
            "--quiet",
            bare.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
    );
    let cache_dir = TempDir::new().unwrap();
    let cache = Arc::new(GitRepoCache::new(
        GitCacheConfig::new(
            cache_dir.path(),
            &format!("file://{}", remotes.path().display()),
            Duration::from_secs(30),
        )
        .unwrap(),
        NoToken,
    ));
    let pool_for_ids = pool.clone();
    let queue = Arc::new(jobs_postgres::PgJobQueue::new(pool.clone()));
    let scheduler = api::CloneJobs::new(Arc::clone(&queue));
    scheduler
        .schedule(
            &schedule_input(1, "octocat", "hello"),
            OffsetDateTime::now_utc(),
        )
        .await
        .unwrap();
    scheduler
        .schedule(
            &schedule_input(2, "octocat", "ghost"),
            OffsetDateTime::now_utc(),
        )
        .await
        .unwrap();
    let worker = api::worker(
        pool,
        api::register_clone_job(jobs::handler::JobRegistry::new(), Arc::clone(&cache)),
        WorkerConfig {
            concurrency: std::num::NonZeroUsize::new(2).unwrap(),
            lease: time::Duration::seconds(60),
            poll_interval: Duration::from_millis(20),
            backoff: Backoff {
                base: time::Duration::milliseconds(10),
                max: time::Duration::milliseconds(100),
            },
        },
    );
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let running = tokio::spawn(async move {
        worker
            .run(async move {
                let _ = stopped.await;
            })
            .await;
    });

    let hello_id = job_id(&pool_for_ids, "hello").await;
    let ghost_id = job_id(&pool_for_ids, "ghost").await;
    let hello = settled(&queue, hello_id).await;
    let ghost = settled(&queue, ghost_id).await;
    stop.send(()).unwrap();
    running.await.unwrap();

    assert_eq!(hello, JobState::Succeeded);
    assert!(cache_dir.path().join("octocat/hello.git/HEAD").is_file());
    assert_eq!(ghost, JobState::Dead);
    let dead = queue.find(ghost_id).await.unwrap().unwrap();
    assert_eq!(dead.attempt, 1, "a missing repository is not retried");
    assert!(!cache_dir.path().join("octocat/ghost.git").exists());
}
