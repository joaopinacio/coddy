use std::future::Future;
use std::path::PathBuf;

use crate::domain::{AccessToken, CacheError, CommitSha, RepoKey, TokenError};

pub trait RepoCache: Send + Sync + 'static {
    fn sync(&self, repo: &RepoKey) -> impl Future<Output = Result<PathBuf, CacheError>> + Send;

    fn has_commit(
        &self,
        repo: &RepoKey,
        sha: &CommitSha,
    ) -> impl Future<Output = Result<bool, CacheError>> + Send;

    fn path(&self, repo: &RepoKey) -> PathBuf;
}

pub trait TokenSource: Send + Sync + 'static {
    fn token(&self) -> impl Future<Output = Result<AccessToken, TokenError>> + Send;
}
