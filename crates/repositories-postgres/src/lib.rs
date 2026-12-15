mod stored;

use std::collections::HashSet;

use repositories::domain::{
    MonitoredRepository, RepoRef, Repository, RepositoryError, RepositoryId,
};
use repositories::ports::RepositoryStore;
use sqlx::PgPool;
use time::OffsetDateTime;

use crate::stored::StoredRepository;

pub struct PgRepositoryStore {
    pool: PgPool,
}

impl PgRepositoryStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn unexpected(error: impl Into<anyhow::Error>, action: &'static str) -> RepositoryError {
    RepositoryError::Unexpected(error.into().context(action))
}

impl RepositoryStore for PgRepositoryStore {
    async fn select(
        &self,
        repository: &Repository,
        now: OffsetDateTime,
    ) -> Result<MonitoredRepository, RepositoryError> {
        let row = sqlx::query(
            "INSERT INTO monitored_repositories \
                 (github_id, owner, name, default_branch, private, fork, selected_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (github_id) DO UPDATE SET owner = EXCLUDED.owner, \
                 name = EXCLUDED.name, default_branch = EXCLUDED.default_branch, \
                 private = EXCLUDED.private, fork = EXCLUDED.fork \
             RETURNING github_id, owner, name, default_branch, private, fork, selected_at",
        )
        .bind(repository.id.0)
        .bind(repository.owner.as_str())
        .bind(repository.name.as_str())
        .bind(&repository.default_branch)
        .bind(repository.private)
        .bind(repository.fork)
        .bind(now)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| unexpected(error, "select repository"))?;
        StoredRepository::try_from(row)
            .map(|stored| stored.0)
            .map_err(|error| unexpected(error, "read selected repository"))
    }

    async fn unselect(&self, repository: &RepoRef) -> Result<(), RepositoryError> {
        sqlx::query(
            "DELETE FROM monitored_repositories \
             WHERE lower(owner) = lower($1) AND lower(name) = lower($2)",
        )
        .bind(repository.owner.as_str())
        .bind(repository.name.as_str())
        .execute(&self.pool)
        .await
        .map_err(|error| unexpected(error, "unselect repository"))?;
        Ok(())
    }

    async fn monitored_ids(&self) -> Result<HashSet<RepositoryId>, RepositoryError> {
        let ids: Vec<i64> = sqlx::query_scalar("SELECT github_id FROM monitored_repositories")
            .fetch_all(&self.pool)
            .await
            .map_err(|error| unexpected(error, "list monitored ids"))?;
        Ok(ids.into_iter().map(RepositoryId).collect())
    }

    async fn list(&self) -> Result<Vec<MonitoredRepository>, RepositoryError> {
        let rows = sqlx::query(
            "SELECT github_id, owner, name, default_branch, private, fork, selected_at \
             FROM monitored_repositories ORDER BY lower(owner), lower(name), github_id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|error| unexpected(error, "list monitored repositories"))?;
        rows.into_iter()
            .map(|row| StoredRepository::try_from(row).map(|stored| stored.0))
            .collect::<anyhow::Result<_>>()
            .map_err(|error| unexpected(error, "read monitored repository"))
    }
}
