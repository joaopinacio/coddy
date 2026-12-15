use std::path::PathBuf;

use crate::credential::{Credential, CredentialError};

pub const DEFAULT_PROGRAM: &str = "/usr/local/bin/claude";
pub const DEFAULT_WORK_DIR: &str = "/tmp";
pub const DEFAULT_MAX_TURNS: u32 = 30;

const PROXY_KEYS: [&str; 6] = [
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
];

fn absolute(key: &'static str, raw: &str) -> Result<PathBuf, ConfigError> {
    let path = PathBuf::from(raw.trim());
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(ConfigError::Invalid { key })
    }
}

fn valid_model(model: &str) -> bool {
    model
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && model.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '[' | ']' | ':' | '/')
        })
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error(transparent)]
    Credential(#[from] CredentialError),
    #[error("{key} is invalid")]
    Invalid { key: &'static str },
}

#[derive(Debug, Clone)]
pub struct ClaudeConfig {
    pub(crate) program: PathBuf,
    pub(crate) credential: Credential,
    pub(crate) proxy: Vec<(String, String)>,
    pub(crate) model: Option<String>,
    pub(crate) max_turns: u32,
    pub(crate) work_dir: PathBuf,
}

impl ClaudeConfig {
    pub fn new(credential: Credential) -> Self {
        Self {
            program: PathBuf::from(DEFAULT_PROGRAM),
            credential,
            proxy: Vec::new(),
            model: None,
            max_turns: DEFAULT_MAX_TURNS,
            work_dir: PathBuf::from(DEFAULT_WORK_DIR),
        }
    }

    #[must_use]
    pub fn program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = program.into();
        self
    }

    #[must_use]
    pub fn work_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.work_dir = dir.into();
        self
    }

    #[must_use]
    pub fn max_turns(mut self, turns: u32) -> Self {
        self.max_turns = turns;
        self
    }

    #[must_use]
    pub fn model(mut self, model: &str) -> Self {
        self.model = Some(model.to_owned());
        self
    }

    #[must_use]
    pub fn proxy(mut self, key: &str, value: &str) -> Self {
        self.proxy.push((key.to_owned(), value.to_owned()));
        self
    }

    pub fn from_source(source: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let source = |key: &str| source(key).filter(|value| !value.trim().is_empty());
        let mut config = Self::new(Credential::from_source(source)?);
        if let Some(raw) = source("CODDY_CLAUDE_BIN") {
            config.program = absolute("CODDY_CLAUDE_BIN", &raw)?;
        }
        if let Some(raw) = source("CODDY_CLAUDE_WORK_DIR") {
            config.work_dir = absolute("CODDY_CLAUDE_WORK_DIR", &raw)?;
        }
        if let Some(raw) = source("CODDY_CLAUDE_MAX_TURNS") {
            config.max_turns = match raw.trim().parse::<u32>() {
                Ok(turns) if turns > 0 => turns,
                _ => {
                    return Err(ConfigError::Invalid {
                        key: "CODDY_CLAUDE_MAX_TURNS",
                    });
                }
            };
        }
        if let Some(raw) = source("CODDY_CLAUDE_MODEL") {
            let model = raw.trim();
            if !valid_model(model) {
                return Err(ConfigError::Invalid {
                    key: "CODDY_CLAUDE_MODEL",
                });
            }
            config.model = Some(model.to_owned());
        }
        for key in PROXY_KEYS {
            if let Some(value) = source(key) {
                config.proxy.push((key.to_owned(), value.trim().to_owned()));
            }
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use super::{ClaudeConfig, ConfigError};
    use crate::credential::CredentialError;

    fn load(values: &[(&str, &str)]) -> Result<ClaudeConfig, ConfigError> {
        let map: HashMap<&str, String> =
            values.iter().map(|(k, v)| (*k, (*v).to_owned())).collect();
        ClaudeConfig::from_source(|key| map.get(key).cloned())
    }

    const TOKEN: (&str, &str) = ("CLAUDE_CODE_OAUTH_TOKEN", "sk-ant-oat01-abc");

    #[test]
    fn defaults_apply_when_only_the_credential_is_set() {
        let config = load(&[TOKEN]).unwrap();

        assert_eq!(config.program, PathBuf::from("/usr/local/bin/claude"));
        assert_eq!(config.work_dir, PathBuf::from("/tmp"));
        assert_eq!(config.max_turns, 30);
        assert_eq!(config.model, None);
        assert!(config.proxy.is_empty());
    }

    #[test]
    fn settings_and_the_proxy_variables_are_read_from_the_source() {
        let config = load(&[
            TOKEN,
            ("CODDY_CLAUDE_BIN", "/opt/claude"),
            ("CODDY_CLAUDE_WORK_DIR", "/scratch"),
            ("CODDY_CLAUDE_MAX_TURNS", "12"),
            ("CODDY_CLAUDE_MODEL", "claude-sonnet-5"),
            ("HTTPS_PROXY", "http://egress-proxy:3128"),
            ("http_proxy", "http://egress-proxy:3128"),
            ("NO_PROXY", "backend"),
            ("HTTP_PROXY", ""),
            ("UNRELATED", "x"),
        ])
        .unwrap();

        assert_eq!(config.program, PathBuf::from("/opt/claude"));
        assert_eq!(config.work_dir, PathBuf::from("/scratch"));
        assert_eq!(config.max_turns, 12);
        assert_eq!(config.model.as_deref(), Some("claude-sonnet-5"));
        let mut proxy = config.proxy.clone();
        proxy.sort();
        assert_eq!(
            proxy,
            vec![
                (
                    "HTTPS_PROXY".to_owned(),
                    "http://egress-proxy:3128".to_owned()
                ),
                ("NO_PROXY".to_owned(), "backend".to_owned()),
                (
                    "http_proxy".to_owned(),
                    "http://egress-proxy:3128".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn blank_settings_count_as_unset_because_compose_passes_empty_values() {
        let config = load(&[
            TOKEN,
            ("CODDY_CLAUDE_BIN", ""),
            ("CODDY_CLAUDE_WORK_DIR", " "),
            ("CODDY_CLAUDE_MAX_TURNS", ""),
            ("CODDY_CLAUDE_MODEL", ""),
        ])
        .unwrap();

        assert_eq!(config.program, PathBuf::from("/usr/local/bin/claude"));
        assert_eq!(config.work_dir, PathBuf::from("/tmp"));
        assert_eq!(config.max_turns, 30);
        assert_eq!(config.model, None);
    }

    #[test]
    fn a_missing_credential_stops_the_configuration() {
        assert_eq!(
            load(&[]).unwrap_err(),
            ConfigError::Credential(CredentialError::Missing)
        );
    }

    #[test]
    fn unusable_settings_are_refused_with_their_key() {
        for (key, value) in [
            ("CODDY_CLAUDE_MAX_TURNS", "0"),
            ("CODDY_CLAUDE_MAX_TURNS", "many"),
            ("CODDY_CLAUDE_BIN", "relative/claude"),
            ("CODDY_CLAUDE_WORK_DIR", "relative"),
            ("CODDY_CLAUDE_MODEL", "--dangerously-skip-permissions"),
            ("CODDY_CLAUDE_MODEL", "two words"),
        ] {
            let error = load(&[TOKEN, (key, value)]).unwrap_err();

            assert_eq!(
                error.to_string(),
                format!("{key} is invalid"),
                "{key}={value}"
            );
        }
    }
}
