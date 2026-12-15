use provider::ProviderError;

use crate::support::{Fake, access_token, refresh_token};

fn leak_free(text: &str) -> bool {
    !text.contains(&access_token())
        && !text.contains(&refresh_token())
        && !text.contains("TESTONLY-dpop-private-key")
        && !text.contains("eyJ")
}

#[tokio::test]
async fn tokens_in_stderr_never_survive_into_an_error() {
    let stderr = format!(
        "request failed with bearer {} and refresh {} and key TESTONLY-dpop-private-key and other eyJhbGciOiJub25lIn0.eyJleHAiOjF9.c2ln",
        access_token(),
        refresh_token()
    );
    let fake = Fake::new("", &stderr, 1);

    let error = fake.run().await.unwrap_err();

    let ProviderError::Crashed(message) = error else {
        panic!("expected a crash, got {error:?}");
    };
    assert!(leak_free(&message), "{message}");
    assert!(message.contains("[redacted]"));
}

#[tokio::test]
async fn tokens_in_a_failed_result_text_never_survive_into_an_error() {
    let stream = serde_json::json!({
        "type": "result",
        "subtype": "success",
        "is_error": true,
        "result": format!("denied for {}", access_token()),
    })
    .to_string();
    let fake = Fake::new(&format!("{stream}\n"), "", 1);

    let error = fake.run().await.unwrap_err();

    let text = format!("{error:?}");
    assert!(leak_free(&text), "{text}");
}

#[tokio::test]
async fn tokens_in_a_classified_failure_never_survive_either() {
    let stderr = format!("Unauthorized for {}", refresh_token());
    let fake = Fake::new("", &stderr, 1);

    let error = fake.run().await.unwrap_err();

    let ProviderError::AuthFailed(message) = error else {
        panic!("expected auth_failed, got {error:?}");
    };
    assert!(leak_free(&message), "{message}");
}

#[tokio::test]
async fn tokens_in_the_result_text_are_masked_in_the_output() {
    let stream = serde_json::json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": format!("leaked {} here", access_token()),
    })
    .to_string();
    let fake = Fake::new(&format!("{stream}\n"), "", 0);

    let output = fake.run().await.unwrap();

    assert!(leak_free(&output.0), "{}", output.0);
    assert!(output.0.contains("[redacted]"));
}

#[tokio::test]
async fn the_credential_error_messages_never_include_a_token() {
    let fake = Fake::new("", "", 0);
    std::fs::write(
        &fake.auth,
        format!(
            r#"{{"accessToken":"{}","refreshToken":"{}","apiKey":"key_live_1234567890"}}"#,
            access_token(),
            refresh_token()
        ),
    )
    .unwrap();

    let error = fake.run().await.unwrap_err();

    let text = format!("{error:?}");
    assert!(
        leak_free(&text) && !text.contains("key_live_1234567890"),
        "{text}"
    );
}
