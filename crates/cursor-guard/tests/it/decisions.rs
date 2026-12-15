use cursor_guard::{Decision, Policy, decide};
use serde_json::{Value, json};
use tempfile::TempDir;

struct World {
    _base: TempDir,
    root: String,
    policy: Policy,
}

fn world() -> World {
    let base = TempDir::new().unwrap();
    let root = base.path().join("octocat+hello+aa+bb");
    std::fs::create_dir_all(root.join("head/src")).unwrap();
    std::fs::write(root.join("head/src/lib.rs"), "fn a() {}\n").unwrap();
    std::fs::write(root.join("diff.patch"), "").unwrap();
    std::fs::create_dir_all(base.path().join("other+repo+cc+dd/head")).unwrap();
    std::fs::write(base.path().join("other+repo+cc+dd/head/secret.txt"), "x").unwrap();
    let policy = Policy {
        base: base.path().canonicalize().unwrap(),
    };
    let root = root.canonicalize().unwrap().to_str().unwrap().to_owned();
    World {
        _base: base,
        root,
        policy,
    }
}

impl World {
    fn pre_tool(&self, tool: &str, input: Value) -> Value {
        json!({
            "conversation_id": "c1",
            "generation_id": "g1",
            "model": "auto",
            "hook_event_name": "preToolUse",
            "cursor_version": "2026.12.04-3564be9",
            "workspace_roots": [self.root],
            "user_email": null,
            "transcript_path": null,
            "tool_name": tool,
            "tool_input": input,
            "tool_use_id": "t1",
            "cwd": self.root,
        })
    }

    fn event(&self, name: &str, extra: Value) -> Value {
        let mut base = json!({
            "conversation_id": "c1",
            "generation_id": "g1",
            "hook_event_name": name,
            "cursor_version": "2026.12.04-3564be9",
            "workspace_roots": [self.root],
        });
        for (key, value) in extra.as_object().unwrap() {
            base[key] = value.clone();
        }
        base
    }

    fn decide(&self, input: &Value) -> Decision {
        decide(input, &self.policy)
    }

    fn path(&self, relative: &str) -> String {
        format!("{}/{relative}", self.root)
    }
}

fn denied(decision: &Decision) -> bool {
    matches!(decision, Decision::Deny(_))
}

#[test]
fn reading_a_file_inside_the_snapshot_is_allowed() {
    let world = world();
    let input = world.pre_tool("Read", json!({"file_path": world.path("head/src/lib.rs")}));

    assert_eq!(world.decide(&input), Decision::Allow);
}

#[test]
fn reading_a_file_that_does_not_exist_yet_inside_the_snapshot_is_allowed() {
    let world = world();
    let input = world.pre_tool("Read", json!({"file_path": world.path("head/new.rs")}));

    assert_eq!(world.decide(&input), Decision::Allow);
}

#[test]
fn a_relative_path_resolves_against_the_hook_cwd() {
    let world = world();
    let input = world.pre_tool("Read", json!({"file_path": "head/src/lib.rs"}));

    assert_eq!(world.decide(&input), Decision::Allow);
}

#[test]
fn searching_and_listing_inside_the_snapshot_are_allowed() {
    let world = world();
    let cases = [
        (
            "Grep",
            json!({"pattern": "fn ", "file_path": world.path("head"), "glob": "*.rs", "output_mode": "content"}),
        ),
        ("Grep", json!({"pattern": "TODO"})),
        (
            "List",
            json!({"file_path": world.path("head/src"), "ignore": []}),
        ),
        (
            "Glob",
            json!({"glob_pattern": "**/*.rs", "target_directory": world.path("head")}),
        ),
        ("Glob", json!({"glob_pattern": "**/*.rs"})),
    ];

    for (tool, input) in cases {
        let decision = world.decide(&world.pre_tool(tool, input.clone()));

        assert_eq!(decision, Decision::Allow, "{tool} {input}");
    }
}

#[test]
fn every_other_tool_is_denied() {
    let world = world();
    let cases = [
        (
            "Write",
            json!({"file_path": world.path("head/a.rs"), "content": "x"}),
        ),
        (
            "Delete",
            json!({"file_path": world.path("head/src/lib.rs")}),
        ),
        ("Shell", json!({"command": "ls", "cwd": world.root})),
        ("Shell", json!({"command": "cat /etc/passwd"})),
        ("Fetch", json!({"url": "https://example.com"})),
        ("WebFetch", json!({"url": "https://example.com"})),
        ("task", json!({"prompt": "do things"})),
        (
            "ReadLints",
            json!({"file_path": world.path("head/src/lib.rs")}),
        ),
        ("WriteShellStdin", json!({"text": "x"})),
        ("FetchMcpResource", json!({"server": "s", "uri": "u"})),
        ("ListMcpResources", json!({})),
        ("MCP:github", json!({"x": 1})),
        ("ApplyPatch", json!({"patch": "x"})),
        ("generateImage", json!({"prompt": "x"})),
        ("read", json!({"file_path": world.path("head/src/lib.rs")})),
        ("", json!({})),
    ];

    for (tool, input) in cases {
        let decision = world.decide(&world.pre_tool(tool, input.clone()));

        assert!(denied(&decision), "{tool:?} {input}: {decision:?}");
    }
}

#[test]
fn a_missing_tool_name_or_a_non_string_one_is_denied() {
    let world = world();
    let mut no_name = world.pre_tool("Read", json!({"file_path": world.path("diff.patch")}));
    no_name.as_object_mut().unwrap().remove("tool_name");
    let mut numeric = world.pre_tool("Read", json!({"file_path": world.path("diff.patch")}));
    numeric["tool_name"] = json!(7);

    assert!(denied(&world.decide(&no_name)));
    assert!(denied(&world.decide(&numeric)));
}

#[test]
fn paths_outside_the_snapshot_are_denied() {
    let world = world();
    let sibling = world
        .policy
        .base
        .join("other+repo+cc+dd/head/secret.txt")
        .to_str()
        .unwrap()
        .to_owned();
    let paths = [
        "/etc/passwd".to_owned(),
        "/proc/self/environ".to_owned(),
        "/home/coddy-runner/.config/cursor/auth.json".to_owned(),
        sibling,
        world.path("../other+repo+cc+dd/head/secret.txt"),
        world.path("head/../../other+repo+cc+dd/head/secret.txt"),
        "../../../etc/passwd".to_owned(),
        "~/.ssh/id_rsa".to_owned(),
        format!("{}2/head/a.rs", world.root),
        world.policy.base.to_str().unwrap().to_owned(),
        "/".to_owned(),
        "".to_owned(),
        format!("{}/head/a\0b", world.root),
    ];

    for path in paths {
        for tool in ["Read", "List", "Grep"] {
            let input = world.pre_tool(tool, json!({"file_path": path, "pattern": "x"}));

            assert!(denied(&world.decide(&input)), "{tool} {path:?}");
        }
        let read_file = world.event("beforeReadFile", json!({"file_path": path, "content": ""}));
        assert!(denied(&world.decide(&read_file)), "beforeReadFile {path:?}");
    }
}

#[test]
fn a_symlink_inside_the_snapshot_that_points_outside_is_denied() {
    let world = world();
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("secret"), "x").unwrap();
    let link = std::path::Path::new(&world.root).join("head/escape");
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    let file_link = std::path::Path::new(&world.root).join("head/secret-link");
    std::os::unix::fs::symlink(outside.path().join("secret"), &file_link).unwrap();

    for path in ["head/escape/secret", "head/secret-link", "head/escape"] {
        let input = world.pre_tool("Read", json!({"file_path": world.path(path)}));

        assert!(denied(&world.decide(&input)), "{path}");
    }
}

#[test]
fn glob_patterns_that_climb_out_or_are_absolute_are_denied() {
    let world = world();
    for pattern in ["../**", "head/../../x/*", "/etc/*", "**/../../*"] {
        let grep = world.pre_tool("Grep", json!({"pattern": "x", "glob": pattern}));
        let glob = world.pre_tool("Glob", json!({"glob_pattern": pattern}));

        assert!(denied(&world.decide(&grep)), "grep {pattern}");
        assert!(denied(&world.decide(&glob)), "glob {pattern}");
    }
}

#[test]
fn a_path_argument_that_is_not_a_string_is_denied() {
    let world = world();
    for value in [json!(null), json!(5), json!(["a"]), json!({"a": 1})] {
        for tool in ["Read", "List", "Grep"] {
            let input = world.pre_tool(tool, json!({"file_path": value, "pattern": "x"}));

            assert!(denied(&world.decide(&input)), "{tool} {value}");
        }
    }
    let no_path = world.pre_tool("Read", json!({}));
    assert!(denied(&world.decide(&no_path)));
}

#[test]
fn shell_mcp_and_subagent_events_are_always_denied() {
    let world = world();
    let events = [
        world.event(
            "beforeShellExecution",
            json!({"command": "ls", "cwd": world.root}),
        ),
        world.event("beforeShellExecution", json!({"command": "true"})),
        world.event(
            "beforeMCPExecution",
            json!({"tool_name": "x", "tool_input": "{}", "mcp_server_name": "s", "command": "npx"}),
        ),
        world.event(
            "subagentStart",
            json!({"subagent_type": "explore", "task": "t"}),
        ),
    ];

    for event in events {
        assert!(denied(&world.decide(&event)), "{event}");
    }
}

#[test]
fn an_unknown_event_or_a_missing_event_name_is_denied() {
    let world = world();
    let unknown = world.event(
        "somethingNew",
        json!({"file_path": world.path("diff.patch")}),
    );
    let mut nameless = world.event("preToolUse", json!({}));
    nameless.as_object_mut().unwrap().remove("hook_event_name");

    assert!(denied(&world.decide(&unknown)));
    assert!(denied(&world.decide(&nameless)));
}

#[test]
fn the_workspace_must_be_inside_the_snapshot_base() {
    let world = world();
    let elsewhere = TempDir::new().unwrap();
    std::fs::write(elsewhere.path().join("a.txt"), "x").unwrap();
    let file = elsewhere.path().join("a.txt").to_str().unwrap().to_owned();
    let mut input = world.pre_tool("Read", json!({"file_path": file}));
    input["workspace_roots"] = json!([elsewhere.path().to_str().unwrap()]);
    input["cwd"] = json!(elsewhere.path().to_str().unwrap());
    let mut empty = world.pre_tool("Read", json!({"file_path": world.path("diff.patch")}));
    empty["workspace_roots"] = json!([]);
    let mut missing = world.pre_tool("Read", json!({"file_path": world.path("diff.patch")}));
    missing.as_object_mut().unwrap().remove("workspace_roots");
    let mut mixed = world.pre_tool("Read", json!({"file_path": world.path("diff.patch")}));
    mixed["workspace_roots"] = json!([world.root, "/etc"]);

    assert!(denied(&world.decide(&input)));
    assert!(denied(&world.decide(&empty)));
    assert!(denied(&world.decide(&missing)));
    assert!(denied(&world.decide(&mixed)));
}

#[test]
fn the_base_itself_is_not_a_workspace() {
    let world = world();
    let base = world.policy.base.to_str().unwrap().to_owned();
    let mut input = world.pre_tool(
        "Read",
        json!({"file_path": format!("{base}/other+repo+cc+dd/head/secret.txt")}),
    );
    input["workspace_roots"] = json!([base]);

    assert!(denied(&world.decide(&input)));
}

#[test]
fn input_that_is_not_an_object_is_denied() {
    let world = world();

    for input in [json!(null), json!([]), json!("x"), json!(3)] {
        assert!(denied(&world.decide(&input)), "{input}");
    }
}

#[test]
fn the_reason_names_the_rule_and_never_echoes_the_content() {
    let world = world();
    let input = world.event(
        "beforeReadFile",
        json!({"file_path": "/etc/passwd", "content": "TOP-SECRET-CONTENT"}),
    );

    let Decision::Deny(reason) = world.decide(&input) else {
        panic!("expected a denial");
    };

    assert!(!reason.contains("TOP-SECRET-CONTENT"), "{reason}");
    assert!(!reason.is_empty());
}
