use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use provider::ProviderError;
use provider_claude::envelope;

use crate::support::{Fake, OAUTH_SECRET, PROMPT_TEXT, SCHEMA, SUCCESS, exists};

fn env_names(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name.to_owned()))
        .filter(|name| !["PWD", "OLDPWD", "SHLVL", "_"].contains(&name.as_str()))
        .collect()
}

fn env_value(text: &str, name: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.strip_prefix(&format!("{name}=")).map(str::to_owned))
}

#[tokio::test]
async fn the_prompt_reaches_claude_over_stdin_and_never_argv() {
    let fake = Fake::new(SUCCESS, "", 0);

    fake.run("review").await.unwrap();

    let recorded = fake.recorded();
    assert_eq!(recorded.read("stdin"), PROMPT_TEXT);
    assert!(
        !recorded.args().iter().any(|arg| arg.contains(PROMPT_TEXT)),
        "{:?}",
        recorded.args()
    );
}

#[tokio::test]
async fn claude_runs_inside_the_snapshot_directory() {
    let fake = Fake::new(SUCCESS, "", 0);

    fake.run("review").await.unwrap();

    let expected = std::fs::canonicalize(fake.snapshot.path()).unwrap();
    assert_eq!(
        fake.recorded().read("cwd").trim(),
        expected.to_str().unwrap()
    );
}

#[tokio::test]
async fn claude_gets_read_only_tools_a_mode_that_never_prompts_and_no_mcp_or_project_settings() {
    let fake = Fake::new(SUCCESS, "", 0);

    fake.run("review").await.unwrap();

    let args = fake.recorded().args();
    let pair = |flag: &str, value: &str| {
        args.windows(2)
            .any(|window| window[0] == flag && window[1] == value)
    };
    assert!(args.contains(&"-p".to_owned()), "{args:?}");
    assert!(pair("--output-format", "json"), "{args:?}");
    assert!(pair("--tools", "Read,Grep,Glob"), "{args:?}");
    assert!(pair("--allowedTools", "Read,Grep,Glob"), "{args:?}");
    assert!(pair("--permission-mode", "dontAsk"), "{args:?}");
    assert!(pair("--permission-prompts", "none"), "{args:?}");
    assert!(pair("--setting-sources", "user"), "{args:?}");
    assert!(args.contains(&"--strict-mcp-config".to_owned()), "{args:?}");
    assert!(
        args.contains(&"--no-session-persistence".to_owned()),
        "{args:?}"
    );
    assert!(
        args.contains(&"--disable-slash-commands".to_owned()),
        "{args:?}"
    );
    let disallowed = args
        .windows(2)
        .find(|window| window[0] == "--disallowedTools")
        .map(|window| window[1].clone())
        .unwrap_or_default();
    for denied in [
        "Bash",
        "Edit",
        "Write",
        "WebFetch",
        "WebSearch",
        "Task",
        "mcp__*",
    ] {
        assert!(
            disallowed.split(',').any(|item| item == denied),
            "{denied} in {disallowed}"
        );
    }
    for forbidden in [
        "bypassPermissions",
        "--dangerously-skip-permissions",
        "acceptEdits",
        "--mcp-config",
        "--add-dir",
    ] {
        assert!(
            !args.iter().any(|arg| arg == forbidden),
            "{forbidden} in {args:?}"
        );
    }
}

#[tokio::test]
async fn turns_and_model_come_from_the_configuration_and_the_default_model_is_left_alone() {
    let fake = Fake::new(SUCCESS, "", 0);
    fake.run("review").await.unwrap();
    let defaults = fake.recorded().args();

    fake.run_with(
        fake.config().max_turns(7).model("claude-sonnet-5"),
        "review",
        Duration::from_secs(20),
    )
    .await
    .unwrap();
    let configured = fake.recorded().args();

    let value = |args: &[String], flag: &str| {
        args.windows(2)
            .find(|window| window[0] == flag)
            .map(|window| window[1].clone())
    };
    assert_eq!(value(&defaults, "--max-turns"), Some("30".to_owned()));
    assert_eq!(value(&defaults, "--model"), None);
    assert_eq!(value(&configured, "--max-turns"), Some("7".to_owned()));
    assert_eq!(
        value(&configured, "--model"),
        Some("claude-sonnet-5".to_owned())
    );
}

#[tokio::test]
async fn the_json_schema_of_a_prompt_is_passed_to_claude() {
    let structured = r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":1,"num_turns":1,"result":"","structured_output":{"findings":[]},"usage":{"input_tokens":1,"output_tokens":1}}"#;
    let fake = Fake::new(structured, "", 0);

    fake.run("structured").await.unwrap();

    let args = fake.recorded().args();
    assert!(
        args.windows(2)
            .any(|w| w[0] == "--json-schema" && w[1] == SCHEMA),
        "{args:?}"
    );
}

#[tokio::test]
async fn the_environment_is_an_explicit_allowlist() {
    let fake = Fake::new(SUCCESS, "", 0);
    let config = fake
        .config()
        .proxy("HTTPS_PROXY", "http://egress-proxy:3128")
        .proxy("HTTP_PROXY", "http://egress-proxy:3128")
        .proxy("NO_PROXY", "backend,localhost");

    fake.run_with(config, "review", Duration::from_secs(20))
        .await
        .unwrap();

    let env = fake.recorded().read("env");
    let expected: BTreeSet<String> = [
        "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
        "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
        "CLAUDE_CODE_DISABLE_CLAUDE_MDS",
        "CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY",
        "CLAUDE_CODE_DISABLE_FILE_CHECKPOINTING",
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
        "CLAUDE_CODE_DISABLE_TERMINAL_TITLE",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_SKIP_PROMPT_HISTORY",
        "DISABLE_AUTOUPDATER",
        "DISABLE_ERROR_REPORTING",
        "DISABLE_FEEDBACK_COMMAND",
        "DISABLE_TELEMETRY",
        "DISABLE_UPDATES",
        "ENABLE_CLAUDEAI_MCP_SERVERS",
        "HOME",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "LANG",
        "NO_PROXY",
        "PATH",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(env_names(&env), expected, "{env}");
    assert_eq!(
        env_value(&env, "CLAUDE_CODE_OAUTH_TOKEN"),
        Some(OAUTH_SECRET.to_owned())
    );
    assert_eq!(env_value(&env, "DISABLE_TELEMETRY"), Some("1".to_owned()));
    assert_eq!(
        env_value(&env, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"),
        Some("1".to_owned())
    );
    assert_eq!(
        env_value(&env, "HTTPS_PROXY"),
        Some("http://egress-proxy:3128".to_owned())
    );
}

#[tokio::test]
async fn an_api_key_credential_is_passed_under_its_own_name_and_never_both() {
    use provider_claude::{ClaudeConfig, Credential, Secret};

    let fake = Fake::new(SUCCESS, "", 0);
    let config = ClaudeConfig::new(Credential::ApiKey(Secret::new(
        "sk-ant-api03-TESTONLYtestonly",
    )))
    .program(fake.program())
    .work_dir(fake.work.path());

    fake.run_with(config, "review", Duration::from_secs(20))
        .await
        .unwrap();

    let env = fake.recorded().read("env");
    assert_eq!(
        env_value(&env, "ANTHROPIC_API_KEY"),
        Some("sk-ant-api03-TESTONLYtestonly".to_owned())
    );
    assert_eq!(env_value(&env, "CLAUDE_CODE_OAUTH_TOKEN"), None);
}

#[tokio::test]
async fn the_credential_never_appears_in_argv() {
    let fake = Fake::new(SUCCESS, "", 0);

    fake.run("review").await.unwrap();

    assert!(
        !fake.recorded().read("argv").contains(OAUTH_SECRET),
        "the credential leaked into argv"
    );
    assert!(!fake.recorded().read("stdin").contains(OAUTH_SECRET));
}

#[tokio::test]
async fn home_is_a_fresh_writable_directory_under_the_work_dir_removed_after_the_run() {
    let fake = Fake::new(SUCCESS, "", 0);

    fake.run("review").await.unwrap();
    let first = fake.recorded().read("home");
    fake.run("review").await.unwrap();
    let second = fake.recorded().read("home");

    assert!(
        first.starts_with(fake.work.path().to_str().unwrap()),
        "{first}"
    );
    assert_ne!(first, second);
    assert_eq!(fake.recorded().read("home_existed").trim(), "yes");
    assert!(!exists(std::path::Path::new(&first)));
    assert!(!exists(std::path::Path::new(&second)));
    assert_eq!(std::fs::read_dir(fake.work.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn home_is_removed_after_a_timeout_and_the_process_group_is_killed() {
    let fake = Fake::sleeping();
    let started = Instant::now();

    let result = fake
        .run_with(fake.config(), "review", Duration::from_millis(500))
        .await;

    assert_eq!(result.unwrap_err(), ProviderError::Timeout);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(std::fs::read_dir(fake.work.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn an_unknown_prompt_id_fails_before_claude_starts() {
    let fake = Fake::new(SUCCESS, "", 0);

    let result = fake.run("no-such-prompt").await;

    assert!(
        matches!(result, Err(ProviderError::Failed(ref message)) if message.contains("no-such-prompt")),
        "{result:?}"
    );
    assert_eq!(fake.recorded().read("argv"), "");
}

#[tokio::test]
async fn a_success_returns_the_envelope_and_it_parses_into_text_usage_cost_and_turns() {
    let fake = Fake::new(SUCCESS, "", 0);

    let output = fake.run("review").await.unwrap();

    let completion = envelope::parse(&output.0).unwrap();
    assert_eq!(completion.text, "Found 2 files");
    assert_eq!(completion.usage.input_tokens, 120);
    assert_eq!(completion.usage.output_tokens, 85);
    assert_eq!(completion.usage.cache_creation_input_tokens, 300);
    assert_eq!(completion.usage.cache_read_input_tokens, 4000);
    assert_eq!(completion.total_cost_usd, Some(0.0421));
    assert_eq!(completion.duration_ms, 4210);
    assert_eq!(completion.num_turns, 3);
    assert_eq!(completion.session_id.as_deref(), Some("session-1"));
    assert_eq!(completion.structured_output, None);
}

#[tokio::test]
async fn structured_output_is_exposed_when_claude_returns_it() {
    let structured = r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":1,"num_turns":2,"result":"","structured_output":{"findings":[{"file":"a.rs"}]},"usage":{"input_tokens":1,"output_tokens":1}}"#;
    let fake = Fake::new(structured, "", 0);

    let output = fake.run("structured").await.unwrap();

    let completion = envelope::parse(&output.0).unwrap();
    assert_eq!(
        completion.structured_output,
        Some(serde_json::json!({"findings": [{"file": "a.rs"}]}))
    );
    assert_eq!(completion.total_cost_usd, None);
}

#[tokio::test]
async fn a_prompt_with_a_schema_and_no_structured_output_is_malformed() {
    let fake = Fake::new(SUCCESS, "", 0);

    let result = fake.run("structured").await;

    assert!(
        matches!(result, Err(ProviderError::Malformed(ref message)) if message.contains("structured")),
        "{result:?}"
    );
}

#[tokio::test]
async fn output_over_the_cap_is_refused() {
    let big = format!(
        r#"{{"type":"result","subtype":"success","is_error":false,"result":"{}"}}"#,
        "x".repeat(200_000)
    );
    let fake = Fake::new(&big, "", 0);

    let result = fake.run("review").await;

    assert_eq!(
        result.unwrap_err(),
        ProviderError::OutputTooLarge { limit: 64 * 1024 }
    );
}

#[test]
fn the_schema_constant_is_valid_json() {
    assert!(serde_json::from_str::<serde_json::Value>(SCHEMA).is_ok());
}
