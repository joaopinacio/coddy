use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use provider::{Invocation, Limits, Output, Provider, ProviderError};
use runner::backend::{Backend, BackendError};
use runner_protocol::{ClaimedTask, FailureKind, ProviderName};
use tempfile::TempDir;
use time::OffsetDateTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    Result(String),
    Failure(FailureKind, String),
}

#[derive(Default)]
pub struct State {
    pub tasks: VecDeque<ClaimedTask>,
    pub reports: Vec<(i64, Report)>,
    pub heartbeats: usize,
    pub report_calls: usize,
    pub claim_calls: usize,
    pub claim_providers: Vec<Vec<ProviderName>>,
}

#[derive(Clone, Default)]
pub struct MemoryBackend {
    pub state: Arc<Mutex<State>>,
    pub heartbeat_lost: Arc<AtomicBool>,
    pub report_lost: Arc<AtomicBool>,
    pub claim_failures: Arc<AtomicUsize>,
}

impl MemoryBackend {
    pub fn reports(&self) -> Vec<(i64, Report)> {
        self.state.lock().unwrap().reports.clone()
    }
}

impl Backend for MemoryBackend {
    async fn claim(&self, providers: &[ProviderName]) -> Result<Option<ClaimedTask>, BackendError> {
        let mut state = self.state.lock().unwrap();
        state.claim_calls += 1;
        state.claim_providers.push(providers.to_vec());
        if self
            .claim_failures
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        {
            return Err(BackendError::Unavailable("down".to_owned()));
        }
        Ok(state.tasks.pop_front())
    }

    async fn heartbeat(&self, _task: &ClaimedTask) -> Result<(), BackendError> {
        self.state.lock().unwrap().heartbeats += 1;
        if self.heartbeat_lost.load(Ordering::SeqCst) {
            Err(BackendError::LeaseLost)
        } else {
            Ok(())
        }
    }

    async fn report_result(&self, task: &ClaimedTask, output: String) -> Result<(), BackendError> {
        let mut state = self.state.lock().unwrap();
        state.report_calls += 1;
        if self.report_lost.load(Ordering::SeqCst) {
            return Err(BackendError::LeaseLost);
        }
        state.reports.push((task.id, Report::Result(output)));
        Ok(())
    }

    async fn report_failure(
        &self,
        task: &ClaimedTask,
        kind: FailureKind,
        message: String,
    ) -> Result<(), BackendError> {
        let mut state = self.state.lock().unwrap();
        state.report_calls += 1;
        if self.report_lost.load(Ordering::SeqCst) {
            return Err(BackendError::LeaseLost);
        }
        state
            .reports
            .push((task.id, Report::Failure(kind, message)));
        Ok(())
    }
}

pub struct Sleepy {
    pub sleep: Duration,
    pub dropped: Arc<AtomicBool>,
}

struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Provider for Sleepy {
    fn run(
        &self,
        _invocation: &Invocation,
        _limits: &Limits,
    ) -> impl Future<Output = Result<Output, ProviderError>> + Send {
        let flag = DropFlag(Arc::clone(&self.dropped));
        let sleep = self.sleep;
        async move {
            let _flag = flag;
            tokio::time::sleep(sleep).await;
            Ok(Output("slept".to_owned()))
        }
    }
}

pub struct Failing(pub ProviderError);

impl Provider for Failing {
    fn run(
        &self,
        _invocation: &Invocation,
        _limits: &Limits,
    ) -> impl Future<Output = Result<Output, ProviderError>> + Send {
        let error = self.0.clone();
        async move { Err(error) }
    }
}

pub struct Snapshots {
    pub dir: TempDir,
}

impl Snapshots {
    pub fn new() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
        }
    }

    pub fn root(&self) -> std::path::PathBuf {
        self.dir.path().join("snapshots")
    }

    pub fn create(&self, name: &str) -> String {
        let snapshot = self.root().join(name);
        std::fs::create_dir_all(snapshot.join("head")).unwrap();
        std::fs::write(snapshot.join("meta.json"), "{}").unwrap();
        snapshot.to_str().unwrap().to_owned()
    }
}

pub fn task(id: i64, snapshot_path: &str, prompt_id: &str) -> ClaimedTask {
    ClaimedTask {
        id,
        attempt: 1,
        snapshot_path: snapshot_path.to_owned(),
        prompt_id: prompt_id.to_owned(),
        provider: ProviderName::Claude,
        deadline: OffsetDateTime::now_utc() + time::Duration::hours(1),
        timeout_secs: 30,
        lease_secs: 30,
    }
}
