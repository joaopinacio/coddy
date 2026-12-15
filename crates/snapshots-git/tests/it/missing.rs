use snapshots::domain::SnapshotError;

use crate::support::{Fixture, create};

const ABSENT: &str = "9999999999999999999999999999999999999999";

#[tokio::test]
async fn a_commit_the_cache_lacks_is_a_typed_error() {
    let fixture = Fixture::new();
    let work = fixture.work();
    work.write("a.txt", b"a\n");
    let known = work.commit("known");

    let missing_head = create(&fixture.snapshots(), &known, ABSENT).await;
    let missing_base = create(&fixture.snapshots(), ABSENT, &known).await;

    match missing_head {
        Err(SnapshotError::MissingCommit(sha)) => assert_eq!(sha.as_str(), ABSENT),
        other => panic!("expected MissingCommit, got {other:?}"),
    }
    match missing_base {
        Err(SnapshotError::MissingCommit(sha)) => assert_eq!(sha.as_str(), ABSENT),
        other => panic!("expected MissingCommit, got {other:?}"),
    }
    assert!(
        !fixture
            .root()
            .join(format!("octocat+hello+{known}+{ABSENT}"))
            .exists()
    );
}

#[tokio::test]
async fn a_repository_that_is_not_cached_reports_a_missing_commit() {
    let fixture = Fixture::new();

    let outcome = create(&fixture.snapshots(), ABSENT, ABSENT).await;

    assert!(
        matches!(outcome, Err(SnapshotError::MissingCommit(_))),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn a_tree_object_is_not_a_commit() {
    let fixture = Fixture::new();
    let raw = fixture.raw();
    let commit = raw.clean_commit(&[("a.txt", "a")]);
    let tree = crate::support::git(raw.git_dir(), &["rev-parse", &format!("{commit}^{{tree}}")]);

    let outcome = create(&fixture.snapshots(), &commit, &tree).await;

    assert!(
        matches!(outcome, Err(SnapshotError::MissingCommit(_))),
        "{outcome:?}"
    );
}
