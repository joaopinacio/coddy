use github_api::domain::{GithubError, LimitKind};
use pull_requests::domain::{PullRequestError, RateWait};
use time::{Duration, OffsetDateTime};

use crate::support::{FakeApi, list};

async fn failure(error: GithubError) -> PullRequestError {
    list(&FakeApi::default().fail(error), None)
        .await
        .unwrap_err()
}

#[tokio::test]
async fn sign_in_problems_keep_their_meaning() {
    assert!(matches!(
        failure(GithubError::NotConnected).await,
        PullRequestError::NotConnected
    ));
    for error in [
        GithubError::ReauthenticationRequired,
        GithubError::Unauthorized,
    ] {
        assert!(matches!(
            failure(error).await,
            PullRequestError::ReauthenticationRequired
        ));
    }
}

#[tokio::test]
async fn a_missing_or_refused_repository_is_not_found() {
    for error in [GithubError::NotFound, GithubError::Forbidden] {
        assert!(matches!(failure(error).await, PullRequestError::NotFound));
    }
}

#[tokio::test]
async fn rate_limits_carry_the_most_precise_wait() {
    let reset = OffsetDateTime::UNIX_EPOCH + Duration::days(20_000);
    for (label, error, expected) in [
        (
            "primary with reset",
            GithubError::RateLimited {
                kind: LimitKind::Primary,
                retry_after: None,
                reset_at: Some(reset),
            },
            RateWait::Until(reset),
        ),
        (
            "retry after beats reset",
            GithubError::RateLimited {
                kind: LimitKind::Primary,
                retry_after: Some(Duration::seconds(30)),
                reset_at: Some(reset),
            },
            RateWait::After(Duration::seconds(30)),
        ),
        (
            "secondary with retry after",
            GithubError::RateLimited {
                kind: LimitKind::Secondary,
                retry_after: Some(Duration::seconds(45)),
                reset_at: None,
            },
            RateWait::After(Duration::seconds(45)),
        ),
        (
            "secondary ignores an unrelated reset",
            GithubError::RateLimited {
                kind: LimitKind::Secondary,
                retry_after: None,
                reset_at: Some(reset),
            },
            RateWait::Unknown,
        ),
        (
            "primary without any hint",
            GithubError::RateLimited {
                kind: LimitKind::Primary,
                retry_after: None,
                reset_at: None,
            },
            RateWait::Unknown,
        ),
    ] {
        let PullRequestError::RateLimited(wait) = failure(error).await else {
            panic!("{label}: expected a rate limit");
        };
        assert_eq!(wait, expected, "{label}");
    }
}

#[tokio::test]
async fn server_and_network_trouble_is_unavailable_and_parse_trouble_unexpected() {
    assert!(matches!(
        failure(GithubError::Status(502)).await,
        PullRequestError::Unavailable(_)
    ));
    assert!(matches!(
        failure(GithubError::Transport(anyhow::anyhow!("reset"))).await,
        PullRequestError::Unavailable(_)
    ));
    assert!(matches!(
        failure(GithubError::Unexpected(anyhow::anyhow!("bug"))).await,
        PullRequestError::Unexpected(_)
    ));
}

#[tokio::test]
async fn not_modified_on_a_later_page_is_unexpected() {
    let api = FakeApi::default()
        .page(crate::support::Page {
            next: Some("/next"),
            ..crate::support::page(serde_json::json!([]))
        })
        .not_modified(None);

    let error = list(&api, None).await.unwrap_err();

    assert!(matches!(error, PullRequestError::Unexpected(_)));
}
