use reviews::domain::{Owner, PullNumber, RepoName, ReviewId, ReviewQuery};
use serde::Deserialize;

use crate::error::ApiError;

pub const DEFAULT_LIMIT: u32 = 20;

#[derive(Deserialize)]
pub struct ListParams {
    repository: Option<String>,
    pull: Option<String>,
    before: Option<String>,
    limit: Option<String>,
}

pub struct Page {
    pub query: ReviewQuery,
    pub limit: usize,
}

fn positive(value: &str) -> Option<i64> {
    value.parse::<i64>().ok().filter(|number| *number > 0)
}

pub fn review_id(value: &str) -> Result<ReviewId, ApiError> {
    positive(value)
        .map(ReviewId)
        .ok_or(ApiError::InvalidReviewId)
}

impl ListParams {
    pub fn into_page(self) -> Result<Page, ApiError> {
        let repository = self
            .repository
            .as_deref()
            .map(|value| {
                let (owner, name) = value.split_once('/').ok_or(ApiError::InvalidRepository)?;
                Ok::<_, ApiError>((
                    Owner::parse(owner).map_err(|_| ApiError::InvalidRepository)?,
                    RepoName::parse(name).map_err(|_| ApiError::InvalidRepository)?,
                ))
            })
            .transpose()?;
        let number = self
            .pull
            .as_deref()
            .map(|value| {
                positive(value)
                    .and_then(|number| PullNumber::new(number).ok())
                    .ok_or(ApiError::InvalidPull)
            })
            .transpose()?;
        let before = self
            .before
            .as_deref()
            .map(|value| positive(value).map(ReviewId).ok_or(ApiError::InvalidCursor))
            .transpose()?;
        let limit = match self.limit.as_deref() {
            None => DEFAULT_LIMIT,
            Some(value) => value
                .parse::<u32>()
                .ok()
                .filter(|limit| (1..=ReviewQuery::MAX_LIMIT).contains(limit))
                .ok_or(ApiError::InvalidLimit)?,
        };
        Ok(Page {
            query: ReviewQuery {
                repository,
                number,
                before,
                limit: limit + 1,
            },
            limit: limit as usize,
        })
    }
}
