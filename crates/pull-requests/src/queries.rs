use crate::domain::{
    HeadKey, Owner, PullListEntry, PullListQuery, PullRequestError, RepoName, RepositoryId,
};
use crate::ports::{HeadReviews, PullRequestReader};

pub struct PullRequestQueries<R, H> {
    pull_requests: R,
    reviews: H,
}

impl<R: PullRequestReader, H: HeadReviews> PullRequestQueries<R, H> {
    pub fn new(pull_requests: R, reviews: H) -> Self {
        Self {
            pull_requests,
            reviews,
        }
    }

    pub async fn list(
        &self,
        owner: &Owner,
        name: &RepoName,
        query: &PullListQuery,
    ) -> Result<Vec<PullListEntry>, PullRequestError> {
        let stored = self.pull_requests.list(owner, name, query).await?;
        let keys: Vec<HeadKey> = stored
            .items
            .iter()
            .map(|pull_request| key(stored.repository, pull_request))
            .collect();
        let reviews = self.reviews.latest(&keys).await?;
        Ok(stored
            .items
            .into_iter()
            .map(|pull_request| {
                let wanted = key(stored.repository, &pull_request);
                let latest_review = reviews
                    .iter()
                    .find(|entry| entry.key == wanted)
                    .map(|entry| entry.review);
                PullListEntry {
                    pull_request,
                    latest_review,
                }
            })
            .collect())
    }
}

fn key(repository: RepositoryId, pull_request: &crate::domain::StoredPullRequest) -> HeadKey {
    HeadKey {
        repository,
        number: pull_request.number,
        head: pull_request.head.sha.clone(),
    }
}
