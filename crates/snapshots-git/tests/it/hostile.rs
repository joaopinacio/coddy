use std::fs;

use snapshots::domain::{Side, SkipReason, SkippedEntry};

use crate::support::{Entry, Fixture, create, files_under, json, listing, read};

fn skipped(side: Side, path: &str, reason: SkipReason) -> SkippedEntry {
    SkippedEntry {
        side,
        path: path.to_owned(),
        reason,
    }
}

fn assert_contained(fixture: &Fixture, before: &[String]) {
    assert_eq!(
        &fixture.tmp_listing(),
        before,
        "something outside the snapshot root changed"
    );
    assert_eq!(read(&fixture.outside().join("canary.txt")), "untouched");
    let inside: Vec<String> = fixture
        .all_symlinks()
        .into_iter()
        .filter(|path| path.starts_with("snapshots"))
        .collect();
    assert!(
        inside.is_empty(),
        "symlinks left in the snapshot root: {inside:?}"
    );
}

#[tokio::test]
async fn a_symlink_to_etc_passwd_is_dropped_and_recorded() {
    let fixture = Fixture::new();
    let raw = fixture.raw();
    let ok = raw.blob(b"fine\n");
    let absolute = raw.blob(b"/etc/passwd");
    let relative = raw.blob(b"../../../../../../etc/passwd");
    let base_tree = raw.tree(&[Entry::file("ok.txt", &ok)]);
    let base = raw.commit(&base_tree, &[], "base");
    let head_tree = raw.tree(&[
        Entry::file("ok.txt", &ok),
        Entry::symlink("passwd", &absolute),
        Entry::symlink("relative", &relative),
    ]);
    let head = raw.commit(&head_tree, &[&base], "head");
    let before = fixture.tmp_listing();

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert_eq!(files_under(&snapshot.head_dir()), ["ok.txt"]);
    assert!(fs::symlink_metadata(snapshot.head_dir().join("passwd")).is_err());
    assert!(fs::symlink_metadata(snapshot.head_dir().join("relative")).is_err());
    assert_eq!(
        snapshot.skipped,
        [
            skipped(Side::Head, "passwd", SkipReason::Symlink),
            skipped(Side::Head, "relative", SkipReason::Symlink),
        ]
    );
    assert_eq!(
        json(&snapshot.meta_file())["skipped"],
        serde_json::json!([
            {"side": "head", "path": "passwd", "reason": "symlink"},
            {"side": "head", "path": "relative", "reason": "symlink"},
        ])
    );
    assert_contained(&fixture, &before);
}

#[tokio::test]
async fn a_symlink_directory_escape_writes_nothing_outside_the_snapshot() {
    let fixture = Fixture::new();
    let raw = fixture.raw();
    let ok = raw.blob(b"fine\n");
    let evil = raw.blob(b"planted\n");
    let to_outside = raw.blob(b"../../../outside");
    let to_root = raw.blob(b"/");
    let inside = raw.tree(&[Entry::file("evil.txt", &evil)]);
    let base_tree = raw.tree(&[Entry::file("ok.txt", &ok)]);
    let base = raw.commit(&base_tree, &[], "base");
    let head_tree = raw.tree(&[
        Entry::symlink("escape", &to_outside),
        Entry::dir("escape", &inside),
        Entry::symlink("rootlink", &to_root),
        Entry::dir("rootlink", &inside),
        Entry::file("ok.txt", &ok),
    ]);
    let head = raw.commit(&head_tree, &[&base], "head");
    let before = fixture.tmp_listing();

    let outcome = create(&fixture.snapshots(), &base, &head).await;

    let snapshot = outcome.unwrap();
    assert_eq!(
        files_under(&snapshot.head_dir()),
        ["escape/evil.txt", "ok.txt", "rootlink/evil.txt"]
    );
    assert!(
        fs::symlink_metadata(snapshot.head_dir().join("escape"))
            .unwrap()
            .is_dir()
    );
    assert!(
        snapshot
            .skipped
            .contains(&skipped(Side::Head, "escape", SkipReason::Symlink))
    );
    assert!(
        snapshot
            .skipped
            .contains(&skipped(Side::Head, "rootlink", SkipReason::Symlink))
    );
    assert!(!fixture.outside().join("evil.txt").exists());
    assert_contained(&fixture, &before);
}

#[tokio::test]
async fn dotdot_dotgit_and_absolute_tree_entries_are_skipped_and_never_written() {
    let fixture = Fixture::new();
    let raw = fixture.raw();
    let ok = raw.blob(b"fine\n");
    let pwned = raw.blob(b"pwned\n");
    let absolute_target = fixture.outside().join("abs.txt");
    let absolute_name = absolute_target.to_str().unwrap().to_owned();
    let nested = raw.tree(&[Entry::file("pwned.txt", &pwned)]);
    let sub = raw.tree(&[
        Entry::raw_name("40000", b"..", &nested),
        Entry::file("fine.txt", &ok),
    ]);
    let base_tree = raw.tree(&[Entry::file("ok.txt", &ok)]);
    let base = raw.commit(&base_tree, &[], "base");
    let head_tree = raw.tree(&[
        Entry::raw_name("40000", b"..", &nested),
        Entry::raw_name("100644", b"a/../../escape.txt", &pwned),
        Entry::raw_name("100644", absolute_name.as_bytes(), &pwned),
        Entry::raw_name("40000", b".git", &nested),
        Entry::raw_name("40000", b".GIT", &nested),
        Entry::raw_name("100644", b"dot/./file.txt", &pwned),
        Entry::file("ok.txt", &ok),
        Entry::dir("sub", &sub),
    ]);
    let head = raw.commit(&head_tree, &[&base], "head");
    let before = fixture.tmp_listing();

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert_eq!(
        files_under(&snapshot.head_dir()),
        ["ok.txt", "sub/fine.txt"]
    );
    assert!(!absolute_target.exists());
    assert!(!fixture.root().join("escape.txt").exists());
    let skipped_paths: Vec<(&str, SkipReason)> = snapshot
        .skipped
        .iter()
        .map(|entry| (entry.path.as_str(), entry.reason))
        .collect();
    for expected in [
        ("../pwned.txt", SkipReason::UnsafePath),
        ("a/../../escape.txt", SkipReason::UnsafePath),
        (absolute_name.as_str(), SkipReason::UnsafePath),
        (".git/pwned.txt", SkipReason::UnsafePath),
        (".GIT/pwned.txt", SkipReason::UnsafePath),
        ("dot/./file.txt", SkipReason::UnsafePath),
        ("sub/../pwned.txt", SkipReason::UnsafePath),
    ] {
        assert!(
            skipped_paths.contains(&expected),
            "{expected:?} not in {skipped_paths:?}"
        );
    }
    assert!(
        !listing(&snapshot.path)
            .iter()
            .any(|(path, _)| path.contains(".git"))
    );
    assert_contained(&fixture, &before);
}

#[tokio::test]
async fn names_that_are_not_utf8_are_skipped() {
    let fixture = Fixture::new();
    let raw = fixture.raw();
    let ok = raw.blob(b"fine\n");
    let data = raw.blob(b"data\n");
    let base_tree = raw.tree(&[Entry::file("ok.txt", &ok)]);
    let base = raw.commit(&base_tree, &[], "base");
    let head_tree = raw.tree(&[
        Entry::file("ok.txt", &ok),
        Entry::raw_name("100644", b"b\xffd.txt", &data),
    ]);
    let head = raw.commit(&head_tree, &[&base], "head");
    let before = fixture.tmp_listing();

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert_eq!(files_under(&snapshot.head_dir()), ["ok.txt"]);
    assert_eq!(snapshot.skipped.len(), 1);
    assert_eq!(snapshot.skipped[0].reason, SkipReason::NonUtf8Path);
    assert!(
        snapshot.changed_files.is_empty(),
        "{:?}",
        snapshot.changed_files
    );
    assert_contained(&fixture, &before);
}

#[tokio::test]
async fn a_submodule_is_recorded_and_never_fetched() {
    let fixture = Fixture::new();
    let raw = fixture.raw();
    let ok = raw.blob(b"fine\n");
    let modules = raw.blob(
        format!(
            "[submodule \"x\"]\n\tpath = vendor\n\turl = file://{}\n",
            fixture.outside().display()
        )
        .as_bytes(),
    );
    let base_tree = raw.tree(&[Entry::file("ok.txt", &ok)]);
    let base = raw.commit(&base_tree, &[], "base");
    let head_tree = raw.tree(&[
        Entry::file(".gitmodules", &modules),
        Entry::file("ok.txt", &ok),
        Entry::submodule("vendor", "1234567890123456789012345678901234567890"),
    ]);
    let head = raw.commit(&head_tree, &[&base], "head");
    let before = fixture.tmp_listing();

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert_eq!(files_under(&snapshot.head_dir()), [".gitmodules", "ok.txt"]);
    assert!(!snapshot.head_dir().join("vendor").exists());
    assert_eq!(
        snapshot.skipped,
        [skipped(Side::Head, "vendor", SkipReason::Submodule)]
    );
    assert_contained(&fixture, &before);
}

#[tokio::test]
async fn a_hostile_base_side_is_contained_too() {
    let fixture = Fixture::new();
    let raw = fixture.raw();
    let ok = raw.blob(b"fine\n");
    let target = raw.blob(b"/etc/passwd");
    let pwned = raw.blob(b"pwned\n");
    let base_tree = raw.tree(&[
        Entry::file("ok.txt", &ok),
        Entry::symlink("link", &target),
        Entry::raw_name("100644", b"../base-escape.txt", &pwned),
    ]);
    let base = raw.commit(&base_tree, &[], "base");
    let head_tree = raw.tree(&[Entry::file("ok.txt", &pwned)]);
    let head = raw.commit(&head_tree, &[&base], "head");
    let before = fixture.tmp_listing();

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert_eq!(files_under(&snapshot.base_dir()), ["ok.txt"]);
    assert!(!fixture.root().join("base-escape.txt").exists());
    assert_contained(&fixture, &before);
}
