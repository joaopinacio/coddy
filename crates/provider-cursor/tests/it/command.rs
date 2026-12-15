use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use provider::ProviderError;
use provider_cursor::Mode;

use crate::support::{
    Fake, NOW, PROMPT_TEXT, SUCCESS_STREAM, access_token, auth_json, refresh_token,
};

#[tokio::test]
async fn a_successful_run_returns_the_final_result_event_and_nothing_else() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);

    let output = fake.run().await.unwrap();

    let last = SUCCESS_STREAM.lines().last().unwrap();
    assert_eq!(output.0, last);
    assert!(!output.0.contains("tool_call"));
}

#[tokio::test]
async fn the_cli_runs_in_the_snapshot_with_a_read_only_print_command_and_the_prompt_last() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);

    fake.run().await.unwrap();

    let recorded = fake.recorded();
    let args = recorded.args();
    let expected_prefix = [
        "--print",
        "--output-format",
        "stream-json",
        "--trust",
        "--sandbox",
        "disabled",
        "--disable-auto-update",
        "--disable-project-configs",
        "--disable-indexing",
        "--exclude-workspace-context",
        "--workspace",
    ];
    assert_eq!(args[..expected_prefix.len()], expected_prefix);
    let snapshot = fake.snapshot.path().canonicalize().unwrap();
    assert_eq!(
        std::path::Path::new(&args[expected_prefix.len()])
            .canonicalize()
            .unwrap(),
        snapshot
    );
    assert_eq!(
        &args[expected_prefix.len() + 1..],
        ["--mode", "ask", PROMPT_TEXT]
    );
    assert_eq!(
        std::path::Path::new(recorded.read("cwd").trim())
            .canonicalize()
            .unwrap(),
        snapshot
    );
    for flag in [
        "--force",
        "--yolo",
        "--api-key",
        "--approve-mcps",
        "--resume",
        "--continue",
    ] {
        assert!(!args.iter().any(|arg| arg == flag), "{flag}");
    }
}

#[tokio::test]
async fn the_model_and_the_mode_are_configurable() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    let config = fake.config().model("auto").mode(Mode::Plan);

    fake.run_with(config, Duration::from_secs(20))
        .await
        .unwrap();

    let args = fake.recorded().args();
    let position = args.iter().position(|arg| arg == "--mode").unwrap();
    assert_eq!(args[position + 1], "plan");
    let position = args.iter().position(|arg| arg == "--model").unwrap();
    assert_eq!(args[position + 1], "auto");
}

#[tokio::test]
async fn the_agent_mode_passes_no_mode_flag() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);

    fake.run_with(fake.config().mode(Mode::Agent), Duration::from_secs(20))
        .await
        .unwrap();

    assert!(!fake.recorded().args().iter().any(|arg| arg == "--mode"));
}

#[tokio::test]
async fn stdin_is_closed_so_the_prompt_cannot_come_from_it() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);

    fake.run().await.unwrap();

    assert_eq!(fake.recorded().read("stdin"), "");
}

#[tokio::test]
async fn only_the_allowlisted_environment_reaches_the_cli() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    let config = fake
        .config()
        .proxy("HTTPS_PROXY", "http://egress-proxy:3128")
        .proxy("NO_PROXY", "backend");

    fake.run_with(config, Duration::from_secs(20))
        .await
        .unwrap();

    let keys = fake.recorded().env_keys();
    let allowed = [
        "AGENT_CLI_CREDENTIAL_STORE",
        "CURSOR_CONFIG_DIR",
        "CURSOR_DATA_DIR",
        "HOME",
        "HTTPS_PROXY",
        "LANG",
        "NODE_COMPILE_CACHE",
        "NODE_USE_ENV_PROXY",
        "NO_COLOR",
        "NO_OPEN_BROWSER",
        "NO_PROXY",
        "PATH",
        "PWD",
        "SHLVL",
        "TMPDIR",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "_",
    ];
    let stray: Vec<_> = keys
        .iter()
        .filter(|key| !allowed.contains(&key.as_str()))
        .collect();
    assert!(stray.is_empty(), "unexpected variables: {stray:?}");
    let recorded = fake.recorded();
    assert_eq!(
        recorded.env("AGENT_CLI_CREDENTIAL_STORE").as_deref(),
        Some("file")
    );
    assert_eq!(recorded.env("NO_OPEN_BROWSER").as_deref(), Some("1"));
    assert_eq!(recorded.env("NODE_USE_ENV_PROXY").as_deref(), Some("1"));
    assert_eq!(
        recorded.env("HTTPS_PROXY").as_deref(),
        Some("http://egress-proxy:3128")
    );
}

#[tokio::test]
async fn the_sign_in_is_copied_into_a_private_home_with_mode_0600_and_removed_afterwards() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    let original = std::fs::read(&fake.auth).unwrap();

    fake.run().await.unwrap();

    let recorded = fake.recorded();
    assert_eq!(recorded.read("auth.json").into_bytes(), original);
    assert_eq!(recorded.read("auth.mode").trim(), "600");
    assert_eq!(recorded.read("home.mode").trim(), "700");
    let home = recorded.read("home");
    assert!(
        home.starts_with(fake.work.path().to_str().unwrap())
            || home.starts_with(fake.work.path().canonicalize().unwrap().to_str().unwrap()),
        "{home}"
    );
    assert!(
        !std::path::Path::new(&home).exists(),
        "the home must be removed"
    );
    assert_eq!(std::fs::read_dir(fake.work.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn the_source_file_is_never_modified_or_made_readable_to_others() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    std::fs::set_permissions(&fake.auth, std::fs::Permissions::from_mode(0o400)).unwrap();
    let before = std::fs::read(&fake.auth).unwrap();

    fake.run().await.unwrap();

    assert_eq!(std::fs::read(&fake.auth).unwrap(), before);
    let mode = std::fs::metadata(&fake.auth).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o400);
}

#[tokio::test]
async fn no_token_reaches_the_arguments_the_environment_or_stdin() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);

    fake.run().await.unwrap();

    let recorded = fake.recorded();
    for secret in [
        access_token(),
        refresh_token(),
        "TESTONLY-dpop-private-key".to_owned(),
    ] {
        assert!(!recorded.read("argv").contains(&secret));
        assert!(!recorded.read("env").contains(&secret));
        assert!(!recorded.read("stdin").contains(&secret));
    }
}

#[tokio::test]
async fn the_cli_config_denies_shell_write_delete_fetch_and_mcp() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);

    fake.run().await.unwrap();

    let config: serde_json::Value =
        serde_json::from_str(&fake.recorded().read("cli-config.json")).unwrap();
    let deny: Vec<&str> = config["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| rule.as_str().unwrap())
        .collect();
    for rule in [
        "Shell(*)",
        "Write(**)",
        "Delete(**)",
        "WebFetch(*)",
        "Mcp(*:*)",
    ] {
        assert!(deny.contains(&rule), "{rule}");
    }
    assert_eq!(config["permissions"]["allow"], serde_json::json!([]));
}

#[tokio::test]
async fn an_expired_sign_in_is_auth_failed_and_the_cli_never_starts() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    std::fs::write(&fake.auth, auth_json(NOW - 10, NOW + 60)).unwrap();

    let error = fake.run().await.unwrap_err();

    let ProviderError::AuthFailed(message) = error else {
        panic!("expected auth_failed, got {error:?}");
    };
    assert!(message.contains("cursor-agent login"), "{message}");
    assert!(!fake.recorded().ran());
}

#[tokio::test]
async fn a_sign_in_that_expires_within_the_margin_is_treated_as_expired() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    std::fs::write(&fake.auth, auth_json(NOW + 300, NOW + 599)).unwrap();

    let error = fake.run().await.unwrap_err();

    assert!(matches!(error, ProviderError::AuthFailed(_)), "{error:?}");
}

#[tokio::test]
async fn a_sign_in_file_that_vanished_or_broke_is_auth_failed_without_starting_the_cli() {
    for content in [None, Some("garbage"), Some(r#"{"accessToken":"x"}"#)] {
        let fake = Fake::new(SUCCESS_STREAM, "", 0);
        match content {
            None => std::fs::remove_file(&fake.auth).unwrap(),
            Some(text) => std::fs::write(&fake.auth, text).unwrap(),
        }

        let error = fake.run().await.unwrap_err();

        assert!(
            matches!(error, ProviderError::AuthFailed(_)),
            "{content:?}: {error:?}"
        );
        assert!(!fake.recorded().ran());
    }
}

#[tokio::test]
async fn the_sign_in_is_read_again_on_every_run_so_a_refreshed_secret_is_picked_up() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    std::fs::write(&fake.auth, auth_json(NOW - 10, NOW + 60)).unwrap();
    assert!(fake.run().await.is_err());

    std::fs::write(&fake.auth, auth_json(NOW + 86_400, NOW + 90_000)).unwrap();

    assert!(fake.run().await.is_ok());
}

#[tokio::test]
async fn an_unknown_prompt_id_fails_before_anything_starts() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    let provider = provider_cursor::CursorProvider::new(fake.config(), Fake::registry());

    let error = provider::Provider::run(
        &provider,
        &provider::Invocation {
            snapshot: fake.snapshot.path().to_owned(),
            prompt_id: "nope".to_owned(),
        },
        &provider::Limits {
            timeout: Duration::from_secs(5),
            max_output_bytes: 1024,
        },
    )
    .await
    .unwrap_err();

    assert!(matches!(error, ProviderError::Failed(_)), "{error:?}");
    assert!(!fake.recorded().ran());
}

#[tokio::test]
async fn a_cli_that_never_finishes_times_out_and_is_stopped() {
    let fake = Fake::sleeping();

    let error = fake
        .run_with(fake.config(), Duration::from_millis(300))
        .await
        .unwrap_err();

    assert_eq!(error, ProviderError::Timeout);
}

#[tokio::test]
async fn the_final_result_over_the_output_cap_is_refused_but_a_long_stream_is_not() {
    let mut stream = String::new();
    for index in 0..200 {
        stream.push_str(&format!(
            "{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{}\"}}]}},\"i\":{index}}}\n",
            "x".repeat(1000)
        ));
    }
    let small = format!(
        "{stream}{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\"}}\n"
    );
    let fake = Fake::new(&small, "", 0);

    let output = fake.run().await.unwrap();

    assert!(output.0.contains("\"result\":\"ok\""));
    let big = format!(
        "{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"{}\"}}\n",
        "y".repeat(5000)
    );
    let fake = Fake::new(&big, "", 0);
    let error = fake
        .run_limits(
            fake.config(),
            provider::Limits {
                timeout: Duration::from_secs(20),
                max_output_bytes: 1024,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(error, ProviderError::OutputTooLarge { limit: 1024 });
}

#[tokio::test]
async fn a_stream_over_the_stream_cap_is_killed_as_output_too_large() {
    let stream = format!("{}\n", "z".repeat(5000));
    let fake = Fake::new(&stream, "", 0);

    let error = fake
        .run_limits(
            fake.config().max_stream_bytes(1000),
            provider::Limits {
                timeout: Duration::from_secs(20),
                max_output_bytes: 500,
            },
        )
        .await
        .unwrap_err();

    assert!(
        matches!(error, ProviderError::OutputTooLarge { .. }),
        "{error:?}"
    );
}
