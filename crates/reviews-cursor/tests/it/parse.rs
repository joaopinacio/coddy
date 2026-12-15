use reviews::domain::AgentProvider;
use reviews::ports::{AgentReport, OutputError, OutputParser};
use std::collections::HashMap;

use reviews::validate::{Caps, ChangedPath, Material, validate};
use reviews_cursor::CursorOutputParser;
use serde_json::{Value, json};

fn finding(line: Value) -> Value {
    json!({
        "file": "src/lib.rs",
        "line": line,
        "end_line": 7,
        "severity": "high",
        "title": "SQL injection",
        "explanation": "The input reaches the query.",
        "evidence": "run(&query);",
        "suggestion": "Bind it."
    })
}

fn answer() -> String {
    json!({"summary": "adds a query", "findings": [finding(json!(6))]}).to_string()
}

fn event(text: &str) -> String {
    json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "duration_ms": 4321,
        "duration_api_ms": 4000,
        "result": text,
        "session_id": "s-1",
        "request_id": "r-1",
        "usage": {"inputTokens": 11, "outputTokens": 22, "cacheReadTokens": 44, "cacheWriteTokens": 33}
    })
    .to_string()
}

fn parse(text: &str) -> Result<AgentReport, OutputError> {
    CursorOutputParser.parse(AgentProvider::Cursor, text)
}

#[test]
fn a_plain_json_answer_is_read_with_findings_usage_and_duration() {
    let report = parse(&event(&answer())).unwrap();

    assert_eq!(report.output.summary, "adds a query");
    assert_eq!(report.output.malformed, 0);
    let first = &report.output.findings[0];
    assert_eq!(first.file, "src/lib.rs");
    assert_eq!(first.line, 6);
    assert_eq!(first.end_line, Some(7));
    assert_eq!(first.severity, "high");
    assert_eq!(first.suggestion.as_deref(), Some("Bind it."));
    assert_eq!(report.usage.input_tokens, 11);
    assert_eq!(report.usage.output_tokens, 22);
    assert_eq!(report.usage.cache_creation_input_tokens, 33);
    assert_eq!(report.usage.cache_read_input_tokens, 44);
    assert_eq!(report.duration_ms, Some(4321));
    assert_eq!(report.cost_usd, None);
    assert_eq!(report.turns, None);
    assert_eq!(report.model, None);
}

#[test]
fn a_fenced_block_is_tolerated_with_or_without_a_language_tag() {
    for fence in ["```json\n", "```JSON\n", "```\n"] {
        let text = format!("{fence}{}\n```", answer());

        let report = parse(&event(&text)).unwrap();

        assert_eq!(report.output.findings.len(), 1, "{fence:?}");
    }
    let padded = format!("\n  ```json\n{}\n```  \n", answer());
    assert!(parse(&event(&padded)).is_ok());
}

#[test]
fn an_empty_findings_list_is_a_valid_answer() {
    let report = parse(&event(r#"{"summary":"nothing wrong","findings":[]}"#)).unwrap();

    assert!(report.output.findings.is_empty());
}

#[test]
fn text_around_the_object_is_refused_so_nothing_is_guessed() {
    let cases = [
        ("prose before", format!("Here is my review: {}", answer())),
        ("prose after", format!("{} hope that helps", answer())),
        ("two objects", format!("{}{}", answer(), answer())),
        ("two lines", format!("{}\n{}", answer(), answer())),
        (
            "fence with prose",
            format!("Sure:\n```json\n{}\n```", answer()),
        ),
        (
            "fence then prose",
            format!("```json\n{}\n```\nDone", answer()),
        ),
        (
            "two fences",
            format!("```json\n{}\n```\n```json\n{}\n```", answer(), answer()),
        ),
        ("python fence", format!("```python\n{}\n```", answer())),
        ("unclosed fence", format!("```json\n{}", answer())),
        ("array", format!("[{}]", answer())),
        ("string", "\"findings\"".to_owned()),
        ("empty", String::new()),
        ("blank", "  \n ".to_owned()),
        ("truncated", answer()[..20].to_owned()),
        ("not json", "I found nothing".to_owned()),
    ];

    for (name, text) in cases {
        let error = parse(&event(&text)).unwrap_err();

        assert!(!error.0.is_empty(), "{name}");
    }
}

#[test]
fn a_missing_summary_or_findings_list_is_refused() {
    for text in [
        r#"{"findings":[]}"#,
        r#"{"summary":"x"}"#,
        r#"{"summary":3,"findings":[]}"#,
        r#"{"summary":"x","findings":{}}"#,
        "{}",
    ] {
        assert!(parse(&event(text)).is_err(), "{text}");
    }
}

#[test]
fn a_malformed_finding_is_counted_and_the_good_ones_survive() {
    let text = json!({
        "summary": "s",
        "findings": [finding(json!(6)), finding(json!("six")), {"file": "x"}]
    })
    .to_string();

    let report = parse(&event(&text)).unwrap();

    assert_eq!(report.output.findings.len(), 1);
    assert_eq!(report.output.malformed, 2);
}

const LIB: &str = "fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn danger(input: &str) {\n    let query = format!(\"SELECT {input}\");\n    run(&query);\n}\n";

const DIFF: &str = "\
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,2 +1,3 @@
 fn add(a: i32, b: i32) -> i32 {
     a + b
+}
@@ -4,0 +5,4 @@
+fn danger(input: &str) {
+    let query = format!(\"SELECT {input}\");
+    run(&query);
+}
";

fn material() -> Material {
    Material {
        changed: vec![ChangedPath {
            path: "src/lib.rs".to_owned(),
            deleted: false,
        }],
        diff: DIFF.to_owned(),
        head_files: HashMap::from([("src/lib.rs".to_owned(), LIB.to_owned())]),
    }
}

#[test]
fn the_parsed_output_goes_through_the_same_validator_as_claude() {
    let grounded = json!({"summary": "s", "findings": [finding(json!(7))]}).to_string();
    let invented = json!({
        "summary": "s",
        "findings": [{
            "file": "src/lib.rs", "line": 7, "severity": "high", "title": "t",
            "explanation": "e", "evidence": "nothing like this exists"
        }]
    })
    .to_string();

    let accepted = validate(
        &parse(&event(&grounded)).unwrap().output,
        &material(),
        &Caps::default(),
    );
    let rejected = validate(
        &parse(&event(&invented)).unwrap().output,
        &material(),
        &Caps::default(),
    );

    assert_eq!(accepted.accepted.len(), 1);
    assert_eq!(rejected.accepted.len(), 0);
    assert_eq!(rejected.invalid_count(), 1);
}

#[test]
fn a_failed_or_foreign_result_is_refused_with_its_reason() {
    let failed =
        json!({"type": "result", "subtype": "success", "is_error": true, "result": "usage limit"})
            .to_string();
    let assistant = json!({"type": "assistant", "message": "x"}).to_string();

    for (text, needle) in [
        (failed.as_str(), "usage limit"),
        (assistant.as_str(), "result"),
        ("garbage", "result"),
        ("", "result"),
    ] {
        let error = parse(text).unwrap_err();

        assert!(error.0.contains(needle), "{text:?}: {}", error.0);
    }
}

#[test]
fn a_claude_envelope_is_not_mistaken_for_a_cursor_answer() {
    let claude = json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": "done",
        "structured_output": {"summary": "s", "findings": []}
    })
    .to_string();

    assert!(parse(&claude).is_err());
}
