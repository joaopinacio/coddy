use time::{Duration, OffsetDateTime};

use crate::domain::{Listing, PollState, PullRequestError, RateWait, Scheduled};
use crate::ports::{Clock, GithubPullRequests, PullRequestStore, ReviewScheduler};
use crate::tasks::{PollTask, ReviewTask};

const NOT_FOUND_DEFERRAL: Duration = Duration::minutes(15);
const UNKNOWN_RATE_WAIT: Duration = Duration::minutes(1);
const MIN_RATE_WAIT: Duration = Duration::seconds(1);
const MAX_RATE_WAIT: Duration = Duration::hours(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollOutcome {
    NotDue {
        until: OffsetDateTime,
    },
    Unchanged,
    RepositoryGone,
    Listed {
        open: usize,
        reviews_enqueued: usize,
    },
}

pub struct PollService<G, S, R, C> {
    github: G,
    store: S,
    reviews: R,
    clock: C,
}

impl<G: GithubPullRequests, S: PullRequestStore, R: ReviewScheduler, C: Clock>
    PollService<G, S, R, C>
{
    pub fn new(github: G, store: S, reviews: R, clock: C) -> Self {
        Self {
            github,
            store,
            reviews,
            clock,
        }
    }

    pub async fn poll(&self, task: &PollTask) -> Result<PollOutcome, PullRequestError> {
        match self.poll_repository(task).await {
            Err(PullRequestError::RepositoryGone) => Ok(PollOutcome::RepositoryGone),
            other => other,
        }
    }

    async fn poll_repository(&self, task: &PollTask) -> Result<PollOutcome, PullRequestError> {
        let repository = &task.repository;
        let now = self.clock.now();
        let state = self.store.poll_state(repository.id).await?;
        if let Some(until) = state.not_before.filter(|until| *until > now) {
            return Ok(PollOutcome::NotDue { until });
        }
        let listing = match self.github.list_open(repository, state.etag.as_ref()).await {
            Ok(listing) => listing,
            Err(PullRequestError::RateLimited(wait)) => {
                let until = now + rate_limit_delay(wait, now);
                self.store.defer(repository.id, Some(until), now).await?;
                return Err(PullRequestError::RateLimited(wait));
            }
            Err(PullRequestError::NotFound) => {
                self.store
                    .defer(repository.id, Some(now + NOT_FOUND_DEFERRAL), now)
                    .await?;
                return Err(PullRequestError::NotFound);
            }
            Err(error) => return Err(error),
        };
        match listing {
            Listing::Unchanged { poll_interval } => {
                let not_before = poll_interval.map(|interval| now + interval);
                self.store.defer(repository.id, not_before, now).await?;
                Ok(PollOutcome::Unchanged)
            }
            Listing::Changed {
                pull_requests,
                etag,
                poll_interval,
            } => {
                let mut reviews_enqueued = 0;
                for pull_request in &pull_requests {
                    if let Some(reason) = pull_request.skip_reason() {
                        tracing::debug!(
                            repository = repository.id.0,
                            number = pull_request.number.get(),
                            ?reason,
                            "skipping pull request"
                        );
                        continue;
                    }
                    let review = ReviewTask::for_pull_request(repository, pull_request);
                    if self.reviews.schedule(&review, now).await? == Scheduled::New {
                        reviews_enqueued += 1;
                    }
                }
                let state = PollState {
                    etag,
                    not_before: poll_interval.map(|interval| now + interval),
                };
                self.store
                    .record_listing(repository.id, &pull_requests, &state, now)
                    .await?;
                Ok(PollOutcome::Listed {
                    open: pull_requests.len(),
                    reviews_enqueued,
                })
            }
        }
    }
}

fn rate_limit_delay(wait: RateWait, now: OffsetDateTime) -> Duration {
    let delay = match wait {
        RateWait::After(delay) => delay,
        RateWait::Until(reset) => reset - now,
        RateWait::Unknown => UNKNOWN_RATE_WAIT,
    };
    delay.clamp(MIN_RATE_WAIT, MAX_RATE_WAIT)
}
