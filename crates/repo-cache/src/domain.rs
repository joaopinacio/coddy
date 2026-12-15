use std::fmt;

const OWNER_MAX_CHARS: usize = 39;
const NAME_MAX_CHARS: usize = 100;
const SHA1_HEX_CHARS: usize = 40;
const SHA256_HEX_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InvalidName {
    #[error(
        "owner must have 1 to 39 letters, digits, hyphens or underscores and start with a letter or digit"
    )]
    Owner,
    #[error(
        "name must have 1 to 100 letters, digits, hyphens, underscores or dots, not start with a hyphen and not be . or .."
    )]
    Name,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Owner(String);

impl Owner {
    pub fn parse(value: &str) -> Result<Self, InvalidName> {
        let mut chars = value.chars();
        let starts_well = chars
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric());
        let rest_well = chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if starts_well && rest_well && value.len() <= OWNER_MAX_CHARS {
            Ok(Self(value.to_owned()))
        } else {
            Err(InvalidName::Owner)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoName(String);

impl RepoName {
    pub fn parse(value: &str) -> Result<Self, InvalidName> {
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
            Err(InvalidName::Name)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoKey {
    owner: Owner,
    name: RepoName,
}

impl RepoKey {
    pub fn parse(owner: &str, name: &str) -> Result<Self, InvalidName> {
        Ok(Self {
            owner: Owner::parse(owner)?,
            name: RepoName::parse(name)?,
        })
    }

    pub fn owner(&self) -> &Owner {
        &self.owner
    }

    pub fn name(&self) -> &RepoName {
        &self.name
    }

    pub fn owner_dir(&self) -> String {
        self.owner.as_str().to_ascii_lowercase()
    }

    pub fn repo_dir(&self) -> String {
        format!("{}.git", self.name.as_str().to_ascii_lowercase())
    }
}

impl fmt::Display for RepoKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner.as_str(), self.name.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommitSha(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a commit id has 40 or 64 hexadecimal digits")]
pub struct InvalidCommitSha;

impl CommitSha {
    pub fn parse(value: &str) -> Result<Self, InvalidCommitSha> {
        let sized = matches!(value.len(), SHA1_HEX_CHARS | SHA256_HEX_CHARS);
        if sized && value.chars().all(|c| c.is_ascii_hexdigit()) {
            Ok(Self(value.to_ascii_lowercase()))
        } else {
            Err(InvalidCommitSha)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken(String);

impl AccessToken {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(<redacted>)")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("repository not found")]
    NotFound,
    #[error("credentials are missing or were rejected")]
    Unauthorized,
    #[error("the remote is unavailable")]
    Unavailable(#[source] anyhow::Error),
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    #[error("github is not connected")]
    NotConnected,
    #[error("github authorization was revoked or expired")]
    ReauthenticationRequired,
    #[error("the token source is unavailable")]
    Unavailable(#[source] anyhow::Error),
    #[error(transparent)]
    Unexpected(#[from] anyhow::Error),
}
