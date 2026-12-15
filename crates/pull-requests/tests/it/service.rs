use pull_requests::domain::{
    Listing, PollState, PullRequestError, PullState, RateWait, RepositoryId,
};
use pull_requests::poll::{PollOutcome, PollService};
use pull_requests::tasks::PollTask;
use time::Duration;

use crate::support::{
    FakeClock, FakeGithub, FakeReviews, FakeStore, changed, pull, repository, sha, t0,
};

struct Rig {
    github: FakeGithub,
    store: FakeStore,
    reviews: FakeReviews,
    clock: FakeClock,
    service: PollService<FakeGithub, FakeStore, FakeReviews, FakeClock>,
}

fn rig() -> Rig {
    let github = FakeGithub::default();
    let store = FakeStore::default();
    let reviews = FakeReviews::default();
    let clock = FakeClock::at(t0());
    let service = PollService::new(
        github.clone(),
        store.clone(),
        reviews.clone(),
        clock.clone(),
    );
    Rig {
        github,
        store,
        reviews,
        clock,
        service,
    }
}

fn task() -> PollTask {
    PollTask {
        repository: repository(),
        bucket: 1,
    }
}

fn reviewed_heads(rig: &Rig) -> Vec<(i64, String)> {
    rig.reviews
        .tasks()
        .iter()
        .map(|task| (task.number.get(), task.head.sha.to_string()))
        .collect()
}

#[tokio::test]
async fn an_open_same_repository_pull_request_gets_one_review() {
    let rig = rig();
    rig.github.push(Ok(changed(vec![pull(1, 'a')], "\"e1\"")));

    let outcome = rig.service.poll(&task()).await.unwrap();

    assert_eq!(
        outcome,
        PollOutcome::Listed {
            open: 1,
            reviews_enqueued: 1
        }
    );
    assert_eq!(reviewed_heads(&rig), [(1, sha('a'))]);
}

#[tokio::test]
async fn drafts_closed_forks_and_deleted_forks_are_recorded_but_never_reviewed() {
    let rig = rig();
    let mut draft = pull(1, 'a');
    draft.draft = true;
    let mut closed = pull(2, 'a');
    closed.state = PullState::Closed;
    let mut fork = pull(3, 'a');
    fork.head_repository_id = Some(RepositoryId(99));
    let mut deleted = pull(4, 'a');
    deleted.head_repository_id = None;
    let ready = pull(5, 'a');
    rig.github.push(Ok(changed(
        vec![draft, closed, fork, deleted, ready],
        "\"e1\"",
    )));

    let outcome = rig.service.poll(&task()).await.unwrap();

    assert_eq!(
        outcome,
        PollOutcome::Listed {
            open: 5,
            reviews_enqueued: 1
        }
    );
    assert_eq!(reviewed_heads(&rig), [(5, sha('a'))]);
    assert_eq!(rig.store.listings()[0].len(), 5);
}

#[tokio::test]
async fn polling_again_with_the_stored_etag_and_no_change_enqueues_nothing() {
    let rig = rig();
    rig.github.push(Ok(changed(vec![pull(1, 'a')], "\"e1\"")));
    rig.service.poll(&task()).await.unwrap();
    rig.github.push(Ok(Listing::Unchanged {
        poll_interval: None,
    }));

    let outcome = rig.service.poll(&task()).await.unwrap();

    assert_eq!(outcome, PollOutcome::Unchanged);
    assert_eq!(rig.github.etags_sent(), [None, Some("\"e1\"".to_owned())]);
    assert_eq!(rig.reviews.tasks().len(), 1);
    assert_eq!(rig.store.state().etag.unwrap().as_str(), "\"e1\"");
}

#[tokio::test]
async fn a_listing_with_a_new_etag_but_the_same_heads_enqueues_nothing_new() {
    let rig = rig();
    rig.github.push(Ok(changed(vec![pull(1, 'a')], "\"e1\"")));
    rig.service.poll(&task()).await.unwrap();
    rig.github.push(Ok(changed(vec![pull(1, 'a')], "\"e2\"")));

    let outcome = rig.service.poll(&task()).await.unwrap();

    assert_eq!(
        outcome,
        PollOutcome::Listed {
            open: 1,
            reviews_enqueued: 0
        }
    );
    assert_eq!(rig.reviews.tasks().len(), 1);
    assert_eq!(rig.store.state().etag.unwrap().as_str(), "\"e2\"");
}

#[tokio::test]
async fn a_new_head_sha_enqueues_exactly_one_new_review() {
    let rig = rig();
    rig.github
        .push(Ok(changed(vec![pull(1, 'a'), pull(2, 'a')], "\"e1\"")));
    rig.service.poll(&task()).await.unwrap();
    rig.github
        .push(Ok(changed(vec![pull(1, 'c'), pull(2, 'a')], "\"e2\"")));

    let outcome = rig.service.poll(&task()).await.unwrap();

    assert_eq!(
        outcome,
        PollOutcome::Listed {
            open: 2,
            reviews_enqueued: 1
        }
    );
    assert_eq!(
        reviewed_heads(&rig),
        [(1, sha('a')), (2, sha('a')), (1, sha('c'))]
    );
}

#[tokio::test]
async fn a_draft_turning_ready_starts_reviewing() {
    let rig = rig();
    let mut draft = pull(1, 'a');
    draft.draft = true;
    rig.github.push(Ok(changed(vec![draft], "\"e1\"")));
    rig.service.poll(&task()).await.unwrap();
    assert!(rig.reviews.tasks().is_empty());
    rig.github.push(Ok(changed(vec![pull(1, 'a')], "\"e2\"")));

    rig.service.poll(&task()).await.unwrap();

    assert_eq!(reviewed_heads(&rig), [(1, sha('a'))]);
}

#[tokio::test]
async fn the_etag_is_not_saved_when_scheduling_a_review_fails() {
    let rig = rig();
    rig.reviews.fail();
    rig.github.push(Ok(changed(vec![pull(1, 'a')], "\"e1\"")));

    let outcome = rig.service.poll(&task()).await;

    assert!(matches!(outcome, Err(PullRequestError::Unexpected(_))));
    assert_eq!(rig.store.state(), PollState::default());
    assert!(rig.store.listings().is_empty());
}

#[tokio::test]
async fn a_rate_limit_defers_the_repository_until_the_hint_without_asking_github_again() {
    for (label, wait, expected) in [
        (
            "retry after",
            RateWait::After(Duration::seconds(120)),
            t0() + Duration::seconds(120),
        ),
        (
            "reset time",
            RateWait::Until(t0() + Duration::minutes(10)),
            t0() + Duration::minutes(10),
        ),
        ("no hint", RateWait::Unknown, t0() + Duration::minutes(1)),
        (
            "absurd hint is capped",
            RateWait::After(Duration::days(1)),
            t0() + Duration::hours(1),
        ),
        (
            "reset in the past still waits a little",
            RateWait::Until(t0() - Duration::hours(1)),
            t0() + Duration::seconds(1),
        ),
    ] {
        let rig = rig();
        rig.github.push(Err(PullRequestError::RateLimited(wait)));

        let outcome = rig.service.poll(&task()).await;

        assert!(
            matches!(outcome, Err(PullRequestError::RateLimited(_))),
            "{label}"
        );
        assert_eq!(rig.store.state().not_before, Some(expected), "{label}");

        let early = rig.service.poll(&task()).await.unwrap();
        assert_eq!(early, PollOutcome::NotDue { until: expected }, "{label}");
        assert_eq!(rig.github.etags_sent().len(), 1, "{label}");
    }
}

#[tokio::test]
async fn polling_resumes_once_the_deferral_has_passed() {
    let rig = rig();
    rig.github
        .push(Err(PullRequestError::RateLimited(RateWait::After(
            Duration::seconds(30),
        ))));
    rig.service.poll(&task()).await.unwrap_err();
    rig.clock.advance(Duration::seconds(31));
    rig.github.push(Ok(changed(vec![pull(1, 'a')], "\"e1\"")));

    let outcome = rig.service.poll(&task()).await.unwrap();

    assert!(matches!(outcome, PollOutcome::Listed { .. }));
    assert_eq!(rig.store.state().not_before, None);
}

#[tokio::test]
async fn the_poll_interval_header_is_honored_on_both_answers() {
    for unchanged in [true, false] {
        let rig = rig();
        let interval = Some(Duration::seconds(90));
        rig.github.push(Ok(if unchanged {
            Listing::Unchanged {
                poll_interval: interval,
            }
        } else {
            Listing::Changed {
                pull_requests: vec![],
                etag: None,
                poll_interval: interval,
            }
        }));
        rig.service.poll(&task()).await.unwrap();
        let until = t0() + Duration::seconds(90);

        rig.clock.advance(Duration::seconds(30));
        let early = rig.service.poll(&task()).await.unwrap();
        assert_eq!(
            early,
            PollOutcome::NotDue { until },
            "unchanged={unchanged}"
        );
        assert_eq!(rig.github.etags_sent().len(), 1, "unchanged={unchanged}");

        rig.clock.advance(Duration::seconds(61));
        rig.github.push(Ok(Listing::Unchanged {
            poll_interval: None,
        }));
        rig.service.poll(&task()).await.unwrap();
        assert_eq!(rig.github.etags_sent().len(), 2, "unchanged={unchanged}");
        assert_eq!(rig.store.state().not_before, None, "unchanged={unchanged}");
    }
}

#[tokio::test]
async fn an_unchanged_answer_keeps_the_etag() {
    let rig = rig();
    rig.github.push(Ok(changed(vec![], "\"e1\"")));
    rig.service.poll(&task()).await.unwrap();
    rig.github.push(Ok(Listing::Unchanged {
        poll_interval: Some(Duration::seconds(10)),
    }));

    rig.service.poll(&task()).await.unwrap();

    assert_eq!(rig.store.state().etag.unwrap().as_str(), "\"e1\"");
}

#[tokio::test]
async fn a_missing_repository_is_deferred_for_a_long_while() {
    let rig = rig();
    rig.github.push(Err(PullRequestError::NotFound));

    let outcome = rig.service.poll(&task()).await;

    assert!(matches!(outcome, Err(PullRequestError::NotFound)));
    assert_eq!(
        rig.store.state().not_before,
        Some(t0() + Duration::minutes(15))
    );
}

#[tokio::test]
async fn sign_in_problems_surface_without_deferring() {
    for failure in [
        (|| PullRequestError::NotConnected) as fn() -> PullRequestError,
        || PullRequestError::ReauthenticationRequired,
        || PullRequestError::Unavailable(anyhow::anyhow!("down")),
    ] {
        let rig = rig();
        rig.github.push(Err(failure()));

        assert!(rig.service.poll(&task()).await.is_err());
        assert_eq!(rig.store.state().not_before, None);
    }
}

#[tokio::test]
async fn a_repository_unselected_mid_poll_is_a_quiet_outcome() {
    let rig = rig();
    rig.store.vanish();
    rig.github.push(Ok(changed(vec![pull(1, 'a')], "\"e1\"")));

    let outcome = rig.service.poll(&task()).await.unwrap();

    assert_eq!(outcome, PollOutcome::RepositoryGone);
}
