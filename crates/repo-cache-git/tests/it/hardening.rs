use std::time::Duration;

use repo_cache::domain::CacheError;
use repo_cache::ports::RepoCache;
use repo_cache_git::{GitCacheConfig, GitRepoCache};
use tempfile::TempDir;

use crate::support::{FixedToken, Remotes, TOKEN, entries, file_cache, git, key, write_script};

#[tokio::test]
async fn git_runs_with_hooks_submodules_and_foreign_protocols_switched_off() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    remote.commit("main", "a.txt", "one");
    let cache_dir = TempDir::new().unwrap();
    let scripts = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    let probe = write_script(
        scripts.path(),
        "git",
        &format!(
            "git config --list >> {logs}/config.log\nexec git \"$@\"",
            logs = logs.path().display()
        ),
    );
    let cache = GitRepoCache::new(
        GitCacheConfig::new(
            cache_dir.path(),
            &remotes.file_url(),
            Duration::from_secs(60),
        )
        .unwrap()
        .with_program(probe),
        FixedToken(TOKEN),
    );

    cache.sync(&key("octocat", "hello")).await.unwrap();

    let seen = std::fs::read_to_string(logs.path().join("config.log")).unwrap();
    for expected in [
        "core.hookspath=/dev/null",
        "protocol.allow=never",
        "protocol.file.allow=always",
        "transfer.fsckobjects=true",
        "fetch.recursesubmodules=false",
        "gc.autodetach=false",
    ] {
        assert!(seen.contains(expected), "missing {expected}:\n{seen}");
    }
    assert!(!seen.contains("protocol.https.allow"), "{seen}");
}

#[tokio::test]
async fn an_object_that_fails_the_integrity_check_is_refused() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    remote.commit("main", "a.txt", "one");
    let tree = git(&remote.bare, &["rev-parse", "main^{tree}"]);
    let bad = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "printf 'tree {tree}\\nauthor not an author line\\n\\nbroken\\n' | git --git-dir {} hash-object -t commit -w --stdin --literally",
            remote.bare.display()
        ))
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    let bad = String::from_utf8(bad.stdout).unwrap().trim().to_owned();
    git(&remote.bare, &["update-ref", "refs/heads/evil", &bad]);
    let cache_dir = TempDir::new().unwrap();
    let cache = file_cache(&cache_dir, &remotes);
    let repo = key("octocat", "hello");

    let outcome = cache.sync(&repo).await;

    assert!(
        matches!(outcome, Err(CacheError::Unexpected(_))),
        "{outcome:?}"
    );
    assert!(!cache.path(&repo).exists());
    assert!(
        entries(cache_dir.path())
            .iter()
            .all(|entry| !entry.ends_with(".git")),
        "{:?}",
        entries(cache_dir.path())
    );
}
