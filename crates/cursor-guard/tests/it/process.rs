use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

fn run(base: &std::path::Path, stdin: &[u8]) -> (i32, Value) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_coddy-cursor-guard"))
        .arg("--base")
        .arg(base)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(stdin);
    let output = child.wait_with_output().unwrap();
    let body = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    (output.status.code().unwrap_or(-1), body)
}

fn snapshot() -> (TempDir, String) {
    let base = TempDir::new().unwrap();
    let root = base.path().join("a+b+c+d");
    std::fs::create_dir_all(root.join("head")).unwrap();
    std::fs::write(root.join("head/x.rs"), "x").unwrap();
    let root = root.canonicalize().unwrap().to_str().unwrap().to_owned();
    (base, root)
}

#[test]
fn an_allowed_read_exits_zero_with_an_allow_decision() {
    let (base, root) = snapshot();
    let input = json!({
        "hook_event_name": "preToolUse",
        "workspace_roots": [root],
        "tool_name": "Read",
        "tool_input": {"file_path": format!("{root}/head/x.rs")},
        "cwd": root,
    });

    let (code, body) = run(base.path(), input.to_string().as_bytes());

    assert_eq!(code, 0);
    assert_eq!(body["permission"], "allow");
}

#[test]
fn a_denied_tool_exits_two_with_a_deny_decision_and_messages() {
    let (base, root) = snapshot();
    let input = json!({
        "hook_event_name": "preToolUse",
        "workspace_roots": [root],
        "tool_name": "Shell",
        "tool_input": {"command": "id"},
        "cwd": root,
    });

    let (code, body) = run(base.path(), input.to_string().as_bytes());

    assert_eq!(code, 2);
    assert_eq!(body["permission"], "deny");
    assert!(body["user_message"].is_string());
    assert!(body["agent_message"].is_string());
}

#[test]
fn garbage_empty_and_truncated_input_all_fail_closed() {
    let (base, _) = snapshot();

    for input in [&b""[..], b"not json", b"{\"hook_event_name\":", b"\xff\xfe"] {
        let (code, body) = run(base.path(), input);

        assert_eq!(code, 2, "{input:?}");
        assert_eq!(body["permission"], "deny", "{input:?}");
    }
}

#[test]
fn oversized_input_fails_closed() {
    let (base, root) = snapshot();
    let input = json!({
        "hook_event_name": "beforeReadFile",
        "workspace_roots": [root],
        "file_path": format!("{root}/head/x.rs"),
        "content": "x".repeat(9 * 1024 * 1024),
    });

    let (code, body) = run(base.path(), input.to_string().as_bytes());

    assert_eq!(code, 2);
    assert_eq!(body["permission"], "deny");
}

#[test]
fn a_missing_base_argument_uses_the_image_default_and_still_denies_outside_it() {
    let (_, root) = snapshot();
    let mut child = Command::new(env!("CARGO_BIN_EXE_coddy-cursor-guard"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let input = json!({
        "hook_event_name": "preToolUse",
        "workspace_roots": [root],
        "tool_name": "Read",
        "tool_input": {"file_path": format!("{root}/head/x.rs")},
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();

    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn the_shipped_hooks_file_fails_closed_for_every_permission_event() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/hooks.json")).unwrap();
    let hooks: Value = serde_json::from_str(&text).unwrap();

    assert_eq!(hooks["version"], 1);
    let events = hooks["hooks"].as_object().unwrap();
    for event in [
        "preToolUse",
        "beforeReadFile",
        "beforeShellExecution",
        "beforeMCPExecution",
        "subagentStart",
    ] {
        let entries = events[event].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{event}");
        assert_eq!(entries[0]["failClosed"], true, "{event}");
        assert_eq!(
            entries[0]["command"], "/usr/local/bin/coddy-cursor-guard",
            "{event}"
        );
    }
    assert_eq!(events.len(), 5);
}
