use std::fmt;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use time::OffsetDateTime;

pub const DEFAULT_MAX_ATTEMPTS: NonZeroU32 = NonZeroU32::new(3).unwrap();
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_NAME_LEN: usize = 64;
const MAX_MESSAGE_CHARS: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TaskId(pub i64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidName(&'static str);

impl fmt::Display for InvalidName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid {}", self.0)
    }
}

impl std::error::Error for InvalidName {}

fn name_chars_ok(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_NAME_LEN
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptId(String);

impl PromptId {
    pub fn parse(value: &str) -> Result<Self, InvalidName> {
        if name_chars_ok(value) && !value.starts_with('.') {
            Ok(Self(value.to_owned()))
        } else {
            Err(InvalidName("prompt id"))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerId(String);

impl RunnerId {
    pub fn parse(value: &str) -> Result<Self, InvalidName> {
        if name_chars_ok(value) {
            Ok(Self(value.to_owned()))
        } else {
            Err(InvalidName("runner id"))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupKey(String);

impl DedupKey {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotPath(PathBuf);

impl SnapshotPath {
    pub fn parse(value: &str) -> Result<Self, InvalidName> {
        let path = Path::new(value);
        let clean = path.is_absolute()
            && value.len() > 1
            && value
                .split('/')
                .skip(1)
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if clean && !value.contains('\0') {
            Ok(Self(path.to_path_buf()))
        } else {
            Err(InvalidName("snapshot path"))
        }
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TaskProvider {
    Claude,
    Cursor,
}

impl TaskProvider {
    pub const ALL: [Self; 2] = [Self::Claude, Self::Cursor];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Cursor => "cursor",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|provider| provider.as_str() == value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output(String);

impl Output {
    pub fn new(value: String) -> Result<Self, OutputTooLarge> {
        if value.len() > MAX_OUTPUT_BYTES {
            Err(OutputTooLarge)
        } else {
            Ok(Self(value))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputTooLarge;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureReason {
    Timeout,
    Crashed,
    OutputTooLarge,
    ProviderError,
    AuthFailed,
    RateLimited,
    Overloaded,
    LeaseExpired,
    DeadlineExceeded,
}

impl FailureReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Crashed => "crashed",
            Self::OutputTooLarge => "output_too_large",
            Self::ProviderError => "provider_error",
            Self::AuthFailed => "auth_failed",
            Self::RateLimited => "rate_limited",
            Self::Overloaded => "overloaded",
            Self::LeaseExpired => "lease_expired",
            Self::DeadlineExceeded => "deadline_exceeded",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::Timeout,
            Self::Crashed,
            Self::OutputTooLarge,
            Self::ProviderError,
            Self::AuthFailed,
            Self::RateLimited,
            Self::Overloaded,
            Self::LeaseExpired,
            Self::DeadlineExceeded,
        ]
        .into_iter()
        .find(|reason| reason.as_str() == value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub reason: FailureReason,
    pub message: String,
}

impl Failure {
    pub fn new(reason: FailureReason, message: &str) -> Self {
        Self {
            reason,
            message: message.chars().take(MAX_MESSAGE_CHARS).collect(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewTask {
    pub dedup_key: DedupKey,
    pub snapshot_path: SnapshotPath,
    pub prompt_id: PromptId,
    pub provider: TaskProvider,
    pub deadline: OffsetDateTime,
    pub max_attempts: NonZeroU32,
}

impl NewTask {
    pub fn new(
        dedup_key: DedupKey,
        snapshot_path: SnapshotPath,
        prompt_id: PromptId,
        deadline: OffsetDateTime,
    ) -> Self {
        Self {
            dedup_key,
            snapshot_path,
            prompt_id,
            provider: TaskProvider::Claude,
            deadline,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
        }
    }

    #[must_use]
    pub fn with_provider(mut self, provider: TaskProvider) -> Self {
        self.provider = provider;
        self
    }

    #[must_use]
    pub fn with_max_attempts(mut self, max_attempts: NonZeroU32) -> Self {
        self.max_attempts = max_attempts;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    Created(TaskId),
    Duplicate(TaskId),
}

impl Enqueued {
    pub fn id(self) -> TaskId {
        match self {
            Self::Created(id) | Self::Duplicate(id) => id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease {
    pub id: TaskId,
    pub attempt: u32,
}

#[derive(Debug, Clone)]
pub struct Claimed {
    pub lease: Lease,
    pub snapshot_path: SnapshotPath,
    pub prompt_id: PromptId,
    pub provider: TaskProvider,
    pub deadline: OffsetDateTime,
    pub max_attempts: NonZeroU32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskState {
    Queued,
    Running {
        runner: RunnerId,
        lease_expires_at: OffsetDateTime,
    },
    Succeeded {
        output: Output,
    },
    Failed(Failure),
}

#[derive(Debug, Clone)]
pub struct Task {
    pub id: TaskId,
    pub dedup_key: DedupKey,
    pub snapshot_path: SnapshotPath,
    pub prompt_id: PromptId,
    pub provider: TaskProvider,
    pub deadline: OffsetDateTime,
    pub attempt: u32,
    pub max_attempts: NonZeroU32,
    pub state: TaskState,
}

#[cfg(test)]
mod tests {
    use super::{Failure, FailureReason, Output, PromptId, RunnerId, SnapshotPath, TaskProvider};

    #[test]
    fn providers_round_trip_through_their_names_and_unknown_names_are_refused() {
        for provider in TaskProvider::ALL {
            assert_eq!(TaskProvider::parse(provider.as_str()), Some(provider));
        }
        assert_eq!(TaskProvider::parse("fake"), None);
        assert_eq!(TaskProvider::parse("Claude"), None);
        assert_eq!(TaskProvider::parse(""), None);
    }

    #[test]
    fn snapshot_paths_must_be_absolute_and_free_of_dot_parts() {
        for bad in [
            "",
            "/",
            "relative/snap",
            "/var/../etc",
            "/var/./snap",
            "/var//snap",
            "/var/snap/",
            "/a\0b",
        ] {
            assert!(SnapshotPath::parse(bad).is_err(), "{bad:?}");
        }
        assert!(SnapshotPath::parse("/var/lib/coddy/snapshots/o+n+aa+bb").is_ok());
    }

    #[test]
    fn prompt_and_runner_ids_use_a_small_charset() {
        for bad in ["", "a b", "a/b", "..", ".hidden", &"x".repeat(65)] {
            assert!(PromptId::parse(bad).is_err(), "{bad:?}");
        }
        assert!(PromptId::parse("finder-v1").is_ok());
        assert!(RunnerId::parse("runner_1.a").is_ok());
        assert!(RunnerId::parse("run ner").is_err());
    }

    #[test]
    fn output_over_the_cap_is_refused() {
        assert!(Output::new("x".repeat(super::MAX_OUTPUT_BYTES)).is_ok());
        assert!(Output::new("x".repeat(super::MAX_OUTPUT_BYTES + 1)).is_err());
    }

    #[test]
    fn failure_reasons_round_trip_and_messages_are_cut() {
        for reason in [
            FailureReason::Timeout,
            FailureReason::Crashed,
            FailureReason::OutputTooLarge,
            FailureReason::ProviderError,
            FailureReason::AuthFailed,
            FailureReason::RateLimited,
            FailureReason::Overloaded,
            FailureReason::LeaseExpired,
            FailureReason::DeadlineExceeded,
        ] {
            assert_eq!(FailureReason::parse(reason.as_str()), Some(reason));
        }
        assert_eq!(FailureReason::parse("nope"), None);
        let failure = Failure::new(FailureReason::Crashed, &"é".repeat(5000));
        assert_eq!(failure.message.chars().count(), 1024);
    }
}
