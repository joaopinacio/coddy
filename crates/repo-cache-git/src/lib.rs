mod classify;
mod config;
mod git;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use repo_cache::domain::{AccessToken, CacheError, CommitSha, RepoKey, TokenError};
use repo_cache::ports::{RepoCache, TokenSource};
use tokio::sync::Mutex as AsyncMutex;

pub use config::GitCacheConfig;

const BRANCH_REFSPEC: &str = "+refs/heads/*:refs/heads/*";

pub struct GitRepoCache<T> {
    config: GitCacheConfig,
    tokens: T,
    locks: Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>,
}

impl<T: TokenSource> GitRepoCache<T> {
    pub fn new(config: GitCacheConfig, tokens: T) -> Self {
        Self {
            config,
            tokens,
            locks: Mutex::new(HashMap::new()),
        }
    }

    fn lock_for(&self, repo: &RepoKey) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(locks.entry(self.config.repo_path(repo)).or_default())
    }

    async fn token(&self) -> Result<Option<AccessToken>, CacheError> {
        if !self.config.scheme.carries_credentials() {
            return Ok(None);
        }
        let token = self.tokens.token().await.map_err(|error| match error {
            TokenError::NotConnected | TokenError::ReauthenticationRequired => {
                CacheError::Unauthorized
            }
            TokenError::Unavailable(source) => CacheError::Unavailable(source),
            TokenError::Unexpected(source) => CacheError::Unexpected(source),
        })?;
        git::accept_token(&token)?;
        Ok(Some(token))
    }

    async fn fetch(
        &self,
        git_dir: &Path,
        repo: &RepoKey,
        token: Option<&AccessToken>,
    ) -> Result<(), CacheError> {
        let url = self.config.remote_url(repo);
        git::run_checked(
            &self.config,
            token,
            "fetch",
            &[
                OsStr::new("--git-dir"),
                git_dir.as_os_str(),
                OsStr::new("fetch"),
                OsStr::new("--quiet"),
                OsStr::new("--prune"),
                OsStr::new("--no-tags"),
                OsStr::new("--no-recurse-submodules"),
                OsStr::new("--"),
                OsStr::new(&url),
                OsStr::new(BRANCH_REFSPEC),
            ],
        )
        .await
    }

    async fn populate(
        &self,
        incoming: &Path,
        repo: &RepoKey,
        token: Option<&AccessToken>,
    ) -> Result<(), CacheError> {
        git::run_checked(
            &self.config,
            None,
            "init",
            &[
                OsStr::new("init"),
                OsStr::new("--quiet"),
                OsStr::new("--bare"),
                OsStr::new("--initial-branch=main"),
                OsStr::new("--template="),
                incoming.as_os_str(),
            ],
        )
        .await?;
        self.fetch(incoming, repo, token).await
    }

    async fn clone_into_place(
        &self,
        repo: &RepoKey,
        token: Option<&AccessToken>,
    ) -> Result<PathBuf, CacheError> {
        let target = self.config.repo_path(repo);
        let incoming = self.config.incoming_path(repo);
        discard(&incoming).await?;
        create_parent(&incoming).await?;
        if let Err(error) = self.populate(&incoming, repo, token).await {
            discard_quietly(&incoming).await;
            return Err(error);
        }
        create_parent(&target).await?;
        match tokio::fs::rename(&incoming, &target).await {
            Ok(()) => Ok(target),
            Err(_) if is_repository(&target) => {
                discard_quietly(&incoming).await;
                Ok(target)
            }
            Err(error) => {
                discard_quietly(&incoming).await;
                Err(CacheError::Unexpected(
                    anyhow::Error::new(error).context("moving the clone into the cache"),
                ))
            }
        }
    }

    async fn sync_locked(&self, repo: &RepoKey) -> Result<PathBuf, CacheError> {
        let token = self.token().await?;
        tokio::fs::create_dir_all(&self.config.root)
            .await
            .context("creating the cache root")
            .map_err(CacheError::Unexpected)?;
        let target = self.config.repo_path(repo);
        if is_repository(&target) {
            self.fetch(&target, repo, token.as_ref()).await?;
            tracing::debug!(%repo, "cached repository fetched");
            Ok(target)
        } else {
            let path = self.clone_into_place(repo, token.as_ref()).await?;
            tracing::info!(%repo, "repository cloned into the cache");
            Ok(path)
        }
    }
}

impl<T: TokenSource> RepoCache for GitRepoCache<T> {
    async fn sync(&self, repo: &RepoKey) -> Result<PathBuf, CacheError> {
        let lock = self.lock_for(repo);
        let _guard = lock.lock().await;
        match tokio::time::timeout(self.config.timeout, self.sync_locked(repo)).await {
            Ok(outcome) => outcome,
            Err(_) => {
                discard_quietly(&self.config.incoming_path(repo)).await;
                Err(CacheError::Unavailable(anyhow::anyhow!(
                    "git did not finish within {} seconds",
                    self.config.timeout.as_secs()
                )))
            }
        }
    }

    async fn has_commit(&self, repo: &RepoKey, sha: &CommitSha) -> Result<bool, CacheError> {
        let target = self.config.repo_path(repo);
        if !is_repository(&target) {
            return Ok(false);
        }
        let spec = format!("{}^{{commit}}", sha.as_str());
        let finished = git::run(
            &self.config,
            None,
            &[
                OsStr::new("--git-dir"),
                target.as_os_str(),
                OsStr::new("rev-parse"),
                OsStr::new("--verify"),
                OsStr::new("--quiet"),
                OsStr::new(&spec),
            ],
        )
        .await?;
        match finished.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(classify::failure("rev-parse", &finished.stderr, None)),
        }
    }

    fn path(&self, repo: &RepoKey) -> PathBuf {
        self.config.repo_path(repo)
    }
}

fn is_repository(path: &Path) -> bool {
    path.join("HEAD").is_file()
}

async fn create_parent(path: &Path) -> Result<(), CacheError> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .context("creating a cache directory")
            .map_err(CacheError::Unexpected)?;
    }
    Ok(())
}

async fn discard(path: &Path) -> Result<(), CacheError> {
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(CacheError::Unexpected(
            anyhow::Error::new(error).context("removing a stale incoming clone"),
        )),
    }
}

async fn discard_quietly(path: &Path) {
    if let Err(error) = discard(path).await {
        tracing::warn!(%error, "could not remove an incoming clone");
    }
}
