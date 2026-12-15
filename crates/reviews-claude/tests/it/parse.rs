use reviews::domain::AgentProvider;
use reviews::ports::{AgentReport, OutputParser};
use reviews::validate::Caps;
use reviews_claude::ClaudeOutputParser;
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

fn envelope(structured: Value) -> String {
    json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": "done",
        "structured_output": structured,
        "usage": {
            "input_tokens": 11,
            "output_tokens": 22,
            "cache_creation_input_tokens": 33,
            "cache_read_input_tokens": 44
        },
        "total_cost_usd": 0.5,
        "duration_ms": 1234,
        "num_turns": 5,
        "modelUsage": { "claude-test": {} }
    })
    .to_string()
}

fn parse(text: &str) -> Result<AgentReport, reviews::ports::OutputError> {
    ClaudeOutputParser.parse(AgentProvider::Claude, text)
}

#[test]
fn a_structured_result_is_read_with_findings_usage_cost_and_model() {
    let report = parse(&envelope(
        json!({"summary": "adds a query", "findings": [finding(json!(6))]}),
    ))
    .unwrap();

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
    assert_eq!(report.cost_usd, Some(0.5));
    assert_eq!(report.duration_ms, Some(1234));
    assert_eq!(report.turns, Some(5));
    assert_eq!(report.model.as_deref(), Some("claude-test"));
}

#[test]
fn an_empty_findings_list_is_a_valid_result() {
    let report = parse(&envelope(json!({"summary": "nothing", "findings": []}))).unwrap();

    assert!(report.output.findings.is_empty());
}

#[test]
fn optional_fields_may_be_missing() {
    let mut bare = finding(json!(6));
    bare.as_object_mut().unwrap().remove("end_line");
    bare.as_object_mut().unwrap().remove("suggestion");

    let report = parse(&envelope(json!({"summary": "s", "findings": [bare]}))).unwrap();

    assert_eq!(report.output.findings[0].end_line, None);
    assert_eq!(report.output.findings[0].suggestion, None);
}

#[test]
fn entries_that_break_the_schema_are_counted_not_trusted() {
    let mut missing = finding(json!(6));
    missing.as_object_mut().unwrap().remove("evidence");
    let entries = vec![
        finding(json!(6)),
        missing,
        finding(json!("six")),
        finding(json!(2.5)),
        json!("just text"),
        json!(null),
        finding(json!(8)),
    ];

    let report = parse(&envelope(json!({"summary": "s", "findings": entries}))).unwrap();

    let lines: Vec<_> = report.output.findings.iter().map(|f| f.line).collect();
    assert_eq!(lines, [6, 8]);
    assert_eq!(report.output.malformed, 5);
}

#[test]
fn a_result_that_does_not_have_the_shape_is_refused() {
    for (name, structured) in [
        ("a list", json!([])),
        ("a string", json!("findings")),
        ("no findings", json!({"summary": "s"})),
        (
            "findings not a list",
            json!({"summary": "s", "findings": {}}),
        ),
        ("no summary", json!({"findings": []})),
        ("summary not text", json!({"summary": 4, "findings": []})),
        ("null", Value::Null),
    ] {
        let outcome = parse(&envelope(structured));

        assert!(outcome.is_err(), "{name}: {outcome:?}");
    }
}

#[test]
fn text_instead_of_json_and_other_messages_are_refused() {
    for text in [
        "plain text from a provider",
        "",
        "{\"type\":\"assistant\"}",
        "[1,2]",
        "{\"type\":\"result\",\"subtype\":\"error_max_turns\",\"is_error\":true}",
    ] {
        assert!(parse(text).is_err(), "{text:?}");
    }
}

#[test]
fn a_success_without_structured_output_is_refused_and_the_text_is_not_trusted() {
    let text = json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": "{\"summary\":\"s\",\"findings\":[]}"
    })
    .to_string();

    let error = parse(&text).unwrap_err();

    assert!(error.0.contains("structured"), "{error}");
}

#[test]
fn missing_usage_and_cost_stay_unknown_instead_of_zero() {
    let text = json!({
        "type": "result",
        "subtype": "success",
        "structured_output": {"summary": "s", "findings": []}
    })
    .to_string();

    let report = parse(&text).unwrap();

    assert_eq!(report.cost_usd, None);
    assert_eq!(report.model, None);
    assert_eq!(report.usage.input_tokens, 0);
}

#[test]
fn the_caps_and_the_schema_agree_with_the_prompt_crate() {
    assert_eq!(Caps::default().max_findings, finder_prompt::MAX_FINDINGS);
    let schema: Value = serde_json::from_str(finder_prompt::OUTPUT_SCHEMA).unwrap();
    let item = &schema["properties"]["findings"]["items"];
    let mut properties: Vec<_> = item["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    properties.sort();
    assert_eq!(
        properties,
        [
            "end_line",
            "evidence",
            "explanation",
            "file",
            "line",
            "severity",
            "suggestion",
            "title"
        ]
    );
}
