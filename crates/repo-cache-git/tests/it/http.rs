use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use repo_cache::domain::CacheError;
use repo_cache::ports::RepoCache;
use repo_cache_git::{GitCacheConfig, GitRepoCache};
use tempfile::TempDir;
use wiremock::matchers::any;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::support::{
    FixedToken, Remotes, TOKEN, TOKEN_AS_BASIC, contains_text, key, rev, write_script,
};

struct DumbGit {
    root: PathBuf,
    required: Option<String>,
    seen: Arc<Mutex<Vec<Option<String>>>>,
}

impl Respond for DumbGit {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let given = request
            .headers
            .get("authorization")
            .map(|value| value.to_str().unwrap().to_owned());
        self.seen.lock().unwrap().push(given.clone());
        if self.required.is_some() && given != self.required {
            return ResponseTemplate::new(401)
                .insert_header("www-authenticate", "Basic realm=\"test\"");
        }
        let relative = request.url.path().trim_start_matches('/');
        match std::fs::read(self.root.join(relative)) {
            Ok(bytes) => ResponseTemplate::new(200).set_body_bytes(bytes),
            Err(_) => ResponseTemplate::new(404),
        }
    }
}

async fn serve(
    remotes: &Remotes,
    required: Option<&str>,
) -> (MockServer, Arc<Mutex<Vec<Option<String>>>>) {
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(any())
        .respond_with(DumbGit {
            root: remotes.root().to_path_buf(),
            required: required.map(str::to_owned),
            seen: Arc::clone(&seen),
        })
        .mount(&server)
        .await;
    (server, seen)
}

fn http_cache(cache_dir: &TempDir, base: &str) -> GitRepoCache<FixedToken> {
    GitRepoCache::new(
        GitCacheConfig::new(cache_dir.path(), base, Duration::from_secs(60)).unwrap(),
        FixedToken(TOKEN),
    )
}

#[tokio::test]
async fn the_token_reaches_the_server_only_as_basic_credentials() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    let sha = remote.commit("main", "a.txt", "one");
    let required = format!("Basic {TOKEN_AS_BASIC}");
    let (server, seen) = serve(&remotes, Some(&required)).await;
    let cache_dir = TempDir::new().unwrap();
    let cache = http_cache(&cache_dir, &server.uri());

    let path = cache.sync(&key("octocat", "hello")).await.unwrap();

    assert_eq!(rev(&path, "refs/heads/main"), Some(sha));
    let seen = seen.lock().unwrap();
    assert!(
        seen.iter()
            .any(|given| given.as_deref() == Some(required.as_str()))
    );
    assert!(
        seen.iter()
            .all(|given| given.is_none() || given.as_deref() == Some(required.as_str())),
        "{seen:?}"
    );
}

#[tokio::test]
async fn the_token_never_appears_in_argv_on_disk_or_in_unrelated_environment() {
    let remotes = Remotes::new();
    let remote = remotes.create("octocat", "hello");
    remote.commit("main", "a.txt", "one");
    let required = format!("Basic {TOKEN_AS_BASIC}");
    let (server, _) = serve(&remotes, Some(&required)).await;
    let cache_dir = TempDir::new().unwrap();
    let scripts = TempDir::new().unwrap();
    let logs = TempDir::new().unwrap();
    let recorder = write_script(
        scripts.path(),
        "git",
        &format!(
            "{{ printf 'ARGV'; for a in \"$@\"; do printf ' [%s]' \"$a\"; done; printf '\\n'; }} >> {logs}/argv.log\nenv >> {logs}/env.log\nexec git \"$@\"",
            logs = logs.path().display()
        ),
    );
    let cache = GitRepoCache::new(
        GitCacheConfig::new(cache_dir.path(), &server.uri(), Duration::from_secs(60))
            .unwrap()
            .with_program(recorder),
        FixedToken(TOKEN),
    );

    let path = cache.sync(&key("octocat", "hello")).await.unwrap();

    let argv = std::fs::read_to_string(logs.path().join("argv.log")).unwrap();
    assert!(argv.contains("fetch"), "the recorder saw no fetch: {argv}");
    assert!(!argv.contains(TOKEN), "token in argv: {argv}");
    assert!(!argv.contains(TOKEN_AS_BASIC), "credential in argv: {argv}");
    assert!(
        !contains_text(cache_dir.path(), TOKEN),
        "token written under the cache root"
    );
    assert!(!contains_text(cache_dir.path(), TOKEN_AS_BASIC));
    assert!(
        !std::fs::read_to_string(path.join("config"))
            .unwrap()
            .contains(TOKEN)
    );
    let env = std::fs::read_to_string(logs.path().join("env.log")).unwrap();
    for line in env.lines().filter(|line| line.contains(TOKEN)) {
        assert!(line.starts_with("CODDY_GIT_TOKEN="), "token in: {line}");
    }
    let allowed: BTreeSet<&str> = [
        "PATH",
        "LC_ALL",
        "LANG",
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
        "CODDY_GIT_TOKEN",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_NOSYSTEM",
        "GIT_TERMINAL_PROMPT",
        "GIT_PROTOCOL_FROM_USER",
    ]
    .into_iter()
    .collect();
    for line in env.lines() {
        let Some((name, _)) = line.split_once('=') else {
            continue;
        };
        let known = allowed.contains(name)
            || name.starts_with("GIT_CONFIG_KEY_")
            || name.starts_with("GIT_CONFIG_VALUE_");
        assert!(known, "unexpected variable reached git: {name}");
    }
}

#[tokio::test]
async fn a_token_the_server_rejects_is_unauthorized() {
    let remotes = Remotes::new();
    remotes.create("octocat", "hello");
    let (server, _) = serve(&remotes, Some("Basic never-matches")).await;
    let cache_dir = TempDir::new().unwrap();
    let cache = http_cache(&cache_dir, &server.uri());

    let outcome = cache.sync(&key("octocat", "hello")).await;

    assert!(
        matches!(outcome, Err(CacheError::Unauthorized)),
        "{outcome:?}"
    );
    assert!(!cache.path(&key("octocat", "hello")).exists());
}

#[tokio::test]
async fn http_statuses_map_to_the_error_the_caller_acts_on() {
    let cases = [
        (404, "not found"),
        (401, "unauthorized"),
        (403, "unauthorized"),
        (429, "unavailable"),
        (500, "unavailable"),
        (502, "unavailable"),
        (503, "unavailable"),
    ];
    for (status, expected) in cases {
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        let cache_dir = TempDir::new().unwrap();
        let cache = http_cache(&cache_dir, &server.uri());

        let outcome = cache.sync(&key("octocat", "hello")).await;

        let seen = match &outcome {
            Err(CacheError::NotFound) => "not found",
            Err(CacheError::Unauthorized) => "unauthorized",
            Err(CacheError::Unavailable(_)) => "unavailable",
            _ => "other",
        };
        assert_eq!(seen, expected, "status {status}: {outcome:?}");
    }
}

#[tokio::test]
async fn a_refused_connection_is_unavailable() {
    let cache_dir = TempDir::new().unwrap();
    let cache = http_cache(&cache_dir, "http://127.0.0.1:1");

    let outcome = cache.sync(&key("octocat", "hello")).await;

    assert!(
        matches!(outcome, Err(CacheError::Unavailable(_))),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn the_token_is_not_offered_to_another_origin_after_a_redirect() {
    let other = MockServer::start().await;
    let other_seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(any())
        .respond_with(DumbGit {
            root: PathBuf::from("/nonexistent"),
            required: Some("Basic never".to_owned()),
            seen: Arc::clone(&other_seen),
        })
        .mount(&other)
        .await;
    let origin = MockServer::start().await;
    let target = format!(
        "{}/octocat/hello.git/info/refs?service=git-upload-pack",
        other.uri()
    );
    Mock::given(any())
        .respond_with(ResponseTemplate::new(301).insert_header("location", target.as_str()))
        .mount(&origin)
        .await;
    let cache_dir = TempDir::new().unwrap();
    let cache = http_cache(&cache_dir, &origin.uri());

    let outcome = cache.sync(&key("octocat", "hello")).await;

    assert!(outcome.is_err());
    let seen = other_seen.lock().unwrap();
    assert!(!seen.is_empty(), "the redirect was not followed");
    assert!(
        seen.iter().all(Option::is_none),
        "credentials leaked: {seen:?}"
    );
}

#[tokio::test]
async fn a_token_that_could_inject_credential_lines_is_refused() {
    let cache_dir = TempDir::new().unwrap();
    let server = MockServer::start().await;
    for token in ["abc\npassword=evil", "abc def", "", "tab\there"] {
        let cache = GitRepoCache::new(
            GitCacheConfig::new(cache_dir.path(), &server.uri(), Duration::from_secs(5)).unwrap(),
            FixedToken(token),
        );

        let outcome = cache.sync(&key("octocat", "hello")).await;

        assert!(
            matches!(outcome, Err(CacheError::Unexpected(_))),
            "token {token:?}: {outcome:?}"
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}
