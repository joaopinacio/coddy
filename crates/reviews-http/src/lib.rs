mod error;
mod query;
mod response;

use std::sync::Arc;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::routing::get;
use axum::{Json, Router};
use reviews::ports::ReviewStore;

use crate::error::ApiError;
use crate::query::{ListParams, review_id};
use crate::response::{ReviewList, ReviewResponse};

pub fn router<S: ReviewStore>(store: Arc<S>) -> Router {
    Router::new()
        .route("/reviews", get(list::<S>))
        .route("/reviews/{id}", get(show::<S>))
        .with_state(store)
}

async fn list<S: ReviewStore>(
    State(store): State<Arc<S>>,
    params: Result<Query<ListParams>, QueryRejection>,
) -> Result<Json<ReviewList>, ApiError> {
    let Query(params) = params.map_err(|_| ApiError::InvalidQuery)?;
    let page = params.into_page()?;
    let found = store.list(&page.query).await?;
    Ok(Json(ReviewList::page(found, page.limit)))
}

async fn show<S: ReviewStore>(
    State(store): State<Arc<S>>,
    Path(id): Path<String>,
) -> Result<Json<ReviewResponse>, ApiError> {
    let id = review_id(&id)?;
    let detail = store.get(id).await?.ok_or(ApiError::NotFound)?;
    Ok(Json(ReviewResponse::from(&detail)))
}
