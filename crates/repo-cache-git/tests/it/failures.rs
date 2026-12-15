use repo_cache::domain::{CacheError, TokenError};
use repo_cache::ports::RepoCache;
use repo_cache_git::{GitCacheConfig, GitRepoCache};
use tempfile::TempDir;

use crate::support::{FailingToken, FixedToken, Remotes, TOKEN, entries, file_cache, key};

type MakeError = fn() -> TokenError;

#[tokio::test]
async fn a_missing_remote_is_not_found_and_leaves_nothing_behind() {
    let remotes = Remotes::new();
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);
    let repo = key("octocat", "ghost");

    let outcome = cache.sync(&repo).await;

    assert!(matches!(outcome, Err(CacheError::NotFound)), "{outcome:?}");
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
async fn a_remote_deleted_after_the_first_sync_is_not_found() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    remote.commit("main", "a.txt", "one");
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);
    let repo = key("octocat", "hello");
    let path = cache.sync(&repo).await.unwrap();
    std::fs::remove_dir_all(&remote.bare).unwrap();

    let outcome = cache.sync(&repo).await;

    assert!(matches!(outcome, Err(CacheError::NotFound)), "{outcome:?}");
    assert!(path.join("HEAD").is_file(), "the cache stays in place");
}

#[tokio::test]
async fn a_program_that_cannot_start_is_an_unexpected_error() {
    let remotes = Remotes::new();
    let cache_dir = TempDir::new().unwrap();
    let config = GitCacheConfig::new(
        cache_dir.path(),
        &remotes.file_url(),
        std::time::Duration::from_secs(5),
    )
    .unwrap()
    .with_program("/nonexistent/git");
    let cache = GitRepoCache::new(config, FixedToken(TOKEN));

    let outcome = cache.sync(&key("octocat", "hello")).await;

    assert!(
        matches!(outcome, Err(CacheError::Unexpected(_))),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn token_failures_map_to_cache_errors_without_running_git() {
    let cache_dir = TempDir::new().unwrap();
    let repo = key("octocat", "hello");
    let cases: [(MakeError, &str); 4] = [
        (|| TokenError::NotConnected, "unauthorized"),
        (|| TokenError::ReauthenticationRequired, "unauthorized"),
        (
            || TokenError::Unavailable(anyhow::anyhow!("down")),
            "unavailable",
        ),
        (
            || TokenError::Unexpected(anyhow::anyhow!("bug")),
            "unexpected",
        ),
    ];

    for (make, expected) in cases {
        let config = GitCacheConfig::new(
            cache_dir.path(),
            "https://github.com",
            std::time::Duration::from_secs(5),
        )
        .unwrap()
        .with_program("/nonexistent/git");
        let cache = GitRepoCache::new(config, FailingToken(make));

        let outcome = cache.sync(&repo).await;

        let seen = match outcome {
            Err(CacheError::Unauthorized) => "unauthorized",
            Err(CacheError::Unavailable(_)) => "unavailable",
            Err(CacheError::Unexpected(error)) if error.to_string().contains("bug") => "unexpected",
            other => panic!("{expected}: {other:?}"),
        };
        assert_eq!(seen, expected);
    }
}

#[test]
fn only_http_https_and_file_base_urls_are_accepted() {
    let root = std::path::Path::new("/tmp/x");
    let timeout = std::time::Duration::from_secs(1);

    for url in [
        "https://github.com",
        "https://github.com/",
        "http://127.0.0.1:9",
        "file:///srv/remotes",
    ] {
        assert!(GitCacheConfig::new(root, url, timeout).is_ok(), "{url}");
    }
    for url in [
        "",
        "github.com",
        "ssh://git@github.com",
        "git://github.com",
        "ext::sh -c id",
        "/srv/remotes",
        "https://user:pass@github.com",
        "https://github.com?x=1",
    ] {
        assert!(GitCacheConfig::new(root, url, timeout).is_err(), "{url}");
    }
}
