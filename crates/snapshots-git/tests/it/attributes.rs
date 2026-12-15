use std::fs;

use crate::support::{Entry, Fixture, create, read, write_script};

const ATTRIBUTES: &str = "*.txt filter=evil diff=evil export-subst\n*.log -diff\n";

#[tokio::test]
async fn gitattributes_filters_textconv_and_export_subst_are_never_applied() {
    let fixture = Fixture::new();
    let raw = fixture.raw();
    let scripts = tempfile::TempDir::new().unwrap();
    let canary = fixture.outside().join("ran");
    let hook = write_script(
        scripts.path(),
        "hook.sh",
        &format!("echo ran >> {}\ncat", canary.display()),
    );
    let hook = hook.to_str().unwrap();
    for (key, value) in [
        ("filter.evil.smudge", hook),
        ("filter.evil.clean", hook),
        ("filter.evil.process", hook),
        ("filter.evil.required", "true"),
        ("diff.evil.textconv", hook),
        ("diff.evil.command", hook),
        ("diff.external", hook),
        ("core.fsmonitor", hook),
    ] {
        raw.config(key, value);
    }
    let attributes = raw.blob(ATTRIBUTES.as_bytes());
    let old_text = raw.blob(b"$Format:%H$\n$Id$\nold\n");
    let new_text = raw.blob(b"$Format:%H$\n$Id$\nnew\n");
    let old_log = raw.blob(b"old line\n");
    let new_log = raw.blob(b"new line\n");
    let base_tree = raw.tree(&[
        Entry::file(".gitattributes", &attributes),
        Entry::file("a.log", &old_log),
        Entry::file("a.txt", &old_text),
    ]);
    let base = raw.commit(&base_tree, &[], "base");
    let head_tree = raw.tree(&[
        Entry::file(".gitattributes", &attributes),
        Entry::file("a.log", &new_log),
        Entry::file("a.txt", &new_text),
    ]);
    let head = raw.commit(&head_tree, &[&base], "head");
    crate::support::git(
        raw.git_dir(),
        &["symbolic-ref", "HEAD", &format!("refs/heads/{head}")],
    );
    raw.config("attr.tree", &head);
    fs::create_dir_all(raw.git_dir().join("info")).unwrap();
    fs::write(raw.git_dir().join("info/attributes"), "*.txt diff=evil\n").unwrap();

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert!(!canary.exists(), "a configured filter or driver ran");
    assert_eq!(
        read(&snapshot.head_dir().join("a.txt")),
        "$Format:%H$\n$Id$\nnew\n"
    );
    assert_eq!(
        read(&snapshot.head_dir().join(".gitattributes")),
        ATTRIBUTES
    );
    let diff = read(&snapshot.diff_file());
    assert!(diff.contains("-old\n+new\n"), "{diff}");
    assert!(
        diff.contains("-old line\n+new line\n"),
        "an attribute changed how git diffs the file:\n{diff}"
    );
    let log = snapshot
        .changed_files
        .iter()
        .find(|file| file.path == "a.log")
        .unwrap();
    assert!(!log.binary);
    assert!(fs::read_dir(fixture.outside()).unwrap().count() == 1);
}
