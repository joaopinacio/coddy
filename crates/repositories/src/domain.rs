use time::OffsetDateTime;

const OWNER_MAX_CHARS: usize = 39;
const NAME_MAX_CHARS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepositoryId(pub i64);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Owner(String);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoName(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidRepositoryName {
    #[error(
        "owner must have 1 to 39 letters, digits, hyphens or underscores and start with a letter or digit"
    )]
    Owner,
    #[error(
        "name must have 1 to 100 letters, digits, hyphens, underscores or dots, not start with a hyphen and not be . or .."
    )]
    Name,
}

impl Owner {
    pub fn parse(value: &str) -> Result<Self, InvalidRepositoryName> {
        let mut chars = value.chars();
        let starts_well = chars
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric());
        let rest_well = chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if starts_well && rest_well && value.len() <= OWNER_MAX_CHARS {
            Ok(Self(value.to_owned()))
        } else {
            Err(InvalidRepositoryName::Owner)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl RepoName {
    pub fn parse(value: &str) -> Result<Self, InvalidRepositoryName> {
        let charset = value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        let dots_only = value == "." || value == "..";
        if !value.is_empty()
            && value.len() <= NAME_MAX_CHARS
            && charset
            && !dots_only
            && !value.starts_with('-')
        {
            Ok(Self(value.to_owned()))
        } else {
            Err(InvalidRepositoryName::Name)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoRef {
    pub owner: Owner,
    pub name: RepoName,
}

impl RepoRef {
    pub fn parse(owner: &str, name: &str) -> Result<Self, InvalidRepositoryName> {
        Ok(Self {
            owner: Owner::parse(owner)?,
            name: RepoName::parse(name)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    pub id: RepositoryId,
    pub owner: Owner,
    pub name: RepoName,
    pub default_branch: String,
    pub private: bool,
    pub fork: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitoredRepository {
    pub repository: Repository,
    pub selected_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableRepository {
    pub repository: Repository,
    pub monitored: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum RepositoryError {
    #[error("github is not connected")]
    NotConnected,
    #[error("github authorization was revoked or expired, sign in again")]
    ReauthenticationRequired,
    #[error("repository not found or not accessible")]
    NotFound,
    #[error("github is unavailable")]
    Unavailable(#[source] anyhow::Error),
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}
