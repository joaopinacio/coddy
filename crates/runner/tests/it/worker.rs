use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use provider_fake::{Behavior, FakeProvider};
use runner::Runner;
use runner_protocol::FailureKind;

use provider::ProviderError;

use crate::support::{Failing, MemoryBackend, Report, Sleepy, Snapshots, task};

const POLL: Duration = Duration::from_millis(50);
const CAP: usize = 4096;

fn runner<P: provider::Provider>(
    backend: MemoryBackend,
    provider: P,
    snapshots: &Snapshots,
    cap: usize,
) -> Runner<MemoryBackend, P> {
    Runner::new(backend, provider, snapshots.root(), POLL, cap)
}

#[tokio::test]
async fn a_finished_task_reports_the_provider_output_as_the_result() {
    let snapshots = Snapshots::new();
    let path = snapshots.create("a+b+c+d");
    let backend = MemoryBackend::default();
    let runner = runner(
        backend.clone(),
        FakeProvider::new(Behavior::Ok),
        &snapshots,
        CAP,
    );

    runner.handle(&task(7, &path, "finder")).await;

    assert_eq!(
        backend.reports(),
        vec![(
            7,
            Report::Result("fake-review prompt=finder snapshot=a+b+c+d entries=2\n".to_owned())
        )]
    );
}

#[tokio::test]
async fn a_crashing_provider_reports_a_crash() {
    let snapshots = Snapshots::new();
    let path = snapshots.create("s");
    let backend = MemoryBackend::default();
    let runner = runner(
        backend.clone(),
        FakeProvider::new(Behavior::Ok),
        &snapshots,
        CAP,
    );

    runner.handle(&task(1, &path, "fake-crash")).await;

    let reports = backend.reports();
    assert!(matches!(
        reports.as_slice(),
        [(1, Report::Failure(FailureKind::Crashed, message))] if message.contains("exit code 70")
    ));
}

#[tokio::test]
async fn a_slow_provider_is_stopped_at_the_task_timeout() {
    let snapshots = Snapshots::new();
    let path = snapshots.create("s");
    let backend = MemoryBackend::default();
    let runner = runner(
        backend.clone(),
        FakeProvider::new(Behavior::Ok),
        &snapshots,
        CAP,
    );
    let mut slow = task(2, &path, "fake-slow");
    slow.timeout_secs = 1;
    let started = Instant::now();

    runner.handle(&slow).await;

    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(matches!(
        backend.reports().as_slice(),
        [(2, Report::Failure(FailureKind::Timeout, _))]
    ));
}

#[tokio::test]
async fn output_over_the_runner_cap_is_reported_as_too_large() {
    let snapshots = Snapshots::new();
    let path = snapshots.create("s");
    let backend = MemoryBackend::default();
    let runner = runner(
        backend.clone(),
        FakeProvider::new(Behavior::Ok),
        &snapshots,
        10,
    );

    runner.handle(&task(3, &path, "finder")).await;

    assert!(matches!(
        backend.reports().as_slice(),
        [(3, Report::Failure(FailureKind::OutputTooLarge, _))]
    ));
}

#[tokio::test]
async fn a_snapshot_outside_the_snapshot_directory_never_reaches_the_provider() {
    let snapshots = Snapshots::new();
    snapshots.create("s");
    let outside = snapshots.dir.path().to_str().unwrap().to_owned();
    let backend = MemoryBackend::default();
    let dropped = Arc::new(AtomicBool::new(false));
    let provider = Sleepy {
        sleep: Duration::ZERO,
        dropped: Arc::clone(&dropped),
    };
    let runner = runner(backend.clone(), provider, &snapshots, CAP);

    runner.handle(&task(4, &outside, "finder")).await;
    runner
        .handle(&task(5, "/var/lib/coddy/snapshots/../../etc", "finder"))
        .await;

    assert!(!dropped.load(Ordering::SeqCst), "the provider ran");
    assert!(matches!(
        backend.reports().as_slice(),
        [
            (4, Report::Failure(FailureKind::ProviderError, _)),
            (5, Report::Failure(FailureKind::ProviderError, _))
        ]
    ));
}

#[tokio::test]
async fn heartbeats_are_sent_while_the_provider_works() {
    let snapshots = Snapshots::new();
    let path = snapshots.create("s");
    let backend = MemoryBackend::default();
    let provider = Sleepy {
        sleep: Duration::from_millis(900),
        dropped: Arc::default(),
    };
    let runner = runner(backend.clone(), provider, &snapshots, CAP);
    let mut running = task(6, &path, "finder");
    running.lease_secs = 1;

    runner.handle(&running).await;

    assert!(backend.state.lock().unwrap().heartbeats >= 2);
    assert_eq!(backend.reports().len(), 1);
}

#[tokio::test]
async fn a_lost_lease_stops_the_provider_and_reports_nothing() {
    let snapshots = Snapshots::new();
    let path = snapshots.create("s");
    let backend = MemoryBackend::default();
    backend.heartbeat_lost.store(true, Ordering::SeqCst);
    let dropped = Arc::new(AtomicBool::new(false));
    let provider = Sleepy {
        sleep: Duration::from_secs(60),
        dropped: Arc::clone(&dropped),
    };
    let runner = runner(backend.clone(), provider, &snapshots, CAP);
    let mut running = task(8, &path, "finder");
    running.lease_secs = 1;

    runner.handle(&running).await;

    assert!(dropped.load(Ordering::SeqCst), "the provider kept running");
    assert!(backend.reports().is_empty());
    assert_eq!(backend.state.lock().unwrap().report_calls, 0);
}

#[tokio::test]
async fn a_refused_report_is_not_retried() {
    let snapshots = Snapshots::new();
    let path = snapshots.create("s");
    let backend = MemoryBackend::default();
    backend.report_lost.store(true, Ordering::SeqCst);
    let runner = runner(
        backend.clone(),
        FakeProvider::new(Behavior::Ok),
        &snapshots,
        CAP,
    );

    runner.handle(&task(9, &path, "finder")).await;

    assert_eq!(backend.state.lock().unwrap().report_calls, 1);
}

#[tokio::test]
async fn the_loop_survives_claim_errors_and_runs_each_task_once() {
    let snapshots = Snapshots::new();
    let path = snapshots.create("s");
    let backend = MemoryBackend::default();
    backend.claim_failures.store(2, Ordering::SeqCst);
    {
        let mut state = backend.state.lock().unwrap();
        state.tasks.push_back(task(1, &path, "finder"));
        state.tasks.push_back(task(2, &path, "finder"));
    }
    let runner = Arc::new(runner(
        backend.clone(),
        FakeProvider::new(Behavior::Ok),
        &snapshots,
        CAP,
    ));
    let stop = Arc::new(tokio::sync::Notify::new());
    let looping = tokio::spawn({
        let runner = Arc::clone(&runner);
        let stop = Arc::clone(&stop);
        async move { runner.run(async move { stop.notified().await }).await }
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    while backend.reports().len() < 2 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop.notify_one();
    tokio::time::timeout(Duration::from_secs(5), looping)
        .await
        .unwrap()
        .unwrap();

    let ids: Vec<i64> = backend.reports().iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, vec![1, 2]);
    let calls = AtomicUsize::new(backend.state.lock().unwrap().claim_calls);
    assert!(calls.load(Ordering::SeqCst) >= 4);
}

#[tokio::test]
async fn each_provider_failure_class_is_reported_with_its_own_kind() {
    let cases = [
        (ProviderError::Timeout, FailureKind::Timeout),
        (ProviderError::Crashed("x".to_owned()), FailureKind::Crashed),
        (
            ProviderError::OutputTooLarge { limit: 1 },
            FailureKind::OutputTooLarge,
        ),
        (
            ProviderError::Failed("x".to_owned()),
            FailureKind::ProviderError,
        ),
        (
            ProviderError::Malformed("x".to_owned()),
            FailureKind::ProviderError,
        ),
        (
            ProviderError::AuthFailed("x".to_owned()),
            FailureKind::AuthFailed,
        ),
        (
            ProviderError::RateLimited("x".to_owned()),
            FailureKind::RateLimited,
        ),
        (
            ProviderError::Overloaded("x".to_owned()),
            FailureKind::Overloaded,
        ),
    ];
    for (error, expected) in cases {
        let snapshots = Snapshots::new();
        let path = snapshots.create("s");
        let backend = MemoryBackend::default();
        let runner = runner(backend.clone(), Failing(error.clone()), &snapshots, CAP);

        runner.handle(&task(1, &path, "finder")).await;

        let reports = backend.reports();
        assert!(
            matches!(reports.as_slice(), [(1, Report::Failure(kind, message))] if *kind == expected && *message == error.to_string()),
            "{error:?}: {reports:?}"
        );
    }
}
