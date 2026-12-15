mod changes;
mod config;
mod extract;
mod git;
mod meta;
mod store;
mod tree;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use snapshots::domain::{
    BASE_DIR, CommitSha, HEAD_DIR, Snapshot, SnapshotError, SnapshotId, SnapshotRequest,
};
use snapshots::ports::{RepositoryPaths, Snapshots};
use time::OffsetDateTime;
use tokio::sync::Mutex as AsyncMutex;

pub use config::GitSnapshotsConfig;

use git::Git;
use meta::Meta;
use store::blocking;

const INCOMING_DIR: &str = ".incoming";
const SMALL_OUTPUT_BYTES: u64 = 4096;

pub struct GitSnapshots<P> {
    config: GitSnapshotsConfig,
    paths: P,
    locks: Mutex<HashMap<SnapshotId, Arc<AsyncMutex<()>>>>,
}

impl<P: RepositoryPaths> GitSnapshots<P> {
    pub fn new(mut config: GitSnapshotsConfig, paths: P) -> Self {
        if let Ok(root) = std::path::absolute(&config.root) {
            config.root = root;
        }
        Self {
            config,
            paths,
            locks: Mutex::new(HashMap::new()),
        }
    }

    fn lock_for(&self, id: &SnapshotId) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        Arc::clone(locks.entry(id.clone()).or_default())
    }

    fn target(&self, id: &SnapshotId) -> PathBuf {
        self.config.root.join(id.as_str())
    }

    fn staging(&self, id: &SnapshotId) -> PathBuf {
        self.config.root.join(INCOMING_DIR).join(id.as_str())
    }

    async fn discard_staging(&self, id: &SnapshotId) {
        let staging = self.staging(id);
        if let Err(error) = blocking(move || store::remove_tree(&staging)).await {
            tracing::warn!(%error, %id, "could not remove an incoming snapshot");
        }
    }

    async fn create_locked(
        &self,
        request: &SnapshotRequest,
        id: &SnapshotId,
        now: OffsetDateTime,
    ) -> Result<Snapshot, SnapshotError> {
        let target = self.target(id);
        let staging = self.staging(id);
        let probe = (target.clone(), id.clone(), request.clone());
        let existing =
            blocking(move || Ok(store::load_complete(&probe.0, &probe.1, &probe.2))).await?;
        if let Some(snapshot) = existing {
            tracing::debug!(%id, "snapshot reused");
            return Ok(snapshot);
        }
        let prepare = (target.clone(), staging.clone());
        blocking(move || {
            store::remove_tree(&prepare.0)?;
            store::remove_tree(&prepare.1)?;
            fs::create_dir_all(prepare.1.join(HEAD_DIR))?;
            fs::create_dir_all(prepare.1.join(BASE_DIR))
        })
        .await?;
        let built = self.build(request, id, &staging, &target, now).await;
        let placed = match built {
            Ok(snapshot) => {
                let moving = (staging.clone(), target.clone());
                blocking(move || {
                    fs::rename(&moving.0, &moving.1)?;
                    if let Err(error) = store::seal_root(&moving.1) {
                        tracing::warn!(%error, "could not make the snapshot directory read-only");
                    }
                    Ok(())
                })
                .await
                .map(|()| snapshot)
            }
            Err(error) => Err(error),
        };
        if placed.is_err() {
            self.discard_staging(id).await;
        }
        placed
    }

    async fn build(
        &self,
        request: &SnapshotRequest,
        id: &SnapshotId,
        staging: &Path,
        target: &Path,
        now: OffsetDateTime,
    ) -> Result<Snapshot, SnapshotError> {
        let git_dir = self
            .paths
            .git_dir(&request.repository)
            .map(|dir| std::path::absolute(&dir).unwrap_or(dir))
            .filter(|dir| dir.join("HEAD").is_file())
            .ok_or_else(|| SnapshotError::MissingCommit(request.base.clone()))?;
        let git = Git::new(&self.config, &git_dir);
        ensure_commit(&git, &request.base).await?;
        ensure_commit(&git, &request.head).await?;
        let merge_base = merge_base(&git, &request.base, &request.head).await?;
        let limits = self.config.limits;
        let (base_sha, head_sha) = (merge_base.as_str(), request.head.as_str());
        let changes = changes::list(&git, base_sha, head_sha, limits.max_files).await?;
        let patch = changes::patch(&git, base_sha, head_sha, limits.max_diff_bytes).await?;
        let head_entries = tree::list(&git, head_sha, limits.max_files).await?;
        let needs_base = changes
            .iter()
            .any(|change| change.status != snapshots::domain::ChangeStatus::Added);
        let base_entries = if needs_base {
            tree::list(&git, base_sha, limits.max_files).await?
        } else {
            Vec::new()
        };
        let plan = extract::plan(head_entries, base_entries, changes, &limits)?;
        let conflicts = extract::write_all(&git, staging, plan.files).await?;
        let mut skipped = plan.skipped;
        skipped.extend(conflicts);
        let meta = Meta {
            repository: request.repository.clone(),
            base: request.base.clone(),
            head: request.head.clone(),
            merge_base: merge_base.clone(),
            created_at: now,
            skipped,
        };
        let sealed = (staging.to_path_buf(), plan.changed.clone());
        let documents = meta.clone();
        blocking(move || {
            store::write_documents(&sealed.0, &patch, &sealed.1, &documents)?;
            store::verify_tree(&sealed.0)?;
            store::lock_down(&sealed.0)
        })
        .await?;
        Ok(Snapshot {
            id: id.clone(),
            path: target.to_path_buf(),
            repository: meta.repository,
            base: meta.base,
            head: meta.head,
            merge_base,
            created_at: now,
            changed_files: plan.changed,
            skipped: meta.skipped,
        })
    }
}

async fn ensure_commit(git: &Git<'_>, sha: &CommitSha) -> Result<(), SnapshotError> {
    let spec = format!("{sha}^{{commit}}");
    let captured = git
        .capture(
            &[
                OsStr::new("rev-parse"),
                OsStr::new("--verify"),
                OsStr::new("--quiet"),
                OsStr::new(&spec),
            ],
            SMALL_OUTPUT_BYTES,
        )
        .await?;
    match captured.status.code() {
        Some(0) => Ok(()),
        Some(1) => Err(SnapshotError::MissingCommit(sha.clone())),
        _ => Err(git::failure("rev-parse", &captured.stderr)),
    }
}

async fn merge_base(
    git: &Git<'_>,
    base: &CommitSha,
    head: &CommitSha,
) -> Result<CommitSha, SnapshotError> {
    let captured = git
        .capture(
            &[
                OsStr::new("merge-base"),
                OsStr::new(base.as_str()),
                OsStr::new(head.as_str()),
            ],
            SMALL_OUTPUT_BYTES,
        )
        .await?;
    match captured.status.code() {
        Some(0) => {
            let text = String::from_utf8_lossy(&captured.stdout);
            CommitSha::parse(text.trim()).map_err(|error| {
                SnapshotError::Unexpected(anyhow::Error::new(error).context("git merge-base"))
            })
        }
        Some(1) => Err(SnapshotError::NoMergeBase),
        _ => Err(git::failure("merge-base", &captured.stderr)),
    }
}

impl<P: RepositoryPaths> Snapshots for GitSnapshots<P> {
    async fn create(
        &self,
        request: &SnapshotRequest,
        now: OffsetDateTime,
    ) -> Result<Snapshot, SnapshotError> {
        let id = SnapshotId::for_request(request);
        let lock = self.lock_for(&id);
        let _guard = lock.lock().await;
        let outcome =
            tokio::time::timeout(self.config.timeout, self.create_locked(request, &id, now)).await;
        if let Ok(done) = outcome {
            done
        } else {
            self.discard_staging(&id).await;
            Err(SnapshotError::Unexpected(anyhow::anyhow!(
                "the snapshot took longer than {} seconds",
                self.config.timeout.as_secs()
            )))
        }
    }

    async fn remove(&self, snapshot: &Snapshot) -> Result<(), SnapshotError> {
        let lock = self.lock_for(&snapshot.id);
        let _guard = lock.lock().await;
        let target = self.target(&snapshot.id);
        blocking(move || store::remove_tree(&target)).await
    }

    async fn sweep(&self, older_than: OffsetDateTime) -> Result<usize, SnapshotError> {
        let root = self.config.root.clone();
        let cutoff = SystemTime::from(older_than);
        blocking(move || {
            let finished = store::sweep_dir(&root, cutoff)?;
            let abandoned = store::sweep_dir(&root.join(INCOMING_DIR), cutoff)?;
            Ok(finished + abandoned)
        })
        .await
    }
}
