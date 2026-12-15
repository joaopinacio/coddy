use std::ffi::OsStr;
use std::process::{ExitStatus, Stdio};

use anyhow::Context;
use repo_cache::domain::{AccessToken, CacheError};
use tokio::process::Command;

use crate::classify;
use crate::config::GitCacheConfig;

const CHILD_PATH: &str = "/usr/local/bin:/usr/bin:/bin";
const TOKEN_VARIABLE: &str = "CODDY_GIT_TOKEN";
const CREDENTIAL_HELPER: &str = "!f() { test \"$1\" = get && printf 'username=x-access-token\\npassword=%s\\n' \"$CODDY_GIT_TOKEN\"; }; f";
const LOW_SPEED_LIMIT_BYTES: &str = "1000";
const LOW_SPEED_TIME_SECONDS: &str = "60";

pub(crate) struct Finished {
    pub(crate) status: ExitStatus,
    pub(crate) stderr: Vec<u8>,
}

pub(crate) fn accept_token(token: &AccessToken) -> Result<(), CacheError> {
    let value = token.expose();
    if value.is_empty() || !value.chars().all(|c| c.is_ascii_graphic()) {
        return Err(CacheError::Unexpected(anyhow::anyhow!(
            "the access token is empty or has characters git cannot carry"
        )));
    }
    Ok(())
}

fn settings(config: &GitCacheConfig, with_credentials: bool) -> Vec<(String, String)> {
    let mut pairs = vec![
        ("core.hooksPath".to_owned(), "/dev/null".to_owned()),
        ("protocol.allow".to_owned(), "never".to_owned()),
        (
            format!("protocol.{}.allow", config.scheme.name()),
            "always".to_owned(),
        ),
        ("transfer.fsckObjects".to_owned(), "true".to_owned()),
        ("fetch.recurseSubmodules".to_owned(), "false".to_owned()),
        ("gc.autoDetach".to_owned(), "false".to_owned()),
        (
            "http.lowSpeedLimit".to_owned(),
            LOW_SPEED_LIMIT_BYTES.to_owned(),
        ),
        (
            "http.lowSpeedTime".to_owned(),
            LOW_SPEED_TIME_SECONDS.to_owned(),
        ),
    ];
    if with_credentials {
        pairs.push((
            format!("credential.{}.helper", config.base_url),
            CREDENTIAL_HELPER.to_owned(),
        ));
    }
    pairs
}

pub(crate) async fn run(
    config: &GitCacheConfig,
    token: Option<&AccessToken>,
    args: &[&OsStr],
) -> Result<Finished, CacheError> {
    let pairs = settings(
        config,
        token.is_some() && config.scheme.carries_credentials(),
    );
    let mut command = Command::new(&config.program);
    command
        .env_clear()
        .env("PATH", CHILD_PATH)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PROTOCOL_FROM_USER", "0")
        .env("GIT_CONFIG_COUNT", pairs.len().to_string());
    for (index, (key, value)) in pairs.iter().enumerate() {
        command
            .env(format!("GIT_CONFIG_KEY_{index}"), key)
            .env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    if let Some(token) = token.filter(|_| config.scheme.carries_credentials()) {
        command.env(TOKEN_VARIABLE, token.expose());
    }
    command
        .args(args)
        .current_dir(&config.root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = command
        .spawn()
        .context("starting git")
        .map_err(CacheError::Unexpected)?
        .wait_with_output()
        .await
        .context("waiting for git")
        .map_err(CacheError::Unexpected)?;
    Ok(Finished {
        status: output.status,
        stderr: output.stderr,
    })
}

pub(crate) async fn run_checked(
    config: &GitCacheConfig,
    token: Option<&AccessToken>,
    action: &str,
    args: &[&OsStr],
) -> Result<(), CacheError> {
    let finished = run(config, token, args).await?;
    if finished.status.success() {
        Ok(())
    } else {
        Err(classify::failure(action, &finished.stderr, token))
    }
}
