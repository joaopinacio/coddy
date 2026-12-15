macro_rules! review_columns {
    () => {
        "id, repository_id, owner, name, pull_number, base_ref, base_sha, head_ref, head_sha, \
         merge_base_sha, status, inconclusive_reason, shadow, created_at, completed_at"
    };
}

mod rows;

use reviews::domain::{
    InconclusiveReason, Opened, ReviewDetail, ReviewError, ReviewHead, ReviewId, ReviewQuery,
    ReviewRequest, ReviewRound, ReviewSummary, RoundId,
};
use reviews::ports::{
    Completion, DueRetry, FailedExecution, NewExecution, ReviewStore, ReviewWriter,
    RunningExecution, SnapshotCleanup, StartRound, StuckReview, Verdict,
};
use sqlx::{PgPool, Postgres, Row, Transaction};
use time::OffsetDateTime;

use rows::{convert, count, failed, number};

const FIRST_ROUND: i32 = 1;

pub struct PgReviewStore {
    pool: PgPool,
}

impl PgReviewStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    async fn begin(&self, action: &'static str) -> Result<Transaction<'_, Postgres>, ReviewError> {
        self.pool
            .begin()
            .await
            .map_err(|error| failed(error, action))
    }
}

fn one_row(affected: u64) -> Result<(), ReviewError> {
    if affected == 1 {
        Ok(())
    } else {
        Err(ReviewError::Stale)
    }
}

async fn insert_execution(
    tx: &mut Transaction<'_, Postgres>,
    round: i64,
    execution: &NewExecution,
    now: OffsetDateTime,
) -> Result<(), ReviewError> {
    sqlx::query(
        "INSERT INTO agent_executions (round_id, attempt, task_id, prompt_id, state, started_at) \
         VALUES ($1, $2, $3, $4, 'running', $5)",
    )
    .bind(round)
    .bind(count(execution.attempt, "attempt")?)
    .bind(execution.task.0)
    .bind(&execution.prompt_id)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(|error| failed(error, "insert an agent execution"))?;
    Ok(())
}

async fn conclude_review(
    tx: &mut Transaction<'_, Postgres>,
    review: i64,
    reason: InconclusiveReason,
    now: OffsetDateTime,
) -> Result<(), ReviewError> {
    let updated = sqlx::query(
        "UPDATE reviews SET status = 'inconclusive', inconclusive_reason = $2, completed_at = $3 \
         WHERE id = $1 AND status IN ('queued', 'running')",
    )
    .bind(review)
    .bind(reason.as_str())
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(|error| failed(error, "conclude a review"))?;
    one_row(updated.rows_affected())?;
    sqlx::query(
        "UPDATE review_rounds SET concluded_at = $2, retry_at = NULL \
         WHERE review_id = $1 AND concluded_at IS NULL",
    )
    .bind(review)
    .bind(now)
    .execute(&mut **tx)
    .await
    .map_err(|error| failed(error, "close the open round"))?;
    Ok(())
}

impl ReviewWriter for PgReviewStore {
    async fn open(
        &self,
        request: &ReviewRequest,
        now: OffsetDateTime,
    ) -> Result<Opened, ReviewError> {
        let mut tx = self.begin("begin opening a review").await?;
        let inserted = sqlx::query(concat!(
            "INSERT INTO reviews (repository_id, owner, name, pull_number, base_ref, base_sha, \
                head_ref, head_sha, status, shadow, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'queued', true, $9) \
             ON CONFLICT (repository_id, pull_number, head_sha) DO NOTHING \
             RETURNING ",
            review_columns!()
        ))
        .bind(request.repository.id.0)
        .bind(request.repository.owner.as_str())
        .bind(request.repository.name.as_str())
        .bind(request.number.get())
        .bind(&request.base.name)
        .bind(request.base.sha.as_str())
        .bind(&request.head.name)
        .bind(request.head.sha.as_str())
        .bind(now)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| failed(error, "insert a review"))?;
        let (row, created) = match inserted {
            Some(row) => (row, true),
            None => {
                let existing = sqlx::query(concat!(
                    "SELECT ",
                    review_columns!(),
                    " FROM reviews \
                     WHERE repository_id = $1 AND pull_number = $2 AND head_sha = $3"
                ))
                .bind(request.repository.id.0)
                .bind(request.number.get())
                .bind(request.head.sha.as_str())
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| failed(error, "read the existing review"))?;
                (existing, false)
            }
        };
        tx.commit()
            .await
            .map_err(|error| failed(error, "commit opening a review"))?;
        Ok(Opened {
            review: convert::review(&row)?,
            created,
        })
    }

    async fn start_round(
        &self,
        start: &StartRound,
        now: OffsetDateTime,
    ) -> Result<(), ReviewError> {
        let mut tx = self.begin("begin starting a round").await?;
        let updated = sqlx::query(
            "UPDATE reviews SET status = 'running', merge_base_sha = $2 \
             WHERE id = $1 AND status = 'queued'",
        )
        .bind(start.review.0)
        .bind(start.merge_base.as_str())
        .execute(&mut *tx)
        .await
        .map_err(|error| failed(error, "mark a review running"))?;
        one_row(updated.rows_affected())?;
        let round: i64 = sqlx::query_scalar(
            "INSERT INTO review_rounds (review_id, number, snapshot_path, started_at) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(start.review.0)
        .bind(FIRST_ROUND)
        .bind(&start.snapshot_path)
        .bind(now)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| failed(error, "insert a round"))?;
        insert_execution(&mut tx, round, &start.first, now).await?;
        tx.commit()
            .await
            .map_err(|error| failed(error, "commit starting a round"))
    }

    async fn conclude(
        &self,
        review: ReviewId,
        reason: InconclusiveReason,
        now: OffsetDateTime,
    ) -> Result<(), ReviewError> {
        let mut tx = self.begin("begin concluding a review").await?;
        conclude_review(&mut tx, review.0, reason, now).await?;
        tx.commit()
            .await
            .map_err(|error| failed(error, "commit concluding a review"))
    }

    async fn complete(
        &self,
        completion: &Completion,
        now: OffsetDateTime,
    ) -> Result<(), ReviewError> {
        let mut tx = self.begin("begin completing a review").await?;
        let updated = sqlx::query(
            "UPDATE agent_executions SET state = 'succeeded', model = $2, \
                input_tokens = $3, output_tokens = $4, cache_creation_input_tokens = $5, \
                cache_read_input_tokens = $6, cost_usd = $7, duration_ms = $8, turns = $9, \
                invalid_findings = $10, finished_at = $11 \
             WHERE id = $1 AND state = 'running'",
        )
        .bind(completion.execution.0)
        .bind(completion.model.as_deref())
        .bind(number(completion.usage.input_tokens, "input tokens")?)
        .bind(number(completion.usage.output_tokens, "output tokens")?)
        .bind(number(
            completion.usage.cache_creation_input_tokens,
            "cache creation tokens",
        )?)
        .bind(number(
            completion.usage.cache_read_input_tokens,
            "cache read tokens",
        )?)
        .bind(completion.cost_usd)
        .bind(
            completion
                .duration_ms
                .map(|ms| number(ms, "duration"))
                .transpose()?,
        )
        .bind(
            completion
                .turns
                .map(|turns| count(turns, "turns"))
                .transpose()?,
        )
        .bind(count(completion.invalid_findings, "invalid findings")?)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|error| failed(error, "mark an execution succeeded"))?;
        one_row(updated.rows_affected())?;
        for (position, finding) in completion.findings.iter().enumerate() {
            sqlx::query(
                "INSERT INTO findings (round_id, position, file, line, end_line, severity, \
                    title, explanation, evidence, suggestion) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            )
            .bind(completion.round.0)
            .bind(count(
                u32::try_from(position).unwrap_or(u32::MAX),
                "position",
            )?)
            .bind(&finding.file)
            .bind(count(finding.line, "line")?)
            .bind(
                finding
                    .end_line
                    .map(|line| count(line, "end line"))
                    .transpose()?,
            )
            .bind(finding.severity.as_str())
            .bind(&finding.title)
            .bind(&finding.explanation)
            .bind(&finding.evidence)
            .bind(finding.suggestion.as_deref())
            .execute(&mut *tx)
            .await
            .map_err(|error| failed(error, "insert a finding"))?;
        }
        let round = sqlx::query(
            "UPDATE review_rounds SET concluded_at = $2, summary = $3, retry_at = NULL \
             WHERE id = $1 AND concluded_at IS NULL",
        )
        .bind(completion.round.0)
        .bind(now)
        .bind(&completion.summary)
        .execute(&mut *tx)
        .await
        .map_err(|error| failed(error, "conclude a round"))?;
        one_row(round.rows_affected())?;
        let review = sqlx::query(
            "UPDATE reviews SET status = 'completed', completed_at = $2 \
             WHERE id = $1 AND status = 'running'",
        )
        .bind(completion.review.0)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|error| failed(error, "complete a review"))?;
        one_row(review.rows_affected())?;
        tx.commit()
            .await
            .map_err(|error| failed(error, "commit completing a review"))
    }

    async fn fail_execution(
        &self,
        failed_execution: &FailedExecution,
        now: OffsetDateTime,
    ) -> Result<(), ReviewError> {
        let mut tx = self.begin("begin failing an execution").await?;
        let updated = sqlx::query(
            "UPDATE agent_executions SET state = 'failed', failure_reason = $2, \
                failure_detail = $3, finished_at = $4 \
             WHERE id = $1 AND state = 'running'",
        )
        .bind(failed_execution.execution.0)
        .bind(failed_execution.failure.as_str())
        .bind(failed_execution.detail.as_deref())
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|error| failed(error, "mark an execution failed"))?;
        one_row(updated.rows_affected())?;
        match failed_execution.verdict {
            Verdict::RetryAt(at) => {
                let round = sqlx::query(
                    "UPDATE review_rounds SET retry_at = $2 \
                     WHERE id = $1 AND concluded_at IS NULL",
                )
                .bind(failed_execution.round.0)
                .bind(at)
                .execute(&mut *tx)
                .await
                .map_err(|error| failed(error, "schedule a retry"))?;
                one_row(round.rows_affected())?;
            }
            Verdict::Conclude(reason) => {
                conclude_review(&mut tx, failed_execution.review.0, reason, now).await?;
            }
        }
        tx.commit()
            .await
            .map_err(|error| failed(error, "commit failing an execution"))
    }

    async fn start_attempt(
        &self,
        round: RoundId,
        execution: &NewExecution,
        now: OffsetDateTime,
    ) -> Result<(), ReviewError> {
        let mut tx = self.begin("begin starting an attempt").await?;
        let updated = sqlx::query(
            "UPDATE review_rounds SET retry_at = NULL \
             WHERE id = $1 AND retry_at IS NOT NULL AND concluded_at IS NULL",
        )
        .bind(round.0)
        .execute(&mut *tx)
        .await
        .map_err(|error| failed(error, "clear a retry"))?;
        one_row(updated.rows_affected())?;
        insert_execution(&mut tx, round.0, execution, now).await?;
        tx.commit()
            .await
            .map_err(|error| failed(error, "commit starting an attempt"))
    }

    async fn running_executions(&self, limit: u32) -> Result<Vec<RunningExecution>, ReviewError> {
        let rows = sqlx::query(
            "SELECT e.id, e.round_id, r.review_id, e.attempt, e.task_id, r.snapshot_path \
             FROM agent_executions e JOIN review_rounds r ON r.id = e.round_id \
             WHERE e.state = 'running' ORDER BY e.id LIMIT $1",
        )
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(|error| failed(error, "list running executions"))?;
        rows.iter().map(convert::running).collect()
    }

    async fn due_retries(
        &self,
        now: OffsetDateTime,
        limit: u32,
    ) -> Result<Vec<DueRetry>, ReviewError> {
        let rows = sqlx::query(
            "SELECT r.id, r.review_id, r.snapshot_path, \
                (SELECT COALESCE(MAX(e.attempt), 0) + 1 FROM agent_executions e \
                 WHERE e.round_id = r.id)::bigint AS next_attempt \
             FROM review_rounds r \
             WHERE r.retry_at IS NOT NULL AND r.retry_at <= $1 AND r.concluded_at IS NULL \
             ORDER BY r.retry_at, r.id LIMIT $2",
        )
        .bind(now)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(|error| failed(error, "list due retries"))?;
        rows.iter().map(convert::due_retry).collect()
    }

    async fn snapshots_to_remove(&self, limit: u32) -> Result<Vec<SnapshotCleanup>, ReviewError> {
        let rows = sqlx::query(
            "SELECT r.id, v.owner, v.name, v.base_sha, v.head_sha \
             FROM review_rounds r JOIN reviews v ON v.id = r.review_id \
             WHERE r.concluded_at IS NOT NULL AND NOT r.snapshot_removed \
             ORDER BY r.id LIMIT $1",
        )
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(|error| failed(error, "list snapshots to remove"))?;
        rows.iter().map(convert::cleanup).collect()
    }

    async fn snapshot_removed(&self, round: RoundId) -> Result<(), ReviewError> {
        let updated = sqlx::query("UPDATE review_rounds SET snapshot_removed = true WHERE id = $1")
            .bind(round.0)
            .execute(&self.pool)
            .await
            .map_err(|error| failed(error, "record a snapshot removal"))?;
        one_row(updated.rows_affected())
    }

    async fn stuck_queued(
        &self,
        created_before: OffsetDateTime,
        limit: u32,
    ) -> Result<Vec<StuckReview>, ReviewError> {
        let rows = sqlx::query(
            "SELECT id, repository_id, pull_number, head_sha FROM reviews \
             WHERE status = 'queued' AND created_at < $1 \
             ORDER BY created_at, id LIMIT $2",
        )
        .bind(created_before)
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await
        .map_err(|error| failed(error, "list stuck reviews"))?;
        rows.iter().map(convert::stuck).collect()
    }
}

impl ReviewStore for PgReviewStore {
    async fn get(&self, id: ReviewId) -> Result<Option<ReviewDetail>, ReviewError> {
        let row = sqlx::query(concat!(
            "SELECT ",
            review_columns!(),
            " FROM reviews WHERE id = $1"
        ))
        .bind(id.0)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| failed(error, "read a review"))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let review = convert::review(&row)?;
        let round_rows = sqlx::query(
            "SELECT id, number, started_at, concluded_at, summary FROM review_rounds \
             WHERE review_id = $1 ORDER BY number",
        )
        .bind(id.0)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| failed(error, "read rounds"))?;
        let mut rounds = Vec::with_capacity(round_rows.len());
        for round in &round_rows {
            let round_id: i64 = round
                .try_get("id")
                .map_err(|error| failed(error, "read a round"))?;
            let executions = sqlx::query(
                "SELECT id, attempt, task_id, prompt_id, model, state, failure_reason, \
                    failure_detail, input_tokens, output_tokens, cache_creation_input_tokens, \
                    cache_read_input_tokens, cost_usd, duration_ms, turns, invalid_findings, \
                    started_at, finished_at \
                 FROM agent_executions WHERE round_id = $1 ORDER BY attempt",
            )
            .bind(round_id)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| failed(error, "read executions"))?;
            let findings = sqlx::query(
                "SELECT file, line, end_line, severity, title, explanation, evidence, suggestion \
                 FROM findings WHERE round_id = $1 ORDER BY position",
            )
            .bind(round_id)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| failed(error, "read findings"))?;
            rounds.push(ReviewRound {
                findings: findings
                    .iter()
                    .map(convert::finding)
                    .collect::<Result<_, _>>()?,
                executions: executions
                    .iter()
                    .map(convert::execution)
                    .collect::<Result<_, _>>()?,
                ..convert::round(round)?
            });
        }
        Ok(Some(ReviewDetail { review, rounds }))
    }

    async fn list(&self, query: &ReviewQuery) -> Result<Vec<ReviewSummary>, ReviewError> {
        let (owner, name) = match &query.repository {
            Some((owner, name)) => (Some(owner.as_str()), Some(name.as_str())),
            None => (None, None),
        };
        let rows = sqlx::query(concat!(
            "SELECT ",
            review_columns!(),
            ", (SELECT count(*) FROM findings f JOIN review_rounds r ON r.id = f.round_id \
                 WHERE r.review_id = reviews.id) AS finding_count \
             FROM reviews \
             WHERE ($1::text IS NULL OR (lower(owner) = lower($1) AND lower(name) = lower($2))) \
               AND ($3::bigint IS NULL OR pull_number = $3) \
               AND ($4::bigint IS NULL OR id < $4) \
             ORDER BY id DESC LIMIT $5"
        ))
        .bind(owner)
        .bind(name)
        .bind(query.number.map(|number| number.get()))
        .bind(query.before.map(|id| id.0))
        .bind(i64::from(query.limit.clamp(1, ReviewQuery::MAX_LIMIT + 1)))
        .fetch_all(&self.pool)
        .await
        .map_err(|error| failed(error, "list reviews"))?;
        rows.iter().map(convert::summary).collect()
    }

    async fn for_heads(&self, heads: &[ReviewHead]) -> Result<Vec<ReviewSummary>, ReviewError> {
        if heads.is_empty() {
            return Ok(Vec::new());
        }
        let repositories: Vec<i64> = heads.iter().map(|head| head.repository.0).collect();
        let numbers: Vec<i64> = heads.iter().map(|head| head.number.get()).collect();
        let shas: Vec<&str> = heads.iter().map(|head| head.head.as_str()).collect();
        let rows = sqlx::query(concat!(
            "SELECT ",
            review_columns!(),
            ", (SELECT count(*) FROM findings f JOIN review_rounds r ON r.id = f.round_id \
                 WHERE r.review_id = reviews.id) AS finding_count \
             FROM reviews \
             WHERE (repository_id, pull_number, head_sha) IN \
                (SELECT * FROM unnest($1::bigint[], $2::bigint[], $3::text[]))"
        ))
        .bind(&repositories)
        .bind(&numbers)
        .bind(&shas)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| failed(error, "read reviews by head"))?;
        rows.iter().map(convert::summary).collect()
    }
}
