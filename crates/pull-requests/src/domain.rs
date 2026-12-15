use std::fmt;

use time::{Duration, OffsetDateTime};

const OWNER_MAX_CHARS: usize = 39;
const NAME_MAX_CHARS: usize = 100;
const SHA_LENGTHS: [usize; 2] = [40, 64];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepositoryId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PullRequestId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PullNumber(i64);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Owner(String);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoName(String);

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sha(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEtag(String);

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

impl ListEtag {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullState {
    Open,
    Closed,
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
pub struct PullRequest {
    pub id: PullRequestId,
    pub number: PullNumber,
    pub repository_id: RepositoryId,
    pub title: String,
    pub author: Option<String>,
    pub base: Branch,
    pub head: Branch,
    pub head_repository_id: Option<RepositoryId>,
    pub state: PullState,
    pub draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPullRequest {
    pub number: PullNumber,
    pub title: String,
    pub author: Option<String>,
    pub state: PullState,
    pub draft: bool,
    pub base: Branch,
    pub head: Branch,
    pub last_seen_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullListQuery {
    pub before: Option<PullNumber>,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPullRequests {
    pub repository: RepositoryId,
    pub items: Vec<StoredPullRequest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewPhase {
    Queued,
    Running,
    Completed,
    Inconclusive,
}

impl ReviewPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Inconclusive => "inconclusive",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadKey {
    pub repository: RepositoryId,
    pub number: PullNumber,
    pub head: Sha,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeadReview {
    pub review_id: i64,
    pub phase: ReviewPhase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadReviewEntry {
    pub key: HeadKey,
    pub review: HeadReview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullListEntry {
    pub pull_request: StoredPullRequest,
    pub latest_review: Option<HeadReview>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    Closed,
    Draft,
    ForkOrDeletedHead,
}

impl PullRequest {
    pub fn skip_reason(&self) -> Option<SkipReason> {
        if self.state != PullState::Open {
            Some(SkipReason::Closed)
        } else if self.draft {
            Some(SkipReason::Draft)
        } else if self.head_repository_id != Some(self.repository_id) {
            Some(SkipReason::ForkOrDeletedHead)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listing {
    Unchanged {
        poll_interval: Option<Duration>,
    },
    Changed {
        pull_requests: Vec<PullRequest>,
        etag: Option<ListEtag>,
        poll_interval: Option<Duration>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PollState {
    pub etag: Option<ListEtag>,
    pub not_before: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateWait {
    After(Duration),
    Until(OffsetDateTime),
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheduled {
    New,
    Existing,
}

#[derive(Debug, thiserror::Error)]
pub enum PullRequestError {
    #[error("github is not connected")]
    NotConnected,
    #[error("github authorization was revoked or expired, sign in again")]
    ReauthenticationRequired,
    #[error("repository not found or not accessible")]
    NotFound,
    #[error("github rate limit exceeded")]
    RateLimited(RateWait),
    #[error("repository is no longer monitored")]
    RepositoryGone,
    #[error("github is unavailable")]
    Unavailable(#[source] anyhow::Error),
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}
