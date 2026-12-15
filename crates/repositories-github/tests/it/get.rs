use github_api::domain::GithubError;
use repositories::domain::{RepositoryError, RepositoryId};
use serde_json::json;

use crate::support::{Answer, FakeApi, get, github_repo, page};

#[tokio::test]
async fn returns_the_canonical_name_github_reports() {
    let api = FakeApi::default().with(
        "/repos/octocat/hello",
        page(github_repo(10, "Octocat", "Hello")),
    );

    let found = get(api, "octocat", "hello").await.unwrap();

    assert_eq!(found.id, RepositoryId(10));
    assert_eq!(found.owner.as_str(), "Octocat");
    assert_eq!(found.name.as_str(), "Hello");
}

#[tokio::test]
async fn records_the_fork_flag_without_rejecting() {
    let mut body = github_repo(10, "octocat", "hello");
    body["fork"] = json!(true);
    let api = FakeApi::default().with("/repos/octocat/hello", page(body));

    assert!(get(api, "octocat", "hello").await.unwrap().fork);
}

#[tokio::test]
async fn not_found_and_forbidden_both_mean_not_accessible() {
    for failure in [(|| GithubError::NotFound) as fn() -> GithubError, || {
        GithubError::Forbidden
    }] {
        let api = FakeApi::default().with("/repos/octocat/hello", Answer::Fail(failure));

        let error = get(api, "octocat", "hello").await.unwrap_err();

        assert!(matches!(error, RepositoryError::NotFound));
    }
}

#[tokio::test]
async fn a_moved_repository_is_unavailable_not_followed() {
    let api = FakeApi::default().with(
        "/repos/octocat/hello",
        Answer::Fail(|| GithubError::Status(301)),
    );

    let error = get(api, "octocat", "hello").await.unwrap_err();

    assert!(matches!(error, RepositoryError::Unavailable(_)));
}

#[tokio::test]
async fn a_name_github_returns_that_is_unsafe_is_unexpected() {
    let api = FakeApi::default().with(
        "/repos/octocat/hello",
        page(github_repo(10, "octocat", "..")),
    );

    let error = get(api, "octocat", "hello").await.unwrap_err();

    assert!(matches!(error, RepositoryError::Unexpected(_)));
}
