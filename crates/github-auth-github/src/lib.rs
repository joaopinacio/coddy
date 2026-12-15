mod wire;

use std::time::Duration;

use anyhow::{Context, anyhow};
use github_auth::domain::{
    AccessToken, AuthError, DeviceAuthorization, DeviceCode, GithubLogin, PollOutcome,
    RefreshError, RefreshToken, TokenGrant,
};
use github_auth::ports::GithubOAuth;
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode};
use serde::de::DeserializeOwned;
use time::Duration as TimeDuration;

use crate::wire::{DeviceCodeBody, Reply, TokenBody, UserBody};

const API_VERSION: &str = "2022-11-28";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

pub struct GithubUrls {
    pub web: String,
    pub api: String,
}

impl GithubUrls {
    pub fn github_com() -> Self {
        Self {
            web: "https://github.com".to_owned(),
            api: "https://api.github.com".to_owned(),
        }
    }
}

pub struct GithubOAuthClient {
    http: Client,
    client_id: String,
    urls: GithubUrls,
}

enum CallError {
    Unavailable(anyhow::Error),
    Unexpected(anyhow::Error),
}

impl From<CallError> for AuthError {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Unavailable(source) => Self::Unavailable(source),
            CallError::Unexpected(source) => Self::Unexpected(source),
        }
    }
}

impl GithubOAuthClient {
    pub fn new(client_id: String, urls: GithubUrls, timeout: Duration) -> anyhow::Result<Self> {
        let http = Client::builder()
            .user_agent("coddy-backend")
            .timeout(timeout)
            .connect_timeout(timeout)
            .redirect(Policy::none())
            .build()
            .context("build github http client")?;
        Ok(Self {
            http,
            client_id,
            urls,
        })
    }

    fn web(&self, path: &str) -> String {
        format!("{}{path}", self.urls.web.trim_end_matches('/'))
    }

    fn api(&self, path: &str) -> String {
        format!("{}{path}", self.urls.api.trim_end_matches('/'))
    }

    async fn post_form<T: DeserializeOwned>(
        &self,
        url: String,
        form: &[(&str, &str)],
    ) -> Result<Reply<T>, CallError> {
        let response = self
            .http
            .post(url)
            .header("Accept", "application/json")
            .form(form)
            .send()
            .await
            .map_err(transport_error)?;
        read_reply(response).await
    }
}

fn transport_error(error: reqwest::Error) -> CallError {
    CallError::Unavailable(anyhow::Error::new(error.without_url()).context("github request"))
}

async fn read_reply<T: DeserializeOwned>(
    response: reqwest::Response,
) -> Result<Reply<T>, CallError> {
    let status = response.status();
    if status.is_server_error() {
        return Err(CallError::Unavailable(anyhow!("github answered {status}")));
    }
    response.json().await.map_err(|error| {
        CallError::Unexpected(
            anyhow::Error::new(error.without_url())
                .context(format!("read github response ({status})")),
        )
    })
}

fn unexpected_error(code: &str) -> anyhow::Error {
    anyhow!("github refused the request: {code}")
}

fn grant_from(body: TokenBody) -> anyhow::Result<TokenGrant> {
    let (Some(refresh_token), Some(expires_in), Some(refresh_expires_in)) = (
        body.refresh_token,
        body.expires_in,
        body.refresh_token_expires_in,
    ) else {
        return Err(anyhow!(
            "github returned a token that does not expire, enable expiring user tokens on the oauth app"
        ));
    };
    Ok(TokenGrant {
        access_token: AccessToken::new(body.access_token),
        refresh_token: RefreshToken::new(refresh_token),
        expires_in: TimeDuration::seconds(expires_in),
        refresh_expires_in: TimeDuration::seconds(refresh_expires_in),
    })
}

impl GithubOAuth for GithubOAuthClient {
    async fn request_device_code(&self, scope: &str) -> Result<DeviceAuthorization, AuthError> {
        let reply: Reply<DeviceCodeBody> = self
            .post_form(
                self.web("/login/device/code"),
                &[("client_id", &self.client_id), ("scope", scope)],
            )
            .await?;
        match reply {
            Reply::Failure(failure) => Err(AuthError::Unexpected(unexpected_error(&failure.error))),
            Reply::Success(body) => Ok(DeviceAuthorization {
                device_code: DeviceCode::new(body.device_code),
                user_code: body.user_code,
                verification_uri: body.verification_uri,
                expires_in: TimeDuration::seconds(body.expires_in),
                interval: TimeDuration::seconds(body.interval),
            }),
        }
    }

    async fn poll_device_code(&self, device_code: &DeviceCode) -> Result<PollOutcome, AuthError> {
        let reply: Reply<TokenBody> = self
            .post_form(
                self.web("/login/oauth/access_token"),
                &[
                    ("client_id", &self.client_id),
                    ("device_code", device_code.expose()),
                    ("grant_type", DEVICE_GRANT),
                ],
            )
            .await?;
        match reply {
            Reply::Success(body) => Ok(PollOutcome::Authorized(
                grant_from(body).map_err(AuthError::Unexpected)?,
            )),
            Reply::Failure(failure) => match failure.error.as_str() {
                "authorization_pending" => Ok(PollOutcome::Pending),
                "slow_down" => Ok(PollOutcome::SlowDown),
                "expired_token" => Ok(PollOutcome::Expired),
                "access_denied" => Ok(PollOutcome::Denied),
                other => Err(AuthError::Unexpected(unexpected_error(other))),
            },
        }
    }

    async fn refresh(&self, refresh_token: &RefreshToken) -> Result<TokenGrant, RefreshError> {
        let reply: Reply<TokenBody> = self
            .post_form(
                self.web("/login/oauth/access_token"),
                &[
                    ("client_id", &self.client_id),
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh_token.expose()),
                ],
            )
            .await
            .map_err(|error| match error {
                CallError::Unavailable(source) | CallError::Unexpected(source) => {
                    RefreshError::Failed(source)
                }
            })?;
        match reply {
            Reply::Success(body) => grant_from(body).map_err(RefreshError::Failed),
            Reply::Failure(failure) if failure.error == "bad_refresh_token" => {
                Err(RefreshError::Revoked)
            }
            Reply::Failure(failure) => Err(RefreshError::Failed(unexpected_error(&failure.error))),
        }
    }

    async fn fetch_login(&self, access_token: &AccessToken) -> Result<GithubLogin, AuthError> {
        let response = self
            .http
            .get(self.api("/user"))
            .bearer_auth(access_token.expose())
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", API_VERSION)
            .send()
            .await
            .map_err(transport_error)?;
        let status = response.status();
        if status.is_server_error() {
            return Err(AuthError::Unavailable(anyhow!("github answered {status}")));
        }
        if status != StatusCode::OK {
            return Err(AuthError::Unexpected(anyhow!(
                "github rejected the access token ({status})"
            )));
        }
        let user: UserBody = response.json().await.map_err(|error| {
            AuthError::Unexpected(
                anyhow::Error::new(error.without_url()).context("read github user"),
            )
        })?;
        Ok(GithubLogin(user.login))
    }
}
