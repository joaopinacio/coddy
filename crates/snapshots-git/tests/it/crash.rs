use std::time::Duration;

use snapshots::domain::SnapshotId;
use snapshots::ports::Snapshots;

use crate::support::{Fixture, create, files_under, listing, request, write_script};

#[tokio::test]
async fn a_crash_mid_build_leaves_nothing_that_looks_complete() {
    let fixture = Fixture::new();
    let work = fixture.work();
    work.write("a.txt", b"one\n");
    let base = work.commit("base");
    work.write("a.txt", b"two\n");
    work.write("b.txt", b"b\n");
    let head = work.commit("head");
    let scripts = tempfile::TempDir::new().unwrap();
    let stall = write_script(
        scripts.path(),
        "git",
        "case \" $* \" in *\" cat-file \"*) exec sleep 60;; esac\nexec git \"$@\"",
    );
    let stalled = fixture.snapshots_with(fixture.config(Default::default()).with_program(stall));
    let id = SnapshotId::for_request(&request(&base, &head));
    let incoming = fixture.root().join(".incoming").join(id.as_str());

    let building = {
        let request = request(&base, &head);
        tokio::spawn(async move { stalled.create(&request, crate::support::now()).await })
    };
    for _ in 0..200 {
        if incoming.join("head").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(incoming.join("head").exists(), "the build never started");
    building.abort();
    let _ = building.await;

    assert!(!fixture.root().join(id.as_str()).exists());
    let complete: Vec<String> = listing(&fixture.root())
        .into_iter()
        .map(|(path, _)| path)
        .filter(|path| path.ends_with("meta.json") && !path.starts_with(".incoming"))
        .collect();
    assert!(complete.is_empty(), "{complete:?}");

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert_eq!(files_under(&snapshot.head_dir()), ["a.txt", "b.txt"]);
    assert!(listing(&fixture.root().join(".incoming")).is_empty());
}

#[tokio::test]
async fn stale_incoming_leftovers_are_wiped_by_the_next_call() {
    let fixture = Fixture::new();
    let work = fixture.work();
    work.write("a.txt", b"one\n");
    let base = work.commit("base");
    work.write("a.txt", b"two\n");
    let head = work.commit("head");
    let id = SnapshotId::for_request(&request(&base, &head));
    let stale = fixture.root().join(".incoming").join(id.as_str());
    std::fs::create_dir_all(stale.join("head/deep")).unwrap();
    std::fs::write(stale.join("head/deep/planted.txt"), "stale").unwrap();
    std::fs::write(stale.join("meta.json"), "{}").unwrap();
    crate::support::lock(&stale);

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert_eq!(files_under(&snapshot.head_dir()), ["a.txt"]);
    assert_ne!(std::fs::read_to_string(snapshot.meta_file()).unwrap(), "{}");
    assert!(listing(&fixture.root().join(".incoming")).is_empty());
}

#[tokio::test]
async fn a_failed_build_cleans_up_after_itself() {
    let fixture = Fixture::new();
    let work = fixture.work();
    work.write("a.txt", b"one\n");
    let base = work.commit("base");
    work.write("a.txt", b"two\n");
    let head = work.commit("head");
    let scripts = tempfile::TempDir::new().unwrap();
    let broken = write_script(
        scripts.path(),
        "git",
        "case \" $* \" in *\" cat-file \"*) echo boom >&2; exit 3;; esac\nexec git \"$@\"",
    );
    let snapshots = fixture.snapshots_with(fixture.config(Default::default()).with_program(broken));

    let outcome = create(&snapshots, &base, &head).await;

    assert!(
        matches!(
            outcome,
            Err(snapshots::domain::SnapshotError::Unexpected(_))
        ),
        "{outcome:?}"
    );
    assert!(
        listing(&fixture.root())
            .into_iter()
            .all(|(path, _)| path == ".incoming")
    );
}
