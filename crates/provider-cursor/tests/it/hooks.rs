use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use provider::ProviderError;
use provider_cursor::{ConfigError, CursorConfig, HooksError};
use serde_json::json;

use crate::support::{Fake, SUCCESS_STREAM, hooks_json, now};

fn guard_path(fake: &Fake) -> String {
    fake.dir.path().join("guard").to_str().unwrap().to_owned()
}

fn rewrite(fake: &Fake, edit: impl FnOnce(&mut serde_json::Value)) {
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&fake.hooks).unwrap()).unwrap();
    edit(&mut value);
    std::fs::write(&fake.hooks, value.to_string()).unwrap();
}

async fn refused(fake: &Fake) -> String {
    let error = fake.run().await.unwrap_err();
    let ProviderError::Failed(message) = error else {
        panic!("expected a failure, got {error:?}");
    };
    assert!(
        !fake.recorded().ran(),
        "the CLI must not start without its guard"
    );
    message
}

#[tokio::test]
async fn a_complete_fail_closed_hooks_file_lets_the_cli_run() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);

    assert!(fake.run().await.is_ok());
}

#[tokio::test]
async fn a_missing_or_unreadable_hooks_file_stops_the_run_before_the_cli_starts() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    std::fs::remove_file(&fake.hooks).unwrap();
    assert!(refused(&fake).await.contains("guard"));

    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    std::fs::set_permissions(&fake.hooks, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&fake.hooks).is_err() {
        assert!(refused(&fake).await.contains("guard"));
    }
}

#[tokio::test]
async fn a_hooks_file_that_is_not_json_or_has_no_hooks_stops_the_run() {
    for text in [
        "not json",
        "[]",
        r#"{"version":1}"#,
        r#"{"version":1,"hooks":[]}"#,
    ] {
        let fake = Fake::new(SUCCESS_STREAM, "", 0);
        std::fs::write(&fake.hooks, text).unwrap();

        refused(&fake).await;
    }
}

#[tokio::test]
async fn every_permission_event_must_be_guarded_and_fail_closed() {
    for event in [
        "preToolUse",
        "beforeReadFile",
        "beforeShellExecution",
        "beforeMCPExecution",
        "subagentStart",
    ] {
        let missing = Fake::new(SUCCESS_STREAM, "", 0);
        rewrite(&missing, |value| {
            value["hooks"].as_object_mut().unwrap().remove(event);
        });
        assert!(refused(&missing).await.contains(event), "{event} missing");

        let empty = Fake::new(SUCCESS_STREAM, "", 0);
        rewrite(&empty, |value| value["hooks"][event] = json!([]));
        assert!(refused(&empty).await.contains(event), "{event} empty");

        let open = Fake::new(SUCCESS_STREAM, "", 0);
        rewrite(&open, |value| {
            value["hooks"][event][0]["failClosed"] = json!(false)
        });
        assert!(refused(&open).await.contains(event), "{event} fail-open");

        let unset = Fake::new(SUCCESS_STREAM, "", 0);
        rewrite(&unset, |value| {
            value["hooks"][event][0]
                .as_object_mut()
                .unwrap()
                .remove("failClosed");
        });
        assert!(refused(&unset).await.contains(event), "{event} default");
    }
}

#[tokio::test]
async fn one_fail_open_entry_among_guarded_ones_still_stops_the_run() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    let guard = guard_path(&fake);
    rewrite(&fake, |value| {
        value["hooks"]["preToolUse"] = json!([
            {"command": guard, "failClosed": true},
            {"command": guard}
        ]);
    });

    refused(&fake).await;
}

#[tokio::test]
async fn a_guard_that_does_not_exist_or_cannot_run_stops_the_run() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    std::fs::remove_file(fake.dir.path().join("guard")).unwrap();
    assert!(refused(&fake).await.contains("guard"));

    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    std::fs::set_permissions(
        fake.dir.path().join("guard"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(refused(&fake).await.contains("guard"));
}

#[tokio::test]
async fn a_relative_guard_command_is_refused_because_its_path_could_be_planted() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    std::fs::write(&fake.hooks, hooks_json("guard")).unwrap();

    refused(&fake).await;
}

#[tokio::test]
async fn a_guard_command_with_arguments_is_checked_by_its_program() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    std::fs::write(
        &fake.hooks,
        hooks_json(&format!(
            "{} --base /var/lib/coddy/snapshots",
            guard_path(&fake)
        )),
    )
    .unwrap();

    assert!(fake.run().await.is_ok());
}

#[tokio::test]
async fn the_hooks_file_is_checked_again_on_every_run() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    assert!(fake.run().await.is_ok());
    std::fs::remove_file(fake.dir.path().join("record/argv")).unwrap();

    std::fs::remove_file(&fake.hooks).unwrap();

    refused(&fake).await;
}

#[test]
fn the_configuration_refuses_to_start_without_a_valid_guard_and_names_the_setting() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    let values = |hooks: &str| {
        let auth = fake.auth.to_str().unwrap().to_owned();
        let hooks = hooks.to_owned();
        move |key: &str| match key {
            "CODDY_CURSOR_AUTH_FILE" => Some(auth.clone()),
            "CODDY_CURSOR_HOOKS_FILE" if !hooks.is_empty() => Some(hooks.clone()),
            _ => None,
        }
    };
    std::fs::remove_file(&fake.hooks).unwrap();

    let missing = CursorConfig::from_source_with_clock(values(fake.hooks.to_str().unwrap()), now)
        .unwrap_err();
    let default_path = CursorConfig::from_source_with_clock(values(""), now);
    let relative = CursorConfig::from_source_with_clock(values("hooks.json"), now).unwrap_err();

    assert!(
        matches!(missing, ConfigError::Hooks(HooksError::Missing(_))),
        "{missing:?}"
    );
    assert!(missing.to_string().contains("guard"));
    assert_eq!(
        relative,
        ConfigError::Invalid {
            key: "CODDY_CURSOR_HOOKS_FILE"
        }
    );
    if !std::path::Path::new("/etc/cursor/hooks.json").exists() {
        assert!(
            matches!(default_path, Err(ConfigError::Hooks(_))),
            "{default_path:?}"
        );
    }
}

#[test]
fn the_configuration_accepts_a_valid_guard() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);
    let auth = fake.auth.to_str().unwrap().to_owned();
    let hooks = fake.hooks.to_str().unwrap().to_owned();

    let config = CursorConfig::from_source_with_clock(
        |key| match key {
            "CODDY_CURSOR_AUTH_FILE" => Some(auth.clone()),
            "CODDY_CURSOR_HOOKS_FILE" => Some(hooks.clone()),
            _ => None,
        },
        now,
    );

    assert!(config.is_ok(), "{config:?}");
    let _ = Duration::from_secs(1);
}
