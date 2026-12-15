use pull_requests::domain::{
    Branch, ListEtag, Owner, PollState, PullListQuery, PullNumber, PullRequest, PullRequestError,
    PullState, RepoName, RepositoryId, StoredPullRequest, StoredPullRequests,
};
use pull_requests::ports::{PullRequestReader, PullRequestStore};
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

fn stored(error: &'static str) -> PullRequestError {
    PullRequestError::Unexpected(anyhow::anyhow!("the stored {error} is not valid"))
}

fn stored_pull_request(row: &sqlx::postgres::PgRow) -> Result<StoredPullRequest, PullRequestError> {
    let read = |error| failed(error, "read a pull request");
    let state = match row.try_get::<String, _>("state").map_err(read)?.as_str() {
        "open" => PullState::Open,
        "closed" => PullState::Closed,
        _ => return Err(stored("pull request state")),
    };
    let branch = |name: &str, sha: &str| {
        Branch::new(
            &row.try_get::<String, _>(name).map_err(read)?,
            &row.try_get::<String, _>(sha).map_err(read)?,
        )
        .map_err(|_| stored("branch"))
    };
    Ok(StoredPullRequest {
        number: PullNumber::new(row.try_get("number").map_err(read)?)
            .map_err(|_| stored("pull request number"))?,
        title: row.try_get("title").map_err(read)?,
        author: row.try_get("author_login").map_err(read)?,
        state,
        draft: row.try_get("draft").map_err(read)?,
        base: branch("base_ref", "base_sha")?,
        head: branch("head_ref", "head_sha")?,
        last_seen_at: row.try_get("last_seen_at").map_err(read)?,
    })
}

impl PullRequestReader for PgPullRequestStore {
    async fn list(
        &self,
        owner: &Owner,
        name: &RepoName,
        query: &PullListQuery,
    ) -> Result<StoredPullRequests, PullRequestError> {
        let repository: Option<i64> = sqlx::query_scalar(
            "SELECT github_id FROM monitored_repositories \
             WHERE lower(owner) = lower($1) AND lower(name) = lower($2)",
        )
        .bind(owner.as_str())
        .bind(name.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| failed(error, "find the monitored repository"))?;
        let repository = repository.ok_or(PullRequestError::RepositoryGone)?;
        let rows = sqlx::query(
            "SELECT number, title, author_login, state, draft, base_ref, base_sha, head_ref, \
                head_sha, last_seen_at \
             FROM pull_requests \
             WHERE repository_id = $1 AND ($2::bigint IS NULL OR number < $2) \
             ORDER BY number DESC LIMIT $3",
        )
        .bind(repository)
        .bind(query.before.map(PullNumber::get))
        .bind(i64::from(query.limit))
        .fetch_all(&self.pool)
        .await
        .map_err(|error| failed(error, "list pull requests"))?;
        Ok(StoredPullRequests {
            repository: RepositoryId(repository),
            items: rows
                .iter()
                .map(stored_pull_request)
                .collect::<Result<_, _>>()?,
        })
    }
}
