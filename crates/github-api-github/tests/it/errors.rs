use std::time::Duration;

use github_api::domain::{GithubError, LimitKind, Resource};
use github_api::ports::GithubApi;
use github_api_github::GithubClient;
use time::OffsetDateTime;
use wiremock::matchers::method;
use wiremock::{Mock, ResponseTemplate};

use crate::support::{FakeTokens, client, leak, server};

async fn fail_with(response: ResponseTemplate) -> GithubError {
    let server = server().await;
    Mock::given(method("GET"))
        .respond_with(response)
        .mount(&server)
        .await;
    client(&server, leak(FakeTokens::always("t")))
        .get(&Resource::path("/x"), None)
        .await
        .expect_err("request fails")
}

#[tokio::test]
async fn maps_plain_statuses_to_typed_errors() {
    assert!(matches!(
        fail_with(ResponseTemplate::new(401)).await,
        GithubError::Unauthorized
    ));
    assert!(matches!(
        fail_with(
            ResponseTemplate::new(403).set_body_string("{\"message\":\"Resource not accessible\"}")
        )
        .await,
        GithubError::Forbidden
    ));
    assert!(matches!(
        fail_with(ResponseTemplate::new(404)).await,
        GithubError::NotFound
    ));
    assert!(matches!(
        fail_with(ResponseTemplate::new(502)).await,
        GithubError::Status(502)
    ));
    assert!(matches!(
        fail_with(ResponseTemplate::new(301)).await,
        GithubError::Status(301)
    ));
}

#[tokio::test]
async fn a_403_with_no_requests_remaining_is_the_primary_limit_with_its_reset_time() {
    let error = fail_with(
        ResponseTemplate::new(403)
            .insert_header("x-ratelimit-remaining", "0")
            .insert_header("x-ratelimit-reset", "1700000000"),
    )
    .await;

    let GithubError::RateLimited {
        kind,
        retry_after,
        reset_at,
    } = error
    else {
        panic!("expected rate limited, got {error:?}");
    };
    assert_eq!(kind, LimitKind::Primary);
    assert!(retry_after.is_none());
    assert_eq!(
        reset_at,
        Some(OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap())
    );
}

#[tokio::test]
async fn a_429_with_no_requests_remaining_is_the_primary_limit() {
    let error = fail_with(
        ResponseTemplate::new(429)
            .insert_header("x-ratelimit-remaining", "0")
            .insert_header("x-ratelimit-reset", "1700000000"),
    )
    .await;

    assert!(matches!(
        error,
        GithubError::RateLimited {
            kind: LimitKind::Primary,
            ..
        }
    ));
}

#[tokio::test]
async fn retry_after_marks_a_secondary_limit() {
    let error = fail_with(
        ResponseTemplate::new(403)
            .insert_header("retry-after", "60")
            .insert_header("x-ratelimit-remaining", "100"),
    )
    .await;

    let GithubError::RateLimited {
        kind, retry_after, ..
    } = error
    else {
        panic!("expected rate limited, got {error:?}");
    };
    assert_eq!(kind, LimitKind::Secondary);
    assert_eq!(retry_after, Some(time::Duration::seconds(60)));
}

#[tokio::test]
async fn a_429_without_headers_is_a_secondary_limit() {
    let error = fail_with(ResponseTemplate::new(429)).await;

    assert!(matches!(
        error,
        GithubError::RateLimited {
            kind: LimitKind::Secondary,
            retry_after: None,
            reset_at: None
        }
    ));
}

#[tokio::test]
async fn a_403_with_a_secondary_limit_message_is_rate_limited() {
    let error = fail_with(ResponseTemplate::new(403).set_body_string(
        "{\"message\":\"You have exceeded a secondary rate limit. Please wait a few minutes before you try again.\"}",
    ))
    .await;

    assert!(matches!(
        error,
        GithubError::RateLimited {
            kind: LimitKind::Secondary,
            ..
        }
    ));
}

#[tokio::test]
async fn an_unreachable_server_is_a_transport_error() {
    let client = GithubClient::new(
        "http://127.0.0.1:1".to_owned(),
        leak(FakeTokens::always("t")),
        Duration::from_secs(2),
    )
    .expect("client builds");

    let result = client.get(&Resource::path("/x"), None).await;

    assert!(matches!(result, Err(GithubError::Transport(_))));
}
