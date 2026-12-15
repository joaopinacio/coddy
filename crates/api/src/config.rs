use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use platform::auth::ApiToken;
use platform::secrets::SecretKey;
use reviews::domain::AgentProvider;
use reviews::settings::ReviewSettings;
use snapshots::domain::Limits;

pub const DEFAULT_GITHUB_CLIENT_ID: &str = "Ov23liXjUY8hujgeJbNG";
pub const DEFAULT_REPO_CACHE_DIR: &str = "repo-cache";
pub const DEFAULT_SNAPSHOT_DIR: &str = "snapshots";
pub const DEFAULT_SNAPSHOT_MAX_AGE_SECS: u64 = 86_400;
pub const DEFAULT_WORKER_CONCURRENCY: u64 = 2;
pub const DEFAULT_GIT_TIMEOUT_SECS: u64 = 600;
pub const DEFAULT_POLL_INTERVAL_SECS: u64 = 60;
pub const DEFAULT_RUNNER_ADDRESS: &str = "0.0.0.0:3001";
pub const DEFAULT_TASK_LEASE_SECS: u64 = 60;
pub const DEFAULT_REVIEW_AGENT_DEADLINE_SECS: u64 = 600;
pub const DEFAULT_REVIEW_MAX_ATTEMPTS: u64 = 3;
pub const DEFAULT_REVIEW_RETRY_BACKOFF_SECS: u64 = 30;
pub const DEFAULT_REVIEW_RECONCILE_INTERVAL_SECS: u64 = 5;
pub const DEFAULT_REVIEW_STUCK_AFTER_SECS: u64 = 1_800;

pub struct Config {
    pub address: String,
    pub database_url: String,
    pub log_filter: String,
    pub api_token: ApiToken,
    pub secret_key: SecretKey,
    pub runner_token: ApiToken,
    pub runner_address: String,
    pub task_lease: Duration,
    pub github_client_id: String,
    pub repo_cache_dir: PathBuf,
    pub worker_concurrency: NonZeroUsize,
    pub git_timeout: Duration,
    pub poll_interval: Duration,
    pub snapshot_dir: PathBuf,
    pub snapshot_max_age: Duration,
    pub snapshot_limits: Limits,
    pub review: ReviewSettings,
    pub review_reconcile_interval: Duration,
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
        let api_token = required("CODDY_API_TOKEN")?;
        let runner_token = required("CODDY_RUNNER_TOKEN")?;
        anyhow::ensure!(
            api_token.trim() != runner_token.trim(),
            "CODDY_RUNNER_TOKEN must differ from CODDY_API_TOKEN"
        );
        let review = review_settings(&source)?;
        Ok(Self {
            address: source("ADDRESS").unwrap_or_else(|| "0.0.0.0:3000".to_owned()),
            database_url: required("DATABASE_URL")?,
            log_filter: source("LOG_FILTER").unwrap_or_else(|| "info".to_owned()),
            api_token: ApiToken::parse(&api_token).context("CODDY_API_TOKEN is invalid")?,
            runner_token: ApiToken::parse(&runner_token)
                .context("CODDY_RUNNER_TOKEN is invalid")?,
            runner_address: source("CODDY_RUNNER_ADDRESS")
                .unwrap_or_else(|| DEFAULT_RUNNER_ADDRESS.to_owned()),
            task_lease: Duration::from_secs(positive(
                &source,
                "CODDY_TASK_LEASE_SECS",
                DEFAULT_TASK_LEASE_SECS,
            )?),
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
            review,
            review_reconcile_interval: Duration::from_secs(positive(
                &source,
                "CODDY_REVIEW_RECONCILE_INTERVAL_SECS",
                DEFAULT_REVIEW_RECONCILE_INTERVAL_SECS,
            )?),
        })
    }
}

fn review_settings(source: &impl Fn(&str) -> Option<String>) -> anyhow::Result<ReviewSettings> {
    let seconds = |key: &str, default: u64| -> anyhow::Result<time::Duration> {
        let value = i64::try_from(positive(source, key, default)?)
            .with_context(|| format!("{key} is too large"))?;
        Ok(time::Duration::seconds(value))
    };
    let mut settings = ReviewSettings::new(finder_prompt::PROMPT_ID);
    if let Some(raw) = source("CODDY_REVIEW_PROVIDER").filter(|raw| !raw.trim().is_empty()) {
        settings.provider = AgentProvider::parse(raw.trim())
            .context("CODDY_REVIEW_PROVIDER must be claude or cursor")?;
    }
    settings.agent_deadline = seconds(
        "CODDY_REVIEW_AGENT_DEADLINE_SECS",
        DEFAULT_REVIEW_AGENT_DEADLINE_SECS,
    )?;
    settings.retry_base = seconds(
        "CODDY_REVIEW_RETRY_BACKOFF_SECS",
        DEFAULT_REVIEW_RETRY_BACKOFF_SECS,
    )?;
    settings.max_attempts = u32::try_from(positive(
        source,
        "CODDY_REVIEW_MAX_ATTEMPTS",
        DEFAULT_REVIEW_MAX_ATTEMPTS,
    )?)
    .ok()
    .and_then(std::num::NonZeroU32::new)
    .context("CODDY_REVIEW_MAX_ATTEMPTS is too large")?;
    settings.stuck_after = seconds(
        "CODDY_REVIEW_STUCK_AFTER_SECS",
        DEFAULT_REVIEW_STUCK_AFTER_SECS,
    )?;
    settings.retry_max = settings.retry_max.max(settings.retry_base);
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Config, DEFAULT_GITHUB_CLIENT_ID};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    const RUNNER_TOKEN: &str = "fedcba9876543210fedcba9876543210";

    fn values() -> HashMap<&'static str, String> {
        HashMap::from([
            ("DATABASE_URL", "postgres://localhost/coddy".to_owned()),
            ("CODDY_API_TOKEN", TOKEN.to_owned()),
            ("CODDY_RUNNER_TOKEN", RUNNER_TOKEN.to_owned()),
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
    fn the_review_provider_defaults_to_claude_and_can_be_cursor() {
        let default = load(&values()).unwrap();
        let mut cursor = values();
        cursor.insert("CODDY_REVIEW_PROVIDER", " cursor ".to_owned());
        let mut blank = values();
        blank.insert("CODDY_REVIEW_PROVIDER", " ".to_owned());

        assert_eq!(
            default.review.provider,
            reviews::domain::AgentProvider::Claude
        );
        assert_eq!(
            load(&cursor).unwrap().review.provider,
            reviews::domain::AgentProvider::Cursor
        );
        assert_eq!(
            load(&blank).unwrap().review.provider,
            reviews::domain::AgentProvider::Claude
        );
    }

    #[test]
    fn an_unknown_review_provider_stops_startup_and_names_the_choices() {
        for value in ["gpt", "Claude", "claude,cursor", "fake"] {
            let mut values = values();
            values.insert("CODDY_REVIEW_PROVIDER", value.to_owned());

            let error = load(&values).err().expect("startup should fail");

            let text = format!("{error:#}");
            assert!(text.contains("CODDY_REVIEW_PROVIDER"), "{value}: {text}");
            assert!(
                text.contains("claude") && text.contains("cursor"),
                "{value}: {text}"
            );
        }
    }

    #[test]
    fn applies_review_defaults() {
        let config = load(&values()).unwrap();

        assert_eq!(config.review.prompt_id, finder_prompt::PROMPT_ID);
        assert_eq!(config.review.agent_deadline, time::Duration::seconds(600));
        assert_eq!(config.review.max_attempts.get(), 3);
        assert_eq!(config.review.retry_base, time::Duration::seconds(30));
        assert_eq!(config.review.stuck_after, time::Duration::seconds(1800));
        assert_eq!(
            config.review_reconcile_interval,
            std::time::Duration::from_secs(5)
        );
    }

    #[test]
    fn lets_the_review_settings_be_overridden() {
        let mut values = values();
        values.insert("CODDY_REVIEW_AGENT_DEADLINE_SECS", "120".to_owned());
        values.insert("CODDY_REVIEW_MAX_ATTEMPTS", "5".to_owned());
        values.insert("CODDY_REVIEW_RETRY_BACKOFF_SECS", "7".to_owned());
        values.insert("CODDY_REVIEW_RECONCILE_INTERVAL_SECS", "1".to_owned());
        values.insert("CODDY_REVIEW_STUCK_AFTER_SECS", "90".to_owned());

        let config = load(&values).unwrap();

        assert_eq!(config.review.stuck_after, time::Duration::seconds(90));
        assert_eq!(config.review.agent_deadline, time::Duration::seconds(120));
        assert_eq!(config.review.max_attempts.get(), 5);
        assert_eq!(config.review.retry_base, time::Duration::seconds(7));
        assert_eq!(
            config.review_reconcile_interval,
            std::time::Duration::from_secs(1)
        );
    }

    #[test]
    fn a_long_backoff_raises_the_backoff_ceiling_with_it() {
        let mut values = values();
        values.insert("CODDY_REVIEW_RETRY_BACKOFF_SECS", "3600".to_owned());

        let config = load(&values).unwrap();

        assert_eq!(config.review.retry_delay(1), time::Duration::hours(1));
        assert_eq!(config.review.retry_delay(4), time::Duration::hours(1));
    }

    #[test]
    fn unusable_review_settings_stop_startup() {
        for (key, value) in [
            ("CODDY_REVIEW_AGENT_DEADLINE_SECS", "0"),
            ("CODDY_REVIEW_AGENT_DEADLINE_SECS", "soon"),
            ("CODDY_REVIEW_MAX_ATTEMPTS", "0"),
            ("CODDY_REVIEW_MAX_ATTEMPTS", "99999999999"),
            ("CODDY_REVIEW_RETRY_BACKOFF_SECS", "-1"),
            ("CODDY_REVIEW_RECONCILE_INTERVAL_SECS", "0"),
            ("CODDY_REVIEW_STUCK_AFTER_SECS", "0"),
            ("CODDY_REVIEW_STUCK_AFTER_SECS", "never"),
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
        for key in [
            "DATABASE_URL",
            "CODDY_API_TOKEN",
            "CODDY_RUNNER_TOKEN",
            "CODDY_SECRET_KEY",
        ] {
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

    #[test]
    fn the_runner_settings_have_defaults_and_can_be_overridden() {
        let config = load(&values()).unwrap();

        assert_eq!(config.runner_address, "0.0.0.0:3001");
        assert_eq!(config.task_lease, std::time::Duration::from_secs(60));

        let mut values = values();
        values.insert("CODDY_RUNNER_ADDRESS", "0.0.0.0:4001".to_owned());
        values.insert("CODDY_TASK_LEASE_SECS", "90".to_owned());
        let config = load(&values).unwrap();

        assert_eq!(config.runner_address, "0.0.0.0:4001");
        assert_eq!(config.task_lease, std::time::Duration::from_secs(90));
    }

    #[test]
    fn the_runner_token_must_differ_from_the_api_token() {
        let mut values = values();
        values.insert("CODDY_RUNNER_TOKEN", TOKEN.to_owned());

        let error = load(&values).err().expect("startup should fail");

        assert!(error.to_string().contains("must differ"), "{error}");
    }

    #[test]
    fn a_short_runner_token_or_lease_is_refused() {
        for (key, value) in [
            ("CODDY_RUNNER_TOKEN", "short"),
            ("CODDY_TASK_LEASE_SECS", "0"),
            ("CODDY_TASK_LEASE_SECS", "soon"),
        ] {
            let mut values = values();
            values.insert(key, value.to_owned());

            let error = load(&values).err().expect("startup should fail");

            assert!(error.to_string().contains(key), "{key}={value}: {error}");
        }
    }
}
