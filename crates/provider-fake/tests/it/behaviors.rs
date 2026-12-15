use std::time::Duration;

use provider::{Invocation, Limits, Output, Provider, ProviderError};
use provider_fake::{Behavior, FakeProvider};
use tempfile::TempDir;

fn limits(timeout_ms: u64) -> Limits {
    Limits {
        timeout: Duration::from_millis(timeout_ms),
        max_output_bytes: 4096,
    }
}

fn invocation(dir: &TempDir, prompt_id: &str) -> Invocation {
    Invocation {
        snapshot: dir.path().to_path_buf(),
        prompt_id: prompt_id.to_owned(),
    }
}

fn snapshot_with_entries() -> TempDir {
    let dir = TempDir::new().unwrap();
    for name in ["head", "base", "meta.json"] {
        std::fs::write(dir.path().join(name), "x").unwrap();
    }
    dir
}

#[tokio::test]
async fn ok_is_deterministic_and_reads_the_snapshot() {
    let dir = snapshot_with_entries();
    let name = dir.path().file_name().unwrap().to_str().unwrap().to_owned();
    let provider = FakeProvider::new(Behavior::Ok);

    let first = provider
        .run(&invocation(&dir, "finder"), &limits(5000))
        .await;
    let second = provider
        .run(&invocation(&dir, "finder"), &limits(5000))
        .await;

    let expected = Output(format!(
        "fake-review prompt=finder snapshot={name} entries=3\n"
    ));
    assert_eq!(first, Ok(expected.clone()));
    assert_eq!(second, Ok(expected));
}

#[tokio::test]
async fn slow_runs_until_the_timeout() {
    let dir = snapshot_with_entries();

    let output = FakeProvider::new(Behavior::Slow)
        .run(&invocation(&dir, "finder"), &limits(300))
        .await;

    assert_eq!(output, Err(ProviderError::Timeout));
}

#[tokio::test]
async fn crash_is_a_crash_with_its_message() {
    let dir = snapshot_with_entries();

    let output = FakeProvider::new(Behavior::Crash)
        .run(&invocation(&dir, "finder"), &limits(5000))
        .await;

    assert_eq!(
        output,
        Err(ProviderError::Crashed(
            "exit code 70: fake provider crashed on purpose".to_owned()
        ))
    );
}

#[tokio::test]
async fn a_fake_prompt_id_overrides_the_default_behavior() {
    let dir = snapshot_with_entries();
    let provider = FakeProvider::new(Behavior::Ok);

    let crash = provider
        .run(&invocation(&dir, "fake-crash"), &limits(5000))
        .await;
    let slow = provider
        .run(&invocation(&dir, "fake-slow"), &limits(300))
        .await;
    let ok = provider
        .run(&invocation(&dir, "fake-ok"), &limits(5000))
        .await;
    let unknown = provider
        .run(&invocation(&dir, "fake-other"), &limits(5000))
        .await;

    assert!(matches!(crash, Err(ProviderError::Crashed(_))));
    assert_eq!(slow, Err(ProviderError::Timeout));
    assert!(ok.is_ok());
    assert!(unknown.is_ok());
}
