use std::sync::Arc;

use pull_requests::domain::{
    HeadKey, HeadReview, HeadReviewEntry, PullNumber, PullRequestError, RepositoryId, ReviewPhase,
    Sha,
};
use pull_requests::ports::HeadReviews;
use reviews::domain::{ReviewHead, ReviewStatus, ReviewSummary};
use reviews::ports::ReviewStore;

pub struct ReviewHeads<S>(Arc<S>);

impl<S> ReviewHeads<S> {
    pub fn new(store: Arc<S>) -> Self {
        Self(store)
    }
}

fn phase(status: ReviewStatus) -> ReviewPhase {
    match status {
        ReviewStatus::Queued => ReviewPhase::Queued,
        ReviewStatus::Running => ReviewPhase::Running,
        ReviewStatus::Completed => ReviewPhase::Completed,
        ReviewStatus::Inconclusive(_) => ReviewPhase::Inconclusive,
    }
}

fn entry(summary: &ReviewSummary) -> Result<HeadReviewEntry, PullRequestError> {
    let review = &summary.review;
    let invalid =
        |error: pull_requests::domain::InvalidValue| PullRequestError::Unexpected(error.into());
    Ok(HeadReviewEntry {
        key: HeadKey {
            repository: RepositoryId(review.repository.id.0),
            number: PullNumber::new(review.number.get()).map_err(invalid)?,
            head: Sha::parse(review.head.sha.as_str()).map_err(invalid)?,
        },
        review: HeadReview {
            review_id: review.id.0,
            phase: phase(review.status),
        },
    })
}

impl<S: ReviewStore> HeadReviews for ReviewHeads<S> {
    async fn latest(&self, heads: &[HeadKey]) -> Result<Vec<HeadReviewEntry>, PullRequestError> {
        let wanted = heads
            .iter()
            .map(|head| {
                let invalid = |error: reviews::domain::InvalidValue| {
                    PullRequestError::Unexpected(error.into())
                };
                Ok(ReviewHead {
                    repository: reviews::domain::RepositoryId(head.repository.0),
                    number: reviews::domain::PullNumber::new(head.number.get()).map_err(invalid)?,
                    head: reviews::domain::Sha::parse(head.head.as_str()).map_err(invalid)?,
                })
            })
            .collect::<Result<Vec<_>, PullRequestError>>()?;
        let found = self
            .0
            .for_heads(&wanted)
            .await
            .map_err(|error| PullRequestError::Unexpected(error.into()))?;
        found.iter().map(entry).collect()
    }
}
