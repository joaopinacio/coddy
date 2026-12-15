use std::fs;

use snapshots::ports::Snapshots;
use time::OffsetDateTime;

use crate::support::{Fixture, create, files_under, listing, now, request};

fn pull_request(fixture: &Fixture) -> (String, String) {
    let work = fixture.work();
    work.write("a.txt", b"one\n");
    let base = work.commit("base");
    work.write("a.txt", b"two\n");
    (base, work.commit("head"))
}

#[tokio::test]
async fn a_repeated_call_reuses_the_complete_snapshot_without_running_git() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);
    let first = create(&fixture.snapshots(), &base, &head).await.unwrap();
    let marker = first.path.join("head").join("a.txt");
    let inode = |path: &std::path::Path| {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).unwrap().ino()
    };
    let before = inode(&marker);
    let no_git = fixture.snapshots_with(
        fixture
            .config(Default::default())
            .with_program("/nonexistent/git"),
    );
    let later = now() + time::Duration::hours(5);

    let second = no_git.create(&request(&base, &head), later).await.unwrap();

    assert_eq!(second, first);
    assert_eq!(second.created_at, now());
    assert_eq!(inode(&marker), before);
}

#[tokio::test]
async fn different_pull_requests_get_different_snapshots() {
    let fixture = Fixture::new();
    let work = fixture.work();
    work.write("a.txt", b"one\n");
    let base = work.commit("base");
    work.write("a.txt", b"two\n");
    let first_head = work.commit("first");
    work.write("a.txt", b"three\n");
    let second_head = work.commit("second");
    let snapshots = fixture.snapshots();

    let first = create(&snapshots, &base, &first_head).await.unwrap();
    let second = create(&snapshots, &base, &second_head).await.unwrap();

    assert_ne!(first.path, second.path);
    assert_eq!(
        fs::read_to_string(first.head_dir().join("a.txt")).unwrap(),
        "two\n"
    );
    assert_eq!(
        fs::read_to_string(second.head_dir().join("a.txt")).unwrap(),
        "three\n"
    );
}

#[tokio::test]
async fn concurrent_calls_for_one_pull_request_build_one_snapshot() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);
    let snapshots = std::sync::Arc::new(fixture.snapshots());

    let calls: Vec<_> = (0..4)
        .map(|_| {
            let snapshots = std::sync::Arc::clone(&snapshots);
            let request = request(&base, &head);
            tokio::spawn(async move { snapshots.create(&request, now()).await })
        })
        .collect();
    let mut results = Vec::new();
    for call in calls {
        results.push(call.await.unwrap().unwrap());
    }

    assert!(results.windows(2).all(|pair| pair[0] == pair[1]));
    assert_eq!(files_under(&results[0].head_dir()), ["a.txt"]);
}

#[tokio::test]
async fn an_incomplete_directory_at_the_final_path_is_rebuilt() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);
    let id = snapshots::domain::SnapshotId::for_request(&request(&base, &head));
    let broken = fixture.root().join(id.as_str());
    fs::create_dir_all(broken.join("head")).unwrap();
    fs::write(broken.join("meta.json"), "not json").unwrap();

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert_eq!(files_under(&snapshot.head_dir()), ["a.txt"]);
}

#[tokio::test]
async fn remove_deletes_a_read_only_snapshot() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);
    let snapshots = fixture.snapshots();
    let snapshot = create(&snapshots, &base, &head).await.unwrap();

    snapshots.remove(&snapshot).await.unwrap();

    assert!(!snapshot.path.exists());
    snapshots.remove(&snapshot).await.unwrap();
    assert!(
        listing(&fixture.root())
            .iter()
            .all(|(path, _)| path == ".incoming")
    );
}

#[tokio::test]
async fn a_snapshot_can_be_created_again_after_remove() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);
    let snapshots = fixture.snapshots();
    let snapshot = create(&snapshots, &base, &head).await.unwrap();
    snapshots.remove(&snapshot).await.unwrap();

    let again = create(&snapshots, &base, &head).await.unwrap();

    assert_eq!(files_under(&again.head_dir()), ["a.txt"]);
}

#[tokio::test]
async fn sweep_removes_old_snapshots_and_stale_incoming_but_keeps_recent_and_foreign_dirs() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);
    let snapshots = fixture.snapshots();
    let snapshot = create(&snapshots, &base, &head).await.unwrap();
    let stale_id = format!("octocat+hello+{}+{}", "1".repeat(40), "2".repeat(40));
    let stale = fixture.root().join(".incoming").join(&stale_id);
    fs::create_dir_all(stale.join("head")).unwrap();
    fs::write(stale.join("head/x.txt"), "x").unwrap();
    crate::support::lock(&stale);
    let foreign = fixture.root().join("precious");
    fs::create_dir_all(&foreign).unwrap();
    fs::write(foreign.join("keep.txt"), "keep").unwrap();
    let long_ago = OffsetDateTime::from_unix_timestamp(0).unwrap();

    let removed = snapshots.sweep(long_ago).await.unwrap();

    assert_eq!(removed, 0);
    assert!(snapshot.path.exists());
    assert!(stale.exists());

    let removed = snapshots
        .sweep(now() + time::Duration::days(3650))
        .await
        .unwrap();

    assert_eq!(removed, 2);
    assert!(!snapshot.path.exists());
    assert!(!stale.exists());
    assert!(fixture.root().join(".incoming").exists());
    assert!(foreign.join("keep.txt").exists());
}

#[tokio::test]
async fn sweep_on_a_missing_root_does_nothing() {
    let fixture = Fixture::new();

    assert_eq!(fixture.snapshots().sweep(now()).await.unwrap(), 0);
    assert!(!fixture.root().exists());
}
