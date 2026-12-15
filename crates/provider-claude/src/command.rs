use std::path::Path;

use provider::process::ProcessSpec;

use crate::config::ClaudeConfig;
use crate::prompts::Prompt;

const TOOLS: &str = "Read,Grep,Glob";
const DENIED_TOOLS: &str =
    "Bash,Edit,Write,MultiEdit,NotebookEdit,WebFetch,WebSearch,Task,Agent,mcp__*";
const LOCALE: &str = "C.UTF-8";
const SWITCHES: [&str; 14] = [
    "DISABLE_TELEMETRY",
    "DISABLE_ERROR_REPORTING",
    "DISABLE_FEEDBACK_COMMAND",
    "DISABLE_AUTOUPDATER",
    "DISABLE_UPDATES",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    "CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY",
    "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
    "CLAUDE_CODE_DISABLE_CLAUDE_MDS",
    "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
    "CLAUDE_CODE_DISABLE_TERMINAL_TITLE",
    "CLAUDE_CODE_DISABLE_FILE_CHECKPOINTING",
    "CLAUDE_CODE_SKIP_PROMPT_HISTORY",
    "ENABLE_CLAUDEAI_MCP_SERVERS",
];

pub(crate) fn build(
    config: &ClaudeConfig,
    prompt: &Prompt,
    snapshot: &Path,
    home: &Path,
) -> ProcessSpec {
    let mut spec = ProcessSpec::new(&config.program)
        .arg("-p")
        .arg("--output-format")
        .arg("json")
        .arg("--tools")
        .arg(TOOLS)
        .arg("--allowedTools")
        .arg(TOOLS)
        .arg("--disallowedTools")
        .arg(DENIED_TOOLS)
        .arg("--permission-mode")
        .arg("dontAsk")
        .arg("--permission-prompts")
        .arg("none")
        .arg("--max-turns")
        .arg(config.max_turns.to_string())
        .arg("--strict-mcp-config")
        .arg("--setting-sources")
        .arg("user")
        .arg("--no-session-persistence")
        .arg("--disable-slash-commands");
    if let Some(model) = &config.model {
        spec = spec.arg("--model").arg(model);
    }
    if let Some(schema) = &prompt.json_schema {
        spec = spec.arg("--json-schema").arg(schema);
    }
    spec = spec
        .cwd(snapshot)
        .stdin(prompt.text.clone().into_bytes())
        .env("HOME", &home.to_string_lossy())
        .env("LANG", LOCALE)
        .env(
            config.credential.env_name(),
            config.credential.secret().expose(),
        );
    for name in SWITCHES {
        let value = if name == "ENABLE_CLAUDEAI_MCP_SERVERS" {
            "false"
        } else {
            "1"
        };
        spec = spec.env(name, value);
    }
    for (key, value) in &config.proxy {
        spec = spec.env(key, value);
    }
    spec
}
