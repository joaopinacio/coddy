mod dto;

use anyhow::anyhow;
use github_api::domain::{Etag, Fetched, GithubError, LimitKind, Resource};
use github_api::ports::GithubApi;
use pull_requests::domain::{
    ListEtag, Listing, PullRequest, PullRequestError, RateWait, RepositoryRef,
};
use pull_requests::ports::GithubPullRequests;
use serde_json::value::RawValue;

use crate::dto::PullDto;

pub struct GithubPullRequestClient<A> {
    api: A,
}

impl<A: GithubApi> GithubPullRequestClient<A> {
    pub fn new(api: A) -> Self {
        Self { api }
    }
}

fn first_page(repository: &RepositoryRef) -> Resource {
    Resource::path(format!(
        "/repos/{}/{}/pulls?state=open&sort=updated&direction=desc&per_page=100",
        repository.owner.as_str(),
        repository.name.as_str()
    ))
}

impl<A: GithubApi> GithubPullRequests for GithubPullRequestClient<A> {
    async fn list_open(
        &self,
        repository: &RepositoryRef,
        etag: Option<&ListEtag>,
    ) -> Result<Listing, PullRequestError> {
        let sent = etag.map(|etag| Etag::new(etag.as_str().to_owned()));
        let first = match self
            .api
            .get(&first_page(repository), sent.as_ref())
            .await
            .map_err(github_error)?
        {
            Fetched::NotModified { poll_interval, .. } => {
                return Ok(Listing::Unchanged { poll_interval });
            }
            Fetched::Modified(response) => response,
        };
        let etag = first
            .etag
            .as_ref()
            .map(|etag| ListEtag::new(etag.as_str().to_owned()));
        let poll_interval = first.poll_interval;
        let mut pull_requests = decode(repository, &first.body)?;
        let mut next = first.next;
        while let Some(resource) = next {
            match self.api.get(&resource, None).await.map_err(github_error)? {
                Fetched::Modified(page) => {
                    pull_requests.extend(decode(repository, &page.body)?);
                    next = page.next;
                }
                Fetched::NotModified { .. } => {
                    return Err(PullRequestError::Unexpected(anyhow!(
                        "github answered not modified to an unconditional request"
                    )));
                }
            }
        }
        Ok(Listing::Changed {
            pull_requests,
            etag,
            poll_interval,
        })
    }
}

fn decode(repository: &RepositoryRef, body: &[u8]) -> Result<Vec<PullRequest>, PullRequestError> {
    let items: Vec<Box<RawValue>> = serde_json::from_slice(body)
        .map_err(|error| PullRequestError::Unexpected(anyhow::Error::new(error)))?;
    Ok(items
        .into_iter()
        .filter_map(|item| {
            let dto: PullDto = match serde_json::from_str(item.get()) {
                Ok(dto) => dto,
                Err(error) => {
                    tracing::warn!(repository = repository.id.0, %error, "skipping a pull request github described unexpectedly");
                    return None;
                }
            };
            let number = dto.number();
            match PullRequest::try_from(dto) {
                Ok(pull_request) => Some(pull_request),
                Err(error) => {
                    tracing::warn!(repository = repository.id.0, number, %error, "skipping an unusable pull request");
                    None
                }
            }
        })
        .collect())
}

fn github_error(error: GithubError) -> PullRequestError {
    match error {
        GithubError::NotConnected => PullRequestError::NotConnected,
        GithubError::ReauthenticationRequired | GithubError::Unauthorized => {
            PullRequestError::ReauthenticationRequired
        }
        GithubError::NotFound | GithubError::Forbidden => PullRequestError::NotFound,
        GithubError::RateLimited {
            kind,
            retry_after,
            reset_at,
        } => PullRequestError::RateLimited(match (retry_after, kind, reset_at) {
            (Some(after), _, _) => RateWait::After(after),
            (None, LimitKind::Primary, Some(reset)) => RateWait::Until(reset),
            _ => RateWait::Unknown,
        }),
        error @ (GithubError::Status(_) | GithubError::Transport(_)) => {
            PullRequestError::Unavailable(error.into())
        }
        GithubError::Unexpected(error) => PullRequestError::Unexpected(error),
    }
}
