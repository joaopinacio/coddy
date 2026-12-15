use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration as StdDuration;

use jobs::domain::{JobId, JobKind, JobState};
use jobs::handler::{HandlerError, JobRegistry};
use jobs::ports::{Clock, JobQueue};
use jobs::worker::Worker;
use time::OffsetDateTime;
use tokio::sync::oneshot;
use tokio::time::sleep;

use crate::support::{FnHandler, InMemoryQueue, TokioClock, config, kind, new_job, shared};

struct Running {
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

fn start(
    queue: &Arc<InMemoryQueue>,
    clock: &Arc<TokioClock>,
    registry: JobRegistry,
    concurrency: usize,
) -> Running {
    let worker = Worker::new(
        Arc::clone(queue),
        Arc::clone(clock),
        registry,
        config(concurrency),
    );
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        worker
            .run(async {
                let _ = stopped.await;
            })
            .await;
    });
    Running { stop, task }
}

impl Running {
    async fn shutdown(self) {
        self.stop.send(()).unwrap();
        self.task.await.unwrap();
    }
}

async fn enqueue(queue: &InMemoryQueue, clock: &TokioClock, key: &str) -> JobId {
    queue.enqueue(new_job(key), clock.now()).await.unwrap().id()
}

async fn until_settled(queue: &InMemoryQueue, id: JobId) -> jobs::domain::Job {
    for _ in 0..1_000 {
        let job = queue.find(id).await.unwrap().unwrap();
        if matches!(job.state, JobState::Succeeded | JobState::Dead) {
            return job;
        }
        sleep(StdDuration::from_millis(50)).await;
    }
    panic!("job {id:?} never settled");
}

#[tokio::test(start_paused = true)]
async fn a_claimed_job_runs_its_handler_and_succeeds() {
    let queue = shared(InMemoryQueue::default());
    let clock = shared(TokioClock::new());
    let seen = shared(Mutex::new(Vec::new()));
    let handler_seen = Arc::clone(&seen);
    let registry = JobRegistry::new().register(
        kind(),
        FnHandler(move |job: jobs::domain::ClaimedJob| {
            let seen = Arc::clone(&handler_seen);
            async move {
                seen.lock().unwrap().push(job.payload);
                Ok(())
            }
        }),
    );
    let id = enqueue(&queue, &clock, "pr-1").await;
    let running = start(&queue, &clock, registry, 2);

    let job = until_settled(&queue, id).await;
    running.shutdown().await;

    assert_eq!(job.state, JobState::Succeeded);
    assert_eq!(
        *seen.lock().unwrap(),
        [serde_json::json!({ "key": "pr-1" })]
    );
}

#[tokio::test(start_paused = true)]
async fn no_more_than_the_configured_jobs_run_at_once() {
    let queue = shared(InMemoryQueue::default());
    let clock = shared(TokioClock::new());
    let in_flight = shared(AtomicUsize::new(0));
    let peak = shared(AtomicUsize::new(0));
    let (handler_in_flight, handler_peak) = (Arc::clone(&in_flight), Arc::clone(&peak));
    let registry = JobRegistry::new().register(
        kind(),
        FnHandler(move |_job| {
            let (in_flight, peak) = (Arc::clone(&handler_in_flight), Arc::clone(&handler_peak));
            async move {
                let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                sleep(StdDuration::from_secs(1)).await;
                in_flight.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            }
        }),
    );
    let mut ids = Vec::new();
    for n in 0..6 {
        ids.push(enqueue(&queue, &clock, &format!("pr-{n}")).await);
    }
    let running = start(&queue, &clock, registry, 2);

    for id in ids {
        until_settled(&queue, id).await;
    }
    running.shutdown().await;

    assert_eq!(peak.load(Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn a_transient_failure_is_retried_with_backoff_until_the_job_is_dead() {
    let queue = shared(InMemoryQueue::default());
    let clock = shared(TokioClock::new());
    let calls = shared(Mutex::new(Vec::<OffsetDateTime>::new()));
    let (handler_calls, handler_clock) = (Arc::clone(&calls), Arc::clone(&clock));
    let registry = JobRegistry::new().register(
        kind(),
        FnHandler(move |_job| {
            let (calls, clock) = (Arc::clone(&handler_calls), Arc::clone(&handler_clock));
            async move {
                calls.lock().unwrap().push(clock.now());
                Err(HandlerError::Transient(anyhow::anyhow!("upstream down")))
            }
        }),
    );
    let id = queue
        .enqueue(
            new_job("pr-1").with_max_attempts(3.try_into().unwrap()),
            clock.now(),
        )
        .await
        .unwrap()
        .id();
    let running = start(&queue, &clock, registry, 1);

    let job = until_settled(&queue, id).await;
    running.shutdown().await;

    assert_eq!(job.state, JobState::Dead);
    assert_eq!(job.attempt, 3);
    assert!(job.last_error.unwrap().contains("upstream down"));
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert!(
        calls[1] - calls[0] >= time::Duration::seconds(1),
        "first backoff"
    );
    assert!(
        calls[2] - calls[1] >= time::Duration::seconds(2),
        "second backoff"
    );
}

#[tokio::test(start_paused = true)]
async fn a_permanent_failure_kills_the_job_on_the_first_attempt() {
    let queue = shared(InMemoryQueue::default());
    let clock = shared(TokioClock::new());
    let registry = JobRegistry::new().register(
        kind(),
        FnHandler(|_job| async { Err(HandlerError::Permanent(anyhow::anyhow!("bad payload"))) }),
    );
    let id = enqueue(&queue, &clock, "pr-1").await;
    let running = start(&queue, &clock, registry, 1);

    let job = until_settled(&queue, id).await;
    running.shutdown().await;

    assert_eq!(job.state, JobState::Dead);
    assert_eq!(job.attempt, 1);
}

#[tokio::test(start_paused = true)]
async fn a_job_without_a_registered_handler_is_never_claimed() {
    let queue = shared(InMemoryQueue::default());
    let clock = shared(TokioClock::new());
    let registry =
        JobRegistry::new().register(JobKind::new("clone"), FnHandler(|_job| async { Ok(()) }));
    let id = enqueue(&queue, &clock, "pr-1").await;
    let running = start(&queue, &clock, registry, 1);

    sleep(StdDuration::from_secs(10)).await;
    running.shutdown().await;

    let job = queue.find(id).await.unwrap().unwrap();
    assert!(matches!(job.state, JobState::Queued { .. }));
    assert_eq!(job.attempt, 0);
}

#[tokio::test(start_paused = true)]
async fn shutdown_waits_for_the_running_handler() {
    let queue = shared(InMemoryQueue::default());
    let clock = shared(TokioClock::new());
    let started = shared(AtomicUsize::new(0));
    let handler_started = Arc::clone(&started);
    let registry = JobRegistry::new().register(
        kind(),
        FnHandler(move |_job| {
            let started = Arc::clone(&handler_started);
            async move {
                started.fetch_add(1, Ordering::SeqCst);
                sleep(StdDuration::from_secs(30)).await;
                Ok(())
            }
        }),
    );
    let id = enqueue(&queue, &clock, "pr-1").await;
    let running = start(&queue, &clock, registry, 1);
    sleep(StdDuration::from_secs(1)).await;
    assert_eq!(
        started.load(Ordering::SeqCst),
        1,
        "handler should be running"
    );

    running.shutdown().await;

    let job = queue.find(id).await.unwrap().unwrap();
    assert_eq!(job.state, JobState::Succeeded);
}
