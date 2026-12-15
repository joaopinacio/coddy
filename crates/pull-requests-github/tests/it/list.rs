use pull_requests::domain::{Listing, PullNumber, PullRequestId, PullState, RepositoryId};
use serde_json::json;
use time::Duration;

use crate::support::{FIRST_PAGE, FakeApi, Page, list, page, pull, sha};

fn changed(
    listing: Listing,
) -> (
    Vec<pull_requests::domain::PullRequest>,
    Option<String>,
    Option<Duration>,
) {
    let Listing::Changed {
        pull_requests,
        etag,
        poll_interval,
    } = listing
    else {
        panic!("expected a changed listing");
    };
    (
        pull_requests,
        etag.map(|etag| etag.as_str().to_owned()),
        poll_interval,
    )
}

#[tokio::test]
async fn asks_for_open_pull_requests_in_a_stable_page_with_the_stored_etag() {
    let api = FakeApi::default().page(page(json!([])));

    list(&api, Some("\"e1\"")).await.unwrap();

    assert_eq!(
        api.calls(),
        [(FIRST_PAGE.to_owned(), Some("\"e1\"".to_owned()))]
    );
}

#[tokio::test]
async fn maps_every_field_the_domain_needs() {
    let api = FakeApi::default().page(Page {
        etag: Some("\"e2\""),
        poll_interval: Some(Duration::seconds(60)),
        ..page(json!([pull(12, 'a')]))
    });

    let (pulls, etag, interval) = changed(list(&api, None).await.unwrap());

    assert_eq!(etag.as_deref(), Some("\"e2\""));
    assert_eq!(interval, Some(Duration::seconds(60)));
    let pull = &pulls[0];
    assert_eq!(pull.id, PullRequestId(1012));
    assert_eq!(pull.number, PullNumber::new(12).unwrap());
    assert_eq!(pull.repository_id, RepositoryId(7));
    assert_eq!(pull.title, "change 12");
    assert_eq!(pull.author.as_deref(), Some("hubot"));
    assert_eq!(pull.base.name, "main");
    assert_eq!(pull.base.sha.as_str(), sha('b'));
    assert_eq!(pull.head.name, "feature");
    assert_eq!(pull.head.sha.as_str(), sha('a'));
    assert_eq!(pull.head_repository_id, Some(RepositoryId(7)));
    assert_eq!(pull.state, PullState::Open);
    assert!(!pull.draft);
    assert_eq!(pull.skip_reason(), None);
}

#[tokio::test]
async fn reads_drafts_forks_deleted_forks_and_ghost_authors() {
    let mut draft = pull(1, 'a');
    draft["draft"] = json!(true);
    let mut fork = pull(2, 'a');
    fork["head"]["repo"] = json!({ "id": 99, "name": "hello" });
    let mut deleted = pull(3, 'a');
    deleted["head"]["repo"] = json!(null);
    let mut ghost = pull(4, 'a');
    ghost["user"] = json!(null);
    let mut old = pull(5, 'a');
    old.as_object_mut().unwrap().remove("draft");
    let api = FakeApi::default().page(page(json!([draft, fork, deleted, ghost, old])));

    let (pulls, ..) = changed(list(&api, None).await.unwrap());

    assert!(pulls[0].draft);
    assert_eq!(pulls[1].head_repository_id, Some(RepositoryId(99)));
    assert_eq!(pulls[2].head_repository_id, None);
    assert_eq!(pulls[3].author, None);
    assert!(!pulls[4].draft);
}

#[tokio::test]
async fn follows_the_next_link_without_an_etag_and_keeps_the_first_page_etag() {
    let second = "/repositories/7/pulls?state=open&page=2";
    let api = FakeApi::default()
        .page(Page {
            next: Some(second),
            etag: Some("\"first\""),
            poll_interval: Some(Duration::seconds(30)),
            ..page(json!([pull(1, 'a')]))
        })
        .page(Page {
            etag: Some("\"second\""),
            ..page(json!([pull(2, 'a')]))
        });

    let (pulls, etag, interval) = changed(list(&api, Some("\"old\"")).await.unwrap());

    let numbers: Vec<i64> = pulls.iter().map(|pull| pull.number.get()).collect();
    assert_eq!(numbers, [1, 2]);
    assert_eq!(etag.as_deref(), Some("\"first\""));
    assert_eq!(interval, Some(Duration::seconds(30)));
    assert_eq!(
        api.calls(),
        [
            (FIRST_PAGE.to_owned(), Some("\"old\"".to_owned())),
            (second.to_owned(), None)
        ]
    );
}

#[tokio::test]
async fn not_modified_is_an_unchanged_listing_with_the_poll_interval() {
    let api = FakeApi::default().not_modified(Some(Duration::seconds(75)));

    let listing = list(&api, Some("\"e1\"")).await.unwrap();

    assert_eq!(
        listing,
        Listing::Unchanged {
            poll_interval: Some(Duration::seconds(75))
        }
    );
}

#[tokio::test]
async fn a_pull_request_that_cannot_be_modeled_is_skipped_and_the_rest_kept() {
    let mut bad_sha = pull(1, 'a');
    bad_sha["head"]["sha"] = json!("not-a-sha");
    let mut bad_number = pull(2, 'a');
    bad_number["number"] = json!(0);
    let mut no_head = pull(3, 'a');
    no_head.as_object_mut().unwrap().remove("head");
    let api = FakeApi::default().page(page(json!([bad_sha, bad_number, no_head, pull(4, 'a')])));

    let (pulls, ..) = changed(list(&api, None).await.unwrap());

    let numbers: Vec<i64> = pulls.iter().map(|pull| pull.number.get()).collect();
    assert_eq!(numbers, [4]);
}

#[tokio::test]
async fn a_body_that_is_not_a_list_is_an_unexpected_error() {
    let api = FakeApi::default().page(page(json!({"message": "oops"})));

    let error = list(&api, None).await.unwrap_err();

    assert!(matches!(
        error,
        pull_requests::domain::PullRequestError::Unexpected(_)
    ));
}
