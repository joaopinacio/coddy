use anyhow::Context;
use repositories::domain::{MonitoredRepository, Owner, RepoName, Repository, RepositoryId};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;

pub struct StoredRepository(pub MonitoredRepository);

impl TryFrom<PgRow> for StoredRepository {
    type Error = anyhow::Error;

    fn try_from(row: PgRow) -> anyhow::Result<Self> {
        let owner: String = row.try_get("owner")?;
        let name: String = row.try_get("name")?;
        let selected_at: OffsetDateTime = row.try_get("selected_at")?;
        Ok(Self(MonitoredRepository {
            repository: Repository {
                id: RepositoryId(row.try_get("github_id")?),
                owner: Owner::parse(&owner).context("stored owner")?,
                name: RepoName::parse(&name).context("stored name")?,
                default_branch: row.try_get("default_branch")?,
                private: row.try_get("private")?,
                fork: row.try_get("fork")?,
            },
            selected_at,
        }))
    }
}
