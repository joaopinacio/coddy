use reviews::domain::{
    InconclusiveReason, Owner, PullNumber, RepoName, RepositoryId, ReviewHead, ReviewId,
    ReviewQuery, ReviewStatus, Sha,
};
use reviews::ports::{ReviewStore, ReviewWriter};
use sqlx::PgPool;

use crate::support::{completion, finding, request, request_in, sha, started, store, t0};

#[sqlx::test(migrations = "../../migrations")]
async fn an_unknown_review_is_none(pool: PgPool) {
    assert!(store(&pool).get(ReviewId(42)).await.unwrap().is_none());
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_list_is_newest_first_with_finding_counts(pool: PgPool) {
    let store = store(&pool);
    let with_findings = started(&store, &request(1, 'a')).await;
    store
        .complete(
            &completion(&with_findings, vec![finding(3, "a"), finding(8, "b")]),
            t0(),
        )
        .await
        .unwrap();
    let queued = store.open(&request(2, 'a'), t0()).await.unwrap().review.id;
    let inconclusive = store.open(&request(3, 'a'), t0()).await.unwrap().review.id;
    store
        .conclude(inconclusive, InconclusiveReason::NoMergeBase, t0())
        .await
        .unwrap();

    let listed = store.list(&ReviewQuery::latest(10)).await.unwrap();

    let shown: Vec<_> = listed
        .iter()
        .map(|entry| {
            (
                entry.review.id,
                entry.review.status.name(),
                entry.finding_count,
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (inconclusive, "inconclusive", 0),
            (queued, "queued", 0),
            (with_findings.review, "completed", 2),
        ]
    );
    assert_eq!(
        listed[0].review.status,
        ReviewStatus::Inconclusive(InconclusiveReason::NoMergeBase)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_list_filters_by_repository_and_pull_request_ignoring_case(pool: PgPool) {
    let store = store(&pool);
    store.open(&request(1, 'a'), t0()).await.unwrap();
    store.open(&request(2, 'a'), t0()).await.unwrap();
    store
        .open(&request_in(8, "other", "repo", 1, 'a'), t0())
        .await
        .unwrap();

    let mut query = ReviewQuery::latest(10);
    query.repository = Some((
        Owner::parse("OctoCat").unwrap(),
        RepoName::parse("HELLO").unwrap(),
    ));
    assert_eq!(store.list(&query).await.unwrap().len(), 2);

    query.number = Some(PullNumber::new(2).unwrap());
    let found = store.list(&query).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].review.number.get(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_list_pages_with_a_cursor_and_caps_the_limit(pool: PgPool) {
    let store = store(&pool);
    for number in 1..=5 {
        store.open(&request(number, 'a'), t0()).await.unwrap();
    }

    let first = store.list(&ReviewQuery::latest(2)).await.unwrap();
    let mut next = ReviewQuery::latest(2);
    next.before = Some(first[1].review.id);
    let second = store.list(&next).await.unwrap();

    let numbers = |page: &[reviews::domain::ReviewSummary]| {
        page.iter()
            .map(|entry| entry.review.number.get())
            .collect::<Vec<_>>()
    };
    assert_eq!(numbers(&first), [5, 4]);
    assert_eq!(numbers(&second), [3, 2]);
    assert_eq!(ReviewQuery::latest(10_000).limit, ReviewQuery::MAX_LIMIT);
    assert_eq!(ReviewQuery::latest(0).limit, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn reviews_are_found_by_repository_pull_request_and_head_sha(pool: PgPool) {
    let store = store(&pool);
    let finished = started(&store, &request(1, 'a')).await;
    store
        .complete(&completion(&finished, vec![finding(3, "a")]), t0())
        .await
        .unwrap();
    let other_head = store.open(&request(1, 'c'), t0()).await.unwrap().review.id;
    store.open(&request(2, 'a'), t0()).await.unwrap();
    store
        .open(&request_in(9, "octocat", "hello", 1, 'a'), t0())
        .await
        .unwrap();
    let head = |repository: i64, number: i64, seed: char| ReviewHead {
        repository: RepositoryId(repository),
        number: PullNumber::new(number).unwrap(),
        head: Sha::parse(&sha(seed)).unwrap(),
    };

    let found = store
        .for_heads(&[
            head(7, 1, 'a'),
            head(7, 1, 'c'),
            head(7, 5, 'a'),
            head(7, 1, 'd'),
        ])
        .await
        .unwrap();

    let shown: Vec<_> = found
        .iter()
        .map(|entry| {
            (
                entry.review.id,
                entry.review.status.name(),
                entry.finding_count,
            )
        })
        .collect();
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown.contains(&(finished.review, "completed", 1)));
    assert!(shown.contains(&(other_head, "queued", 0)));
    assert!(store.for_heads(&[]).await.unwrap().is_empty());
}
