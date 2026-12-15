use crate::domain::{AgentFailure, AgentProvider, InconclusiveReason, ReviewError};
use crate::ports::{
    AgentError, AgentJob, AgentReport, AgentTasks, Clock, Completion, DueRetry, FailedExecution,
    NewExecution, OutputParser, ReviewJobs, ReviewWriter, RunningExecution, SnapshotCleanup,
    SnapshotReader, SnapshotWorkspace, TaskStatus, Verdict,
};
use crate::settings::ReviewSettings;
use crate::validate::validate;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickReport {
    pub completed: u32,
    pub failed: u32,
    pub retries_started: u32,
    pub snapshots_removed: u32,
    pub stuck_concluded: u32,
    pub errors: u32,
}

pub struct Collaborators<W, A, R, P, S, J> {
    pub writer: W,
    pub agents: A,
    pub reader: R,
    pub parser: P,
    pub snapshots: S,
    pub jobs: J,
}

pub struct ReviewReconciler<W, A, R, P, S, J, K> {
    writer: W,
    agents: A,
    reader: R,
    parser: P,
    snapshots: S,
    jobs: J,
    clock: K,
    settings: ReviewSettings,
}

impl<W, A, R, P, S, J, K> ReviewReconciler<W, A, R, P, S, J, K>
where
    W: ReviewWriter,
    A: AgentTasks,
    R: SnapshotReader,
    P: OutputParser,
    S: SnapshotWorkspace,
    J: ReviewJobs,
    K: Clock,
{
    pub fn new(
        collaborators: Collaborators<W, A, R, P, S, J>,
        clock: K,
        settings: ReviewSettings,
    ) -> Self {
        let Collaborators {
            writer,
            agents,
            reader,
            parser,
            snapshots,
            jobs,
        } = collaborators;
        Self {
            writer,
            agents,
            reader,
            parser,
            snapshots,
            jobs,
            clock,
            settings,
        }
    }

    pub async fn tick(&self) -> TickReport {
        let mut report = TickReport::default();
        self.settle_running(&mut report).await;
        self.start_due_retries(&mut report).await;
        self.remove_snapshots(&mut report).await;
        self.conclude_stuck(&mut report).await;
        report
    }

    async fn settle_running(&self, report: &mut TickReport) {
        let running = match self.writer.running_executions(self.settings.batch).await {
            Ok(running) => running,
            Err(error) => return log_error(report, "listing running executions", &error),
        };
        for execution in running {
            let status = match self.agents.status(execution.task).await {
                Ok(status) => status,
                Err(error) => {
                    tracing::warn!(task = execution.task.0, %error, "reading an agent task failed");
                    report.errors += 1;
                    continue;
                }
            };
            let settled = match status {
                TaskStatus::Pending => continue,
                TaskStatus::Succeeded { output, provider } => {
                    self.finish(&execution, provider, &output).await
                }
                TaskStatus::Failed { failure, message } => {
                    self.fail(&execution, failure, Some(message)).await
                }
                TaskStatus::Missing => {
                    self.fail(
                        &execution,
                        AgentFailure::Crashed,
                        Some("the agent task disappeared".to_owned()),
                    )
                    .await
                }
            };
            match settled {
                Ok(Settled::Completed) => report.completed += 1,
                Ok(Settled::Failed) => report.failed += 1,
                Err(ReviewError::Stale) => {
                    tracing::debug!(review = execution.review.0, "execution was settled already");
                }
                Err(error) => log_error(report, "settling an execution", &error),
            }
        }
    }

    async fn finish(
        &self,
        execution: &RunningExecution,
        provider: AgentProvider,
        output: &str,
    ) -> Result<Settled, ReviewError> {
        let parsed = match self.parser.parse(provider, output) {
            Ok(parsed) => parsed,
            Err(error) => {
                return self
                    .fail(
                        execution,
                        AgentFailure::InvalidOutput,
                        Some(error.to_string()),
                    )
                    .await;
            }
        };
        let cited = parsed.output.cited_files();
        let material = match self.reader.load(&execution.snapshot_path, &cited).await {
            Ok(material) => material,
            Err(error) => {
                let failed = FailedExecution {
                    review: execution.review,
                    round: execution.round,
                    execution: execution.execution,
                    failure: AgentFailure::InvalidOutput,
                    detail: Some(error.to_string()),
                    verdict: Verdict::Conclude(InconclusiveReason::Internal),
                };
                tracing::warn!(review = execution.review.0, %error, "the snapshot cannot be read");
                self.writer
                    .fail_execution(&failed, self.clock.now())
                    .await?;
                return Ok(Settled::Failed);
            }
        };
        let validated = validate(&parsed.output, &material, &self.settings.caps);
        for (index, rejection) in &validated.rejected {
            tracing::debug!(review = execution.review.0, index, %rejection, "finding dropped");
        }
        let AgentReport {
            output,
            usage,
            cost_usd,
            duration_ms,
            turns,
            model,
        } = parsed;
        let completion = Completion {
            review: execution.review,
            round: execution.round,
            execution: execution.execution,
            summary: output.summary.clone(),
            invalid_findings: validated.invalid_count(),
            findings: validated.accepted,
            model,
            usage,
            cost_usd,
            duration_ms,
            turns,
        };
        self.writer.complete(&completion, self.clock.now()).await?;
        Ok(Settled::Completed)
    }

    async fn fail(
        &self,
        execution: &RunningExecution,
        failure: AgentFailure,
        detail: Option<String>,
    ) -> Result<Settled, ReviewError> {
        let now = self.clock.now();
        let verdict =
            if failure.is_retryable() && execution.attempt < self.settings.max_attempts.get() {
                Verdict::RetryAt(now + self.settings.retry_delay(execution.attempt))
            } else {
                Verdict::Conclude(InconclusiveReason::Agent(failure))
            };
        let failed = FailedExecution {
            review: execution.review,
            round: execution.round,
            execution: execution.execution,
            failure,
            detail: detail.map(|text| text.chars().take(500).collect()),
            verdict,
        };
        self.writer.fail_execution(&failed, now).await?;
        Ok(Settled::Failed)
    }

    async fn start_due_retries(&self, report: &mut TickReport) {
        let due = match self
            .writer
            .due_retries(self.clock.now(), self.settings.batch)
            .await
        {
            Ok(due) => due,
            Err(error) => return log_error(report, "listing due retries", &error),
        };
        for retry in due {
            match self.start_retry(&retry).await {
                Ok(()) => report.retries_started += 1,
                Err(ReviewError::Stale) => {}
                Err(error) => log_error(report, "starting a retry", &error),
            }
        }
    }

    async fn start_retry(&self, retry: &DueRetry) -> Result<(), ReviewError> {
        let now = self.clock.now();
        let job = AgentJob {
            key: ReviewSettings::job_key(retry.review, retry.next_attempt),
            snapshot_path: retry.snapshot_path.clone(),
            prompt_id: self.settings.prompt_id.clone(),
            provider: self.settings.provider,
            deadline: now + self.settings.agent_deadline,
        };
        let task = self
            .agents
            .submit(&job)
            .await
            .map_err(|error| match error {
                AgentError::DeadlinePassed => ReviewError::Unexpected(anyhow::anyhow!(
                    "the agent deadline had already passed"
                )),
                AgentError::Unexpected(source) => ReviewError::Unexpected(source),
            })?;
        let execution = NewExecution {
            attempt: retry.next_attempt,
            task,
            prompt_id: self.settings.prompt_id.clone(),
        };
        self.writer
            .start_attempt(retry.round, &execution, now)
            .await
    }

    async fn conclude_stuck(&self, report: &mut TickReport) {
        let now = self.clock.now();
        let stuck = match self
            .writer
            .stuck_queued(now - self.settings.stuck_after, self.settings.batch)
            .await
        {
            Ok(stuck) => stuck,
            Err(error) => return log_error(report, "listing stuck reviews", &error),
        };
        for review in stuck {
            match self.jobs.is_live(&review).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => {
                    log_error(report, "checking the review job", &error);
                    continue;
                }
            }
            match self
                .writer
                .conclude(review.review, InconclusiveReason::Internal, now)
                .await
            {
                Ok(()) => {
                    tracing::warn!(review = review.review.0, "a stuck review was concluded");
                    report.stuck_concluded += 1;
                }
                Err(ReviewError::Stale) => {}
                Err(error) => log_error(report, "concluding a stuck review", &error),
            }
        }
    }

    async fn remove_snapshots(&self, report: &mut TickReport) {
        let cleanups = match self.writer.snapshots_to_remove(self.settings.batch).await {
            Ok(cleanups) => cleanups,
            Err(error) => return log_error(report, "listing snapshots to remove", &error),
        };
        for SnapshotCleanup { round, spec } in cleanups {
            if let Err(error) = self.snapshots.remove(&spec).await {
                tracing::warn!(%error, "removing a review snapshot failed");
                report.errors += 1;
                continue;
            }
            match self.writer.snapshot_removed(round).await {
                Ok(()) => report.snapshots_removed += 1,
                Err(error) => log_error(report, "recording a snapshot removal", &error),
            }
        }
    }
}

enum Settled {
    Completed,
    Failed,
}

fn log_error(report: &mut TickReport, action: &str, error: &ReviewError) {
    tracing::warn!(%error, "{action} failed");
    report.errors += 1;
}
