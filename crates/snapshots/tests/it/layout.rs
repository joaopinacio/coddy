use std::path::PathBuf;

use snapshots::domain::{CommitSha, Repository, Snapshot, SnapshotId, SnapshotRequest};
use time::OffsetDateTime;

#[test]
fn a_snapshot_names_its_files_under_its_directory() {
    let request = SnapshotRequest {
        repository: Repository::parse("octocat", "hello").unwrap(),
        base: CommitSha::parse(&"1".repeat(40)).unwrap(),
        head: CommitSha::parse(&"2".repeat(40)).unwrap(),
    };
    let snapshot = Snapshot {
        id: SnapshotId::for_request(&request),
        path: PathBuf::from("/data/snap"),
        repository: request.repository,
        base: request.base,
        head: request.head,
        merge_base: CommitSha::parse(&"3".repeat(40)).unwrap(),
        created_at: OffsetDateTime::UNIX_EPOCH,
        changed_files: Vec::new(),
        skipped: Vec::new(),
    };

    assert_eq!(snapshot.head_dir(), PathBuf::from("/data/snap/head"));
    assert_eq!(snapshot.base_dir(), PathBuf::from("/data/snap/base"));
    assert_eq!(snapshot.diff_file(), PathBuf::from("/data/snap/diff.patch"));
    assert_eq!(
        snapshot.changed_files_file(),
        PathBuf::from("/data/snap/changed-files.json")
    );
    assert_eq!(snapshot.meta_file(), PathBuf::from("/data/snap/meta.json"));
}
