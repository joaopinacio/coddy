use repositories::clone_task::{CLONE_JOB_KIND, CloneTask};

use crate::support::repository;

#[test]
fn the_job_kind_is_stable() {
    assert_eq!(CLONE_JOB_KIND, "repository.clone");
}

#[test]
fn the_dedup_key_depends_on_the_repository_id_only() {
    let first = CloneTask::for_repository(&repository(7, "octocat", "hello"));
    let renamed = CloneTask::for_repository(&repository(7, "octocat", "renamed"));
    let other = CloneTask::for_repository(&repository(8, "octocat", "hello"));

    assert_eq!(first.dedup_key(), renamed.dedup_key());
    assert_ne!(first.dedup_key(), other.dedup_key());
    assert!(first.dedup_key().contains('7'));
}

#[test]
fn the_payload_round_trips() {
    let task = CloneTask::for_repository(&repository(7, "octocat", "hello"));

    let payload = task.payload();

    assert_eq!(payload["repository_id"], 7);
    assert_eq!(CloneTask::from_payload(&payload).unwrap(), task);
}

#[test]
fn a_payload_with_an_unsafe_name_is_refused() {
    let payload = serde_json::json!({"repository_id": 7, "owner": "octocat", "name": "../x"});

    assert!(CloneTask::from_payload(&payload).is_err());
}

#[test]
fn a_payload_missing_a_field_is_refused() {
    let payload = serde_json::json!({"owner": "octocat", "name": "hello"});

    assert!(CloneTask::from_payload(&payload).is_err());
}
