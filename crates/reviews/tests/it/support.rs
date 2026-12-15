use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use reviews::domain::{
    AgentFailure, AgentProvider, Branch, ExecutionId, Finding, InconclusiveReason, Opened,
    PullNumber, RepositoryRef, Review, ReviewError, ReviewId, ReviewRequest, ReviewStatus, RoundId,
    Sha, SnapshotSpec, TaskRef, Usage,
};
use reviews::ports::{
    AgentError, AgentJob, AgentReport, AgentTasks, CacheFailure, Clock, CommitCache, Completion,
    DueRetry, FailedExecution, MaterialError, NewExecution, OutputError, OutputParser,
    PreparedSnapshot, ReviewJobs, ReviewWriter, RunningExecution, SnapshotCleanup, SnapshotFailure,
    SnapshotReader, SnapshotWorkspace, StartRound, StuckReview, TaskStatus, Verdict,
};
use reviews::reconcile::{Collaborators, ReviewReconciler};
use reviews::settings::ReviewSettings;
use reviews::start::ReviewStarter;
use reviews::validate::{ChangedPath, FinderOutput, Material, RawFinding};
use time::{Duration, OffsetDateTime};

pub const SNAPSHOT_PATH: &str = "/snapshots/octocat+hello+b+h";
pub const PROMPT: &str = "review-finder-v1";

pub fn sha(seed: char) -> String {
    seed.to_string().repeat(40)
}

pub fn request(number: i64, head: char) -> ReviewRequest {
    ReviewRequest {
        repository: RepositoryRef::parse(7, "octocat", "hello").unwrap(),
        number: PullNumber::new(number).unwrap(),
        base: Branch::new("main", &sha('b')).unwrap(),
        head: Branch::new("feature", &sha(head)).unwrap(),
    }
}

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Clone)]
pub struct TestClock(Arc<Mutex<OffsetDateTime>>);

impl TestClock {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(
            OffsetDateTime::UNIX_EPOCH + Duration::days(20_000),
        )))
    }

    pub fn advance(&self, by: Duration) {
        *guard(&self.0) += by;
    }

    pub fn current(&self) -> OffsetDateTime {
        *guard(&self.0)
    }
}

impl Clock for TestClock {
    fn now(&self) -> OffsetDateTime {
        self.current()
    }
}

#[derive(Debug, Clone)]
pub struct ReviewRow {
    pub id: ReviewId,
    pub request: ReviewRequest,
    pub status: ReviewStatus,
    pub merge_base: Option<Sha>,
    pub created_at: OffsetDateTime,
    pub completed_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone)]
pub struct RoundRow {
    pub id: RoundId,
    pub review: ReviewId,
    pub snapshot_path: String,
    pub retry_at: Option<OffsetDateTime>,
    pub concluded: bool,
    pub snapshot_removed: bool,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExecState {
    Running,
    Succeeded,
    Failed(AgentFailure),
}

#[derive(Debug, Clone)]
pub struct ExecRow {
    pub id: ExecutionId,
    pub round: RoundId,
    pub attempt: u32,
    pub task: TaskRef,
    pub prompt_id: String,
    pub state: ExecState,
    pub detail: Option<String>,
    pub invalid_findings: u32,
    pub model: Option<String>,
}

#[derive(Default)]
pub struct Rows {
    pub reviews: Vec<ReviewRow>,
    pub rounds: Vec<RoundRow>,
    pub executions: Vec<ExecRow>,
    pub findings: Vec<(ReviewId, Finding)>,
}

#[derive(Clone, Default)]
pub struct MemoryStore(pub Arc<Mutex<Rows>>);

impl MemoryStore {
    pub fn rows(&self) -> MutexGuard<'_, Rows> {
        guard(&self.0)
    }

    pub fn status_of(&self, number: i64, head: char) -> ReviewStatus {
        let wanted = sha(head);
        self.rows()
            .reviews
            .iter()
            .find(|row| {
                row.request.number.get() == number && row.request.head.sha.as_str() == wanted
            })
            .unwrap()
            .status
    }

    pub fn review_count(&self) -> usize {
        self.rows().reviews.len()
    }
}

impl ReviewWriter for MemoryStore {
    async fn open(
        &self,
        request: &ReviewRequest,
        now: OffsetDateTime,
    ) -> Result<Opened, ReviewError> {
        let mut rows = self.rows();
        let existing = rows.reviews.iter().find(|row| {
            row.request.repository.id == request.repository.id
                && row.request.number == request.number
                && row.request.head.sha == request.head.sha
        });
        let (row, created) = match existing {
            Some(row) => (row.clone(), false),
            None => {
                let row = ReviewRow {
                    id: ReviewId(i64::try_from(rows.reviews.len()).unwrap() + 1),
                    request: request.clone(),
                    status: ReviewStatus::Queued,
                    merge_base: None,
                    created_at: now,
                    completed_at: None,
                };
                rows.reviews.push(row.clone());
                (row, true)
            }
        };
        Ok(Opened {
            review: Review {
                id: row.id,
                repository: row.request.repository.clone(),
                number: row.request.number,
                base: row.request.base.clone(),
                head: row.request.head.clone(),
                merge_base: row.merge_base.clone(),
                status: row.status,
                shadow: true,
                created_at: row.created_at,
                completed_at: row.completed_at,
            },
            created,
        })
    }

    async fn start_round(
        &self,
        start: &StartRound,
        _now: OffsetDateTime,
    ) -> Result<(), ReviewError> {
        let mut rows = self.rows();
        let review = rows
            .reviews
            .iter_mut()
            .find(|row| row.id == start.review)
            .unwrap();
        if review.status != ReviewStatus::Queued {
            return Err(ReviewError::Stale);
        }
        review.status = ReviewStatus::Running;
        review.merge_base = Some(start.merge_base.clone());
        let round = RoundId(i64::try_from(rows.rounds.len()).unwrap() + 1);
        rows.rounds.push(RoundRow {
            id: round,
            review: start.review,
            snapshot_path: start.snapshot_path.clone(),
            retry_at: None,
            concluded: false,
            snapshot_removed: false,
            summary: None,
        });
        push_execution(&mut rows, round, &start.first);
        Ok(())
    }

    async fn conclude(
        &self,
        review: ReviewId,
        reason: InconclusiveReason,
        now: OffsetDateTime,
    ) -> Result<(), ReviewError> {
        let mut rows = self.rows();
        let row = rows
            .reviews
            .iter_mut()
            .find(|row| row.id == review)
            .unwrap();
        if row.status.is_final() {
            return Err(ReviewError::Stale);
        }
        row.status = ReviewStatus::Inconclusive(reason);
        row.completed_at = Some(now);
        Ok(())
    }

    async fn complete(
        &self,
        completion: &Completion,
        now: OffsetDateTime,
    ) -> Result<(), ReviewError> {
        let mut rows = self.rows();
        let execution = rows
            .executions
            .iter_mut()
            .find(|row| row.id == completion.execution)
            .unwrap();
        if execution.state != ExecState::Running {
            return Err(ReviewError::Stale);
        }
        execution.state = ExecState::Succeeded;
        execution.invalid_findings = completion.invalid_findings;
        execution.model.clone_from(&completion.model);
        let round = rows
            .rounds
            .iter_mut()
            .find(|row| row.id == completion.round)
            .unwrap();
        round.concluded = true;
        round.summary = Some(completion.summary.clone());
        let review = rows
            .reviews
            .iter_mut()
            .find(|row| row.id == completion.review)
            .unwrap();
        review.status = ReviewStatus::Completed;
        review.completed_at = Some(now);
        for finding in &completion.findings {
            rows.findings.push((completion.review, finding.clone()));
        }
        Ok(())
    }

    async fn fail_execution(
        &self,
        failed: &FailedExecution,
        now: OffsetDateTime,
    ) -> Result<(), ReviewError> {
        let mut rows = self.rows();
        let execution = rows
            .executions
            .iter_mut()
            .find(|row| row.id == failed.execution)
            .unwrap();
        if execution.state != ExecState::Running {
            return Err(ReviewError::Stale);
        }
        execution.state = ExecState::Failed(failed.failure);
        execution.detail.clone_from(&failed.detail);
        match failed.verdict {
            Verdict::RetryAt(at) => {
                let round = rows
                    .rounds
                    .iter_mut()
                    .find(|row| row.id == failed.round)
                    .unwrap();
                round.retry_at = Some(at);
            }
            Verdict::Conclude(reason) => {
                let round = rows
                    .rounds
                    .iter_mut()
                    .find(|row| row.id == failed.round)
                    .unwrap();
                round.concluded = true;
                let review = rows
                    .reviews
                    .iter_mut()
                    .find(|row| row.id == failed.review)
                    .unwrap();
                review.status = ReviewStatus::Inconclusive(reason);
                review.completed_at = Some(now);
            }
        }
        Ok(())
    }

    async fn start_attempt(
        &self,
        round: RoundId,
        execution: &NewExecution,
        _now: OffsetDateTime,
    ) -> Result<(), ReviewError> {
        let mut rows = self.rows();
        let row = rows.rounds.iter_mut().find(|row| row.id == round).unwrap();
        if row.retry_at.is_none() || row.concluded {
            return Err(ReviewError::Stale);
        }
        row.retry_at = None;
        push_execution(&mut rows, round, execution);
        Ok(())
    }

    async fn running_executions(&self, limit: u32) -> Result<Vec<RunningExecution>, ReviewError> {
        let rows = self.rows();
        Ok(rows
            .executions
            .iter()
            .filter(|row| row.state == ExecState::Running)
            .take(limit as usize)
            .map(|row| {
                let round = rows
                    .rounds
                    .iter()
                    .find(|round| round.id == row.round)
                    .unwrap();
                RunningExecution {
                    execution: row.id,
                    round: row.round,
                    review: round.review,
                    attempt: row.attempt,
                    task: row.task,
                    snapshot_path: round.snapshot_path.clone(),
                }
            })
            .collect())
    }

    async fn due_retries(
        &self,
        now: OffsetDateTime,
        limit: u32,
    ) -> Result<Vec<DueRetry>, ReviewError> {
        let rows = self.rows();
        Ok(rows
            .rounds
            .iter()
            .filter(|round| !round.concluded && round.retry_at.is_some_and(|at| at <= now))
            .take(limit as usize)
            .map(|round| DueRetry {
                round: round.id,
                review: round.review,
                next_attempt: u32::try_from(
                    rows.executions
                        .iter()
                        .filter(|e| e.round == round.id)
                        .count(),
                )
                .unwrap()
                    + 1,
                snapshot_path: round.snapshot_path.clone(),
            })
            .collect())
    }

    async fn snapshots_to_remove(&self, limit: u32) -> Result<Vec<SnapshotCleanup>, ReviewError> {
        let rows = self.rows();
        Ok(rows
            .rounds
            .iter()
            .filter(|round| round.concluded && !round.snapshot_removed)
            .take(limit as usize)
            .map(|round| {
                let review = rows
                    .reviews
                    .iter()
                    .find(|row| row.id == round.review)
                    .unwrap();
                SnapshotCleanup {
                    round: round.id,
                    spec: review.request.snapshot_spec(),
                }
            })
            .collect())
    }

    async fn snapshot_removed(&self, round: RoundId) -> Result<(), ReviewError> {
        let mut rows = self.rows();
        rows.rounds
            .iter_mut()
            .find(|row| row.id == round)
            .unwrap()
            .snapshot_removed = true;
        Ok(())
    }

    async fn stuck_queued(
        &self,
        created_before: OffsetDateTime,
        limit: u32,
    ) -> Result<Vec<StuckReview>, ReviewError> {
        Ok(self
            .rows()
            .reviews
            .iter()
            .filter(|row| row.status == ReviewStatus::Queued && row.created_at < created_before)
            .take(limit as usize)
            .map(|row| StuckReview {
                review: row.id,
                repository: row.request.repository.id,
                number: row.request.number,
                head: row.request.head.sha.clone(),
            })
            .collect())
    }
}

#[derive(Clone, Default)]
pub struct FakeJobs {
    pub live: Arc<Mutex<HashSet<ReviewId>>>,
    pub down: Arc<Mutex<bool>>,
}

impl FakeJobs {
    pub fn keep_alive(&self, review: ReviewId) {
        guard(&self.live).insert(review);
    }
}

impl ReviewJobs for FakeJobs {
    async fn is_live(&self, review: &StuckReview) -> Result<bool, ReviewError> {
        if *guard(&self.down) {
            return Err(ReviewError::Unexpected(anyhow::anyhow!("jobs unreachable")));
        }
        Ok(guard(&self.live).contains(&review.review))
    }
}

fn push_execution(rows: &mut Rows, round: RoundId, new: &NewExecution) {
    let id = ExecutionId(i64::try_from(rows.executions.len()).unwrap() + 1);
    rows.executions.push(ExecRow {
        id,
        round,
        attempt: new.attempt,
        task: new.task,
        prompt_id: new.prompt_id.clone(),
        state: ExecState::Running,
        detail: None,
        invalid_findings: 0,
        model: None,
    });
}

#[derive(Clone, Default)]
pub struct FakeCache {
    pub known: Arc<Mutex<HashSet<String>>>,
    pub syncs: Arc<Mutex<u32>>,
    pub gone: Arc<Mutex<bool>>,
    pub down: Arc<Mutex<bool>>,
}

impl FakeCache {
    pub fn with(shas: &[char]) -> Self {
        let cache = Self::default();
        guard(&cache.known).extend(shas.iter().map(|seed| sha(*seed)));
        cache
    }

    pub fn syncs(&self) -> u32 {
        *guard(&self.syncs)
    }
}

impl CommitCache for FakeCache {
    async fn has_commit(
        &self,
        _repository: &RepositoryRef,
        sha: &Sha,
    ) -> Result<bool, CacheFailure> {
        if *guard(&self.gone) {
            return Err(CacheFailure::Gone);
        }
        if *guard(&self.down) {
            return Err(CacheFailure::Unavailable(anyhow::anyhow!("network down")));
        }
        Ok(guard(&self.known).contains(sha.as_str()))
    }

    async fn sync(&self, _repository: &RepositoryRef) -> Result<(), CacheFailure> {
        *guard(&self.syncs) += 1;
        if *guard(&self.down) {
            return Err(CacheFailure::Unavailable(anyhow::anyhow!("network down")));
        }
        let mut known = guard(&self.known);
        for seed in ['b', 'a', 'c'] {
            known.insert(sha(seed));
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct FakeSnapshots {
    pub script: Arc<Mutex<Vec<Result<(), String>>>>,
    pub created: Arc<Mutex<Vec<SnapshotSpec>>>,
    pub removed: Arc<Mutex<Vec<SnapshotSpec>>>,
    pub remove_fails: Arc<Mutex<bool>>,
}

impl FakeSnapshots {
    pub fn failing(errors: &[&str]) -> Self {
        let snapshots = Self::default();
        *guard(&snapshots.script) = errors.iter().map(|e| Err((*e).to_owned())).collect();
        snapshots
    }

    pub fn created(&self) -> usize {
        guard(&self.created).len()
    }

    pub fn removed(&self) -> usize {
        guard(&self.removed).len()
    }
}

impl SnapshotWorkspace for FakeSnapshots {
    async fn create(
        &self,
        spec: &SnapshotSpec,
        _now: OffsetDateTime,
    ) -> Result<PreparedSnapshot, SnapshotFailure> {
        let next = {
            let mut script = guard(&self.script);
            if script.is_empty() {
                Ok(())
            } else {
                script.remove(0)
            }
        };
        match next.as_ref().map_err(String::as_str) {
            Ok(()) => {
                guard(&self.created).push(spec.clone());
                Ok(PreparedSnapshot {
                    path: SNAPSHOT_PATH.to_owned(),
                    merge_base: Sha::parse(&sha('e')).unwrap(),
                })
            }
            Err("missing_commit") => Err(SnapshotFailure::MissingCommit),
            Err("no_merge_base") => Err(SnapshotFailure::NoMergeBase),
            Err("too_large") => Err(SnapshotFailure::TooLarge),
            Err(other) => Err(SnapshotFailure::Unexpected(anyhow::anyhow!("{other}"))),
        }
    }

    async fn remove(&self, spec: &SnapshotSpec) -> Result<(), SnapshotFailure> {
        if *guard(&self.remove_fails) {
            return Err(SnapshotFailure::Unexpected(anyhow::anyhow!("disk busy")));
        }
        guard(&self.removed).push(spec.clone());
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct FakeAgents {
    pub jobs: Arc<Mutex<Vec<AgentJob>>>,
    pub statuses: Arc<Mutex<HashMap<i64, TaskStatus>>>,
    pub submit_fails: Arc<Mutex<bool>>,
}

impl FakeAgents {
    pub fn jobs(&self) -> Vec<AgentJob> {
        guard(&self.jobs).clone()
    }

    pub fn set(&self, task: i64, status: TaskStatus) {
        guard(&self.statuses).insert(task, status);
    }
}

impl AgentTasks for FakeAgents {
    async fn submit(&self, job: &AgentJob) -> Result<TaskRef, AgentError> {
        if *guard(&self.submit_fails) {
            return Err(AgentError::Unexpected(anyhow::anyhow!("database down")));
        }
        let mut jobs = guard(&self.jobs);
        let position = jobs.iter().position(|known| known.key == job.key);
        let index = match position {
            Some(index) => index,
            None => {
                jobs.push(job.clone());
                jobs.len() - 1
            }
        };
        Ok(TaskRef(i64::try_from(index).unwrap() + 1))
    }

    async fn status(&self, task: TaskRef) -> Result<TaskStatus, AgentError> {
        Ok(guard(&self.statuses)
            .get(&task.0)
            .cloned()
            .unwrap_or(TaskStatus::Pending))
    }
}

#[derive(Clone)]
pub struct FakeReader(pub Arc<Mutex<Result<Material, String>>>);

pub const LIB: &str = "fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn danger(input: &str) {\n    let query = format!(\"SELECT {input}\");\n    run(&query);\n}\n";

pub const DIFF: &str = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,2 +1,3 @@
 fn add(a: i32, b: i32) -> i32 {
     a + b
+}
@@ -4,0 +5,4 @@
+fn danger(input: &str) {
+    let query = format!(\"SELECT {input}\");
+    run(&query);
+}
";

impl FakeReader {
    pub fn fixture() -> Self {
        Self(Arc::new(Mutex::new(Ok(Material {
            changed: vec![ChangedPath {
                path: "src/lib.rs".to_owned(),
                deleted: false,
            }],
            diff: DIFF.to_owned(),
            head_files: HashMap::from([("src/lib.rs".to_owned(), LIB.to_owned())]),
        }))))
    }

    pub fn break_it(&self) {
        *guard(&self.0) = Err("snapshot directory is gone".to_owned());
    }
}

impl SnapshotReader for FakeReader {
    async fn load(
        &self,
        _path: &str,
        _cited: &BTreeSet<String>,
    ) -> Result<Material, MaterialError> {
        guard(&self.0)
            .clone()
            .map_err(|text| MaterialError::Unreadable(anyhow::anyhow!("{text}")))
    }
}

pub fn good_finding() -> RawFinding {
    RawFinding {
        file: "src/lib.rs".to_owned(),
        line: 6,
        end_line: None,
        severity: "high".to_owned(),
        title: "SQL injection".to_owned(),
        explanation: "The input reaches the query text.".to_owned(),
        evidence: "let query = format!(\"SELECT {input}\");".to_owned(),
        suggestion: None,
    }
}

pub fn fabricated_finding() -> RawFinding {
    RawFinding {
        line: 90,
        evidence: "nothing like this exists".to_owned(),
        title: "invented".to_owned(),
        ..good_finding()
    }
}

#[derive(Clone)]
pub struct FakeParser {
    pub findings: Arc<Mutex<Vec<RawFinding>>>,
    pub seen: Arc<Mutex<Vec<AgentProvider>>>,
}

pub fn succeeded(output: &str) -> TaskStatus {
    succeeded_by(output, AgentProvider::Claude)
}

pub fn succeeded_by(output: &str, provider: AgentProvider) -> TaskStatus {
    TaskStatus::Succeeded {
        output: output.to_owned(),
        provider,
    }
}

impl OutputParser for FakeParser {
    fn parse(&self, provider: AgentProvider, output: &str) -> Result<AgentReport, OutputError> {
        guard(&self.seen).push(provider);
        if output != "ok" {
            return Err(OutputError(format!("cannot read {output:?}")));
        }
        Ok(AgentReport {
            output: FinderOutput {
                summary: "adds a query".to_owned(),
                findings: guard(&self.findings).clone(),
                malformed: 0,
            },
            usage: Usage {
                input_tokens: 10,
                output_tokens: 5,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 2,
            },
            cost_usd: Some(0.25),
            duration_ms: Some(1500),
            turns: Some(4),
            model: Some("test-model".to_owned()),
        })
    }
}

pub type Starter = ReviewStarter<MemoryStore, FakeCache, FakeSnapshots, FakeAgents, TestClock>;
pub type Reconciler = ReviewReconciler<
    MemoryStore,
    FakeAgents,
    FakeReader,
    FakeParser,
    FakeSnapshots,
    FakeJobs,
    TestClock,
>;

pub struct World {
    pub store: MemoryStore,
    pub cache: FakeCache,
    pub snapshots: FakeSnapshots,
    pub agents: FakeAgents,
    pub reader: FakeReader,
    pub jobs: FakeJobs,
    pub clock: TestClock,
    pub settings: ReviewSettings,
    pub parsed: Arc<Mutex<Vec<AgentProvider>>>,
}

impl World {
    pub fn new() -> Self {
        Self::with(FakeCache::with(&['a', 'b']), FakeSnapshots::default())
    }

    pub fn with(cache: FakeCache, snapshots: FakeSnapshots) -> Self {
        Self {
            store: MemoryStore::default(),
            cache,
            snapshots,
            agents: FakeAgents::default(),
            reader: FakeReader::fixture(),
            jobs: FakeJobs::default(),
            clock: TestClock::new(),
            settings: ReviewSettings::new(PROMPT),
            parsed: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn starter(&self) -> Starter {
        ReviewStarter::new(
            self.store.clone(),
            self.cache.clone(),
            self.snapshots.clone(),
            self.agents.clone(),
            self.clock.clone(),
            self.settings.clone(),
        )
    }

    pub fn reconciler(&self, findings: Vec<RawFinding>) -> Reconciler {
        ReviewReconciler::new(
            Collaborators {
                writer: self.store.clone(),
                agents: self.agents.clone(),
                reader: self.reader.clone(),
                parser: FakeParser {
                    findings: Arc::new(Mutex::new(findings)),
                    seen: self.parsed.clone(),
                },
                snapshots: self.snapshots.clone(),
                jobs: self.jobs.clone(),
            },
            self.clock.clone(),
            self.settings.clone(),
        )
    }
}
