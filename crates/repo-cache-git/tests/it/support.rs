use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use repo_cache::domain::{AccessToken, RepoKey, TokenError};
use repo_cache::ports::TokenSource;
use repo_cache_git::{GitCacheConfig, GitRepoCache};
use tempfile::TempDir;

pub const TOKEN: &str = "gho_testtoken";
pub const TOKEN_AS_BASIC: &str = "eC1hY2Nlc3MtdG9rZW46Z2hvX3Rlc3R0b2tlbg==";

pub fn git(dir: &Path, args: &[&str]) -> String {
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
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub fn rev(bare: &Path, reference: &str) -> Option<String> {
    let output = Command::new("git")
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .arg("--git-dir")
        .arg(bare)
        .args(["rev-parse", "--verify", "--quiet", reference])
        .output()
        .unwrap();
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).unwrap().trim().to_owned())
}

pub struct Remotes {
    dir: TempDir,
}

pub struct Remote {
    pub bare: PathBuf,
    work: PathBuf,
}

impl Remotes {
    pub fn new() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
        }
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn file_url(&self) -> String {
        format!("file://{}", self.dir.path().display())
    }

    pub fn create(&self, owner: &str, name: &str) -> Remote {
        let bare = self.dir.path().join(owner).join(format!("{name}.git"));
        fs::create_dir_all(&bare).unwrap();
        git(
            &bare,
            &["init", "--quiet", "--bare", "--initial-branch=main"],
        );
        let work = self.dir.path().join(".work").join(owner).join(name);
        fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "--quiet", "--initial-branch=main"]);
        git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        Remote { bare, work }
    }
}

impl Remote {
    pub fn commit(&self, branch: &str, file: &str, content: &str) -> String {
        git(&self.work, &["checkout", "--quiet", "-B", branch]);
        fs::write(self.work.join(file), content).unwrap();
        git(&self.work, &["add", file]);
        git(
            &self.work,
            &["commit", "--quiet", "--no-gpg-sign", "-m", content],
        );
        let reference = format!("HEAD:refs/heads/{branch}");
        git(
            &self.work,
            &["push", "--quiet", "--force", "origin", &reference],
        );
        git(&self.bare, &["update-server-info"]);
        git(&self.work, &["rev-parse", "HEAD"])
    }

    pub fn delete_branch(&self, branch: &str) {
        git(
            &self.work,
            &["push", "--quiet", "origin", "--delete", branch],
        );
        git(&self.bare, &["update-server-info"]);
    }
}

pub struct FixedToken(pub &'static str);

impl TokenSource for FixedToken {
    async fn token(&self) -> Result<AccessToken, TokenError> {
        Ok(AccessToken::new(self.0.to_owned()))
    }
}

pub struct FailingToken(pub fn() -> TokenError);

impl TokenSource for FailingToken {
    async fn token(&self) -> Result<AccessToken, TokenError> {
        Err((self.0)())
    }
}

pub fn key(owner: &str, name: &str) -> RepoKey {
    RepoKey::parse(owner, name).unwrap()
}

pub fn config(cache: &TempDir, base_url: &str) -> GitCacheConfig {
    GitCacheConfig::new(cache.path(), base_url, Duration::from_secs(60)).unwrap()
}

pub fn file_cache(cache: &TempDir, remotes: &Remotes) -> GitRepoCache<FixedToken> {
    GitRepoCache::new(config(cache, &remotes.file_url()), FixedToken(TOKEN))
}

pub fn entries(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    walk(dir, dir, &mut found);
    found.sort();
    found
}

fn walk(root: &Path, dir: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        found.push(path.strip_prefix(root).unwrap().display().to_string());
        if path.is_dir() {
            walk(root, &path, found);
        }
    }
}

pub fn contains_text(dir: &Path, needle: &str) -> bool {
    fs::read_dir(dir).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        if path.is_dir() {
            contains_text(&path, needle)
        } else {
            fs::read(&path)
                .map(|bytes| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
                .unwrap_or(false)
        }
    })
}

pub fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}
