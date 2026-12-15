use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use repo_cache::domain::{CacheError, CommitSha, RepoKey};
use repo_cache::ports::RepoCache;
use snapshots::domain::{CommitSha as SnapshotSha, Limits, Repository, SnapshotRequest};
use snapshots::ports::Snapshots;
use tempfile::TempDir;
use time::OffsetDateTime;

struct CacheAt(PathBuf);

impl RepoCache for CacheAt {
    async fn sync(&self, _repo: &RepoKey) -> Result<PathBuf, CacheError> {
        Ok(self.0.clone())
    }

    async fn has_commit(&self, _repo: &RepoKey, _sha: &CommitSha) -> Result<bool, CacheError> {
        Ok(true)
    }

    fn path(&self, repo: &RepoKey) -> PathBuf {
        self.0.join(repo.owner_dir()).join(repo.repo_dir())
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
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
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[tokio::test]
async fn a_snapshot_is_built_from_the_cached_bare_repository() {
    let dir = TempDir::new().unwrap();
    let cache_root = dir.path().join("cache");
    let bare = cache_root.join("octocat").join("hello.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(
        &bare,
        &["init", "--quiet", "--bare", "--initial-branch=main"],
    );
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(work.join("a.txt"), "one\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "--quiet", "--no-gpg-sign", "-m", "base"]);
    let base = git(&work, &["rev-parse", "HEAD"]);
    std::fs::write(work.join("a.txt"), "two\n").unwrap();
    git(
        &work,
        &["commit", "--quiet", "--no-gpg-sign", "-am", "head"],
    );
    let head = git(&work, &["rev-parse", "HEAD"]);
    git(
        &work,
        &[
            "push",
            "--quiet",
            bare.to_str().unwrap(),
            "HEAD:refs/heads/main",
        ],
    );
    let snapshots = api::snapshots(
        Arc::new(CacheAt(cache_root)),
        dir.path().join("snapshots"),
        Limits::default(),
        Duration::from_secs(60),
    );
    let request = SnapshotRequest {
        repository: Repository::parse("OctoCat", "Hello").unwrap(),
        base: SnapshotSha::parse(&base).unwrap(),
        head: SnapshotSha::parse(&head).unwrap(),
    };

    let snapshot = snapshots
        .create(&request, OffsetDateTime::now_utc())
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(snapshot.head_dir().join("a.txt")).unwrap(),
        "two\n"
    );
    assert_eq!(
        std::fs::read_to_string(snapshot.base_dir().join("a.txt")).unwrap(),
        "one\n"
    );
    snapshots.remove(&snapshot).await.unwrap();
    assert!(!snapshot.path.exists());
}

#[tokio::test]
async fn an_uncached_repository_is_a_missing_commit() {
    let dir = TempDir::new().unwrap();
    let snapshots = api::snapshots(
        Arc::new(CacheAt(dir.path().join("cache"))),
        dir.path().join("snapshots"),
        Limits::default(),
        Duration::from_secs(60),
    );
    let request = SnapshotRequest {
        repository: Repository::parse("octocat", "hello").unwrap(),
        base: SnapshotSha::parse(&"1".repeat(40)).unwrap(),
        head: SnapshotSha::parse(&"2".repeat(40)).unwrap(),
    };

    let outcome = snapshots.create(&request, OffsetDateTime::now_utc()).await;

    assert!(
        matches!(
            outcome,
            Err(snapshots::domain::SnapshotError::MissingCommit(_))
        ),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn the_startup_sweep_removes_old_snapshots_only() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("snapshots");
    let id = format!("octocat+hello+{}+{}", "1".repeat(40), "2".repeat(40));
    std::fs::create_dir_all(root.join(&id)).unwrap();
    let snapshots = api::snapshots(
        Arc::new(CacheAt(dir.path().join("cache"))),
        root.clone(),
        Limits::default(),
        Duration::from_secs(60),
    );

    api::sweep_snapshots(&snapshots, Duration::from_secs(3600)).await;
    assert!(root.join(&id).exists());

    tokio::time::sleep(Duration::from_millis(50)).await;
    api::sweep_snapshots(&snapshots, Duration::ZERO).await;
    assert!(!root.join(&id).exists());
}
