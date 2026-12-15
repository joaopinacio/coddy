use pull_requests::domain::{Branch, PullNumber, PullRequest};
use pull_requests::tasks::{PollTask, ReviewTask};
use serde_json::{Value, json};

use crate::support::{pull, repository, sha};

fn review() -> ReviewTask {
    ReviewTask::for_pull_request(&repository(), &pull(12, 'a'))
}

#[test]
fn a_review_task_survives_the_payload_round_trip() {
    let task = review();

    assert_eq!(ReviewTask::from_payload(&task.payload()).unwrap(), task);
}

#[test]
fn the_review_payload_carries_everything_a_snapshot_needs() {
    assert_eq!(
        review().payload(),
        json!({
            "repository_id": 7,
            "owner": "octocat",
            "name": "hello",
            "number": 12,
            "base_ref": "main",
            "base_sha": sha('b'),
            "head_ref": "feature",
            "head_sha": sha('a'),
        })
    );
}

#[test]
fn the_review_dedup_key_names_repository_pull_request_and_head() {
    assert_eq!(review().dedup_key(), format!("review:7:12:{}", sha('a')));
}

#[test]
fn a_new_head_changes_the_review_dedup_key_and_a_new_base_does_not() {
    let mut moved_head: PullRequest = pull(12, 'c');
    let other_base = {
        let mut other = pull(12, 'a');
        other.base = Branch::new("main", &sha('d')).unwrap();
        other
    };
    moved_head.number = PullNumber::new(12).unwrap();

    let key = |pull: &PullRequest| ReviewTask::for_pull_request(&repository(), pull).dedup_key();

    assert_ne!(key(&moved_head), review().dedup_key());
    assert_eq!(key(&other_base), review().dedup_key());
}

#[test]
fn a_review_payload_with_a_bad_field_is_refused() {
    let good = review().payload();
    let broken = |key: &str, value: Value| {
        let mut payload = good.clone();
        payload[key] = value;
        payload
    };
    for (label, payload) in [
        ("owner path", broken("owner", json!("../etc"))),
        ("name flag", broken("name", json!("--upload-pack=x"))),
        ("short sha", broken("head_sha", json!("abc123"))),
        ("non hex sha", broken("base_sha", json!("z".repeat(40)))),
        ("zero number", broken("number", json!(0))),
        ("empty branch", broken("head_ref", json!(""))),
        ("text number", broken("number", json!("12"))),
        ("missing id", broken("repository_id", Value::Null)),
    ] {
        assert!(ReviewTask::from_payload(&payload).is_err(), "{label}");
    }
}

#[test]
fn an_uppercase_sha_is_normalized() {
    let mut payload = review().payload();
    payload["head_sha"] = json!(sha('a').to_uppercase());

    let task = ReviewTask::from_payload(&payload).unwrap();

    assert_eq!(task.head.sha.as_str(), sha('a'));
}

#[test]
fn a_poll_task_survives_the_payload_round_trip_and_keys_on_the_bucket() {
    let task = PollTask {
        repository: repository(),
        bucket: 28_000_123,
    };

    assert_eq!(PollTask::from_payload(&task.payload()).unwrap(), task);
    assert_eq!(task.dedup_key(), "poll:7:28000123");
}

#[test]
fn a_poll_payload_with_a_bad_field_is_refused() {
    for payload in [
        json!({"repository_id": 7, "owner": "a/b", "name": "hello", "bucket": 1}),
        json!({"repository_id": 7, "owner": "octocat", "name": "hello"}),
        json!({"owner": "octocat", "name": "hello", "bucket": 1}),
    ] {
        assert!(PollTask::from_payload(&payload).is_err(), "{payload}");
    }
}
