use reviews::domain::{
    Branch, ExecutionId, Finding, PullNumber, RepositoryRef, ReviewId, ReviewRequest, RoundId,
    Severity, TaskRef, Usage,
};
use reviews::ports::{Completion, NewExecution, ReviewWriter, StartRound};
use reviews_postgres::PgReviewStore;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};

pub fn t0() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::days(20_000)
}

pub fn sha(seed: char) -> String {
    seed.to_string().repeat(40)
}

pub fn request(number: i64, head: char) -> ReviewRequest {
    request_in(7, "octocat", "hello", number, head)
}

pub fn request_in(id: i64, owner: &str, name: &str, number: i64, head: char) -> ReviewRequest {
    ReviewRequest {
        repository: RepositoryRef::parse(id, owner, name).unwrap(),
        number: PullNumber::new(number).unwrap(),
        base: Branch::new("main", &sha('b')).unwrap(),
        head: Branch::new("feature", &sha(head)).unwrap(),
    }
}

pub fn execution(attempt: u32, task: i64) -> NewExecution {
    NewExecution {
        attempt,
        task: TaskRef(task),
        prompt_id: "review-finder-v1".to_owned(),
    }
}

pub fn finding(line: u32, title: &str) -> Finding {
    Finding {
        file: "src/lib.rs".to_owned(),
        line,
        end_line: Some(line + 1),
        severity: Severity::High,
        title: title.to_owned(),
        explanation: "because".to_owned(),
        evidence: "let x = 1;".to_owned(),
        suggestion: Some("do better".to_owned()),
    }
}

pub struct Started {
    pub review: ReviewId,
    pub round: RoundId,
    pub execution: ExecutionId,
}

pub async fn started(store: &PgReviewStore, request: &ReviewRequest) -> Started {
    let review = store.open(request, t0()).await.unwrap().review.id;
    store
        .start_round(
            &StartRound {
                review,
                merge_base: reviews::domain::Sha::parse(&sha('e')).unwrap(),
                snapshot_path: "/snapshots/one".to_owned(),
                first: execution(1, 11),
            },
            t0(),
        )
        .await
        .unwrap();
    let running = reviews::ports::ReviewWriter::running_executions(store, 100)
        .await
        .unwrap();
    let found = running.iter().find(|row| row.review == review).unwrap();
    Started {
        review,
        round: found.round,
        execution: found.execution,
    }
}

pub fn completion(started: &Started, findings: Vec<Finding>) -> Completion {
    Completion {
        review: started.review,
        round: started.round,
        execution: started.execution,
        summary: "adds things".to_owned(),
        findings,
        invalid_findings: 2,
        model: Some("claude-test".to_owned()),
        usage: Usage {
            input_tokens: 100,
            output_tokens: 50,
            cache_creation_input_tokens: 7,
            cache_read_input_tokens: 9,
        },
        cost_usd: Some(0.125),
        duration_ms: Some(4200),
        turns: Some(6),
    }
}

pub fn store(pool: &PgPool) -> PgReviewStore {
    PgReviewStore::new(pool.clone())
}
