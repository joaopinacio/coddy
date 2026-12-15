use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use platform::auth::ApiToken;
use platform::secrets::SecretKey;
use snapshots::domain::Limits;

pub const DEFAULT_GITHUB_CLIENT_ID: &str = "Ov23liXjUY8hujgeJbNG";
pub const DEFAULT_REPO_CACHE_DIR: &str = "repo-cache";
pub const DEFAULT_SNAPSHOT_DIR: &str = "snapshots";
pub const DEFAULT_SNAPSHOT_MAX_AGE_SECS: u64 = 86_400;
pub const DEFAULT_WORKER_CONCURRENCY: u64 = 2;
pub const DEFAULT_GIT_TIMEOUT_SECS: u64 = 600;
pub const DEFAULT_POLL_INTERVAL_SECS: u64 = 60;

pub struct Config {
    pub address: String,
    pub database_url: String,
    pub log_filter: String,
    pub api_token: ApiToken,
    pub secret_key: SecretKey,
    pub github_client_id: String,
    pub repo_cache_dir: PathBuf,
    pub worker_concurrency: NonZeroUsize,
    pub git_timeout: Duration,
    pub poll_interval: Duration,
    pub snapshot_dir: PathBuf,
    pub snapshot_max_age: Duration,
    pub snapshot_limits: Limits,
}

fn positive(
    source: &impl Fn(&str) -> Option<String>,
    key: &str,
    default: u64,
) -> anyhow::Result<u64> {
    let Some(raw) = source(key) else {
        return Ok(default);
    };
    match raw.trim().parse::<u64>() {
        Ok(value) if value > 0 => Ok(value),
        _ => anyhow::bail!("{key} must be a positive whole number"),
    }
}

fn directory(
    source: &impl Fn(&str) -> Option<String>,
    key: &str,
    default: &str,
) -> anyhow::Result<PathBuf> {
    match source(key) {
        Some(dir) if dir.trim().is_empty() => anyhow::bail!("{key} must not be empty"),
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(PathBuf::from(default)),
    }
}

impl Config {
    pub fn from_source(source: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let required = |key: &str| source(key).with_context(|| format!("{key} is not set"));
        let defaults = Limits::default();
        Ok(Self {
            address: source("ADDRESS").unwrap_or_else(|| "0.0.0.0:3000".to_owned()),
            database_url: required("DATABASE_URL")?,
            log_filter: source("LOG_FILTER").unwrap_or_else(|| "info".to_owned()),
            api_token: ApiToken::parse(&required("CODDY_API_TOKEN")?)
                .context("CODDY_API_TOKEN is invalid")?,
            secret_key: SecretKey::from_hex(&required("CODDY_SECRET_KEY")?)
                .context("CODDY_SECRET_KEY is invalid")?,
            github_client_id: source("CODDY_GITHUB_CLIENT_ID")
                .unwrap_or_else(|| DEFAULT_GITHUB_CLIENT_ID.to_owned()),
            repo_cache_dir: directory(&source, "CODDY_REPO_CACHE_DIR", DEFAULT_REPO_CACHE_DIR)?,
            worker_concurrency: NonZeroUsize::new(
                usize::try_from(positive(
                    &source,
                    "CODDY_WORKER_CONCURRENCY",
                    DEFAULT_WORKER_CONCURRENCY,
                )?)
                .context("CODDY_WORKER_CONCURRENCY is too large")?,
            )
            .context("CODDY_WORKER_CONCURRENCY must be positive")?,
            git_timeout: Duration::from_secs(positive(
                &source,
                "CODDY_GIT_TIMEOUT_SECS",
                DEFAULT_GIT_TIMEOUT_SECS,
            )?),
            poll_interval: Duration::from_secs(positive(
                &source,
                "CODDY_POLL_INTERVAL_SECS",
                DEFAULT_POLL_INTERVAL_SECS,
            )?),
            snapshot_dir: directory(&source, "CODDY_SNAPSHOT_DIR", DEFAULT_SNAPSHOT_DIR)?,
            snapshot_max_age: Duration::from_secs(positive(
                &source,
                "CODDY_SNAPSHOT_MAX_AGE_SECS",
                DEFAULT_SNAPSHOT_MAX_AGE_SECS,
            )?),
            snapshot_limits: Limits {
                max_files: usize::try_from(positive(
                    &source,
                    "CODDY_SNAPSHOT_MAX_FILES",
                    u64::try_from(defaults.max_files).unwrap_or(u64::MAX),
                )?)
                .context("CODDY_SNAPSHOT_MAX_FILES is too large")?,
                max_total_bytes: positive(
                    &source,
                    "CODDY_SNAPSHOT_MAX_BYTES",
                    defaults.max_total_bytes,
                )?,
                ..defaults
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Config, DEFAULT_GITHUB_CLIENT_ID};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn values() -> HashMap<&'static str, String> {
        HashMap::from([
            ("DATABASE_URL", "postgres://localhost/coddy".to_owned()),
            ("CODDY_API_TOKEN", TOKEN.to_owned()),
            ("CODDY_SECRET_KEY", "ab".repeat(32)),
        ])
    }

    fn load(values: &HashMap<&'static str, String>) -> anyhow::Result<Config> {
        Config::from_source(|key| values.get(key).cloned())
    }

    #[test]
    fn applies_defaults() {
        let config = load(&values()).unwrap();

        assert_eq!(config.address, "0.0.0.0:3000");
        assert_eq!(config.log_filter, "info");
        assert_eq!(config.github_client_id, DEFAULT_GITHUB_CLIENT_ID);
        assert_eq!(
            config.repo_cache_dir,
            std::path::PathBuf::from("repo-cache")
        );
        assert_eq!(config.worker_concurrency.get(), 2);
        assert_eq!(config.git_timeout, std::time::Duration::from_secs(600));
        assert_eq!(config.poll_interval, std::time::Duration::from_secs(60));
    }

    #[test]
    fn lets_the_poll_interval_be_overridden() {
        let mut values = values();
        values.insert("CODDY_POLL_INTERVAL_SECS", "300".to_owned());

        assert_eq!(
            load(&values).unwrap().poll_interval,
            std::time::Duration::from_secs(300)
        );
    }

    #[test]
    fn lets_the_cache_and_worker_settings_be_overridden() {
        let mut values = values();
        values.insert("CODDY_REPO_CACHE_DIR", "/var/lib/coddy/repos".to_owned());
        values.insert("CODDY_WORKER_CONCURRENCY", "5".to_owned());
        values.insert("CODDY_GIT_TIMEOUT_SECS", "90".to_owned());

        let config = load(&values).unwrap();

        assert_eq!(
            config.repo_cache_dir,
            std::path::PathBuf::from("/var/lib/coddy/repos")
        );
        assert_eq!(config.worker_concurrency.get(), 5);
        assert_eq!(config.git_timeout, std::time::Duration::from_secs(90));
    }

    #[test]
    fn unusable_cache_and_worker_settings_stop_startup() {
        for (key, value) in [
            ("CODDY_WORKER_CONCURRENCY", "0"),
            ("CODDY_WORKER_CONCURRENCY", "many"),
            ("CODDY_GIT_TIMEOUT_SECS", "0"),
            ("CODDY_GIT_TIMEOUT_SECS", "-1"),
            ("CODDY_GIT_TIMEOUT_SECS", "soon"),
            ("CODDY_POLL_INTERVAL_SECS", "0"),
            ("CODDY_POLL_INTERVAL_SECS", "often"),
            ("CODDY_REPO_CACHE_DIR", ""),
        ] {
            let mut values = values();
            values.insert(key, value.to_owned());

            let error = load(&values).err().expect("startup should fail");

            assert!(error.to_string().contains(key), "{key}={value}: {error}");
        }
    }

    #[test]
    fn applies_snapshot_defaults() {
        let config = load(&values()).unwrap();

        assert_eq!(config.snapshot_dir, std::path::PathBuf::from("snapshots"));
        assert_eq!(
            config.snapshot_max_age,
            std::time::Duration::from_secs(86_400)
        );
        assert_eq!(config.snapshot_limits.max_files, 50_000);
        assert_eq!(config.snapshot_limits.max_total_bytes, 256 * 1024 * 1024);
    }

    #[test]
    fn lets_the_snapshot_settings_be_overridden() {
        let mut values = values();
        values.insert("CODDY_SNAPSHOT_DIR", "/var/lib/coddy/snapshots".to_owned());
        values.insert("CODDY_SNAPSHOT_MAX_AGE_SECS", "3600".to_owned());
        values.insert("CODDY_SNAPSHOT_MAX_FILES", "10".to_owned());
        values.insert("CODDY_SNAPSHOT_MAX_BYTES", "2048".to_owned());

        let config = load(&values).unwrap();

        assert_eq!(
            config.snapshot_dir,
            std::path::PathBuf::from("/var/lib/coddy/snapshots")
        );
        assert_eq!(
            config.snapshot_max_age,
            std::time::Duration::from_secs(3600)
        );
        assert_eq!(config.snapshot_limits.max_files, 10);
        assert_eq!(config.snapshot_limits.max_total_bytes, 2048);
    }

    #[test]
    fn unusable_snapshot_settings_stop_startup() {
        for (key, value) in [
            ("CODDY_SNAPSHOT_DIR", ""),
            ("CODDY_SNAPSHOT_MAX_AGE_SECS", "0"),
            ("CODDY_SNAPSHOT_MAX_AGE_SECS", "a day"),
            ("CODDY_SNAPSHOT_MAX_FILES", "0"),
            ("CODDY_SNAPSHOT_MAX_FILES", "many"),
            ("CODDY_SNAPSHOT_MAX_BYTES", "0"),
            ("CODDY_SNAPSHOT_MAX_BYTES", "-5"),
        ] {
            let mut values = values();
            values.insert(key, value.to_owned());

            let error = load(&values).err().expect("startup should fail");

            assert!(error.to_string().contains(key), "{key}={value}: {error}");
        }
    }

    #[test]
    fn lets_the_github_client_id_be_overridden() {
        let mut values = values();
        values.insert("CODDY_GITHUB_CLIENT_ID", "own-app".to_owned());

        assert_eq!(load(&values).unwrap().github_client_id, "own-app");
    }

    #[test]
    fn each_required_value_stops_startup_when_missing() {
        for key in ["DATABASE_URL", "CODDY_API_TOKEN", "CODDY_SECRET_KEY"] {
            let mut values = values();
            values.remove(key);

            let error = load(&values).err().expect("startup should fail");

            assert!(error.to_string().contains(key), "{key}: {error}");
        }
    }

    #[test]
    fn a_short_api_token_is_refused() {
        let mut values = values();
        values.insert("CODDY_API_TOKEN", "short".to_owned());

        assert!(load(&values).is_err());
    }

    #[test]
    fn a_malformed_secret_key_is_refused() {
        let mut values = values();
        values.insert("CODDY_SECRET_KEY", "not-hex".to_owned());

        assert!(load(&values).is_err());
    }
}
