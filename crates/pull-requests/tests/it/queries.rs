use std::sync::{Arc, Mutex};

use pull_requests::domain::{
    HeadKey, HeadReview, HeadReviewEntry, Owner, PullListQuery, PullNumber, PullRequestError,
    PullState, RepoName, RepositoryId, ReviewPhase, StoredPullRequest, StoredPullRequests,
};
use pull_requests::ports::{HeadReviews, PullRequestReader};
use pull_requests::queries::PullRequestQueries;

use crate::support::{sha, t0};

fn stored(number: i64, head: char) -> StoredPullRequest {
    StoredPullRequest {
        number: PullNumber::new(number).unwrap(),
        title: format!("change {number}"),
        author: None,
        state: PullState::Open,
        draft: false,
        base: pull_requests::domain::Branch::new("main", &sha('b')).unwrap(),
        head: pull_requests::domain::Branch::new("feature", &sha(head)).unwrap(),
        last_seen_at: t0(),
    }
}

struct Stored(Result<StoredPullRequests, ()>);

impl PullRequestReader for Stored {
    async fn list(
        &self,
        _owner: &Owner,
        _name: &RepoName,
        _query: &PullListQuery,
    ) -> Result<StoredPullRequests, PullRequestError> {
        self.0
            .clone()
            .map_err(|()| PullRequestError::RepositoryGone)
    }
}

#[derive(Clone, Default)]
struct Reviews {
    entries: Arc<Mutex<Vec<HeadReviewEntry>>>,
    asked: Arc<Mutex<Vec<HeadKey>>>,
}

impl HeadReviews for Reviews {
    async fn latest(&self, heads: &[HeadKey]) -> Result<Vec<HeadReviewEntry>, PullRequestError> {
        self.asked.lock().unwrap().extend_from_slice(heads);
        Ok(self.entries.lock().unwrap().clone())
    }
}

fn entry(repository: i64, number: i64, head: char, id: i64, phase: ReviewPhase) -> HeadReviewEntry {
    HeadReviewEntry {
        key: HeadKey {
            repository: RepositoryId(repository),
            number: PullNumber::new(number).unwrap(),
            head: pull_requests::domain::Sha::parse(&sha(head)).unwrap(),
        },
        review: HeadReview {
            review_id: id,
            phase,
        },
    }
}

fn names() -> (Owner, RepoName) {
    (
        Owner::parse("octocat").unwrap(),
        RepoName::parse("hello").unwrap(),
    )
}

fn query() -> PullListQuery {
    PullListQuery {
        before: None,
        limit: 20,
    }
}

#[tokio::test]
async fn each_pull_request_gets_only_the_review_of_its_own_repository_number_and_head() {
    let reviews = Reviews::default();
    reviews.entries.lock().unwrap().extend([
        entry(7, 2, 'c', 20, ReviewPhase::Completed),
        entry(7, 2, 'e', 21, ReviewPhase::Completed),
        entry(7, 1, 'a', 10, ReviewPhase::Running),
        entry(8, 3, 'd', 30, ReviewPhase::Queued),
    ]);
    let queries = PullRequestQueries::new(
        Stored(Ok(StoredPullRequests {
            repository: RepositoryId(7),
            items: vec![stored(3, 'd'), stored(2, 'c'), stored(1, 'a')],
        })),
        reviews.clone(),
    );
    let (owner, name) = names();

    let listed = queries.list(&owner, &name, &query()).await.unwrap();

    let shown: Vec<_> = listed
        .iter()
        .map(|entry| {
            (
                entry.pull_request.number.get(),
                entry
                    .latest_review
                    .map(|review| (review.review_id, review.phase)),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (3, None),
            (2, Some((20, ReviewPhase::Completed))),
            (1, Some((10, ReviewPhase::Running))),
        ]
    );
    assert_eq!(reviews.asked.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn a_repository_that_is_not_monitored_is_gone_and_reviews_are_not_read() {
    let reviews = Reviews::default();
    let queries = PullRequestQueries::new(Stored(Err(())), reviews.clone());
    let (owner, name) = names();

    let error = queries.list(&owner, &name, &query()).await.unwrap_err();

    assert!(
        matches!(error, PullRequestError::RepositoryGone),
        "{error:?}"
    );
    assert!(reviews.asked.lock().unwrap().is_empty());
}
