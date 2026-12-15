use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

pub const CLAIM_PATH: &str = "/runner/v1/claims";
pub const HEARTBEAT_PATH: &str = "/runner/v1/tasks/{id}/heartbeat";
pub const RESULT_PATH: &str = "/runner/v1/tasks/{id}/result";
pub const FAILURE_PATH: &str = "/runner/v1/tasks/{id}/failure";

pub fn task_path(template: &str, id: i64) -> String {
    template.replace("{id}", &id.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClaimRequest {
    pub runner_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClaimedTask {
    pub id: i64,
    pub attempt: u32,
    pub snapshot_path: String,
    pub prompt_id: String,
    #[serde(with = "time::serde::rfc3339")]
    pub deadline: OffsetDateTime,
    pub timeout_secs: u64,
    pub lease_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HeartbeatRequest {
    pub attempt: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResultRequest {
    pub attempt: u32,
    pub output: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Timeout,
    Crashed,
    OutputTooLarge,
    ProviderError,
    AuthFailed,
    RateLimited,
    Overloaded,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FailureRequest {
    pub attempt: u32,
    pub kind: FailureKind,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::datetime;

    use super::{ClaimedTask, FailureKind, FailureRequest, task_path};

    #[test]
    fn a_claimed_task_has_a_stable_json_shape() {
        let task = ClaimedTask {
            id: 7,
            attempt: 2,
            snapshot_path: "/var/lib/coddy/snapshots/a".to_owned(),
            prompt_id: "finder".to_owned(),
            deadline: datetime!(2026-01-02 03:04:05 UTC),
            timeout_secs: 90,
            lease_secs: 60,
        };

        assert_eq!(
            serde_json::to_value(&task).unwrap(),
            json!({
                "id": 7,
                "attempt": 2,
                "snapshot_path": "/var/lib/coddy/snapshots/a",
                "prompt_id": "finder",
                "deadline": "2026-01-02T03:04:05Z",
                "timeout_secs": 90,
                "lease_secs": 60
            })
        );
    }

    #[test]
    fn provider_failure_classes_travel_as_snake_case() {
        for (text, expected) in [
            ("auth_failed", FailureKind::AuthFailed),
            ("rate_limited", FailureKind::RateLimited),
            ("overloaded", FailureKind::Overloaded),
        ] {
            let parsed: FailureRequest = serde_json::from_value(json!({
                "attempt": 1,
                "kind": text,
                "message": "m"
            }))
            .unwrap();

            assert_eq!(parsed.kind, expected, "{text}");
        }
    }

    #[test]
    fn failure_kinds_use_snake_case_and_reject_backend_only_reasons() {
        let parsed: FailureRequest = serde_json::from_value(json!({
            "attempt": 1,
            "kind": "output_too_large",
            "message": "too much"
        }))
        .unwrap();

        assert_eq!(parsed.kind, FailureKind::OutputTooLarge);
        assert!(
            serde_json::from_value::<FailureRequest>(json!({
                "attempt": 1,
                "kind": "lease_expired",
                "message": ""
            }))
            .is_err()
        );
    }

    #[test]
    fn task_paths_fill_in_the_id() {
        assert_eq!(
            task_path(super::HEARTBEAT_PATH, 12),
            "/runner/v1/tasks/12/heartbeat"
        );
    }
}
