mod headers;

use std::time::Duration;

use anyhow::{Context, anyhow};
use github_api::domain::{Etag, Fetched, GithubError, LimitKind, Resource, Response};
use github_api::ports::{GithubApi, TokenSource};
use reqwest::header::{ACCEPT, IF_NONE_MATCH};
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode, Url};

const API_VERSION: &str = "2022-11-28";

pub struct GithubClient<T> {
    http: Client,
    base: Url,
    tokens: T,
}

impl<T: TokenSource> GithubClient<T> {
    pub fn new(base_url: String, tokens: T, timeout: Duration) -> anyhow::Result<Self> {
        let base = Url::parse(&base_url).context("parse github api url")?;
        let http = Client::builder()
            .user_agent("coddy-backend")
            .timeout(timeout)
            .connect_timeout(timeout)
            .redirect(Policy::none())
            .build()
            .context("build github http client")?;
        Ok(Self { http, base, tokens })
    }

    fn url(&self, resource: &Resource) -> Result<Url, GithubError> {
        let raw = resource.as_str();
        if raw.starts_with('/') {
            let base = self.base.as_str().trim_end_matches('/');
            return Url::parse(&format!("{base}{raw}"))
                .map_err(|error| GithubError::Unexpected(anyhow::Error::new(error)));
        }
        let url =
            Url::parse(raw).map_err(|error| GithubError::Unexpected(anyhow::Error::new(error)))?;
        if url.origin() != self.base.origin() {
            return Err(GithubError::Unexpected(anyhow!(
                "refusing to send the github token to another origin"
            )));
        }
        Ok(url)
    }
}

impl<T: TokenSource> GithubApi for GithubClient<T> {
    async fn get(&self, resource: &Resource, etag: Option<&Etag>) -> Result<Fetched, GithubError> {
        let url = self.url(resource)?;
        let token = self.tokens.token().await?;
        let mut request = self
            .http
            .get(url)
            .bearer_auth(token.expose())
            .header(ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", API_VERSION);
        if let Some(etag) = etag {
            request = request.header(IF_NONE_MATCH, etag.as_str());
        }
        let response = request.send().await.map_err(transport_error)?;
        let status = response.status();
        let rate_limit = headers::rate_limit(response.headers());
        let poll_interval = headers::poll_interval(response.headers());
        if status == StatusCode::NOT_MODIFIED {
            return Ok(Fetched::NotModified {
                rate_limit,
                poll_interval,
            });
        }
        if status.is_success() {
            let etag = headers::etag(response.headers());
            let next = headers::next_link(response.headers());
            let body = response.bytes().await.map_err(transport_error)?.to_vec();
            return Ok(Fetched::Modified(Response {
                body,
                etag,
                next,
                rate_limit,
                poll_interval,
            }));
        }
        let retry_after = headers::retry_after(response.headers());
        let body = response.text().await.unwrap_or_default();
        Err(classify(
            status,
            rate_limit.remaining,
            retry_after,
            rate_limit.reset_at,
            &body,
        ))
    }
}

fn transport_error(error: reqwest::Error) -> GithubError {
    GithubError::Transport(anyhow::Error::new(error.without_url()).context("github request"))
}

fn classify(
    status: StatusCode,
    remaining: Option<u32>,
    retry_after: Option<time::Duration>,
    reset_at: Option<time::OffsetDateTime>,
    body: &str,
) -> GithubError {
    let limited = |kind| GithubError::RateLimited {
        kind,
        retry_after,
        reset_at,
    };
    let exhausted = remaining == Some(0);
    match status {
        StatusCode::UNAUTHORIZED => GithubError::Unauthorized,
        StatusCode::NOT_FOUND => GithubError::NotFound,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::FORBIDDEN if exhausted => {
            limited(LimitKind::Primary)
        }
        StatusCode::TOO_MANY_REQUESTS => limited(LimitKind::Secondary),
        StatusCode::FORBIDDEN
            if retry_after.is_some() || body.to_ascii_lowercase().contains("rate limit") =>
        {
            limited(LimitKind::Secondary)
        }
        StatusCode::FORBIDDEN => GithubError::Forbidden,
        other => GithubError::Status(other.as_u16()),
    }
}
