use reviews::domain::{
    AgentExecution, ExecutionState, Finding, Review, ReviewDetail, ReviewSummary,
};
use serde::Serialize;
use time::OffsetDateTime;

#[derive(Serialize)]
pub struct ReviewList {
    items: Vec<ReviewItem>,
    next_before: Option<i64>,
}

impl ReviewList {
    pub fn page(mut found: Vec<ReviewSummary>, limit: usize) -> Self {
        let more = found.len() > limit;
        found.truncate(limit);
        let next_before = more
            .then(|| found.last().map(|last| last.review.id.0))
            .flatten();
        Self {
            items: found.iter().map(ReviewItem::from).collect(),
            next_before,
        }
    }
}

#[derive(Serialize)]
struct ReviewItem {
    id: i64,
    repository: String,
    pull_number: i64,
    base_sha: String,
    head_sha: String,
    status: &'static str,
    inconclusive_reason: Option<&'static str>,
    shadow: bool,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    completed_at: Option<OffsetDateTime>,
    finding_count: u32,
}

fn item(review: &Review, finding_count: u32) -> ReviewItem {
    ReviewItem {
        id: review.id.0,
        repository: format!(
            "{}/{}",
            review.repository.owner.as_str(),
            review.repository.name.as_str()
        ),
        pull_number: review.number.get(),
        base_sha: review.base.sha.to_string(),
        head_sha: review.head.sha.to_string(),
        status: review.status.name(),
        inconclusive_reason: review.status.reason().map(|reason| reason.as_str()),
        shadow: review.shadow,
        created_at: review.created_at,
        completed_at: review.completed_at,
        finding_count,
    }
}

impl From<&ReviewSummary> for ReviewItem {
    fn from(summary: &ReviewSummary) -> Self {
        item(&summary.review, summary.finding_count)
    }
}

#[derive(Serialize)]
pub struct ReviewResponse {
    #[serde(flatten)]
    review: ReviewItem,
    merge_base: Option<String>,
    rounds: Vec<RoundResponse>,
    findings: Vec<FindingResponse>,
}

#[derive(Serialize)]
struct RoundResponse {
    number: u32,
    summary: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    started_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    concluded_at: Option<OffsetDateTime>,
    executions: Vec<ExecutionResponse>,
}

#[derive(Serialize)]
struct FindingResponse {
    round: u32,
    file: String,
    line: u32,
    end_line: Option<u32>,
    severity: &'static str,
    title: String,
    explanation: String,
    evidence: String,
    suggestion: Option<String>,
}

#[derive(Serialize)]
struct UsageResponse {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
}

#[derive(Serialize)]
struct ExecutionResponse {
    attempt: u32,
    prompt_id: String,
    model: Option<String>,
    state: &'static str,
    failure_reason: Option<&'static str>,
    usage: UsageResponse,
    cost_usd: Option<f64>,
    duration_ms: Option<u64>,
    turns: Option<u32>,
    invalid_findings: u32,
    #[serde(with = "time::serde::rfc3339")]
    started_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    finished_at: Option<OffsetDateTime>,
}

impl From<&AgentExecution> for ExecutionResponse {
    fn from(execution: &AgentExecution) -> Self {
        let (state, failure_reason) = match execution.state {
            ExecutionState::Running => ("running", None),
            ExecutionState::Succeeded => ("succeeded", None),
            ExecutionState::Failed(failure) => ("failed", Some(failure.as_str())),
        };
        Self {
            attempt: execution.attempt,
            prompt_id: execution.prompt_id.clone(),
            model: execution.model.clone(),
            state,
            failure_reason,
            usage: UsageResponse {
                input_tokens: execution.usage.input_tokens,
                output_tokens: execution.usage.output_tokens,
                cache_creation_input_tokens: execution.usage.cache_creation_input_tokens,
                cache_read_input_tokens: execution.usage.cache_read_input_tokens,
            },
            cost_usd: execution.cost_usd,
            duration_ms: execution.duration_ms,
            turns: execution.turns,
            invalid_findings: execution.invalid_findings,
            started_at: execution.started_at,
            finished_at: execution.finished_at,
        }
    }
}

fn finding(round: u32, finding: &Finding) -> FindingResponse {
    FindingResponse {
        round,
        file: finding.file.clone(),
        line: finding.line,
        end_line: finding.end_line,
        severity: finding.severity.as_str(),
        title: finding.title.clone(),
        explanation: finding.explanation.clone(),
        evidence: finding.evidence.clone(),
        suggestion: finding.suggestion.clone(),
    }
}

impl From<&ReviewDetail> for ReviewResponse {
    fn from(detail: &ReviewDetail) -> Self {
        let findings: Vec<FindingResponse> = detail
            .rounds
            .iter()
            .flat_map(|round| {
                round
                    .findings
                    .iter()
                    .map(|found| finding(round.number, found))
            })
            .collect();
        Self {
            review: item(
                &detail.review,
                u32::try_from(findings.len()).unwrap_or(u32::MAX),
            ),
            merge_base: detail.review.merge_base.as_ref().map(ToString::to_string),
            rounds: detail
                .rounds
                .iter()
                .map(|round| RoundResponse {
                    number: round.number,
                    summary: round.summary.clone(),
                    started_at: round.started_at,
                    concluded_at: round.concluded_at,
                    executions: round.executions.iter().map(Into::into).collect(),
                })
                .collect(),
            findings,
        }
    }
}
