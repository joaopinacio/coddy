use std::time::Duration;

use reqwest::{Client, Response, StatusCode};
use runner_protocol::{
    CLAIM_PATH, ClaimRequest, ClaimedTask, FAILURE_PATH, FailureKind, FailureRequest,
    HEARTBEAT_PATH, HeartbeatRequest, ProviderName, RESULT_PATH, ResultRequest, task_path,
};
use serde::Serialize;

use crate::backend::{Backend, BackendError};
use crate::config::RunnerToken;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

pub struct HttpBackend {
    client: Client,
    base_url: String,
    token: RunnerToken,
    runner_id: String,
}

impl HttpBackend {
    pub fn new(base_url: String, token: RunnerToken, runner_id: String) -> anyhow::Result<Self> {
        let client = Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()?;
        Ok(Self {
            client,
            base_url,
            token,
            runner_id,
        })
    }

    async fn post(&self, path: &str, body: &impl Serialize) -> Result<Response, BackendError> {
        let response = self
            .client
            .post(format!("{}{path}", self.base_url))
            .bearer_auth(self.token.expose())
            .json(body)
            .send()
            .await
            .map_err(|error| BackendError::Unavailable(error.without_url().to_string()))?;
        match response.status() {
            StatusCode::UNAUTHORIZED => Err(BackendError::Unauthorized),
            StatusCode::CONFLICT => Err(BackendError::LeaseLost),
            status if status.is_success() => Ok(response),
            status => Err(BackendError::Unavailable(format!(
                "the backend answered {status}"
            ))),
        }
    }
}

impl Backend for HttpBackend {
    async fn claim(&self, providers: &[ProviderName]) -> Result<Option<ClaimedTask>, BackendError> {
        let response = self
            .post(
                CLAIM_PATH,
                &ClaimRequest {
                    runner_id: self.runner_id.clone(),
                    providers: providers.to_vec(),
                },
            )
            .await?;
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        response
            .json()
            .await
            .map(Some)
            .map_err(|error| BackendError::Unavailable(error.without_url().to_string()))
    }

    async fn heartbeat(&self, task: &ClaimedTask) -> Result<(), BackendError> {
        self.post(
            &task_path(HEARTBEAT_PATH, task.id),
            &HeartbeatRequest {
                attempt: task.attempt,
            },
        )
        .await
        .map(|_| ())
    }

    async fn report_result(&self, task: &ClaimedTask, output: String) -> Result<(), BackendError> {
        self.post(
            &task_path(RESULT_PATH, task.id),
            &ResultRequest {
                attempt: task.attempt,
                output,
            },
        )
        .await
        .map(|_| ())
    }

    async fn report_failure(
        &self,
        task: &ClaimedTask,
        kind: FailureKind,
        message: String,
    ) -> Result<(), BackendError> {
        self.post(
            &task_path(FAILURE_PATH, task.id),
            &FailureRequest {
                attempt: task.attempt,
                kind,
                message,
            },
        )
        .await
        .map(|_| ())
    }
}
