use std::os::unix::fs::symlink;

use provider_cursor::{CredentialError, SignIn};
use tempfile::TempDir;

use crate::support::{ACCESS_EXP, auth_json};

#[test]
fn a_symlink_to_a_regular_file_is_read_like_a_docker_secret_mount() {
    let dir = TempDir::new().unwrap();
    let real = dir.path().join("real.json");
    std::fs::write(&real, auth_json(ACCESS_EXP, ACCESS_EXP + 1)).unwrap();
    let link = dir.path().join("link.json");
    symlink(&real, &link).unwrap();

    let sign_in = SignIn::read(&link).unwrap();

    assert_eq!(sign_in.expires_at(), ACCESS_EXP + 1);
}

#[test]
fn a_directory_or_a_missing_path_is_named_in_the_error() {
    let dir = TempDir::new().unwrap();

    let directory = SignIn::read(dir.path()).unwrap_err();
    let missing = SignIn::read(&dir.path().join("x")).unwrap_err();

    assert!(
        matches!(directory, CredentialError::NotAFile(_)),
        "{directory:?}"
    );
    assert!(
        matches!(missing, CredentialError::Missing(_)),
        "{missing:?}"
    );
    assert!(missing.to_string().contains("cursor-agent login"));
}
