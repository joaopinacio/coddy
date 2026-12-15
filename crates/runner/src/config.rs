use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use provider_claude::ClaudeConfig;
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

#[derive(Debug, Clone)]
pub enum ProviderChoice {
    Fake(Behavior),
    Claude(ClaudeConfig),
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
                        .context("CODDY_FAKE_BEHAVIOR must be ok, slow, crash, finder, finder-fabricated or finder-invalid")?,
                };
                ProviderChoice::Fake(behavior)
            }
            Some("claude") => ProviderChoice::Claude(
                ClaudeConfig::from_source(&source)
                    .context("CODDY_RUNNER_PROVIDER=claude is not usable")?,
            ),
            Some(_) => anyhow::bail!("CODDY_RUNNER_PROVIDER must be fake or claude"),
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
        assert!(matches!(
            config.provider,
            ProviderChoice::Fake(Behavior::Ok)
        ));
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
            ("CODDY_RUNNER_PROVIDER", "gpt"),
            ("CODDY_FAKE_BEHAVIOR", "explode"),
        ] {
            let mut values = values();
            values.insert(key, value.to_owned());

            let error = load(&values).expect_err("startup should fail");

            assert!(error.to_string().contains(key), "{key}={value}: {error}");
        }
    }

    const OAUTH: &str = "sk-ant-oat01-TESTONLYtestonlyTESTONLY0123456789abcdefghij";

    fn claude_values() -> HashMap<&'static str, String> {
        let mut values = values();
        values.insert("CODDY_RUNNER_PROVIDER", "claude".to_owned());
        values
    }

    #[test]
    fn the_claude_provider_starts_with_an_oauth_token_or_an_api_key() {
        for (key, value) in [
            ("CLAUDE_CODE_OAUTH_TOKEN", OAUTH),
            (
                "ANTHROPIC_API_KEY",
                "sk-ant-api03-TESTONLYtestonly0123456789",
            ),
        ] {
            let mut values = claude_values();
            values.insert(key, value.to_owned());

            let config = load(&values).unwrap();

            assert!(
                matches!(config.provider, ProviderChoice::Claude(_)),
                "{key}"
            );
        }
    }

    #[test]
    fn the_claude_provider_without_a_credential_fails_fast_and_names_what_to_set() {
        let error = load(&claude_values()).expect_err("startup should fail");

        let text = format!("{error:#}");
        assert!(text.contains("CODDY_RUNNER_PROVIDER=claude"), "{text}");
        assert!(text.contains("CLAUDE_CODE_OAUTH_TOKEN"), "{text}");
        assert!(text.contains("ANTHROPIC_API_KEY"), "{text}");
    }

    #[test]
    fn the_claude_provider_with_both_credentials_fails_without_printing_either() {
        let mut values = claude_values();
        values.insert("CLAUDE_CODE_OAUTH_TOKEN", OAUTH.to_owned());
        values.insert(
            "ANTHROPIC_API_KEY",
            "sk-ant-api03-OTHERSECRETvalue".to_owned(),
        );

        let error = load(&values).expect_err("startup should fail");

        let text = format!("{error:#}");
        assert!(text.contains("only one"), "{text}");
        assert!(
            !text.contains(OAUTH) && !text.contains("OTHERSECRET"),
            "{text}"
        );
    }

    #[test]
    fn the_claude_settings_and_proxy_come_from_the_runner_environment() {
        let mut values = claude_values();
        values.insert("CLAUDE_CODE_OAUTH_TOKEN", OAUTH.to_owned());
        values.insert("CODDY_CLAUDE_MAX_TURNS", "9".to_owned());
        values.insert("HTTPS_PROXY", "http://egress-proxy:3128".to_owned());

        let config = load(&values).unwrap();

        let ProviderChoice::Claude(claude) = config.provider else {
            panic!("expected the claude provider");
        };
        let debug = format!("{claude:?}");
        assert!(debug.contains("max_turns: 9"), "{debug}");
        assert!(debug.contains("egress-proxy:3128"), "{debug}");
    }

    #[test]
    fn a_bad_claude_setting_stops_startup_with_its_key() {
        let mut values = claude_values();
        values.insert("CLAUDE_CODE_OAUTH_TOKEN", OAUTH.to_owned());
        values.insert("CODDY_CLAUDE_MAX_TURNS", "0".to_owned());

        let error = load(&values).expect_err("startup should fail");

        assert!(format!("{error:#}").contains("CODDY_CLAUDE_MAX_TURNS"));
    }

    #[test]
    fn the_fake_provider_ignores_credentials_in_the_environment() {
        let mut values = values();
        values.insert("CLAUDE_CODE_OAUTH_TOKEN", OAUTH.to_owned());
        values.insert("ANTHROPIC_API_KEY", "both-set-on-purpose".to_owned());

        let config = load(&values).unwrap();

        assert!(matches!(config.provider, ProviderChoice::Fake(_)));
        assert!(!format!("{config:?}").contains(OAUTH));
    }

    #[test]
    fn the_credential_never_shows_in_the_debug_output_of_the_config() {
        let mut values = claude_values();
        values.insert("CLAUDE_CODE_OAUTH_TOKEN", OAUTH.to_owned());

        let config = load(&values).unwrap();

        assert!(!format!("{config:?}").contains(OAUTH));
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
