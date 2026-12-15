use std::time::Duration;

use crate::domain::{PullRequestError, RepositoryRef, Scheduled};
use crate::ports::{Clock, MonitoredRepositories, PollScheduler};
use crate::tasks::PollTask;

pub struct PollPlanner<M, P, C> {
    repositories: M,
    polls: P,
    clock: C,
}

impl<M: MonitoredRepositories, P: PollScheduler, C: Clock> PollPlanner<M, P, C> {
    pub fn new(repositories: M, polls: P, clock: C) -> Self {
        Self {
            repositories,
            polls,
            clock,
        }
    }

    pub async fn plan(&self, interval: Duration) -> Result<usize, PullRequestError> {
        let now = self.clock.now();
        let bucket = bucket(now.unix_timestamp_nanos(), interval);
        let mut scheduled = 0;
        for repository in self.repositories.list().await? {
            let task = poll_task(repository, bucket);
            if self.polls.schedule(&task, now).await? == Scheduled::New {
                scheduled += 1;
            }
        }
        Ok(scheduled)
    }
}

fn poll_task(repository: RepositoryRef, bucket: i64) -> PollTask {
    PollTask { repository, bucket }
}

fn bucket(unix_nanos: i128, interval: Duration) -> i64 {
    let interval_nanos = i128::try_from(interval.as_nanos().max(1)).unwrap_or(i128::MAX);
    i64::try_from(unix_nanos.div_euclid(interval_nanos)).unwrap_or(i64::MAX)
}
