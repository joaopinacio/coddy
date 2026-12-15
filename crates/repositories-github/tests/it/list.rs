use github_api::domain::GithubError;
use repositories::domain::{RepositoryError, RepositoryId};
use serde_json::json;

use crate::support::{Answer, FIRST_PAGE, FakeApi, github_repo, list, page, rate_limited};

type Failure = fn() -> GithubError;

#[tokio::test]
async fn lists_the_repositories_with_the_fields_the_domain_needs() {
    let mut fork = github_repo(2, "acme", "forked");
    fork["fork"] = json!(true);
    fork["private"] = json!(true);
    fork["default_branch"] = json!("trunk");
    let api = FakeApi::default().with(
        FIRST_PAGE,
        page(json!([github_repo(1, "octocat", "hello"), fork])),
    );

    let listed = list(api).await.unwrap();

    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, RepositoryId(1));
    assert_eq!(listed[0].owner.as_str(), "octocat");
    assert_eq!(listed[0].name.as_str(), "hello");
    assert_eq!(listed[0].default_branch, "main");
    assert!(!listed[0].fork && !listed[0].private);
    assert!(listed[1].fork && listed[1].private);
    assert_eq!(listed[1].default_branch, "trunk");
}

#[tokio::test]
async fn follows_the_next_link_across_pages() {
    let second = "/user/repos?page=2&per_page=100";
    let api = FakeApi::default()
        .with(
            FIRST_PAGE,
            Answer::Page {
                body: json!([github_repo(1, "a", "one")]),
                next: Some(second),
            },
        )
        .with(second, page(json!([github_repo(2, "a", "two")])));

    let listed = list(api).await.unwrap();

    let ids: Vec<i64> = listed.iter().map(|repository| repository.id.0).collect();
    assert_eq!(ids, vec![1, 2]);
}

#[tokio::test]
async fn skips_a_repository_whose_name_is_unsafe_to_use_as_a_path() {
    let api = FakeApi::default().with(
        FIRST_PAGE,
        page(json!([
            github_repo(1, "a", "ok"),
            github_repo(2, "a", "bad name")
        ])),
    );

    let listed = list(api).await.unwrap();

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, RepositoryId(1));
}

#[tokio::test]
async fn an_empty_account_lists_nothing() {
    let api = FakeApi::default().with(FIRST_PAGE, page(json!([])));

    assert!(list(api).await.unwrap().is_empty());
}

#[tokio::test]
async fn github_errors_map_to_repository_errors() {
    let cases: [(Failure, &str); 5] = [
        (|| GithubError::NotConnected, "not_connected"),
        (|| GithubError::ReauthenticationRequired, "reauthentication"),
        (|| GithubError::Unauthorized, "reauthentication"),
        (rate_limited, "unavailable"),
        (|| GithubError::Status(502), "unavailable"),
    ];
    for (failure, expected) in cases {
        let api = FakeApi::default().with(FIRST_PAGE, Answer::Fail(failure));

        let error = list(api).await.unwrap_err();

        let actual = match error {
            RepositoryError::NotConnected => "not_connected",
            RepositoryError::ReauthenticationRequired => "reauthentication",
            RepositoryError::Unavailable(_) => "unavailable",
            other => panic!("unexpected {other:?} for {expected}"),
        };
        assert_eq!(actual, expected);
    }
}

#[tokio::test]
async fn a_body_that_is_not_a_repository_list_is_unexpected() {
    let api = FakeApi::default().with(FIRST_PAGE, page(json!({"message": "oops"})));

    let error = list(api).await.unwrap_err();

    assert!(matches!(error, RepositoryError::Unexpected(_)));
}
