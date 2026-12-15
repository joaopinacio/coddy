use pull_requests::domain::{
    Branch, ListEtag, Owner, PollState, PullListQuery, PullNumber, PullRequest, PullRequestError,
    PullRequestId, PullState, RepoName, RepositoryId,
};
use pull_requests::ports::{PullRequestReader, PullRequestStore};
use pull_requests_postgres::PgPullRequestStore;
use sqlx::{PgPool, Row};
use time::{Duration, OffsetDateTime};

const REPO: RepositoryId = RepositoryId(7);
const OTHER: RepositoryId = RepositoryId(8);

fn t0() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::days(20_000)
}

fn sha(seed: char) -> String {
    seed.to_string().repeat(40)
}

async fn monitor(pool: &PgPool, id: i64) {
    sqlx::query(
        "INSERT INTO monitored_repositories \
         (github_id, owner, name, default_branch, private, fork, selected_at) \
         VALUES ($1, 'octocat', $2, 'main', false, false, $3)",
    )
    .bind(id)
    .bind(format!("repo{id}"))
    .bind(t0())
    .execute(pool)
    .await
    .unwrap();
}

fn pull(repository: RepositoryId, number: i64, head: char) -> PullRequest {
    PullRequest {
        id: PullRequestId(repository.0 * 1000 + number),
        number: PullNumber::new(number).unwrap(),
        repository_id: repository,
        title: format!("change {number}"),
        author: Some("hubot".to_owned()),
        base: Branch::new("main", &sha('b')).unwrap(),
        head: Branch::new("feature", &sha(head)).unwrap(),
        head_repository_id: Some(repository),
        state: PullState::Open,
        draft: false,
    }
}

fn polled(etag: &str, not_before: Option<OffsetDateTime>) -> PollState {
    PollState {
        etag: Some(ListEtag::new(etag.to_owned())),
        not_before,
    }
}

async fn states(pool: &PgPool, repository: RepositoryId) -> Vec<(i64, String, String, bool)> {
    sqlx::query(
        "SELECT number, head_sha, state, draft FROM pull_requests \
         WHERE repository_id = $1 ORDER BY number",
    )
    .bind(repository.0)
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|row| {
        (
            row.get("number"),
            row.get("head_sha"),
            row.get("state"),
            row.get("draft"),
        )
    })
    .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_field_of_a_pull_request_is_stored(pool: PgPool) {
    monitor(&pool, 7).await;
    let store = PgPullRequestStore::new(pool.clone());
    let mut forked = pull(REPO, 2, 'a');
    forked.head_repository_id = None;
    forked.author = None;
    forked.draft = true;

    store
        .record_listing(
            REPO,
            &[pull(REPO, 1, 'a'), forked],
            &polled("\"e\"", None),
            t0(),
        )
        .await
        .unwrap();

    let row = sqlx::query(
        "SELECT github_id, title, author_login, base_ref, base_sha, head_ref, head_sha, \
                head_repository_id, state, draft, last_seen_at \
         FROM pull_requests WHERE number = 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.get::<i64, _>("github_id"), 7001);
    assert_eq!(row.get::<String, _>("title"), "change 1");
    assert_eq!(
        row.get::<Option<String>, _>("author_login").as_deref(),
        Some("hubot")
    );
    assert_eq!(row.get::<String, _>("base_ref"), "main");
    assert_eq!(row.get::<String, _>("base_sha"), sha('b'));
    assert_eq!(row.get::<String, _>("head_ref"), "feature");
    assert_eq!(row.get::<String, _>("head_sha"), sha('a'));
    assert_eq!(row.get::<Option<i64>, _>("head_repository_id"), Some(7));
    assert_eq!(row.get::<String, _>("state"), "open");
    assert!(!row.get::<bool, _>("draft"));
    assert_eq!(row.get::<OffsetDateTime, _>("last_seen_at"), t0());
    let second = sqlx::query(
        "SELECT author_login, head_repository_id, draft FROM pull_requests WHERE number = 2",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(second.get::<Option<String>, _>("author_login"), None);
    assert_eq!(second.get::<Option<i64>, _>("head_repository_id"), None);
    assert!(second.get::<bool, _>("draft"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_head_sha_updates_the_same_row_and_refreshes_last_seen(pool: PgPool) {
    monitor(&pool, 7).await;
    let store = PgPullRequestStore::new(pool.clone());
    store
        .record_listing(REPO, &[pull(REPO, 1, 'a')], &polled("\"e1\"", None), t0())
        .await
        .unwrap();
    let mut ready = pull(REPO, 1, 'c');
    ready.title = "renamed".to_owned();

    store
        .record_listing(
            REPO,
            &[ready],
            &polled("\"e2\"", None),
            t0() + Duration::minutes(1),
        )
        .await
        .unwrap();

    assert_eq!(
        states(&pool, REPO).await,
        [(1, sha('c'), "open".to_owned(), false)]
    );
    let seen: OffsetDateTime = sqlx::query_scalar("SELECT last_seen_at FROM pull_requests")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(seen, t0() + Duration::minutes(1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn open_pull_requests_missing_from_the_listing_are_marked_closed(pool: PgPool) {
    monitor(&pool, 7).await;
    monitor(&pool, 8).await;
    let store = PgPullRequestStore::new(pool.clone());
    store
        .record_listing(
            REPO,
            &[pull(REPO, 1, 'a'), pull(REPO, 2, 'a')],
            &polled("\"e1\"", None),
            t0(),
        )
        .await
        .unwrap();
    store
        .record_listing(OTHER, &[pull(OTHER, 1, 'a')], &polled("\"o1\"", None), t0())
        .await
        .unwrap();

    store
        .record_listing(
            REPO,
            &[pull(REPO, 2, 'a')],
            &polled("\"e2\"", None),
            t0() + Duration::minutes(1),
        )
        .await
        .unwrap();

    assert_eq!(
        states(&pool, REPO).await,
        [
            (1, sha('a'), "closed".to_owned(), false),
            (2, sha('a'), "open".to_owned(), false)
        ]
    );
    assert_eq!(
        states(&pool, OTHER).await,
        [(1, sha('a'), "open".to_owned(), false)]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_empty_listing_closes_everything_that_was_open(pool: PgPool) {
    monitor(&pool, 7).await;
    let store = PgPullRequestStore::new(pool.clone());
    store
        .record_listing(REPO, &[pull(REPO, 1, 'a')], &polled("\"e1\"", None), t0())
        .await
        .unwrap();

    store
        .record_listing(REPO, &[], &polled("\"e2\"", None), t0())
        .await
        .unwrap();

    assert_eq!(
        states(&pool, REPO).await,
        [(1, sha('a'), "closed".to_owned(), false)]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_poll_state_round_trips_and_defaults_to_empty(pool: PgPool) {
    monitor(&pool, 7).await;
    let store = PgPullRequestStore::new(pool);
    assert_eq!(store.poll_state(REPO).await.unwrap(), PollState::default());
    let until = t0() + Duration::seconds(90);

    store
        .record_listing(REPO, &[], &polled("\"e1\"", Some(until)), t0())
        .await
        .unwrap();

    assert_eq!(
        store.poll_state(REPO).await.unwrap(),
        polled("\"e1\"", Some(until))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn deferring_keeps_the_etag_and_sets_or_clears_the_gate(pool: PgPool) {
    monitor(&pool, 7).await;
    let store = PgPullRequestStore::new(pool);
    store
        .record_listing(REPO, &[], &polled("\"e1\"", None), t0())
        .await
        .unwrap();
    let until = t0() + Duration::minutes(5);

    store.defer(REPO, Some(until), t0()).await.unwrap();
    assert_eq!(
        store.poll_state(REPO).await.unwrap(),
        polled("\"e1\"", Some(until))
    );

    store.defer(REPO, None, t0()).await.unwrap();
    assert_eq!(
        store.poll_state(REPO).await.unwrap(),
        polled("\"e1\"", None)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn deferring_a_repository_never_polled_creates_its_state(pool: PgPool) {
    monitor(&pool, 7).await;
    let store = PgPullRequestStore::new(pool);
    let until = t0() + Duration::minutes(5);

    store.defer(REPO, Some(until), t0()).await.unwrap();

    assert_eq!(
        store.poll_state(REPO).await.unwrap(),
        PollState {
            etag: None,
            not_before: Some(until)
        }
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn recording_for_an_unmonitored_repository_fails_and_writes_nothing(pool: PgPool) {
    let store = PgPullRequestStore::new(pool.clone());

    let recorded = store
        .record_listing(REPO, &[pull(REPO, 1, 'a')], &polled("\"e1\"", None), t0())
        .await;
    let deferred = store.defer(REPO, Some(t0()), t0()).await;

    assert!(matches!(recorded, Err(PullRequestError::RepositoryGone)));
    assert!(matches!(deferred, Err(PullRequestError::RepositoryGone)));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM pull_requests")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn unselecting_a_repository_removes_its_pull_requests_and_poll_state(pool: PgPool) {
    monitor(&pool, 7).await;
    let store = PgPullRequestStore::new(pool.clone());
    store
        .record_listing(REPO, &[pull(REPO, 1, 'a')], &polled("\"e1\"", None), t0())
        .await
        .unwrap();

    sqlx::query("DELETE FROM monitored_repositories WHERE github_id = 7")
        .execute(&pool)
        .await
        .unwrap();

    assert!(states(&pool, REPO).await.is_empty());
    assert_eq!(store.poll_state(REPO).await.unwrap(), PollState::default());
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_etag_of_one_repository_never_leaks_into_another(pool: PgPool) {
    monitor(&pool, 7).await;
    monitor(&pool, 8).await;
    let store = PgPullRequestStore::new(pool);

    store
        .record_listing(REPO, &[], &polled("\"seven\"", None), t0())
        .await
        .unwrap();

    assert_eq!(store.poll_state(OTHER).await.unwrap(), PollState::default());
}

fn first_page(limit: u32) -> PullListQuery {
    PullListQuery {
        before: None,
        limit,
    }
}

fn names(repository: &str) -> (Owner, RepoName) {
    (
        Owner::parse("octocat").unwrap(),
        RepoName::parse(repository).unwrap(),
    )
}

#[sqlx::test(migrations = "../../migrations")]
async fn stored_pull_requests_are_listed_newest_number_first_with_every_field(pool: PgPool) {
    monitor(&pool, 7).await;
    monitor(&pool, 8).await;
    let store = PgPullRequestStore::new(pool.clone());
    let mut closed = pull(REPO, 3, 'c');
    closed.state = PullState::Closed;
    closed.draft = true;
    closed.author = None;
    store
        .record_listing(
            REPO,
            &[pull(REPO, 1, 'a'), pull(REPO, 2, 'b'), closed],
            &polled("\"e\"", None),
            t0(),
        )
        .await
        .unwrap();
    store
        .record_listing(OTHER, &[pull(OTHER, 1, 'a')], &polled("\"o\"", None), t0())
        .await
        .unwrap();
    let (owner, name) = names("repo7");

    let listed = store.list(&owner, &name, &first_page(10)).await.unwrap();

    assert_eq!(listed.repository, REPO);
    let numbers: Vec<_> = listed.items.iter().map(|item| item.number.get()).collect();
    assert_eq!(numbers, [3, 2, 1]);
    let newest = &listed.items[0];
    assert_eq!(newest.title, "change 3");
    assert_eq!(newest.author, None);
    assert_eq!(newest.state, PullState::Closed);
    assert!(newest.draft);
    assert_eq!(newest.base, Branch::new("main", &sha('b')).unwrap());
    assert_eq!(newest.head, Branch::new("feature", &sha('c')).unwrap());
    assert_eq!(newest.last_seen_at, t0());
    assert_eq!(listed.items[2].author.as_deref(), Some("hubot"));
    assert_eq!(listed.items[2].state, PullState::Open);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_repository_is_matched_ignoring_case_and_pages_by_number(pool: PgPool) {
    monitor(&pool, 7).await;
    let store = PgPullRequestStore::new(pool.clone());
    let all: Vec<_> = (1..=5).map(|number| pull(REPO, number, 'a')).collect();
    store
        .record_listing(REPO, &all, &polled("\"e\"", None), t0())
        .await
        .unwrap();
    let owner = Owner::parse("OCTOCAT").unwrap();
    let name = RepoName::parse("Repo7").unwrap();

    let first = store.list(&owner, &name, &first_page(2)).await.unwrap();
    let second = store
        .list(
            &owner,
            &name,
            &PullListQuery {
                before: Some(PullNumber::new(4).unwrap()),
                limit: 2,
            },
        )
        .await
        .unwrap();

    let numbers = |listed: &pull_requests::domain::StoredPullRequests| {
        listed
            .items
            .iter()
            .map(|item| item.number.get())
            .collect::<Vec<_>>()
    };
    assert_eq!(numbers(&first), [5, 4]);
    assert_eq!(numbers(&second), [3, 2]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repository_that_is_not_monitored_is_gone_and_a_monitored_one_may_be_empty(pool: PgPool) {
    monitor(&pool, 7).await;
    let store = PgPullRequestStore::new(pool);
    let (owner, missing) = names("nothing");
    let (_, empty) = names("repo7");

    let gone = store
        .list(&owner, &missing, &first_page(5))
        .await
        .unwrap_err();
    let none = store.list(&owner, &empty, &first_page(5)).await.unwrap();

    assert!(matches!(gone, PullRequestError::RepositoryGone), "{gone:?}");
    assert!(none.items.is_empty());
}
