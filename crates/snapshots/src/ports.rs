use std::future::Future;
use std::path::PathBuf;

use time::OffsetDateTime;

use crate::domain::{Repository, Snapshot, SnapshotError, SnapshotRequest};

pub trait Snapshots: Send + Sync + 'static {
    fn create(
        &self,
        request: &SnapshotRequest,
        now: OffsetDateTime,
    ) -> impl Future<Output = Result<Snapshot, SnapshotError>> + Send;

    fn remove(&self, snapshot: &Snapshot)
    -> impl Future<Output = Result<(), SnapshotError>> + Send;

    fn sweep(
        &self,
        older_than: OffsetDateTime,
    ) -> impl Future<Output = Result<usize, SnapshotError>> + Send;
}

pub trait RepositoryPaths: Send + Sync + 'static {
    fn git_dir(&self, repository: &Repository) -> Option<PathBuf>;
}
