use std::collections::HashMap;
use std::path::PathBuf;

use provider_cursor::{ConfigError, CredentialError, CursorConfig};
use tempfile::TempDir;

use crate::support::{ACCESS_EXP, NOW, auth_json, now};

fn load(values: &[(&str, &str)]) -> Result<CursorConfig, ConfigError> {
    let mut map: HashMap<&str, String> =
        values.iter().map(|(k, v)| (*k, (*v).to_owned())).collect();
    if let Some(auth) = map.get("CODDY_CURSOR_AUTH_FILE") {
        let hooks = std::path::Path::new(auth).with_file_name("hooks.json");
        if hooks.exists() {
            map.entry("CODDY_CURSOR_HOOKS_FILE")
                .or_insert_with(|| hooks.to_str().unwrap().to_owned());
        }
    }
    CursorConfig::from_source_with_clock(|key| map.get(key).cloned(), now)
}

fn signed_in() -> (TempDir, String) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("auth.json");
    std::fs::write(&path, auth_json(ACCESS_EXP, ACCESS_EXP + 1000)).unwrap();
    let guard = dir.path().join("guard");
    std::fs::write(&guard, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&guard, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(
        dir.path().join("hooks.json"),
        crate::support::hooks_json(guard.to_str().unwrap()),
    )
    .unwrap();
    let path = path.to_str().unwrap().to_owned();
    (dir, path)
}

#[test]
fn defaults_apply_when_only_the_auth_file_is_set() {
    let (_dir, path) = signed_in();

    let config = load(&[("CODDY_CURSOR_AUTH_FILE", &path)]).unwrap();

    let debug = format!("{config:?}");
    assert!(debug.contains("/usr/local/bin/cursor-agent"), "{debug}");
    assert!(debug.contains("mode: Ask"), "{debug}");
    assert!(debug.contains("work_dir: \"/tmp\""), "{debug}");
    assert!(debug.contains("model: None"), "{debug}");
}

#[test]
fn settings_and_the_proxy_variables_are_read_from_the_source() {
    let (_dir, path) = signed_in();

    let config = load(&[
        ("CODDY_CURSOR_AUTH_FILE", &path),
        ("CODDY_CURSOR_BIN", "/opt/cursor-agent"),
        ("CODDY_CURSOR_WORK_DIR", "/scratch"),
        ("CODDY_CURSOR_MODEL", "claude-4-sonnet"),
        ("CODDY_CURSOR_MODE", "plan"),
        ("CODDY_CURSOR_MAX_STREAM_BYTES", "4096"),
        ("HTTPS_PROXY", "http://egress-proxy:3128"),
        ("NO_PROXY", "backend"),
        ("HTTP_PROXY", ""),
        ("UNRELATED", "x"),
    ])
    .unwrap();

    let debug = format!("{config:?}");
    for needle in [
        "/opt/cursor-agent",
        "\"/scratch\"",
        "claude-4-sonnet",
        "mode: Plan",
        "max_stream_bytes: 4096",
        "egress-proxy:3128",
    ] {
        assert!(debug.contains(needle), "{needle} in {debug}");
    }
    assert!(!debug.contains("UNRELATED"));
    assert!(!debug.contains("HTTP_PROXY\", \"\""));
}

#[test]
fn blank_settings_count_as_unset_because_compose_passes_empty_values() {
    let (_dir, path) = signed_in();

    let config = load(&[
        ("CODDY_CURSOR_AUTH_FILE", &path),
        ("CODDY_CURSOR_BIN", ""),
        ("CODDY_CURSOR_WORK_DIR", " "),
        ("CODDY_CURSOR_MODEL", ""),
        ("CODDY_CURSOR_MODE", ""),
    ])
    .unwrap();

    assert!(format!("{config:?}").contains("/usr/local/bin/cursor-agent"));
}

#[test]
fn a_missing_auth_file_setting_stops_the_configuration_and_names_what_to_set() {
    for values in [vec![], vec![("CODDY_CURSOR_AUTH_FILE", " ")]] {
        let error = load(&values).unwrap_err();

        assert_eq!(error, ConfigError::MissingAuthFile);
        assert!(error.to_string().contains("CODDY_CURSOR_AUTH_FILE"));
        assert!(error.to_string().contains("cursor-agent login"));
    }
}

#[test]
fn a_missing_unreadable_or_expired_file_stops_the_configuration() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("nope.json");
    let directory = dir.path().to_str().unwrap().to_owned();
    let expired = dir.path().join("expired.json");
    std::fs::write(&expired, auth_json(NOW - 1, NOW - 1)).unwrap();
    let broken = dir.path().join("broken.json");
    std::fs::write(&broken, "{").unwrap();

    let cases: [(&str, PathBuf); 4] = [
        ("missing", missing),
        ("directory", PathBuf::from(&directory)),
        ("expired", expired),
        ("broken", broken),
    ];
    for (name, path) in cases {
        let error = load(&[("CODDY_CURSOR_AUTH_FILE", path.to_str().unwrap())]).unwrap_err();

        assert!(
            matches!(error, ConfigError::Credential(_)),
            "{name}: {error:?}"
        );
    }
}

#[test]
fn an_expired_file_says_so_and_a_near_expiry_file_is_refused_too() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("a.json");
    std::fs::write(&path, auth_json(NOW + 599, NOW + 599)).unwrap();

    let error = load(&[("CODDY_CURSOR_AUTH_FILE", path.to_str().unwrap())]).unwrap_err();

    assert_eq!(error, ConfigError::Credential(CredentialError::Expired));
    assert!(error.to_string().contains("expired"));
}

#[test]
fn an_oversized_file_is_refused_without_reading_it_whole() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("big.json");
    std::fs::write(&path, vec![b' '; 70 * 1024]).unwrap();

    let error = load(&[("CODDY_CURSOR_AUTH_FILE", path.to_str().unwrap())]).unwrap_err();

    assert_eq!(error, ConfigError::Credential(CredentialError::TooLarge));
}

#[test]
fn unusable_settings_are_refused_with_their_key() {
    let (_dir, path) = signed_in();
    for (key, value) in [
        ("CODDY_CURSOR_AUTH_FILE", "relative/auth.json"),
        ("CODDY_CURSOR_BIN", "relative/cursor-agent"),
        ("CODDY_CURSOR_WORK_DIR", "relative"),
        ("CODDY_CURSOR_MODEL", "--force"),
        ("CODDY_CURSOR_MODEL", "two words"),
        ("CODDY_CURSOR_MODE", "yolo"),
        ("CODDY_CURSOR_MAX_STREAM_BYTES", "0"),
        ("CODDY_CURSOR_MAX_STREAM_BYTES", "lots"),
    ] {
        let mut values = vec![("CODDY_CURSOR_AUTH_FILE", path.as_str())];
        values.push((key, value));

        let error = load(&values).unwrap_err();

        assert_eq!(
            error.to_string(),
            format!("{key} is invalid"),
            "{key}={value}"
        );
    }
}

#[test]
fn the_debug_output_of_the_config_shows_a_path_and_no_token() {
    let (_dir, path) = signed_in();

    let config = load(&[("CODDY_CURSOR_AUTH_FILE", &path)]).unwrap();

    let debug = format!("{config:?}");
    assert!(!debug.contains("eyJ"));
    assert!(!debug.contains("TESTONLY"));
}
