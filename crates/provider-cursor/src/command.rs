use std::path::Path;

use provider::process::ProcessSpec;

use crate::config::CursorConfig;
use crate::prompts::Prompt;

const LOCALE: &str = "C.UTF-8";
pub(crate) const CONFIG_FILE: &str = r#"{"version":1,"permissions":{"allow":[],"deny":["Shell(*)","Write(**)","Delete(**)","WebFetch(*)","Mcp(*:*)"]},"approvalMode":"allowlist"}"#;

pub(crate) fn auth_path(home: &Path) -> std::path::PathBuf {
    home.join(".config").join("cursor").join("auth.json")
}

pub(crate) fn config_path(home: &Path) -> std::path::PathBuf {
    home.join(".cursor").join("cli-config.json")
}

pub(crate) fn build(
    config: &CursorConfig,
    prompt: &Prompt,
    snapshot: &Path,
    home: &Path,
) -> ProcessSpec {
    let mut spec = ProcessSpec::new(&config.program)
        .arg("--print")
        .arg("--output-format")
        .arg("stream-json")
        .arg("--trust")
        .arg("--sandbox")
        .arg("disabled")
        .arg("--disable-auto-update")
        .arg("--disable-project-configs")
        .arg("--disable-indexing")
        .arg("--exclude-workspace-context")
        .arg("--workspace")
        .arg(snapshot);
    if let Some(mode) = config.mode.flag() {
        spec = spec.arg("--mode").arg(mode);
    }
    if let Some(model) = &config.model {
        spec = spec.arg("--model").arg(model);
    }
    let home_text = home.to_string_lossy();
    let under = |tail: &str| format!("{home_text}/{tail}");
    spec = spec
        .arg(&prompt.text)
        .cwd(snapshot)
        .env("HOME", &home_text)
        .env("XDG_CONFIG_HOME", &under(".config"))
        .env("XDG_DATA_HOME", &under(".local/share"))
        .env("XDG_CACHE_HOME", &under(".cache"))
        .env("CURSOR_CONFIG_DIR", &under(".cursor"))
        .env("CURSOR_DATA_DIR", &under(".cursor"))
        .env("TMPDIR", &under("tmp"))
        .env("NODE_COMPILE_CACHE", &under(".cache/node-compile"))
        .env("AGENT_CLI_CREDENTIAL_STORE", "file")
        .env("NO_OPEN_BROWSER", "1")
        .env("NODE_USE_ENV_PROXY", "1")
        .env("NO_COLOR", "1")
        .env("LANG", LOCALE);
    for (key, value) in &config.proxy {
        spec = spec.env(key, value);
    }
    spec
}
