use std::sync::atomic::Ordering;

use github_api::domain::{Etag, Fetched, GithubError, Resource};
use github_api::ports::GithubApi;
use serde_json::json;
use time::OffsetDateTime;
use wiremock::matchers::{header, header_exists, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{FakeTokens, client, leak, server};

#[tokio::test]
async fn sends_the_required_headers_and_the_bearer_token() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", "Bearer gho_access"))
        .and(header("accept", "application/vnd.github+json"))
        .and(header("x-github-api-version", "2022-11-28"))
        .and(header_exists("user-agent"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"login": "octocat"})))
        .expect(1)
        .mount(&server)
        .await;

    let fetched = client(&server, leak(FakeTokens::always("gho_access")))
        .get(&Resource::path("/user"), None)
        .await
        .unwrap();

    let Fetched::Modified(response) = fetched else {
        panic!("expected a modified response");
    };
    assert_eq!(
        response.json::<serde_json::Value>().unwrap()["login"],
        "octocat"
    );
}

#[tokio::test]
async fn asks_the_token_source_on_every_call() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(header("authorization", "Bearer first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(header("authorization", "Bearer second"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    let tokens = leak(FakeTokens::sequence(vec![
        Ok("first".to_owned()),
        Ok("second".to_owned()),
    ]));
    let client = client(&server, tokens);

    client.get(&Resource::path("/a"), None).await.unwrap();
    client.get(&Resource::path("/b"), None).await.unwrap();

    assert_eq!(tokens.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_token_failure_sends_no_request() {
    let server = server().await;
    let tokens = leak(FakeTokens::sequence(vec![]));

    let result = client(&server, tokens)
        .get(&Resource::path("/user"), None)
        .await;

    assert!(matches!(result, Err(GithubError::NotConnected)));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn returns_the_etag_and_sends_it_back_as_if_none_match() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/pulls"))
        .and(header("if-none-match", "\"abc\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/pulls"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"abc\"")
                .set_body_json(json!([])),
        )
        .expect(1)
        .mount(&server)
        .await;
    let client = client(&server, leak(FakeTokens::always("t")));

    let first = client.get(&Resource::path("/pulls"), None).await.unwrap();
    let Fetched::Modified(response) = first else {
        panic!("expected a modified response");
    };
    let etag = response.etag.expect("etag returned");
    assert_eq!(etag.as_str(), "\"abc\"");

    let second = client
        .get(&Resource::path("/pulls"), Some(&etag))
        .await
        .unwrap();
    assert!(matches!(second, Fetched::NotModified { .. }));
}

#[tokio::test]
async fn an_unknown_etag_is_just_a_modified_response() {
    let server = server().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;

    let fetched = client(&server, leak(FakeTokens::always("t")))
        .get(
            &Resource::path("/pulls"),
            Some(&Etag::new("\"old\"".to_owned())),
        )
        .await
        .unwrap();

    let Fetched::Modified(response) = fetched else {
        panic!("expected a modified response");
    };
    assert!(response.etag.is_none());
}

#[tokio::test]
async fn parses_the_rate_limit_headers_on_success_and_on_not_modified() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/ok"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-ratelimit-remaining", "4999")
                .insert_header("x-ratelimit-reset", "1700000000")
                .set_body_json(json!([])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/same"))
        .respond_with(
            ResponseTemplate::new(304)
                .insert_header("x-ratelimit-remaining", "4998")
                .insert_header("x-ratelimit-reset", "1700000000"),
        )
        .mount(&server)
        .await;
    let client = client(&server, leak(FakeTokens::always("t")));
    let reset = OffsetDateTime::from_unix_timestamp(1_700_000_000).unwrap();

    let Fetched::Modified(response) = client.get(&Resource::path("/ok"), None).await.unwrap()
    else {
        panic!("expected a modified response");
    };
    assert_eq!(response.rate_limit.remaining, Some(4999));
    assert_eq!(response.rate_limit.reset_at, Some(reset));

    let Fetched::NotModified { rate_limit, .. } = client
        .get(
            &Resource::path("/same"),
            Some(&Etag::new("\"x\"".to_owned())),
        )
        .await
        .unwrap()
    else {
        panic!("expected not modified");
    };
    assert_eq!(rate_limit.remaining, Some(4998));
    assert_eq!(rate_limit.reset_at, Some(reset));
}

#[tokio::test]
async fn exposes_the_poll_interval_on_modified_and_not_modified_answers() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/ok"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-poll-interval", "90")
                .set_body_json(json!([])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/same"))
        .respond_with(ResponseTemplate::new(304).insert_header("x-poll-interval", "120"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/plain"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    let client = client(&server, leak(FakeTokens::always("t")));

    let Fetched::Modified(modified) = client.get(&Resource::path("/ok"), None).await.unwrap()
    else {
        panic!("expected a modified response");
    };
    let Fetched::NotModified { poll_interval, .. } = client
        .get(
            &Resource::path("/same"),
            Some(&Etag::new("\"x\"".to_owned())),
        )
        .await
        .unwrap()
    else {
        panic!("expected not modified");
    };
    let Fetched::Modified(plain) = client.get(&Resource::path("/plain"), None).await.unwrap()
    else {
        panic!("expected a modified response");
    };

    assert_eq!(modified.poll_interval, Some(time::Duration::seconds(90)));
    assert_eq!(poll_interval, Some(time::Duration::seconds(120)));
    assert_eq!(plain.poll_interval, None);
}
