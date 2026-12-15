use reviews::domain::ReviewError;

pub(crate) fn failed(error: sqlx::Error, action: &'static str) -> ReviewError {
    ReviewError::Unexpected(anyhow::Error::new(error).context(action))
}

pub(crate) fn count(value: u32, what: &'static str) -> Result<i32, ReviewError> {
    i32::try_from(value)
        .map_err(|_| ReviewError::Unexpected(anyhow::anyhow!("{what} does not fit the column")))
}

pub(crate) fn number(value: u64, what: &'static str) -> Result<i64, ReviewError> {
    i64::try_from(value)
        .map_err(|_| ReviewError::Unexpected(anyhow::anyhow!("{what} does not fit the column")))
}

pub(crate) mod convert {
    use reviews::domain::Owner;
    use reviews::domain::{
        AgentExecution, AgentFailure, Branch, ExecutionId, ExecutionState, Finding,
        InconclusiveReason, PullNumber, RepoName, RepositoryId, RepositoryRef, Review, ReviewError,
        ReviewId, ReviewRound, ReviewStatus, ReviewSummary, RoundId, Severity, Sha, SnapshotSpec,
        TaskRef, Usage,
    };
    use reviews::ports::{DueRetry, RunningExecution, SnapshotCleanup, StuckReview};
    use sqlx::Row;
    use sqlx::postgres::PgRow;
    use time::OffsetDateTime;

    use super::failed;

    fn stored(what: &'static str) -> ReviewError {
        ReviewError::Unexpected(anyhow::anyhow!("the stored {what} is not valid"))
    }

    fn get<'r, T>(row: &'r PgRow, column: &'static str) -> Result<T, ReviewError>
    where
        T: sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
    {
        row.try_get(column)
            .map_err(|error| failed(error, "read a column"))
    }

    fn unsigned<T: TryFrom<i64>>(row: &PgRow, column: &'static str) -> Result<T, ReviewError> {
        T::try_from(get::<i64>(row, column)?).map_err(|_| stored(column))
    }

    fn small(row: &PgRow, column: &'static str) -> Result<u32, ReviewError> {
        u32::try_from(get::<i32>(row, column)?).map_err(|_| stored(column))
    }

    fn sha(row: &PgRow, column: &'static str) -> Result<Sha, ReviewError> {
        Sha::parse(&get::<String>(row, column)?).map_err(|_| stored(column))
    }

    fn status(row: &PgRow) -> Result<ReviewStatus, ReviewError> {
        let name: String = get(row, "status")?;
        let reason: Option<String> = get(row, "inconclusive_reason")?;
        match (name.as_str(), reason) {
            ("queued", None) => Ok(ReviewStatus::Queued),
            ("running", None) => Ok(ReviewStatus::Running),
            ("completed", None) => Ok(ReviewStatus::Completed),
            ("inconclusive", Some(reason)) => InconclusiveReason::parse(&reason)
                .map(ReviewStatus::Inconclusive)
                .ok_or_else(|| stored("inconclusive reason")),
            _ => Err(stored("review status")),
        }
    }

    pub(crate) fn review(row: &PgRow) -> Result<Review, ReviewError> {
        let repository = RepositoryRef::parse(
            get(row, "repository_id")?,
            &get::<String>(row, "owner")?,
            &get::<String>(row, "name")?,
        )
        .map_err(|_| stored("repository"))?;
        let branch = |prefix: &str, name: &'static str, sha: &'static str| {
            Branch::new(&get::<String>(row, name)?, &get::<String>(row, sha)?).map_err(|_| {
                stored(if prefix == "base" {
                    "base branch"
                } else {
                    "head branch"
                })
            })
        };
        let merge_base: Option<String> = get(row, "merge_base_sha")?;
        Ok(Review {
            id: ReviewId(get(row, "id")?),
            repository,
            number: PullNumber::new(get(row, "pull_number")?).map_err(|_| stored("pull number"))?,
            base: branch("base", "base_ref", "base_sha")?,
            head: branch("head", "head_ref", "head_sha")?,
            merge_base: merge_base
                .map(|value| Sha::parse(&value).map_err(|_| stored("merge base")))
                .transpose()?,
            status: status(row)?,
            shadow: get(row, "shadow")?,
            created_at: get(row, "created_at")?,
            completed_at: get(row, "completed_at")?,
        })
    }

    pub(crate) fn summary(row: &PgRow) -> Result<ReviewSummary, ReviewError> {
        Ok(ReviewSummary {
            review: review(row)?,
            finding_count: unsigned(row, "finding_count")?,
        })
    }

    pub(crate) fn running(row: &PgRow) -> Result<RunningExecution, ReviewError> {
        Ok(RunningExecution {
            execution: ExecutionId(get(row, "id")?),
            round: RoundId(get(row, "round_id")?),
            review: ReviewId(get(row, "review_id")?),
            attempt: small(row, "attempt")?,
            task: TaskRef(get(row, "task_id")?),
            snapshot_path: get(row, "snapshot_path")?,
        })
    }

    pub(crate) fn stuck(row: &PgRow) -> Result<StuckReview, ReviewError> {
        Ok(StuckReview {
            review: ReviewId(get(row, "id")?),
            repository: RepositoryId(get(row, "repository_id")?),
            number: PullNumber::new(get(row, "pull_number")?).map_err(|_| stored("pull number"))?,
            head: sha(row, "head_sha")?,
        })
    }

    pub(crate) fn due_retry(row: &PgRow) -> Result<DueRetry, ReviewError> {
        Ok(DueRetry {
            round: RoundId(get(row, "id")?),
            review: ReviewId(get(row, "review_id")?),
            next_attempt: unsigned(row, "next_attempt")?,
            snapshot_path: get(row, "snapshot_path")?,
        })
    }

    pub(crate) fn cleanup(row: &PgRow) -> Result<SnapshotCleanup, ReviewError> {
        Ok(SnapshotCleanup {
            round: RoundId(get(row, "id")?),
            spec: SnapshotSpec {
                owner: Owner::parse(&get::<String>(row, "owner")?).map_err(|_| stored("owner"))?,
                name: RepoName::parse(&get::<String>(row, "name")?).map_err(|_| stored("name"))?,
                base: sha(row, "base_sha")?,
                head: sha(row, "head_sha")?,
            },
        })
    }

    pub(crate) fn round(row: &PgRow) -> Result<ReviewRound, ReviewError> {
        Ok(ReviewRound {
            id: RoundId(get(row, "id")?),
            number: small(row, "number")?,
            started_at: get::<OffsetDateTime>(row, "started_at")?,
            concluded_at: get(row, "concluded_at")?,
            summary: get(row, "summary")?,
            findings: Vec::new(),
            executions: Vec::new(),
        })
    }

    pub(crate) fn execution(row: &PgRow) -> Result<AgentExecution, ReviewError> {
        let state = match (
            get::<String>(row, "state")?.as_str(),
            get::<Option<String>>(row, "failure_reason")?,
        ) {
            ("running", None) => ExecutionState::Running,
            ("succeeded", None) => ExecutionState::Succeeded,
            ("failed", Some(reason)) => ExecutionState::Failed(
                AgentFailure::parse(&reason).ok_or_else(|| stored("failure reason"))?,
            ),
            _ => return Err(stored("execution state")),
        };
        Ok(AgentExecution {
            id: ExecutionId(get(row, "id")?),
            attempt: small(row, "attempt")?,
            task: TaskRef(get(row, "task_id")?),
            prompt_id: get(row, "prompt_id")?,
            model: get(row, "model")?,
            state,
            failure_detail: get(row, "failure_detail")?,
            usage: Usage {
                input_tokens: unsigned(row, "input_tokens")?,
                output_tokens: unsigned(row, "output_tokens")?,
                cache_creation_input_tokens: unsigned(row, "cache_creation_input_tokens")?,
                cache_read_input_tokens: unsigned(row, "cache_read_input_tokens")?,
            },
            cost_usd: get(row, "cost_usd")?,
            duration_ms: get::<Option<i64>>(row, "duration_ms")?
                .map(|ms| u64::try_from(ms).map_err(|_| stored("duration")))
                .transpose()?,
            turns: get::<Option<i32>>(row, "turns")?
                .map(|turns| u32::try_from(turns).map_err(|_| stored("turns")))
                .transpose()?,
            invalid_findings: small(row, "invalid_findings")?,
            started_at: get(row, "started_at")?,
            finished_at: get(row, "finished_at")?,
        })
    }

    pub(crate) fn finding(row: &PgRow) -> Result<Finding, ReviewError> {
        Ok(Finding {
            file: get(row, "file")?,
            line: small(row, "line")?,
            end_line: get::<Option<i32>>(row, "end_line")?
                .map(|line| u32::try_from(line).map_err(|_| stored("end line")))
                .transpose()?,
            severity: Severity::parse(&get::<String>(row, "severity")?)
                .ok_or_else(|| stored("severity"))?,
            title: get(row, "title")?,
            explanation: get(row, "explanation")?,
            evidence: get(row, "evidence")?,
            suggestion: get(row, "suggestion")?,
        })
    }
}
