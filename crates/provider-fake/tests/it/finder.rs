use std::time::Duration;

use provider::{Invocation, Limits, Provider, ProviderError};
use provider_fake::{Behavior, FakeProvider};
use serde_json::Value;
use tempfile::TempDir;

const LIB: &str = "fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn danger(input: &str) {\n    run(input);\n}\n";

const DIFF: &str = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,3 @@
 fn add(a: i32, b: i32) -> i32 {
-    a - b
+    a + b
 }
@@ -4,0 +5,3 @@
+fn danger(input: &str) {
+    run(input);
+}
";

fn snapshot(diff: &str, changed: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("head/src")).unwrap();
    std::fs::write(dir.path().join("head/src/lib.rs"), LIB).unwrap();
    std::fs::write(dir.path().join("diff.patch"), diff).unwrap();
    std::fs::write(dir.path().join("changed-files.json"), changed).unwrap();
    dir
}

fn changed() -> &'static str {
    r#"[{"path":"src/lib.rs","old_path":null,"status":"modified","additions":4,"deletions":1,"binary":false}]"#
}

async fn run(behavior: Behavior, dir: &TempDir) -> Result<String, ProviderError> {
    let invocation = Invocation {
        snapshot: dir.path().to_path_buf(),
        prompt_id: "review-finder-v1".to_owned(),
    };
    let limits = Limits {
        timeout: Duration::from_secs(5),
        max_output_bytes: 64 * 1024,
    };
    FakeProvider::new(behavior)
        .run(&invocation, &limits)
        .await
        .map(|output| output.0)
}

fn envelope(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[tokio::test]
async fn finder_quotes_the_first_added_line_of_the_real_snapshot() {
    let dir = snapshot(DIFF, changed());

    let output = run(Behavior::Finder, &dir).await.unwrap();

    let result = envelope(&output);
    assert_eq!(result["type"], "result");
    assert_eq!(result["subtype"], "success");
    let findings = result["structured_output"]["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["file"], "src/lib.rs");
    assert_eq!(findings[0]["line"], 2);
    assert_eq!(findings[0]["evidence"], "a + b");
    assert_eq!(findings[0]["severity"], "medium");
    assert!(result["structured_output"]["summary"].is_string());
    assert!(result["usage"]["input_tokens"].as_u64().unwrap() > 0);
    assert!(result["total_cost_usd"].is_number());
    assert_eq!(result["num_turns"], 3);
}

#[tokio::test]
async fn finder_is_deterministic() {
    let dir = snapshot(DIFF, changed());

    let first = run(Behavior::Finder, &dir).await.unwrap();
    let second = run(Behavior::Finder, &dir).await.unwrap();

    assert_eq!(first, second);
}

#[tokio::test]
async fn finder_without_added_lines_reports_nothing() {
    let dir = snapshot("", "[]");

    let output = run(Behavior::Finder, &dir).await.unwrap();

    let result = envelope(&output);
    assert_eq!(
        result["structured_output"]["findings"],
        serde_json::json!([])
    );
}

#[tokio::test]
async fn finder_fabricated_adds_a_finding_outside_the_diff_with_invented_evidence() {
    let dir = snapshot(DIFF, changed());

    let output = run(Behavior::FinderFabricated, &dir).await.unwrap();

    let result = envelope(&output);
    let findings = result["structured_output"]["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0]["line"], 2);
    assert_eq!(findings[1]["file"], "src/lib.rs");
    assert_eq!(findings[1]["line"], 9999);
    assert!(!LIB.contains(findings[1]["evidence"].as_str().unwrap()));
}

#[tokio::test]
async fn finder_invalid_writes_something_that_is_not_json() {
    let dir = snapshot(DIFF, changed());

    let output = run(Behavior::FinderInvalid, &dir).await.unwrap();

    assert!(serde_json::from_str::<Value>(&output).is_err());
}

#[tokio::test]
async fn a_finder_prompt_override_selects_the_behavior() {
    let dir = snapshot(DIFF, changed());
    let invocation = Invocation {
        snapshot: dir.path().to_path_buf(),
        prompt_id: "fake-finder-invalid".to_owned(),
    };
    let limits = Limits {
        timeout: Duration::from_secs(5),
        max_output_bytes: 64 * 1024,
    };

    let output = FakeProvider::new(Behavior::Ok)
        .run(&invocation, &limits)
        .await
        .unwrap();

    assert!(serde_json::from_str::<Value>(&output.0).is_err());
}

#[tokio::test]
async fn finder_refuses_a_snapshot_it_cannot_read_like_a_crash() {
    let dir = TempDir::new().unwrap();

    let outcome = run(Behavior::Finder, &dir).await;

    assert!(
        matches!(outcome, Err(ProviderError::Crashed(_))),
        "{outcome:?}"
    );
}

#[tokio::test]
async fn finder_output_over_the_limit_is_too_large() {
    let dir = snapshot(DIFF, changed());
    let invocation = Invocation {
        snapshot: dir.path().to_path_buf(),
        prompt_id: "x".to_owned(),
    };
    let limits = Limits {
        timeout: Duration::from_secs(5),
        max_output_bytes: 10,
    };

    let outcome = FakeProvider::new(Behavior::Finder)
        .run(&invocation, &limits)
        .await;

    assert_eq!(outcome, Err(ProviderError::OutputTooLarge { limit: 10 }));
}
