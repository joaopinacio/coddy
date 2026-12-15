use std::time::Duration;

use repo_cache::domain::{CommitSha, RepoKey};
use repo_cache::ports::RepoCache;
use repo_cache_git::{GitCacheConfig, GitRepoCache};
use tempfile::TempDir;

use crate::support::{FixedToken, Remotes, TOKEN, entries, file_cache, key, rev, write_script};

#[tokio::test]
async fn the_first_sync_creates_a_bare_repository_with_every_branch() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    let main = remote.commit("main", "a.txt", "one");
    let feature = remote.commit("feature", "b.txt", "two");
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);

    let path = cache.sync(&key("octocat", "hello")).await.unwrap();

    assert_eq!(path, cache_dir.path().join("octocat").join("hello.git"));
    assert!(path.join("HEAD").is_file());
    assert!(!path.join(".git").exists(), "the repository must be bare");
    assert_eq!(rev(&path, "refs/heads/main"), Some(main));
    assert_eq!(rev(&path, "refs/heads/feature"), Some(feature));
}

#[tokio::test]
async fn a_second_sync_fetches_new_commits_and_moves_updated_branches() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    remote.commit("main", "a.txt", "one");
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);
    let repo = key("octocat", "hello");
    let path = cache.sync(&repo).await.unwrap();

    let next = remote.commit("main", "a.txt", "two");
    let other = remote.commit("other", "c.txt", "three");
    let again = cache.sync(&repo).await.unwrap();

    assert_eq!(again, path);
    assert_eq!(rev(&path, "refs/heads/main"), Some(next));
    assert_eq!(rev(&path, "refs/heads/other"), Some(other));
}

#[tokio::test]
async fn a_force_push_and_a_deleted_branch_reach_the_cache() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    remote.commit("main", "a.txt", "one");
    remote.commit("gone", "g.txt", "doomed");
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);
    let repo = key("octocat", "hello");
    let path = cache.sync(&repo).await.unwrap();
    assert!(rev(&path, "refs/heads/gone").is_some());

    remote.delete_branch("gone");
    cache.sync(&repo).await.unwrap();

    assert_eq!(rev(&path, "refs/heads/gone"), None);
}

#[tokio::test]
async fn the_cache_config_holds_no_remote_url_and_no_hook() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    remote.commit("main", "a.txt", "one");
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);

    let path = cache.sync(&key("octocat", "hello")).await.unwrap();

    let config = std::fs::read_to_string(path.join("config")).unwrap();
    assert!(!config.contains("url"), "config: {config}");
    assert!(!config.contains(&remotes.file_url()), "config: {config}");
    let hooks = path.join("hooks");
    assert!(!hooks.exists() || std::fs::read_dir(hooks).unwrap().next().is_none());
}

#[tokio::test]
async fn an_empty_remote_syncs() {
    let remotes = Remotes::new();
    remotes.create("octocat", "empty");
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);

    let path = cache.sync(&key("octocat", "empty")).await.unwrap();

    assert!(path.join("HEAD").is_file());
}

#[tokio::test]
async fn has_commit_tells_a_cached_commit_from_an_unknown_one() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    let known = remote.commit("main", "a.txt", "one");
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);
    let repo = key("octocat", "hello");

    let before_sync = cache
        .has_commit(&repo, &CommitSha::parse(&known).unwrap())
        .await;
    cache.sync(&repo).await.unwrap();
    let after_sync = cache
        .has_commit(&repo, &CommitSha::parse(&known).unwrap())
        .await;
    let unknown = cache
        .has_commit(&repo, &CommitSha::parse(&"1".repeat(40)).unwrap())
        .await;

    assert!(!before_sync.unwrap());
    assert!(after_sync.unwrap());
    assert!(!unknown.unwrap());
}

#[tokio::test]
async fn a_relative_cache_root_syncs_and_finds_commits() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    let known = remote.commit("main", "a.txt", "one");
    let cache_dir = tempfile::Builder::new()
        .prefix("relative-root-")
        .tempdir_in(".")
        .unwrap();
    let relative = std::path::PathBuf::from(cache_dir.path().file_name().unwrap());
    let cache = GitRepoCache::new(
        GitCacheConfig::new(&relative, &remotes.file_url(), Duration::from_secs(60)).unwrap(),
        FixedToken(TOKEN),
    );
    let repo = key("octocat", "hello");

    let path = cache.sync(&repo).await.unwrap();
    let found = cache
        .has_commit(&repo, &CommitSha::parse(&known).unwrap())
        .await;

    assert!(
        path.is_absolute(),
        "the cache path must be absolute: {path:?}"
    );
    assert!(found.unwrap());
}

#[tokio::test]
async fn paths_stay_inside_the_cache_root_whatever_the_valid_name() {
    let cache_dir = TempDir::new().unwrap();
    let cache = GitRepoCache::new(
        GitCacheConfig::new(
            cache_dir.path(),
            "https://github.com",
            Duration::from_secs(1),
        )
        .unwrap(),
        FixedToken(TOKEN),
    );

    for (owner, name) in [
        ("octocat", ".github"),
        ("octocat", "..a"),
        ("Octo-Cat", "A..B"),
        ("o", "x.git"),
        ("o", "-"),
    ] {
        let Ok(repo) = RepoKey::parse(owner, name) else {
            continue;
        };
        let path = cache.path(&repo);
        let relative = path.strip_prefix(cache_dir.path()).unwrap();
        let parts: Vec<_> = relative.components().collect();
        assert_eq!(parts.len(), 2, "{owner}/{name}: {path:?}");
        assert!(
            parts
                .iter()
                .all(|part| matches!(part, std::path::Component::Normal(_))),
            "{owner}/{name}: {path:?}"
        );
    }
}

#[tokio::test]
async fn case_variants_of_a_name_share_one_cache_entry() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    remote.commit("main", "a.txt", "one");
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);

    let first = cache.sync(&key("octocat", "hello")).await.unwrap();

    assert_eq!(cache.path(&key("OctoCat", "Hello")), first);
}

#[tokio::test]
async fn syncs_of_one_repository_running_together_both_succeed() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    let sha = remote.commit("main", "a.txt", "one");
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);
    let repo = key("octocat", "hello");

    let (first, second, third) =
        tokio::join!(cache.sync(&repo), cache.sync(&repo), cache.sync(&repo));

    for path in [first.unwrap(), second.unwrap(), third.unwrap()] {
        assert_eq!(rev(&path, "refs/heads/main"), Some(sha.clone()));
    }
    assert_eq!(
        entries(cache_dir.path())
            .iter()
            .filter(|e| e.ends_with(".git"))
            .count(),
        1
    );
}

#[tokio::test]
async fn a_stale_incoming_directory_from_a_crash_is_replaced() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    let sha = remote.commit("main", "a.txt", "one");
    let cache_dir = TempDir::new().unwrap();
    let stale = cache_dir.path().join(".incoming/octocat/hello.git");
    std::fs::create_dir_all(stale.join("objects")).unwrap();
    std::fs::write(stale.join("junk"), "left by a crash").unwrap();
    let cache = file_cache(&cache_dir, &remotes);

    let path = cache.sync(&key("octocat", "hello")).await.unwrap();

    assert_eq!(rev(&path, "refs/heads/main"), Some(sha));
    assert!(!path.join("junk").exists());
    assert!(!stale.exists());
}

#[tokio::test]
async fn a_git_that_hangs_is_killed_and_leaves_no_cache_entry() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    remote.commit("main", "a.txt", "one");
    let cache_dir = TempDir::new().unwrap();
    let scripts = TempDir::new().unwrap();
    let hang = write_script(
        scripts.path(),
        "git",
        r#"case "$*" in *fetch*) exec sleep 30 ;; esac
exec git "$@""#,
    );
    let config = GitCacheConfig::new(
        cache_dir.path(),
        &remotes.file_url(),
        Duration::from_millis(1500),
    )
    .unwrap()
    .with_program(hang);
    let cache = GitRepoCache::new(config, FixedToken(TOKEN));
    let repo = key("octocat", "hello");

    let started = std::time::Instant::now();
    let outcome = cache.sync(&repo).await;

    assert!(
        matches!(outcome, Err(repo_cache::domain::CacheError::Unavailable(_))),
        "{outcome:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(!cache.path(&repo).exists());
    assert!(
        entries(cache_dir.path())
            .iter()
            .all(|entry| !entry.ends_with(".git")),
        "{:?}",
        entries(cache_dir.path())
    );
}

#[tokio::test]
async fn dropping_a_sync_midway_leaves_no_cache_entry_and_the_next_sync_recovers() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    let sha = remote.commit("main", "a.txt", "one");
    let cache_dir = TempDir::new().unwrap();
    let scripts = TempDir::new().unwrap();
    let hang = write_script(
        scripts.path(),
        "git",
        r#"case "$*" in *fetch*) exec sleep 30 ;; esac
exec git "$@""#,
    );
    let hanging = GitRepoCache::new(
        GitCacheConfig::new(
            cache_dir.path(),
            &remotes.file_url(),
            Duration::from_secs(60),
        )
        .unwrap()
        .with_program(hang),
        FixedToken(TOKEN),
    );
    let repo = key("octocat", "hello");

    let cut = tokio::time::timeout(Duration::from_millis(800), hanging.sync(&repo)).await;

    assert!(cut.is_err(), "the sync should still be running");
    assert!(!hanging.path(&repo).exists());
    let healthy = file_cache(&cache_dir, &remotes);
    let path = healthy.sync(&repo).await.unwrap();
    assert_eq!(rev(&path, "refs/heads/main"), Some(sha));
}
