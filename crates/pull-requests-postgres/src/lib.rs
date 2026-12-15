use pull_requests::domain::{
    ListEtag, PollState, PullRequest, PullRequestError, PullState, RepositoryId,
};
use pull_requests::ports::PullRequestStore;
use sqlx::{PgPool, Row};
use time::OffsetDateTime;

pub struct PgPullRequestStore {
    pool: PgPool,
}

impl PgPullRequestStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn failed(error: sqlx::Error, action: &'static str) -> PullRequestError {
    if error
        .as_database_error()
        .is_some_and(|database| database.is_foreign_key_violation())
    {
        return PullRequestError::RepositoryGone;
    }
    PullRequestError::Unexpected(anyhow::Error::new(error).context(action))
}

fn state_name(state: PullState) -> &'static str {
    match state {
        PullState::Open => "open",
        PullState::Closed => "closed",
    }
}

const UPSERT_PULL_REQUEST: &str = "INSERT INTO pull_requests \
        (github_id, repository_id, number, title, author_login, base_ref, base_sha, \
         head_ref, head_sha, head_repository_id, state, draft, last_seen_at) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
     ON CONFLICT (github_id) DO UPDATE SET number = EXCLUDED.number, title = EXCLUDED.title, \
        author_login = EXCLUDED.author_login, base_ref = EXCLUDED.base_ref, \
        base_sha = EXCLUDED.base_sha, head_ref = EXCLUDED.head_ref, \
        head_sha = EXCLUDED.head_sha, head_repository_id = EXCLUDED.head_repository_id, \
        state = EXCLUDED.state, draft = EXCLUDED.draft, last_seen_at = EXCLUDED.last_seen_at";

const UPSERT_POLL_STATE: &str = "INSERT INTO pull_request_polls \
        (repository_id, etag, next_poll_at, updated_at) VALUES ($1, $2, $3, $4) \
     ON CONFLICT (repository_id) DO UPDATE SET etag = EXCLUDED.etag, \
        next_poll_at = EXCLUDED.next_poll_at, updated_at = EXCLUDED.updated_at";

impl PullRequestStore for PgPullRequestStore {
    async fn poll_state(&self, repository: RepositoryId) -> Result<PollState, PullRequestError> {
        let row = sqlx::query(
            "SELECT etag, next_poll_at FROM pull_request_polls WHERE repository_id = $1",
        )
        .bind(repository.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| failed(error, "read poll state"))?;
        let Some(row) = row else {
            return Ok(PollState::default());
        };
        let read = |error| failed(error, "read poll state");
        Ok(PollState {
            etag: row
                .try_get::<Option<String>, _>("etag")
                .map_err(read)?
                .map(ListEtag::new),
            not_before: row.try_get("next_poll_at").map_err(read)?,
        })
    }

    async fn record_listing(
        &self,
        repository: RepositoryId,
        pull_requests: &[PullRequest],
        state: &PollState,
        now: OffsetDateTime,
    ) -> Result<(), PullRequestError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|error| failed(error, "begin listing"))?;
        for pull_request in pull_requests {
            sqlx::query(UPSERT_PULL_REQUEST)
                .bind(pull_request.id.0)
                .bind(pull_request.repository_id.0)
                .bind(pull_request.number.get())
                .bind(&pull_request.title)
                .bind(pull_request.author.as_deref())
                .bind(&pull_request.base.name)
                .bind(pull_request.base.sha.as_str())
                .bind(&pull_request.head.name)
                .bind(pull_request.head.sha.as_str())
                .bind(pull_request.head_repository_id.map(|id| id.0))
                .bind(state_name(pull_request.state))
                .bind(pull_request.draft)
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(|error| failed(error, "store pull request"))?;
        }
        let seen: Vec<i64> = pull_requests
            .iter()
            .map(|pull_request| pull_request.id.0)
            .collect();
        sqlx::query(
            "UPDATE pull_requests SET state = 'closed' \
             WHERE repository_id = $1 AND state = 'open' AND github_id <> ALL($2)",
        )
        .bind(repository.0)
        .bind(&seen)
        .execute(&mut *tx)
        .await
        .map_err(|error| failed(error, "close pull requests that left the listing"))?;
        sqlx::query(UPSERT_POLL_STATE)
            .bind(repository.0)
            .bind(state.etag.as_ref().map(ListEtag::as_str))
            .bind(state.not_before)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(|error| failed(error, "store poll state"))?;
        tx.commit()
            .await
            .map_err(|error| failed(error, "commit listing"))
    }

    async fn defer(
        &self,
        repository: RepositoryId,
        not_before: Option<OffsetDateTime>,
        now: OffsetDateTime,
    ) -> Result<(), PullRequestError> {
        sqlx::query(
            "INSERT INTO pull_request_polls (repository_id, etag, next_poll_at, updated_at) \
             VALUES ($1, NULL, $2, $3) \
             ON CONFLICT (repository_id) DO UPDATE SET \
                next_poll_at = EXCLUDED.next_poll_at, updated_at = EXCLUDED.updated_at",
        )
        .bind(repository.0)
        .bind(not_before)
        .bind(now)
        .execute(&self.pool)
        .await
        .map_err(|error| failed(error, "defer polling"))?;
        Ok(())
    }
}
