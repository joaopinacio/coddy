use std::time::Duration;

use pull_requests::domain::RepositoryRef;
use pull_requests::planner::PollPlanner;

use crate::support::{FakeClock, FakePolls, FakeRepositories, t0};

fn planner(
    repositories: Vec<RepositoryRef>,
    clock: &FakeClock,
) -> (
    PollPlanner<FakeRepositories, FakePolls, FakeClock>,
    FakePolls,
) {
    let polls = FakePolls::default();
    (
        PollPlanner::new(FakeRepositories(repositories), polls.clone(), clock.clone()),
        polls,
    )
}

fn repos() -> Vec<RepositoryRef> {
    vec![
        RepositoryRef::parse(7, "octocat", "hello").unwrap(),
        RepositoryRef::parse(8, "acme", "api").unwrap(),
    ]
}

#[tokio::test]
async fn plans_one_poll_per_monitored_repository() {
    let clock = FakeClock::at(t0());
    let (planner, polls) = planner(repos(), &clock);

    let planned = planner.plan(Duration::from_secs(60)).await.unwrap();

    assert_eq!(planned, 2);
    let keys: Vec<String> = polls.tasks().iter().map(|task| task.dedup_key()).collect();
    let bucket = t0().unix_timestamp() / 60;
    assert_eq!(
        keys,
        [format!("poll:7:{bucket}"), format!("poll:8:{bucket}")]
    );
}

#[tokio::test]
async fn planning_twice_inside_one_interval_adds_nothing() {
    let clock = FakeClock::at(t0());
    let (planner, polls) = planner(repos(), &clock);

    planner.plan(Duration::from_secs(60)).await.unwrap();
    clock.advance(time::Duration::seconds(5));
    let again = planner.plan(Duration::from_secs(60)).await.unwrap();

    assert_eq!(again, 0);
    assert_eq!(polls.tasks().len(), 2);
}

#[tokio::test]
async fn the_next_interval_plans_new_polls() {
    let clock = FakeClock::at(t0());
    let (planner, polls) = planner(repos(), &clock);

    planner.plan(Duration::from_secs(60)).await.unwrap();
    clock.advance(time::Duration::seconds(60));
    let next = planner.plan(Duration::from_secs(60)).await.unwrap();

    assert_eq!(next, 2);
    assert_eq!(polls.tasks().len(), 4);
}

#[tokio::test]
async fn no_monitored_repository_plans_nothing() {
    let clock = FakeClock::at(t0());
    let (planner, polls) = planner(vec![], &clock);

    assert_eq!(planner.plan(Duration::from_secs(60)).await.unwrap(), 0);
    assert!(polls.tasks().is_empty());
}
