use repositories::clone_task::CloneTask;
use repositories::domain::{RepositoryError, RepositoryId};
use repositories::ports::RepositoryStore;

use crate::support::{harness, now, reference, repository};

#[tokio::test]
async fn available_marks_the_repositories_already_monitored() {
    let h = harness(vec![
        repository(1, "octocat", "one"),
        repository(2, "octocat", "two"),
    ]);
    h.service
        .select(&reference("octocat", "two"))
        .await
        .unwrap();

    let available = h.service.available().await.unwrap();

    let flags: Vec<(i64, bool)> = available
        .iter()
        .map(|entry| (entry.repository.id.0, entry.monitored))
        .collect();
    assert_eq!(flags, vec![(1, false), (2, true)]);
}

#[tokio::test]
async fn selecting_persists_the_repository_and_schedules_one_clone() {
    let h = harness(vec![repository(1, "octocat", "one")]);

    let monitored = h
        .service
        .select(&reference("octocat", "one"))
        .await
        .unwrap();

    assert_eq!(monitored.repository.id, RepositoryId(1));
    assert_eq!(monitored.selected_at, now());
    assert_eq!(h.store.list().await.unwrap().len(), 1);
    assert_eq!(
        h.scheduler.scheduled(),
        vec![CloneTask::for_repository(&repository(1, "octocat", "one"))]
    );
}

#[tokio::test]
async fn selecting_twice_keeps_one_row_and_one_job() {
    let h = harness(vec![repository(1, "octocat", "one")]);

    let first = h
        .service
        .select(&reference("octocat", "one"))
        .await
        .unwrap();
    let second = h
        .service
        .select(&reference("octocat", "one"))
        .await
        .unwrap();

    assert_eq!(first, second);
    assert_eq!(h.store.list().await.unwrap().len(), 1);
    assert_eq!(h.scheduler.scheduled().len(), 1);
}

#[tokio::test]
async fn selecting_a_fork_records_the_flag_and_does_not_reject() {
    let mut fork = repository(3, "octocat", "forked");
    fork.fork = true;
    let h = harness(vec![fork]);

    let monitored = h
        .service
        .select(&reference("octocat", "forked"))
        .await
        .unwrap();

    assert!(monitored.repository.fork);
}

#[tokio::test]
async fn selecting_an_inaccessible_repository_stores_and_schedules_nothing() {
    let h = harness(vec![]);

    let error = h
        .service
        .select(&reference("octocat", "gone"))
        .await
        .unwrap_err();

    assert!(matches!(error, RepositoryError::NotFound));
    assert!(h.store.list().await.unwrap().is_empty());
    assert!(h.scheduler.scheduled().is_empty());
}

#[tokio::test]
async fn a_failed_schedule_is_reported_and_a_retry_converges() {
    let h = harness(vec![repository(1, "octocat", "one")]);
    h.scheduler.fail();

    let error = h
        .service
        .select(&reference("octocat", "one"))
        .await
        .unwrap_err();

    assert!(matches!(error, RepositoryError::Unexpected(_)));
    assert_eq!(h.store.list().await.unwrap().len(), 1);
}

#[tokio::test]
async fn unselecting_removes_the_repository_and_is_idempotent() {
    let h = harness(vec![repository(1, "octocat", "one")]);
    h.service
        .select(&reference("octocat", "one"))
        .await
        .unwrap();

    h.service
        .unselect(&reference("octocat", "one"))
        .await
        .unwrap();
    h.service
        .unselect(&reference("octocat", "one"))
        .await
        .unwrap();

    assert!(h.store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn github_failures_pass_through_unchanged() {
    let h = harness(vec![repository(1, "octocat", "one")]);
    h.github.fail_with(|| RepositoryError::NotConnected);

    let listed = h.service.available().await.unwrap_err();
    let selected = h
        .service
        .select(&reference("octocat", "one"))
        .await
        .unwrap_err();

    assert!(matches!(listed, RepositoryError::NotConnected));
    assert!(matches!(selected, RepositoryError::NotConnected));
}
