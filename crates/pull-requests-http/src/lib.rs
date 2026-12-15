mod error;
mod response;

use std::sync::Arc;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use pull_requests::domain::{Owner, PullListQuery, PullNumber, RepoName};
use pull_requests::ports::{HeadReviews, PullRequestReader};
use pull_requests::queries::PullRequestQueries;
use serde::Deserialize;

use crate::error::ApiError;
use crate::response::PullList;

const DEFAULT_LIMIT: u32 = 20;
const MAX_LIMIT: u32 = 100;

pub fn router<R: PullRequestReader, H: HeadReviews>(
    queries: Arc<PullRequestQueries<R, H>>,
) -> Router {
    Router::new()
        .route("/repositories/{owner}/{name}/pulls", get(list::<R, H>))
        .with_state(queries)
}

#[derive(Deserialize)]
struct Params {
    before: Option<String>,
    limit: Option<String>,
}

async fn list<R: PullRequestReader, H: HeadReviews>(
    State(queries): State<Arc<PullRequestQueries<R, H>>>,
    Path((owner, name)): Path<(String, String)>,
    params: Result<Query<Params>, QueryRejection>,
) -> Result<Json<PullList>, ApiError> {
    let Query(params) = params.map_err(|_| ApiError::InvalidQuery)?;
    let owner = Owner::parse(&owner).map_err(|_| ApiError::InvalidRepository)?;
    let name = RepoName::parse(&name).map_err(|_| ApiError::InvalidRepository)?;
    let before = params
        .before
        .as_deref()
        .map(|value| {
            value
                .parse::<i64>()
                .ok()
                .and_then(|number| PullNumber::new(number).ok())
                .ok_or(ApiError::InvalidCursor)
        })
        .transpose()?;
    let limit = match params.limit.as_deref() {
        None => DEFAULT_LIMIT,
        Some(value) => value
            .parse::<u32>()
            .ok()
            .filter(|limit| (1..=MAX_LIMIT).contains(limit))
            .ok_or(ApiError::InvalidLimit)?,
    };
    let query = PullListQuery {
        before,
        limit: limit + 1,
    };
    let found = queries.list(&owner, &name, &query).await?;
    Ok(Json(PullList::page(found, limit as usize)))
}
