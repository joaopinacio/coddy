use std::num::NonZeroU32;

use anyhow::Context;
use jobs::domain::{DedupKey, Job, JobId, JobKind, JobState};
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;

pub struct StoredJob(pub Job);

impl TryFrom<PgRow> for StoredJob {
    type Error = anyhow::Error;

    fn try_from(row: PgRow) -> anyhow::Result<Self> {
        let state: String = row.try_get("state")?;
        let run_at: OffsetDateTime = row.try_get("run_at")?;
        let lease_expires_at: Option<OffsetDateTime> = row.try_get("lease_expires_at")?;
        let state = match (state.as_str(), lease_expires_at) {
            ("queued", None) => JobState::Queued { run_at },
            ("running", Some(lease_expires_at)) => JobState::Running { lease_expires_at },
            ("succeeded", None) => JobState::Succeeded,
            ("dead", None) => JobState::Dead,
            (other, _) => anyhow::bail!("job row has an invalid state {other:?}"),
        };
        let attempt: i32 = row.try_get("attempt")?;
        let max_attempts: i32 = row.try_get("max_attempts")?;
        Ok(Self(Job {
            id: JobId(row.try_get("id")?),
            kind: JobKind::new(row.try_get::<String, _>("kind")?),
            dedup_key: DedupKey::new(row.try_get::<String, _>("dedup_key")?),
            state,
            attempt: u32::try_from(attempt).context("negative attempt")?,
            max_attempts: u32::try_from(max_attempts)
                .ok()
                .and_then(NonZeroU32::new)
                .context("max_attempts must be positive")?,
            last_error: row.try_get("last_error")?,
        }))
    }
}
