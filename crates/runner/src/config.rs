use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use provider_fake::Behavior;

pub const DEFAULT_SNAPSHOT_DIR: &str = "/var/lib/coddy/snapshots";
pub const DEFAULT_POLL_INTERVAL_SECS: u64 = 2;
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MIN_TOKEN_CHARS: usize = 32;

#[derive(Clone)]
pub struct RunnerToken(String);

impl RunnerToken {
    pub fn parse(value: &str) -> anyhow::Result<Self> {
        let value = value.trim();
        anyhow::ensure!(
            value.chars().count() >= MIN_TOKEN_CHARS,
            "runner token must have at least {MIN_TOKEN_CHARS} characters"
        );
        Ok(Self(value.to_owned()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RunnerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RunnerToken(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderChoice {
    Fake(Behavior),
}

#[derive(Debug)]
pub struct Config {
    pub backend_url: String,
    pub token: RunnerToken,
    pub runner_id: String,
    pub snapshot_dir: PathBuf,
    pub poll_interval: Duration,
    pub max_output_bytes: usize,
    pub provider: ProviderChoice,
    pub log_filter: String,
}

impl Config {
    pub fn from_source(source: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let required = |key: &str| source(key).with_context(|| format!("{key} is not set"));
        let positive = |key: &str, default: u64| -> anyhow::Result<u64> {
            let Some(raw) = source(key) else {
                return Ok(default);
            };
            match raw.trim().parse::<u64>() {
                Ok(value) if value > 0 => Ok(value),
                _ => anyhow::bail!("{key} must be a positive whole number"),
            }
        };
        let backend_url = required("CODDY_BACKEND_URL")?;
        let backend_url = backend_url.trim_end_matches('/').to_owned();
        anyhow::ensure!(
            backend_url.starts_with("http://") || backend_url.starts_with("https://"),
            "CODDY_BACKEND_URL must start with http:// or https://"
        );
        let snapshot_dir = match source("CODDY_SNAPSHOT_DIR") {
            Some(dir) if dir.trim().is_empty() => {
                anyhow::bail!("CODDY_SNAPSHOT_DIR must not be empty")
            }
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(DEFAULT_SNAPSHOT_DIR),
        };
        anyhow::ensure!(
            snapshot_dir.is_absolute(),
            "CODDY_SNAPSHOT_DIR must be an absolute path"
        );
        let provider = match source("CODDY_RUNNER_PROVIDER").as_deref() {
            None | Some("fake") => {
                let behavior = match source("CODDY_FAKE_BEHAVIOR") {
                    None => Behavior::Ok,
                    Some(raw) => Behavior::parse(raw.trim())
                        .context("CODDY_FAKE_BEHAVIOR must be ok, slow or crash")?,
                };
                ProviderChoice::Fake(behavior)
            }
            Some(_) => anyhow::bail!("CODDY_RUNNER_PROVIDER must be fake"),
        };
        Ok(Self {
            backend_url,
            token: RunnerToken::parse(&required("CODDY_RUNNER_TOKEN")?)
                .context("CODDY_RUNNER_TOKEN is invalid")?,
            runner_id: source("CODDY_RUNNER_ID")
                .or_else(|| source("HOSTNAME"))
                .unwrap_or_else(|| "runner".to_owned()),
            snapshot_dir,
            poll_interval: Duration::from_secs(positive(
                "CODDY_RUNNER_POLL_INTERVAL_SECS",
                DEFAULT_POLL_INTERVAL_SECS,
            )?),
            max_output_bytes: usize::try_from(positive(
                "CODDY_RUNNER_MAX_OUTPUT_BYTES",
                u64::try_from(DEFAULT_MAX_OUTPUT_BYTES).unwrap_or(u64::MAX),
            )?)
            .context("CODDY_RUNNER_MAX_OUTPUT_BYTES is too large")?,
            provider,
            log_filter: source("LOG_FILTER").unwrap_or_else(|| "info".to_owned()),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use provider_fake::Behavior;

    use super::{Config, ProviderChoice};

    const TOKEN: &str = "fedcba9876543210fedcba9876543210";

    fn values() -> HashMap<&'static str, String> {
        HashMap::from([
            ("CODDY_BACKEND_URL", "http://backend:3001/".to_owned()),
            ("CODDY_RUNNER_TOKEN", TOKEN.to_owned()),
        ])
    }

    fn load(values: &HashMap<&'static str, String>) -> anyhow::Result<Config> {
        Config::from_source(|key| values.get(key).cloned())
    }

    #[test]
    fn applies_defaults_and_trims_the_url() {
        let config = load(&values()).unwrap();

        assert_eq!(config.backend_url, "http://backend:3001");
        assert_eq!(config.runner_id, "runner");
        assert_eq!(
            config.snapshot_dir,
            std::path::PathBuf::from("/var/lib/coddy/snapshots")
        );
        assert_eq!(config.provider, ProviderChoice::Fake(Behavior::Ok));
        assert_eq!(config.max_output_bytes, 1024 * 1024);
    }

    #[test]
    fn the_container_hostname_names_the_runner() {
        let mut values = values();
        values.insert("HOSTNAME", "3f2a9c".to_owned());

        assert_eq!(load(&values).unwrap().runner_id, "3f2a9c");

        values.insert("CODDY_RUNNER_ID", "own-name".to_owned());

        assert_eq!(load(&values).unwrap().runner_id, "own-name");
    }

    #[test]
    fn unusable_settings_stop_startup() {
        for (key, value) in [
            ("CODDY_BACKEND_URL", "backend:3001"),
            ("CODDY_RUNNER_TOKEN", "short"),
            ("CODDY_SNAPSHOT_DIR", "snapshots"),
            ("CODDY_SNAPSHOT_DIR", ""),
            ("CODDY_RUNNER_POLL_INTERVAL_SECS", "0"),
            ("CODDY_RUNNER_MAX_OUTPUT_BYTES", "lots"),
            ("CODDY_RUNNER_PROVIDER", "claude"),
            ("CODDY_FAKE_BEHAVIOR", "explode"),
        ] {
            let mut values = values();
            values.insert(key, value.to_owned());

            let error = load(&values).expect_err("startup should fail");

            assert!(error.to_string().contains(key), "{key}={value}: {error}");
        }
    }

    #[test]
    fn each_required_value_stops_startup_when_missing() {
        for key in ["CODDY_BACKEND_URL", "CODDY_RUNNER_TOKEN"] {
            let mut values = values();
            values.remove(key);

            let error = load(&values).expect_err("startup should fail");

            assert!(error.to_string().contains(key), "{key}: {error}");
        }
    }

    #[test]
    fn the_token_never_shows_in_debug_output() {
        let config = load(&values()).unwrap();

        assert!(!format!("{config:?}").contains(TOKEN));
    }
}
