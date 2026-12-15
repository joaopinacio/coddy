use github_auth::domain::{AccessToken, AuthError, GithubLogin};
use github_auth::ports::GithubOAuth;
use serde_json::json;
use wiremock::matchers::{header, header_exists, method, path};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{client, server};

fn token() -> AccessToken {
    AccessToken::new("gho_access".to_owned())
}

#[tokio::test]
async fn fetches_the_login_with_the_required_headers() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", "Bearer gho_access"))
        .and(header("accept", "application/vnd.github+json"))
        .and(header("x-github-api-version", "2022-11-28"))
        .and(header_exists("user-agent"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"login": "octocat", "id": 1})),
        )
        .expect(1)
        .mount(&server)
        .await;

    let login = client(&server).fetch_login(&token()).await.unwrap();

    assert_eq!(login, GithubLogin("octocat".to_owned()));
}

#[tokio::test]
async fn an_unauthorized_token_is_unexpected_after_a_fresh_login() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;

    let result = client(&server).fetch_login(&token()).await;

    assert!(matches!(result, Err(AuthError::Unexpected(_))));
}

#[tokio::test]
async fn a_server_error_while_fetching_the_login_is_unavailable() {
    let server = server().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&server)
        .await;

    let result = client(&server).fetch_login(&token()).await;

    assert!(matches!(result, Err(AuthError::Unavailable(_))));
}
