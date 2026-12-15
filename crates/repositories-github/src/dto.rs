use repositories::domain::{InvalidRepositoryName, Owner, RepoName, Repository, RepositoryId};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct RepositoryDto {
    id: i64,
    pub name: String,
    pub owner: OwnerDto,
    default_branch: String,
    private: bool,
    fork: bool,
}

#[derive(Deserialize)]
pub struct OwnerDto {
    pub login: String,
}

impl TryFrom<RepositoryDto> for Repository {
    type Error = InvalidRepositoryName;

    fn try_from(dto: RepositoryDto) -> Result<Self, Self::Error> {
        Ok(Self {
            id: RepositoryId(dto.id),
            owner: Owner::parse(&dto.owner.login)?,
            name: RepoName::parse(&dto.name)?,
            default_branch: dto.default_branch,
            private: dto.private,
            fork: dto.fork,
        })
    }
}
