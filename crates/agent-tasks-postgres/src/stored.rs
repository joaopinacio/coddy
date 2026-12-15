use std::num::NonZeroU32;

use agent_tasks::domain::{
    DedupKey, Failure, FailureReason, Output, PromptId, RunnerId, SnapshotPath, Task, TaskId,
    TaskState,
};
use anyhow::Context;
use sqlx::Row;
use sqlx::postgres::PgRow;
use time::OffsetDateTime;

pub struct StoredTask(pub Task);

impl TryFrom<PgRow> for StoredTask {
    type Error = anyhow::Error;

    fn try_from(row: PgRow) -> anyhow::Result<Self> {
        let state: String = row.try_get("state")?;
        let runner: Option<String> = row.try_get("runner_id")?;
        let lease_expires_at: Option<OffsetDateTime> = row.try_get("lease_expires_at")?;
        let output: Option<String> = row.try_get("output")?;
        let reason: Option<String> = row.try_get("failure_reason")?;
        let message: Option<String> = row.try_get("failure_message")?;
        let state = match state.as_str() {
            "queued" => TaskState::Queued,
            "running" => TaskState::Running {
                runner: RunnerId::parse(&runner.context("running task without a runner")?)?,
                lease_expires_at: lease_expires_at.context("running task without a lease")?,
            },
            "succeeded" => TaskState::Succeeded {
                output: Output::new(output.context("succeeded task without output")?)
                    .map_err(|_| anyhow::anyhow!("stored output is over the cap"))?,
            },
            "failed" => {
                let reason = reason.context("failed task without a reason")?;
                TaskState::Failed(Failure {
                    reason: FailureReason::parse(&reason)
                        .with_context(|| format!("unknown failure reason {reason:?}"))?,
                    message: message.unwrap_or_default(),
                })
            }
            other => anyhow::bail!("task row has an invalid state {other:?}"),
        };
        let attempt: i32 = row.try_get("attempt")?;
        let max_attempts: i32 = row.try_get("max_attempts")?;
        Ok(Self(Task {
            id: TaskId(row.try_get("id")?),
            dedup_key: DedupKey::new(row.try_get::<String, _>("dedup_key")?),
            snapshot_path: SnapshotPath::parse(&row.try_get::<String, _>("snapshot_path")?)?,
            prompt_id: PromptId::parse(&row.try_get::<String, _>("prompt_id")?)?,
            provider: crate::provider_of(&row.try_get::<String, _>("provider")?)?,
            deadline: row.try_get("deadline")?,
            attempt: u32::try_from(attempt).context("negative attempt")?,
            max_attempts: u32::try_from(max_attempts)
                .ok()
                .and_then(NonZeroU32::new)
                .context("max_attempts must be positive")?,
            state,
        }))
    }
}
