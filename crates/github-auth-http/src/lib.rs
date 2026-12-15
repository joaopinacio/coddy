mod error;
mod response;

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use github_auth::LOGIN_SCOPE;
use github_auth::ports::{AuthStateStore, Clock, GithubOAuth};
use github_auth::service::GithubAuthService;

use crate::error::ApiError;
use crate::response::StatusResponse;

pub fn router<O: GithubOAuth, S: AuthStateStore, C: Clock>(
    service: Arc<GithubAuthService<O, S, C>>,
) -> Router {
    Router::new()
        .route("/auth/github", get(show::<O, S, C>))
        .route("/auth/github", delete(disconnect::<O, S, C>))
        .route("/auth/github/login", post(start_login::<O, S, C>))
        .with_state(service)
}

async fn show<O: GithubOAuth, S: AuthStateStore, C: Clock>(
    State(service): State<Arc<GithubAuthService<O, S, C>>>,
) -> Result<Json<StatusResponse>, ApiError> {
    Ok(Json(service.status().await?.into()))
}

async fn start_login<O: GithubOAuth, S: AuthStateStore, C: Clock>(
    State(service): State<Arc<GithubAuthService<O, S, C>>>,
) -> Result<(StatusCode, Json<StatusResponse>), ApiError> {
    let status = service.start_login(LOGIN_SCOPE).await?;
    Ok((StatusCode::ACCEPTED, Json(status.into())))
}

async fn disconnect<O: GithubOAuth, S: AuthStateStore, C: Clock>(
    State(service): State<Arc<GithubAuthService<O, S, C>>>,
) -> Result<StatusCode, ApiError> {
    service.disconnect().await?;
    Ok(StatusCode::NO_CONTENT)
}
