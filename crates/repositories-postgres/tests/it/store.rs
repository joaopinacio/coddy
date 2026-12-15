use repositories::domain::{Owner, RepoName, RepoRef, Repository, RepositoryId};
use repositories::ports::RepositoryStore;
use repositories_postgres::PgRepositoryStore;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};

fn t0() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::days(20_000)
}

fn repository(id: i64, owner: &str, name: &str) -> Repository {
    Repository {
        id: RepositoryId(id),
        owner: Owner::parse(owner).unwrap(),
        name: RepoName::parse(name).unwrap(),
        default_branch: "main".to_owned(),
        private: false,
        fork: false,
    }
}

fn reference(owner: &str, name: &str) -> RepoRef {
    RepoRef::parse(owner, name).unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_selected_repository_is_stored_with_every_field(pool: PgPool) {
    let store = PgRepositoryStore::new(pool);
    let mut repo = repository(42, "octocat", "hello");
    repo.default_branch = "trunk".to_owned();
    repo.private = true;
    repo.fork = true;

    let monitored = store.select(&repo, t0()).await.unwrap();

    assert_eq!(monitored.repository, repo);
    assert_eq!(monitored.selected_at, t0());
    assert_eq!(store.list().await.unwrap(), vec![monitored]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn selecting_again_keeps_selected_at_and_refreshes_the_metadata(pool: PgPool) {
    let store = PgRepositoryStore::new(pool);
    store
        .select(&repository(42, "octocat", "hello"), t0())
        .await
        .unwrap();
    let mut renamed = repository(42, "octocat", "renamed");
    renamed.default_branch = "develop".to_owned();

    let second = store
        .select(&renamed, t0() + Duration::days(1))
        .await
        .unwrap();

    assert_eq!(second.selected_at, t0());
    assert_eq!(second.repository, renamed);
    assert_eq!(store.list().await.unwrap().len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn monitored_ids_lists_every_selected_repository(pool: PgPool) {
    let store = PgRepositoryStore::new(pool);
    store.select(&repository(1, "a", "x"), t0()).await.unwrap();
    store.select(&repository(2, "a", "y"), t0()).await.unwrap();

    let ids = store.monitored_ids().await.unwrap();

    assert_eq!(ids, [RepositoryId(1), RepositoryId(2)].into());
}

#[sqlx::test(migrations = "../../migrations")]
async fn unselecting_removes_only_that_repository_ignoring_case(pool: PgPool) {
    let store = PgRepositoryStore::new(pool);
    store
        .select(&repository(1, "Octocat", "Hello"), t0())
        .await
        .unwrap();
    store
        .select(&repository(2, "octocat", "other"), t0())
        .await
        .unwrap();

    store
        .unselect(&reference("octocat", "hello"))
        .await
        .unwrap();

    let left = store.list().await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].repository.id, RepositoryId(2));
}

#[sqlx::test(migrations = "../../migrations")]
async fn unselecting_an_unknown_repository_succeeds(pool: PgPool) {
    let store = PgRepositoryStore::new(pool);

    store.unselect(&reference("octocat", "nope")).await.unwrap();

    assert!(store.list().await.unwrap().is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_list_is_ordered_by_owner_then_name(pool: PgPool) {
    let store = PgRepositoryStore::new(pool);
    store
        .select(&repository(1, "zed", "a"), t0())
        .await
        .unwrap();
    store
        .select(&repository(2, "Alpha", "b"), t0())
        .await
        .unwrap();
    store
        .select(&repository(3, "alpha", "a"), t0())
        .await
        .unwrap();

    let ids: Vec<i64> = store
        .list()
        .await
        .unwrap()
        .iter()
        .map(|monitored| monitored.repository.id.0)
        .collect();

    assert_eq!(ids, vec![3, 2, 1]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_row_with_an_unsafe_name_is_an_error_not_a_repository(pool: PgPool) {
    let store = PgRepositoryStore::new(pool.clone());
    sqlx::query(
        "INSERT INTO monitored_repositories \
         (github_id, owner, name, default_branch, private, fork, selected_at) \
         VALUES (9, 'octocat', '../x', 'main', false, false, now())",
    )
    .execute(&pool)
    .await
    .unwrap();

    let error = store.list().await.unwrap_err();

    assert!(matches!(
        error,
        repositories::domain::RepositoryError::Unexpected(_)
    ));
}
