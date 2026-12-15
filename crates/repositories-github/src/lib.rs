mod dto;

use anyhow::anyhow;
use github_api::domain::{Fetched, GithubError, Resource};
use github_api::pagination::get_all;
use github_api::ports::GithubApi;
use repositories::domain::{RepoRef, Repository, RepositoryError};
use repositories::ports::GithubRepositories;

use crate::dto::RepositoryDto;

const LIST_PATH: &str =
    "/user/repos?per_page=100&sort=full_name&affiliation=owner,collaborator,organization_member";

pub struct GithubRepositoryClient<A> {
    api: A,
}

impl<A: GithubApi> GithubRepositoryClient<A> {
    pub fn new(api: A) -> Self {
        Self { api }
    }
}

impl<A: GithubApi> GithubRepositories for GithubRepositoryClient<A> {
    async fn list_accessible(&self) -> Result<Vec<Repository>, RepositoryError> {
        let dtos: Vec<RepositoryDto> = get_all(&self.api, Resource::path(LIST_PATH))
            .await
            .map_err(github_error)?;
        Ok(dtos
            .into_iter()
            .filter_map(|dto| {
                let full_name = format!("{}/{}", dto.owner.login, dto.name);
                match Repository::try_from(dto) {
                    Ok(repository) => Some(repository),
                    Err(error) => {
                        tracing::warn!(%full_name, %error, "skipping a repository with an unsupported name");
                        None
                    }
                }
            })
            .collect())
    }

    async fn get(&self, repository: &RepoRef) -> Result<Repository, RepositoryError> {
        let resource = Resource::path(format!(
            "/repos/{}/{}",
            repository.owner.as_str(),
            repository.name.as_str()
        ));
        let response = match self.api.get(&resource, None).await {
            Ok(Fetched::Modified(response)) => response,
            Ok(Fetched::NotModified { .. }) => {
                return Err(RepositoryError::Unexpected(anyhow!(
                    "github answered not modified to an unconditional request"
                )));
            }
            Err(GithubError::NotFound | GithubError::Forbidden) => {
                return Err(RepositoryError::NotFound);
            }
            Err(error) => return Err(github_error(error)),
        };
        let dto: RepositoryDto = response.json().map_err(github_error)?;
        Repository::try_from(dto).map_err(|error| RepositoryError::Unexpected(error.into()))
    }
}

fn github_error(error: GithubError) -> RepositoryError {
    match error {
        GithubError::NotConnected => RepositoryError::NotConnected,
        GithubError::ReauthenticationRequired | GithubError::Unauthorized => {
            RepositoryError::ReauthenticationRequired
        }
        error @ (GithubError::Forbidden
        | GithubError::NotFound
        | GithubError::RateLimited { .. }
        | GithubError::Status(_)
        | GithubError::Transport(_)) => RepositoryError::Unavailable(error.into()),
        GithubError::Unexpected(error) => RepositoryError::Unexpected(error),
    }
}
