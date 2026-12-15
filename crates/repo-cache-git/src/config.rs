use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, bail};
use repo_cache::domain::RepoKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scheme {
    Http,
    Https,
    File,
}

impl Scheme {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::File => "file",
        }
    }

    pub(crate) fn carries_credentials(self) -> bool {
        matches!(self, Self::Http | Self::Https)
    }
}

#[derive(Debug, Clone)]
pub struct GitCacheConfig {
    pub(crate) root: PathBuf,
    pub(crate) base_url: String,
    pub(crate) scheme: Scheme,
    pub(crate) timeout: Duration,
    pub(crate) program: PathBuf,
}

impl GitCacheConfig {
    pub fn new(
        root: impl Into<PathBuf>,
        base_url: &str,
        timeout: Duration,
    ) -> anyhow::Result<Self> {
        let base_url = base_url.trim_end_matches('/');
        let (scheme, rest) = if let Some(rest) = base_url.strip_prefix("https://") {
            (Scheme::Https, rest)
        } else if let Some(rest) = base_url.strip_prefix("http://") {
            (Scheme::Http, rest)
        } else if let Some(rest) = base_url.strip_prefix("file://") {
            (Scheme::File, rest)
        } else {
            bail!("the git base url must start with https://, http:// or file://");
        };
        let unsafe_char = |c: char| c.is_control() || c.is_whitespace() || matches!(c, '?' | '#');
        if rest.is_empty() || rest.contains(unsafe_char) {
            bail!("the git base url is malformed");
        }
        if scheme.carries_credentials() && rest.contains('@') {
            bail!("the git base url must not carry credentials");
        }
        let root = std::path::absolute(root.into())
            .context("resolving the repository cache directory to an absolute path")?;
        Ok(Self {
            root,
            base_url: base_url.to_owned(),
            scheme,
            timeout,
            program: PathBuf::from("git"),
        })
    }

    #[must_use]
    pub fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = program.into();
        self
    }

    pub(crate) fn remote_url(&self, repo: &RepoKey) -> String {
        format!(
            "{}/{}/{}.git",
            self.base_url,
            repo.owner().as_str(),
            repo.name().as_str()
        )
    }

    pub(crate) fn repo_path(&self, repo: &RepoKey) -> PathBuf {
        self.root.join(repo.owner_dir()).join(repo.repo_dir())
    }

    pub(crate) fn incoming_path(&self, repo: &RepoKey) -> PathBuf {
        self.root
            .join(".incoming")
            .join(repo.owner_dir())
            .join(repo.repo_dir())
    }
}
