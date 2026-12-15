use crate::support::{Fixture, create, files_under, read};

#[tokio::test]
async fn the_merge_base_is_used_when_the_base_branch_has_moved_on() {
    let fixture = Fixture::new();
    let work = fixture.work();
    work.write("main.txt", b"original\n");
    work.write("shared.txt", b"shared\n");
    let fork_point = work.commit("fork point");
    work.write("feature.txt", b"feature\n");
    let head = work.commit("feature");
    work.branch("moved", &fork_point);
    work.write("main.txt", b"moved on\n");
    work.write("late.txt", b"late\n");
    let moved_base = work.commit("base moved on");

    let snapshot = create(&fixture.snapshots(), &moved_base, &head)
        .await
        .unwrap();

    assert_eq!(snapshot.base.as_str(), moved_base);
    assert_eq!(snapshot.merge_base.as_str(), fork_point);
    let paths: Vec<&str> = snapshot
        .changed_files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(paths, ["feature.txt"]);
    let diff = read(&snapshot.diff_file());
    assert!(diff.contains("+feature"), "{diff}");
    assert!(!diff.contains("moved on"), "{diff}");
    assert!(!diff.contains("late.txt"), "{diff}");
    assert_eq!(read(&snapshot.head_dir().join("main.txt")), "original\n");
    assert_eq!(files_under(&snapshot.base_dir()), Vec::<String>::new());
}

#[tokio::test]
async fn unrelated_histories_have_no_merge_base() {
    let fixture = Fixture::new();
    let raw = fixture.raw();
    let first = raw.clean_commit(&[("a.txt", "a")]);
    let second = raw.clean_commit(&[("b.txt", "b")]);

    let outcome = create(&fixture.snapshots(), &first, &second).await;

    assert!(
        matches!(outcome, Err(snapshots::domain::SnapshotError::NoMergeBase)),
        "{outcome:?}"
    );
    assert!(
        !fixture.root().join(".incoming").exists()
            || crate::support::listing(&fixture.root().join(".incoming")).is_empty()
    );
}
