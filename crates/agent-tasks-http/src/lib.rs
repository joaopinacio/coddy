mod error;

use std::sync::Arc;

use agent_tasks::domain::{Failure, FailureReason, Lease, Output, RunnerId, TaskId, TaskProvider};
use agent_tasks::ports::{Clock, TaskStore};
use agent_tasks::service::TaskService;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use runner_protocol::{
    CLAIM_PATH, ClaimRequest, ClaimedTask, FAILURE_PATH, FailureKind, FailureRequest,
    HEARTBEAT_PATH, HeartbeatRequest, ProviderName, RESULT_PATH, ResultRequest,
};

use crate::error::ApiError;

const BODY_LIMIT_BYTES: usize = 8 * 1024 * 1024;

pub fn router<S: TaskStore, C: Clock>(service: Arc<TaskService<S, C>>) -> Router {
    Router::new()
        .route(CLAIM_PATH, post(claim::<S, C>))
        .route(HEARTBEAT_PATH, post(heartbeat::<S, C>))
        .route(RESULT_PATH, post(result::<S, C>))
        .route(FAILURE_PATH, post(failure::<S, C>))
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
        .with_state(service)
}

fn task_provider(name: &ProviderName) -> TaskProvider {
    match name {
        ProviderName::Claude => TaskProvider::Claude,
        ProviderName::Cursor => TaskProvider::Cursor,
    }
}

fn provider_name(provider: TaskProvider) -> ProviderName {
    match provider {
        TaskProvider::Claude => ProviderName::Claude,
        TaskProvider::Cursor => ProviderName::Cursor,
    }
}

fn lease(id: i64, attempt: u32) -> Lease {
    Lease {
        id: TaskId(id),
        attempt,
    }
}

async fn claim<S: TaskStore, C: Clock>(
    State(service): State<Arc<TaskService<S, C>>>,
    Json(request): Json<ClaimRequest>,
) -> Result<Result<Json<ClaimedTask>, StatusCode>, ApiError> {
    let runner = RunnerId::parse(&request.runner_id)?;
    let mut providers: Vec<TaskProvider> = request.providers.iter().map(task_provider).collect();
    providers.sort();
    providers.dedup();
    let Some(claimed) = service.claim(&runner, &providers).await? else {
        return Ok(Err(StatusCode::NO_CONTENT));
    };
    let remaining = (claimed.deadline - service.now()).whole_seconds().max(0);
    Ok(Ok(Json(ClaimedTask {
        id: claimed.lease.id.0,
        attempt: claimed.lease.attempt,
        snapshot_path: claimed
            .snapshot_path
            .as_path()
            .to_string_lossy()
            .into_owned(),
        prompt_id: claimed.prompt_id.as_str().to_owned(),
        provider: provider_name(claimed.provider),
        deadline: claimed.deadline,
        timeout_secs: u64::try_from(remaining).unwrap_or(0),
        lease_secs: u64::try_from(service.lease().whole_seconds()).unwrap_or(0),
    })))
}

async fn heartbeat<S: TaskStore, C: Clock>(
    State(service): State<Arc<TaskService<S, C>>>,
    Path(id): Path<i64>,
    Json(request): Json<HeartbeatRequest>,
) -> Result<StatusCode, ApiError> {
    service.heartbeat(lease(id, request.attempt)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn result<S: TaskStore, C: Clock>(
    State(service): State<Arc<TaskService<S, C>>>,
    Path(id): Path<i64>,
    Json(request): Json<ResultRequest>,
) -> Result<StatusCode, ApiError> {
    let output = Output::new(request.output)?;
    service.succeed(lease(id, request.attempt), &output).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn failure<S: TaskStore, C: Clock>(
    State(service): State<Arc<TaskService<S, C>>>,
    Path(id): Path<i64>,
    Json(request): Json<FailureRequest>,
) -> Result<StatusCode, ApiError> {
    let reason = match request.kind {
        FailureKind::Timeout => FailureReason::Timeout,
        FailureKind::Crashed => FailureReason::Crashed,
        FailureKind::OutputTooLarge => FailureReason::OutputTooLarge,
        FailureKind::ProviderError => FailureReason::ProviderError,
        FailureKind::AuthFailed => FailureReason::AuthFailed,
        FailureKind::RateLimited => FailureReason::RateLimited,
        FailureKind::Overloaded => FailureReason::Overloaded,
    };
    let failure = Failure::new(reason, &request.message);
    service.fail(lease(id, request.attempt), &failure).await?;
    Ok(StatusCode::NO_CONTENT)
}
