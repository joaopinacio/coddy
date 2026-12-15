use serde::{Deserialize, Serialize};
use snapshots::domain::{
    ChangeStatus, ChangedFile, CommitSha, Repository, Side, SkipReason, SkippedEntry,
};
use time::OffsetDateTime;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SideDto {
    Base,
    Head,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReasonDto {
    Symlink,
    Submodule,
    UnsafePath,
    NonUtf8Path,
    TooLarge,
    Conflict,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StatusDto {
    Added,
    Modified,
    Deleted,
    Renamed,
    TypeChanged,
}

#[derive(Serialize, Deserialize)]
struct SkippedDto {
    side: SideDto,
    path: String,
    reason: ReasonDto,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct MetaDto {
    repository: String,
    base_sha: String,
    head_sha: String,
    merge_base_sha: String,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    skipped: Vec<SkippedDto>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ChangedFileDto {
    path: String,
    old_path: Option<String>,
    status: StatusDto,
    additions: u64,
    deletions: u64,
    binary: bool,
}

#[derive(Clone)]
pub(crate) struct Meta {
    pub(crate) repository: Repository,
    pub(crate) base: CommitSha,
    pub(crate) head: CommitSha,
    pub(crate) merge_base: CommitSha,
    pub(crate) created_at: OffsetDateTime,
    pub(crate) skipped: Vec<SkippedEntry>,
}

impl From<&Meta> for MetaDto {
    fn from(meta: &Meta) -> Self {
        Self {
            repository: meta.repository.to_string(),
            base_sha: meta.base.to_string(),
            head_sha: meta.head.to_string(),
            merge_base_sha: meta.merge_base.to_string(),
            created_at: meta.created_at,
            skipped: meta
                .skipped
                .iter()
                .map(|entry| SkippedDto {
                    side: match entry.side {
                        Side::Base => SideDto::Base,
                        Side::Head => SideDto::Head,
                    },
                    path: entry.path.clone(),
                    reason: match entry.reason {
                        SkipReason::Symlink => ReasonDto::Symlink,
                        SkipReason::Submodule => ReasonDto::Submodule,
                        SkipReason::UnsafePath => ReasonDto::UnsafePath,
                        SkipReason::NonUtf8Path => ReasonDto::NonUtf8Path,
                        SkipReason::TooLarge => ReasonDto::TooLarge,
                        SkipReason::Conflict => ReasonDto::Conflict,
                    },
                })
                .collect(),
        }
    }
}

impl MetaDto {
    pub(crate) fn into_meta(self) -> Option<Meta> {
        let (owner, name) = self.repository.split_once('/')?;
        Some(Meta {
            repository: Repository::parse(owner, name).ok()?,
            base: CommitSha::parse(&self.base_sha).ok()?,
            head: CommitSha::parse(&self.head_sha).ok()?,
            merge_base: CommitSha::parse(&self.merge_base_sha).ok()?,
            created_at: self.created_at,
            skipped: self
                .skipped
                .into_iter()
                .map(|entry| SkippedEntry {
                    side: match entry.side {
                        SideDto::Base => Side::Base,
                        SideDto::Head => Side::Head,
                    },
                    path: entry.path,
                    reason: match entry.reason {
                        ReasonDto::Symlink => SkipReason::Symlink,
                        ReasonDto::Submodule => SkipReason::Submodule,
                        ReasonDto::UnsafePath => SkipReason::UnsafePath,
                        ReasonDto::NonUtf8Path => SkipReason::NonUtf8Path,
                        ReasonDto::TooLarge => SkipReason::TooLarge,
                        ReasonDto::Conflict => SkipReason::Conflict,
                    },
                })
                .collect(),
        })
    }
}

impl From<&ChangedFile> for ChangedFileDto {
    fn from(file: &ChangedFile) -> Self {
        Self {
            path: file.path.clone(),
            old_path: file.old_path.clone(),
            status: match file.status {
                ChangeStatus::Added => StatusDto::Added,
                ChangeStatus::Modified => StatusDto::Modified,
                ChangeStatus::Deleted => StatusDto::Deleted,
                ChangeStatus::Renamed => StatusDto::Renamed,
                ChangeStatus::TypeChanged => StatusDto::TypeChanged,
            },
            additions: file.additions,
            deletions: file.deletions,
            binary: file.binary,
        }
    }
}

impl From<ChangedFileDto> for ChangedFile {
    fn from(dto: ChangedFileDto) -> Self {
        Self {
            path: dto.path,
            old_path: dto.old_path,
            status: match dto.status {
                StatusDto::Added => ChangeStatus::Added,
                StatusDto::Modified => ChangeStatus::Modified,
                StatusDto::Deleted => ChangeStatus::Deleted,
                StatusDto::Renamed => ChangeStatus::Renamed,
                StatusDto::TypeChanged => ChangeStatus::TypeChanged,
            },
            additions: dto.additions,
            deletions: dto.deletions,
            binary: dto.binary,
        }
    }
}
