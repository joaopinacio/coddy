use std::sync::Arc;

use jobs::domain::ClaimedJob;
use jobs::handler::{BoxFuture, HandlerError, JobHandler};
use repo_cache::domain::{CacheError, RepoKey};
use repo_cache::ports::RepoCache;
use repositories::clone_task::CloneTask;

pub struct CloneHandler<C> {
    cache: Arc<C>,
}

impl<C: RepoCache> CloneHandler<C> {
    pub fn new(cache: Arc<C>) -> Self {
        Self { cache }
    }
}

impl<C: RepoCache> JobHandler for CloneHandler<C> {
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> BoxFuture<'a, Result<(), HandlerError>> {
        Box::pin(async move {
            let task = CloneTask::from_payload(&job.payload).map_err(HandlerError::Permanent)?;
            let repo = RepoKey::parse(task.owner.as_str(), task.name.as_str())
                .map_err(|error| HandlerError::Permanent(error.into()))?;
            self.cache
                .sync(&repo)
                .await
                .map(|_| ())
                .map_err(|error| match error {
                    CacheError::NotFound | CacheError::Unauthorized => {
                        HandlerError::Permanent(anyhow::Error::new(error).context(repo.to_string()))
                    }
                    CacheError::Unavailable(_) | CacheError::Unexpected(_) => {
                        HandlerError::Transient(anyhow::Error::new(error).context(repo.to_string()))
                    }
                })
        })
    }
}
