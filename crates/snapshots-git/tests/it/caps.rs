use snapshots::domain::{Limit, Limits, SkipReason, SnapshotError};

use crate::support::{Fixture, create, files_under, listing, read};

fn assert_nothing_left(fixture: &Fixture) {
    let left: Vec<String> = if fixture.root().exists() {
        listing(&fixture.root())
            .into_iter()
            .map(|(path, _)| path)
            .filter(|path| path != ".incoming")
            .collect()
    } else {
        Vec::new()
    };
    assert!(left.is_empty(), "left behind: {left:?}");
}

fn limits(f: impl FnOnce(&mut Limits)) -> Limits {
    let mut limits = Limits::default();
    f(&mut limits);
    limits
}

fn two_commits(fixture: &Fixture, files: &[(&str, &[u8])]) -> (String, String) {
    let work = fixture.work();
    work.write("seed.txt", b"seed\n");
    let base = work.commit("base");
    for (path, content) in files {
        work.write(path, content);
    }
    (base, work.commit("head"))
}

#[tokio::test]
async fn too_many_files_is_too_large() {
    let fixture = Fixture::new();
    let (base, head) = two_commits(&fixture, &[("a.txt", b"a"), ("b.txt", b"b")]);
    let snapshots = fixture.snapshots_with(fixture.config(limits(|l| l.max_files = 2)));

    let outcome = create(&snapshots, &base, &head).await;

    assert!(
        matches!(outcome, Err(SnapshotError::TooLarge(Limit::Files))),
        "{outcome:?}"
    );
    assert_nothing_left(&fixture);
}

#[tokio::test]
async fn files_at_the_limit_are_accepted() {
    let fixture = Fixture::new();
    let (base, head) = two_commits(&fixture, &[("a.txt", b"a"), ("b.txt", b"b")]);
    let snapshots = fixture.snapshots_with(fixture.config(limits(|l| l.max_files = 3)));

    let snapshot = create(&snapshots, &base, &head).await.unwrap();

    assert_eq!(
        files_under(&snapshot.head_dir()),
        ["a.txt", "b.txt", "seed.txt"]
    );
}

#[tokio::test]
async fn too_many_bytes_is_too_large() {
    let fixture = Fixture::new();
    let (base, head) = two_commits(
        &fixture,
        &[("a.txt", &[b'x'; 600]), ("b.txt", &[b'y'; 600])],
    );
    let snapshots = fixture.snapshots_with(fixture.config(limits(|l| l.max_total_bytes = 1000)));

    let outcome = create(&snapshots, &base, &head).await;

    assert!(
        matches!(outcome, Err(SnapshotError::TooLarge(Limit::Bytes))),
        "{outcome:?}"
    );
    assert_nothing_left(&fixture);
}

#[tokio::test]
async fn a_diff_over_the_limit_is_too_large() {
    let fixture = Fixture::new();
    let body: String = (0..200).map(|n| format!("line {n}\n")).collect();
    let (base, head) = two_commits(&fixture, &[("a.txt", body.as_bytes())]);
    let snapshots = fixture.snapshots_with(fixture.config(limits(|l| l.max_diff_bytes = 500)));

    let outcome = create(&snapshots, &base, &head).await;

    assert!(
        matches!(outcome, Err(SnapshotError::TooLarge(Limit::Diff))),
        "{outcome:?}"
    );
    assert_nothing_left(&fixture);
}

#[tokio::test]
async fn a_huge_file_is_listed_but_left_out_of_the_tree_and_the_diff() {
    let fixture = Fixture::new();
    let huge: String = (0..400).map(|n| format!("generated line {n}\n")).collect();
    let (base, head) = two_commits(
        &fixture,
        &[
            ("generated.txt", huge.as_bytes()),
            ("small.txt", b"small\n"),
        ],
    );
    let snapshots = fixture.snapshots_with(fixture.config(limits(|l| l.max_file_bytes = 1000)));

    let snapshot = create(&snapshots, &base, &head).await.unwrap();

    assert_eq!(files_under(&snapshot.head_dir()), ["seed.txt", "small.txt"]);
    let diff = read(&snapshot.diff_file());
    assert!(!diff.contains("generated line"), "{diff}");
    assert!(diff.contains("+small"), "{diff}");
    let generated = snapshot
        .changed_files
        .iter()
        .find(|file| file.path == "generated.txt")
        .unwrap();
    assert!(generated.binary);
    assert_eq!(
        snapshot
            .skipped
            .iter()
            .map(|entry| entry.reason)
            .collect::<Vec<_>>(),
        [SkipReason::TooLarge]
    );
}
