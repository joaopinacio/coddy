use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::credential::{CredentialError, SignIn};
use crate::hooks::{self, DEFAULT_HOOKS_FILE, HooksError};

pub const DEFAULT_PROGRAM: &str = "/usr/local/bin/cursor-agent";
pub const DEFAULT_WORK_DIR: &str = "/tmp";
pub const DEFAULT_MAX_STREAM_BYTES: usize = 32 * 1024 * 1024;
pub const AUTH_FILE_KEY: &str = "CODDY_CURSOR_AUTH_FILE";

const PROXY_KEYS: [&str; 6] = [
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Ask,
    Plan,
    Agent,
}

impl Mode {
    pub(crate) fn flag(self) -> Option<&'static str> {
        match self {
            Self::Ask => Some("ask"),
            Self::Plan => Some("plan"),
            Self::Agent => None,
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "ask" => Some(Self::Ask),
            "plan" => Some(Self::Plan),
            "agent" => Some(Self::Agent),
            _ => None,
        }
    }
}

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
            c.is_ascii_alphanumeric()
                || matches!(c, '.' | '-' | '_' | '[' | ']' | ':' | '/' | '=' | ',')
        })
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("set {AUTH_FILE_KEY} to the auth.json written by `cursor-agent login`")]
    MissingAuthFile,
    #[error(transparent)]
    Credential(#[from] CredentialError),
    #[error(transparent)]
    Hooks(#[from] HooksError),
    #[error("{key} is invalid")]
    Invalid { key: &'static str },
}

#[derive(Debug, Clone)]
pub struct CursorConfig {
    pub(crate) program: PathBuf,
    pub(crate) auth_file: PathBuf,
    pub(crate) hooks_file: PathBuf,
    pub(crate) proxy: Vec<(String, String)>,
    pub(crate) model: Option<String>,
    pub(crate) mode: Mode,
    pub(crate) work_dir: PathBuf,
    pub(crate) max_stream_bytes: usize,
    pub(crate) clock: fn() -> u64,
}

impl CursorConfig {
    pub fn new(auth_file: impl Into<PathBuf>) -> Self {
        Self {
            program: PathBuf::from(DEFAULT_PROGRAM),
            auth_file: auth_file.into(),
            hooks_file: PathBuf::from(DEFAULT_HOOKS_FILE),
            proxy: Vec::new(),
            model: None,
            mode: Mode::Ask,
            work_dir: PathBuf::from(DEFAULT_WORK_DIR),
            max_stream_bytes: DEFAULT_MAX_STREAM_BYTES,
            clock: unix_now,
        }
    }

    #[must_use]
    pub fn program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = program.into();
        self
    }

    #[must_use]
    pub fn hooks_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.hooks_file = path.into();
        self
    }

    #[must_use]
    pub fn work_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.work_dir = dir.into();
        self
    }

    #[must_use]
    pub fn model(mut self, model: &str) -> Self {
        self.model = Some(model.to_owned());
        self
    }

    #[must_use]
    pub fn mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self
    }

    #[must_use]
    pub fn proxy(mut self, key: &str, value: &str) -> Self {
        self.proxy.push((key.to_owned(), value.to_owned()));
        self
    }

    #[must_use]
    pub fn max_stream_bytes(mut self, bytes: usize) -> Self {
        self.max_stream_bytes = bytes;
        self
    }

    #[must_use]
    pub fn clock(mut self, clock: fn() -> u64) -> Self {
        self.clock = clock;
        self
    }

    pub fn from_source(source: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        Self::from_source_with_clock(source, unix_now)
    }

    pub fn from_source_with_clock(
        source: impl Fn(&str) -> Option<String>,
        clock: fn() -> u64,
    ) -> Result<Self, ConfigError> {
        let source = |key: &str| source(key).filter(|value| !value.trim().is_empty());
        let auth_file = source(AUTH_FILE_KEY).ok_or(ConfigError::MissingAuthFile)?;
        let mut config = Self::new(absolute(AUTH_FILE_KEY, &auth_file)?).clock(clock);
        SignIn::read(&config.auth_file)?.ensure_fresh(clock())?;
        if let Some(raw) = source("CODDY_CURSOR_HOOKS_FILE") {
            config.hooks_file = absolute("CODDY_CURSOR_HOOKS_FILE", &raw)?;
        }
        hooks::verify(&config.hooks_file)?;
        if let Some(raw) = source("CODDY_CURSOR_BIN") {
            config.program = absolute("CODDY_CURSOR_BIN", &raw)?;
        }
        if let Some(raw) = source("CODDY_CURSOR_WORK_DIR") {
            config.work_dir = absolute("CODDY_CURSOR_WORK_DIR", &raw)?;
        }
        if let Some(raw) = source("CODDY_CURSOR_MODEL") {
            let model = raw.trim();
            if !valid_model(model) {
                return Err(ConfigError::Invalid {
                    key: "CODDY_CURSOR_MODEL",
                });
            }
            config.model = Some(model.to_owned());
        }
        if let Some(raw) = source("CODDY_CURSOR_MODE") {
            config.mode = Mode::parse(raw.trim()).ok_or(ConfigError::Invalid {
                key: "CODDY_CURSOR_MODE",
            })?;
        }
        if let Some(raw) = source("CODDY_CURSOR_MAX_STREAM_BYTES") {
            config.max_stream_bytes = match raw.trim().parse::<usize>() {
                Ok(bytes) if bytes > 0 => bytes,
                _ => {
                    return Err(ConfigError::Invalid {
                        key: "CODDY_CURSOR_MAX_STREAM_BYTES",
                    });
                }
            };
        }
        for key in PROXY_KEYS {
            if let Some(value) = source(key) {
                config.proxy.push((key.to_owned(), value.trim().to_owned()));
            }
        }
        Ok(config)
    }
}
