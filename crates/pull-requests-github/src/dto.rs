use pull_requests::domain::{
    Branch, InvalidValue, PullNumber, PullRequest, PullRequestId, PullState, RepositoryId,
};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct PullDto {
    id: i64,
    number: i64,
    state: String,
    title: String,
    #[serde(default)]
    draft: bool,
    user: Option<UserDto>,
    head: RefDto,
    base: RefDto,
}

#[derive(Deserialize)]
struct UserDto {
    login: String,
}

#[derive(Deserialize)]
struct RefDto {
    #[serde(rename = "ref")]
    name: String,
    sha: String,
    repo: Option<RepoDto>,
}

#[derive(Deserialize)]
struct RepoDto {
    id: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum UnusablePull {
    #[error(transparent)]
    Invalid(#[from] InvalidValue),
    #[error("base repository is missing")]
    NoBaseRepository,
    #[error("unknown state {0}")]
    State(String),
}

impl PullDto {
    pub fn number(&self) -> i64 {
        self.number
    }
}

impl TryFrom<PullDto> for PullRequest {
    type Error = UnusablePull;

    fn try_from(dto: PullDto) -> Result<Self, Self::Error> {
        let state = match dto.state.as_str() {
            "open" => PullState::Open,
            "closed" => PullState::Closed,
            other => return Err(UnusablePull::State(other.to_owned())),
        };
        let base_repository = dto.base.repo.ok_or(UnusablePull::NoBaseRepository)?;
        Ok(Self {
            id: PullRequestId(dto.id),
            number: PullNumber::new(dto.number)?,
            repository_id: RepositoryId(base_repository.id),
            title: dto.title,
            author: dto.user.map(|user| user.login),
            base: Branch::new(&dto.base.name, &dto.base.sha)?,
            head: Branch::new(&dto.head.name, &dto.head.sha)?,
            head_repository_id: dto.head.repo.map(|repo| RepositoryId(repo.id)),
            state,
            draft: dto.draft,
        })
    }
}
