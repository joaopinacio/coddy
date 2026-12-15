mod error;
mod response;

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use repositories::domain::RepoRef;
use repositories::ports::{Clock, CloneScheduler, GithubRepositories, RepositoryStore};
use repositories::service::RepositoryService;

use crate::error::ApiError;
use crate::response::{AvailableList, MonitoredResponse};

pub fn router<G: GithubRepositories, S: RepositoryStore, K: CloneScheduler, C: Clock>(
    service: Arc<RepositoryService<G, S, K, C>>,
) -> Router {
    Router::new()
        .route("/repositories/available", get(available::<G, S, K, C>))
        .route(
            "/repositories/{owner}/{name}",
            put(select::<G, S, K, C>).delete(unselect::<G, S, K, C>),
        )
        .with_state(service)
}

async fn available<G: GithubRepositories, S: RepositoryStore, K: CloneScheduler, C: Clock>(
    State(service): State<Arc<RepositoryService<G, S, K, C>>>,
) -> Result<Json<AvailableList>, ApiError> {
    Ok(Json(service.available().await?.into()))
}

async fn select<G: GithubRepositories, S: RepositoryStore, K: CloneScheduler, C: Clock>(
    State(service): State<Arc<RepositoryService<G, S, K, C>>>,
    Path((owner, name)): Path<(String, String)>,
) -> Result<Json<MonitoredResponse>, ApiError> {
    let repository = RepoRef::parse(&owner, &name)?;
    Ok(Json(service.select(&repository).await?.into()))
}

async fn unselect<G: GithubRepositories, S: RepositoryStore, K: CloneScheduler, C: Clock>(
    State(service): State<Arc<RepositoryService<G, S, K, C>>>,
    Path((owner, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let repository = RepoRef::parse(&owner, &name)?;
    service.unselect(&repository).await?;
    Ok(StatusCode::NO_CONTENT)
}
