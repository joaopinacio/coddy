use std::fmt;
use std::path::PathBuf;

use time::OffsetDateTime;

const OWNER_MAX_CHARS: usize = 39;
const NAME_MAX_CHARS: usize = 100;
const SHA_HEX_CHARS: usize = 40;
const ID_SEPARATOR: char = '+';

pub const HEAD_DIR: &str = "head";
pub const BASE_DIR: &str = "base";
pub const DIFF_FILE: &str = "diff.patch";
pub const CHANGED_FILES_FILE: &str = "changed-files.json";
pub const META_FILE: &str = "meta.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "a repository is owner and name, made of letters, digits, hyphens, underscores and dots, not starting with a hyphen, a dot-only name or longer than GitHub allows"
)]
pub struct InvalidRepository;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Repository {
    owner: String,
    name: String,
}

impl Repository {
    pub fn parse(owner: &str, name: &str) -> Result<Self, InvalidRepository> {
        let mut owner_chars = owner.chars();
        let owner_ok = owner_chars
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric())
            && owner_chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && owner.len() <= OWNER_MAX_CHARS;
        let name_ok = !name.is_empty()
            && name.len() <= NAME_MAX_CHARS
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            && name != "."
            && name != ".."
            && !name.starts_with('-');
        if owner_ok && name_ok {
            Ok(Self {
                owner: owner.to_owned(),
                name: name.to_owned(),
            })
        } else {
            Err(InvalidRepository)
        }
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a commit id has 40 hexadecimal digits")]
pub struct InvalidCommitSha;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommitSha(String);

impl CommitSha {
    pub fn parse(value: &str) -> Result<Self, InvalidCommitSha> {
        if value.len() == SHA_HEX_CHARS && value.chars().all(|c| c.is_ascii_hexdigit()) {
            Ok(Self(value.to_ascii_lowercase()))
        } else {
            Err(InvalidCommitSha)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CommitSha {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRequest {
    pub repository: Repository,
    pub base: CommitSha,
    pub head: CommitSha,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SnapshotId(String);

impl SnapshotId {
    pub fn for_request(request: &SnapshotRequest) -> Self {
        Self(format!(
            "{owner}{ID_SEPARATOR}{name}{ID_SEPARATOR}{base}{ID_SEPARATOR}{head}",
            owner = request.repository.owner().to_ascii_lowercase(),
            name = request.repository.name().to_ascii_lowercase(),
            base = request.base,
            head = request.head,
        ))
    }

    pub fn parse(value: &str) -> Option<Self> {
        let mut parts = value.split(ID_SEPARATOR);
        let (owner, name, base, head) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let canonical = |text: &str| text == text.to_ascii_lowercase();
        let valid = parts.next().is_none()
            && canonical(value)
            && Repository::parse(owner, name).is_ok()
            && CommitSha::parse(base).is_ok()
            && CommitSha::parse(head).is_ok();
        valid.then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SnapshotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    TypeChanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: ChangeStatus,
    pub additions: u64,
    pub deletions: u64,
    pub binary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Base,
    Head,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkipReason {
    Symlink,
    Submodule,
    UnsafePath,
    NonUtf8Path,
    TooLarge,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SkippedEntry {
    pub side: Side,
    pub path: String,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub id: SnapshotId,
    pub path: PathBuf,
    pub repository: Repository,
    pub base: CommitSha,
    pub head: CommitSha,
    pub merge_base: CommitSha,
    pub created_at: OffsetDateTime,
    pub changed_files: Vec<ChangedFile>,
    pub skipped: Vec<SkippedEntry>,
}

impl Snapshot {
    pub fn head_dir(&self) -> PathBuf {
        self.path.join(HEAD_DIR)
    }

    pub fn base_dir(&self) -> PathBuf {
        self.path.join(BASE_DIR)
    }

    pub fn diff_file(&self) -> PathBuf {
        self.path.join(DIFF_FILE)
    }

    pub fn changed_files_file(&self) -> PathBuf {
        self.path.join(CHANGED_FILES_FILE)
    }

    pub fn meta_file(&self) -> PathBuf {
        self.path.join(META_FILE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_files: usize,
    pub max_total_bytes: u64,
    pub max_file_bytes: u64,
    pub max_diff_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_files: 50_000,
            max_total_bytes: 256 * 1024 * 1024,
            max_file_bytes: 2 * 1024 * 1024,
            max_diff_bytes: 16 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Files,
    Bytes,
    Diff,
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Files => "file count",
            Self::Bytes => "total size",
            Self::Diff => "diff size",
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("the repository cache does not have commit {0}")]
    MissingCommit(CommitSha),
    #[error("the base and the head share no history")]
    NoMergeBase,
    #[error("the pull request is over the {0} limit")]
    TooLarge(Limit),
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}
