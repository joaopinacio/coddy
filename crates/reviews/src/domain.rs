use std::fmt;

use time::OffsetDateTime;

const OWNER_MAX_CHARS: usize = 39;
const NAME_MAX_CHARS: usize = 100;
const SHA_LENGTHS: [usize; 2] = [40, 64];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ReviewId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RoundId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExecutionId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TaskRef(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepositoryId(pub i64);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum AgentProvider {
    #[default]
    Claude,
    Cursor,
}

impl AgentProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Cursor => "cursor",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "claude" => Some(Self::Claude),
            "cursor" => Some(Self::Cursor),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PullNumber(i64);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Owner(String);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoName(String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sha(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidValue {
    #[error(
        "owner must have 1 to 39 letters, digits, hyphens or underscores and start with a letter or digit"
    )]
    Owner,
    #[error(
        "name must have 1 to 100 letters, digits, hyphens, underscores or dots, not start with a hyphen and not be . or .."
    )]
    Name,
    #[error("pull request number must be positive")]
    Number,
    #[error("commit id must be 40 or 64 hexadecimal digits")]
    Sha,
    #[error("branch name must not be empty")]
    Branch,
}

impl Owner {
    pub fn parse(value: &str) -> Result<Self, InvalidValue> {
        let mut chars = value.chars();
        let starts_well = chars
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric());
        let rest_well = chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if starts_well && rest_well && value.len() <= OWNER_MAX_CHARS {
            Ok(Self(value.to_owned()))
        } else {
            Err(InvalidValue::Owner)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl RepoName {
    pub fn parse(value: &str) -> Result<Self, InvalidValue> {
        let charset = value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if !value.is_empty()
            && value.len() <= NAME_MAX_CHARS
            && charset
            && value != "."
            && value != ".."
            && !value.starts_with('-')
        {
            Ok(Self(value.to_owned()))
        } else {
            Err(InvalidValue::Name)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl PullNumber {
    pub fn new(value: i64) -> Result<Self, InvalidValue> {
        if value > 0 {
            Ok(Self(value))
        } else {
            Err(InvalidValue::Number)
        }
    }

    pub fn get(self) -> i64 {
        self.0
    }
}

impl Sha {
    pub fn parse(value: &str) -> Result<Self, InvalidValue> {
        if SHA_LENGTHS.contains(&value.len()) && value.chars().all(|c| c.is_ascii_hexdigit()) {
            Ok(Self(value.to_ascii_lowercase()))
        } else {
            Err(InvalidValue::Sha)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Sha {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryRef {
    pub id: RepositoryId,
    pub owner: Owner,
    pub name: RepoName,
}

impl RepositoryRef {
    pub fn parse(id: i64, owner: &str, name: &str) -> Result<Self, InvalidValue> {
        Ok(Self {
            id: RepositoryId(id),
            owner: Owner::parse(owner)?,
            name: RepoName::parse(name)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub sha: Sha,
}

impl Branch {
    pub fn new(name: &str, sha: &str) -> Result<Self, InvalidValue> {
        if name.is_empty() {
            return Err(InvalidValue::Branch);
        }
        Ok(Self {
            name: name.to_owned(),
            sha: Sha::parse(sha)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRequest {
    pub repository: RepositoryRef,
    pub number: PullNumber,
    pub base: Branch,
    pub head: Branch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotSpec {
    pub owner: Owner,
    pub name: RepoName,
    pub base: Sha,
    pub head: Sha,
}

impl ReviewRequest {
    pub fn snapshot_spec(&self) -> SnapshotSpec {
        SnapshotSpec {
            owner: self.repository.owner.clone(),
            name: self.repository.name.clone(),
            base: self.base.sha.clone(),
            head: self.head.sha.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentFailure {
    Timeout,
    Crashed,
    OutputTooLarge,
    ProviderError,
    AuthFailed,
    RateLimited,
    Overloaded,
    LeaseExpired,
    DeadlineExceeded,
    InvalidOutput,
}

impl AgentFailure {
    pub const ALL: [Self; 10] = [
        Self::Timeout,
        Self::Crashed,
        Self::OutputTooLarge,
        Self::ProviderError,
        Self::AuthFailed,
        Self::RateLimited,
        Self::Overloaded,
        Self::LeaseExpired,
        Self::DeadlineExceeded,
        Self::InvalidOutput,
    ];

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
            Self::InvalidOutput => "invalid_output",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|failure| failure.as_str() == value)
    }

    pub fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::Timeout
                | Self::Crashed
                | Self::RateLimited
                | Self::Overloaded
                | Self::LeaseExpired
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InconclusiveReason {
    Agent(AgentFailure),
    SnapshotTooLarge,
    NoMergeBase,
    CommitUnavailable,
    Internal,
}

impl InconclusiveReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agent(failure) => failure.as_str(),
            Self::SnapshotTooLarge => "snapshot_too_large",
            Self::NoMergeBase => "no_merge_base",
            Self::CommitUnavailable => "commit_unavailable",
            Self::Internal => "internal_error",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        AgentFailure::parse(value).map(Self::Agent).or(match value {
            "snapshot_too_large" => Some(Self::SnapshotTooLarge),
            "no_merge_base" => Some(Self::NoMergeBase),
            "commit_unavailable" => Some(Self::CommitUnavailable),
            "internal_error" => Some(Self::Internal),
            _ => None,
        })
    }
}

impl fmt::Display for InconclusiveReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    Queued,
    Running,
    Completed,
    Inconclusive(InconclusiveReason),
}

impl ReviewStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Inconclusive(_) => "inconclusive",
        }
    }

    pub fn is_final(self) -> bool {
        matches!(self, Self::Completed | Self::Inconclusive(_))
    }

    pub fn reason(self) -> Option<InconclusiveReason> {
        match self {
            Self::Inconclusive(reason) => Some(reason),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub id: ReviewId,
    pub repository: RepositoryRef,
    pub number: PullNumber,
    pub base: Branch,
    pub head: Branch,
    pub merge_base: Option<Sha>,
    pub status: ReviewStatus,
    pub shadow: bool,
    pub created_at: OffsetDateTime,
    pub completed_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub review: Review,
    pub created: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    Low,
    Medium,
    High,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Critical => "critical",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Low, Self::Medium, Self::High, Self::Critical]
            .into_iter()
            .find(|severity| severity.as_str() == value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub file: String,
    pub line: u32,
    pub end_line: Option<u32>,
    pub severity: Severity,
    pub title: String,
    pub explanation: String,
    pub evidence: String,
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionState {
    Running,
    Succeeded,
    Failed(AgentFailure),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentExecution {
    pub id: ExecutionId,
    pub attempt: u32,
    pub task: TaskRef,
    pub prompt_id: String,
    pub model: Option<String>,
    pub state: ExecutionState,
    pub failure_detail: Option<String>,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<u64>,
    pub turns: Option<u32>,
    pub invalid_findings: u32,
    pub started_at: OffsetDateTime,
    pub finished_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewRound {
    pub id: RoundId,
    pub number: u32,
    pub started_at: OffsetDateTime,
    pub concluded_at: Option<OffsetDateTime>,
    pub summary: Option<String>,
    pub findings: Vec<Finding>,
    pub executions: Vec<AgentExecution>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewDetail {
    pub review: Review,
    pub rounds: Vec<ReviewRound>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSummary {
    pub review: Review,
    pub finding_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewHead {
    pub repository: RepositoryId,
    pub number: PullNumber,
    pub head: Sha,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewQuery {
    pub repository: Option<(Owner, RepoName)>,
    pub number: Option<PullNumber>,
    pub before: Option<ReviewId>,
    pub limit: u32,
}

impl ReviewQuery {
    pub const MAX_LIMIT: u32 = 100;

    pub fn latest(limit: u32) -> Self {
        Self {
            repository: None,
            number: None,
            before: None,
            limit: limit.clamp(1, Self::MAX_LIMIT),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ReviewError {
    #[error("the review state moved on, nothing was changed")]
    Stale,
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}

#[cfg(test)]
mod tests {
    use super::{AgentFailure, InconclusiveReason, Sha};

    #[test]
    fn every_failure_and_reason_round_trips_through_its_code() {
        for failure in AgentFailure::ALL {
            assert_eq!(AgentFailure::parse(failure.as_str()), Some(failure));
            let reason = InconclusiveReason::Agent(failure);
            assert_eq!(InconclusiveReason::parse(reason.as_str()), Some(reason));
        }
        for reason in [
            InconclusiveReason::SnapshotTooLarge,
            InconclusiveReason::NoMergeBase,
            InconclusiveReason::CommitUnavailable,
            InconclusiveReason::Internal,
        ] {
            assert_eq!(InconclusiveReason::parse(reason.as_str()), Some(reason));
        }
        assert_eq!(InconclusiveReason::parse("clean"), None);
    }

    #[test]
    fn only_transient_failures_are_retryable() {
        let retryable: Vec<_> = AgentFailure::ALL
            .into_iter()
            .filter(|failure| failure.is_retryable())
            .map(AgentFailure::as_str)
            .collect();

        assert_eq!(
            retryable,
            [
                "timeout",
                "crashed",
                "rate_limited",
                "overloaded",
                "lease_expired"
            ]
        );
    }

    #[test]
    fn a_sha_is_lowercased_and_checked() {
        assert_eq!(
            Sha::parse(&"AB".repeat(20)).unwrap().as_str(),
            "ab".repeat(20)
        );
        assert!(Sha::parse("abc").is_err());
        assert!(Sha::parse(&"zz".repeat(20)).is_err());
    }
}
