use pull_requests::domain::{HeadReview, PullListEntry, PullState};
use serde::Serialize;
use time::OffsetDateTime;

#[derive(Serialize)]
pub struct PullList {
    items: Vec<PullItem>,
    next_before: Option<i64>,
}

impl PullList {
    pub fn page(mut found: Vec<PullListEntry>, limit: usize) -> Self {
        let more = found.len() > limit;
        found.truncate(limit);
        let next_before = more
            .then(|| found.last().map(|last| last.pull_request.number.get()))
            .flatten();
        Self {
            items: found.into_iter().map(Into::into).collect(),
            next_before,
        }
    }
}

#[derive(Serialize)]
struct PullItem {
    number: i64,
    title: String,
    author: Option<String>,
    state: &'static str,
    draft: bool,
    base_ref: String,
    base_sha: String,
    head_ref: String,
    head_sha: String,
    #[serde(with = "time::serde::rfc3339")]
    last_seen_at: OffsetDateTime,
    latest_review: Option<LatestReview>,
}

#[derive(Serialize)]
struct LatestReview {
    id: i64,
    status: &'static str,
}

impl From<HeadReview> for LatestReview {
    fn from(review: HeadReview) -> Self {
        Self {
            id: review.review_id,
            status: review.phase.as_str(),
        }
    }
}

impl From<PullListEntry> for PullItem {
    fn from(entry: PullListEntry) -> Self {
        let pull_request = entry.pull_request;
        Self {
            number: pull_request.number.get(),
            title: pull_request.title,
            author: pull_request.author,
            state: match pull_request.state {
                PullState::Open => "open",
                PullState::Closed => "closed",
            },
            draft: pull_request.draft,
            base_ref: pull_request.base.name,
            base_sha: pull_request.base.sha.to_string(),
            head_ref: pull_request.head.name,
            head_sha: pull_request.head.sha.to_string(),
            last_seen_at: pull_request.last_seen_at,
            latest_review: entry.latest_review.map(Into::into),
        }
    }
}
