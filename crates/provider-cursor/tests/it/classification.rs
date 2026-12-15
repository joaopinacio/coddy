use provider::ProviderError;

use crate::support::{Fake, SUCCESS_STREAM};

fn class(error: &ProviderError) -> &'static str {
    match error {
        ProviderError::Timeout => "timeout",
        ProviderError::Crashed(_) => "crashed",
        ProviderError::OutputTooLarge { .. } => "output_too_large",
        ProviderError::Failed(_) => "failed",
        ProviderError::Malformed(_) => "malformed",
        ProviderError::AuthFailed(_) => "auth_failed",
        ProviderError::RateLimited(_) => "rate_limited",
        ProviderError::Overloaded(_) => "overloaded",
    }
}

fn error_result(text: &str) -> String {
    format!(
        "{{\"type\":\"system\",\"subtype\":\"init\"}}\n{}\n",
        serde_json::json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "duration_ms": 5,
            "result": text,
            "session_id": "s"
        })
    )
}

#[tokio::test]
async fn failures_on_stderr_without_a_result_event_map_to_their_class() {
    let cases = [
        (
            "invalid stored auth (binary)",
            "Your stored authentication is invalid. Please log in again.\n\nPlease run 'agent login' to authenticate.",
            "auth_failed",
        ),
        (
            "no auth (binary)",
            "Error: Authentication required. Please run 'agent login' first, or set CURSOR_API_KEY environment variable.",
            "auth_failed",
        ),
        (
            "session ended (binary)",
            "Your session has ended. Please log in again.",
            "auth_failed",
        ),
        (
            "refresh failed (binary)",
            "Your session could not be refreshed. Please log in again.",
            "auth_failed",
        ),
        ("http 401", "Request failed: HTTP 401", "auth_failed"),
        (
            "usage limit",
            "You've hit your usage limit. Upgrade to continue.",
            "rate_limited",
        ),
        (
            "usage limit plain",
            "Usage limit reached for this billing period",
            "rate_limited",
        ),
        (
            "429 status",
            "ConnectError: [resource_exhausted] HTTP 429",
            "rate_limited",
        ),
        ("too many requests", "Too Many Requests", "rate_limited"),
        (
            "rate limited",
            "Request was rate-limited due to too many requests",
            "rate_limited",
        ),
        (
            "overloaded",
            "The service is overloaded, try again",
            "overloaded",
        ),
        ("503", "HTTP 503 Service Unavailable", "overloaded"),
        ("529", "Error 529", "overloaded"),
        ("high load", "Model is experiencing high load", "overloaded"),
        (
            "something else",
            "TypeError: cannot read properties of undefined",
            "crashed",
        ),
        ("nothing", "", "crashed"),
    ];

    for (name, stderr, expected) in cases {
        let fake = Fake::new("", stderr, 1);

        let error = fake.run().await.unwrap_err();

        assert_eq!(class(&error), expected, "{name}: {error:?}");
    }
}

#[tokio::test]
async fn failed_result_events_map_to_their_class_whatever_the_exit_code() {
    let cases = [
        ("usage limit", "You've hit your usage limit", "rate_limited"),
        ("429", "Request failed with status 429", "rate_limited"),
        ("overloaded", "Provider overloaded", "overloaded"),
        (
            "session",
            "Your session has ended. Please log in again.",
            "auth_failed",
        ),
        ("unauthorized", "Unauthorized", "auth_failed"),
        ("unknown", "the model refused", "failed"),
    ];

    for exit in [0, 1] {
        for (name, text, expected) in cases {
            let fake = Fake::new(&error_result(text), "", exit);

            let error = fake.run().await.unwrap_err();

            assert_eq!(class(&error), expected, "{name} exit {exit}: {error:?}");
        }
    }
}

#[tokio::test]
async fn a_result_event_without_text_reports_its_subtype() {
    let stream = "{\"type\":\"result\",\"subtype\":\"error_during_execution\",\"is_error\":true}\n";
    let fake = Fake::new(stream, "", 1);

    let error = fake.run().await.unwrap_err();

    assert_eq!(
        error,
        ProviderError::Failed("error_during_execution".to_owned())
    );
}

#[tokio::test]
async fn tool_output_in_the_stream_never_decides_the_class() {
    let fake = Fake::new(SUCCESS_STREAM, "", 0);

    let output = fake.run().await;

    assert!(output.is_ok(), "{output:?}");
    let crashed = Fake::new(
        "{\"type\":\"assistant\",\"message\":\"You hit your usage limit 429 Unauthorized\"}\n",
        "segmentation fault",
        139,
    );
    let error = crashed.run().await.unwrap_err();
    assert_eq!(class(&error), "crashed", "{error:?}");
}

#[tokio::test]
async fn a_clean_exit_without_a_result_event_is_malformed() {
    for stdout in ["", "not json\n", "{\"type\":\"assistant\"}\n"] {
        let fake = Fake::new(stdout, "", 0);

        let error = fake.run().await.unwrap_err();

        assert_eq!(class(&error), "malformed", "{stdout:?}: {error:?}");
    }
}

#[tokio::test]
async fn a_success_event_with_a_failing_exit_code_is_a_crash() {
    let fake = Fake::new(SUCCESS_STREAM, "boom", 7);

    let error = fake.run().await.unwrap_err();

    let ProviderError::Crashed(message) = error else {
        panic!("expected a crash");
    };
    assert!(
        message.contains("exit code 7") && message.contains("boom"),
        "{message}"
    );
}

#[tokio::test]
async fn a_crash_without_stderr_still_names_the_exit_status() {
    let fake = Fake::new("", "", 3);

    let error = fake.run().await.unwrap_err();

    assert_eq!(error, ProviderError::Crashed("exit code 3".to_owned()));
}

#[tokio::test]
async fn a_binary_that_does_not_exist_fails_to_start() {
    let fake = Fake::new("", "", 0);
    let config = fake.config().program("/nonexistent/cursor-agent");

    let error = fake
        .run_with(config, std::time::Duration::from_secs(5))
        .await
        .unwrap_err();

    assert!(matches!(error, ProviderError::Failed(_)), "{error:?}");
}

#[tokio::test]
async fn the_reason_is_cut_to_a_short_text() {
    let fake = Fake::new(&error_result(&"é".repeat(2000)), "", 1);

    let ProviderError::Failed(message) = fake.run().await.unwrap_err() else {
        panic!("expected a generic failure");
    };

    assert_eq!(message.chars().count(), 300);
}
