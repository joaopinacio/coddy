use provider::ProviderError;
use provider_claude::{ClaudeConfig, Credential, Secret};

use crate::support::{Fake, OAUTH_SECRET, SUCCESS};

const OTHER_TOKEN: &str = "sk-ant-oat01-SOMEOTHERTOKENvalue0123456789";

fn text_of(error: &ProviderError) -> String {
    error.to_string()
}

#[tokio::test]
async fn the_credential_is_removed_from_the_stderr_of_a_crash() {
    let stderr = format!("fatal: cannot use {OAUTH_SECRET} and {OTHER_TOKEN} here");
    let fake = Fake::new("", &stderr, 2);

    let error = fake.run("review").await.unwrap_err();

    let text = text_of(&error);
    assert!(text.contains("exit code 2"), "{text}");
    assert!(!text.contains(OAUTH_SECRET), "{text}");
    assert!(!text.contains("SOMEOTHERTOKEN"), "{text}");
    assert!(text.contains("[redacted]"), "{text}");
}

#[tokio::test]
async fn the_credential_is_removed_from_a_classified_failure_message() {
    let stdout = format!(
        r#"{{"type":"result","subtype":"success","is_error":true,"api_error_status":401,"result":"Invalid token {OAUTH_SECRET} rejected","num_turns":1,"duration_ms":1,"usage":{{"input_tokens":0,"output_tokens":0}}}}"#
    );
    let fake = Fake::new(&stdout, "", 1);

    let error = fake.run("review").await.unwrap_err();

    assert!(matches!(error, ProviderError::AuthFailed(_)), "{error:?}");
    assert!(!text_of(&error).contains(OAUTH_SECRET), "{error:?}");
}

#[tokio::test]
async fn the_credential_is_removed_from_a_successful_output() {
    let stdout = SUCCESS.replace(
        "Found 2 files",
        &format!("echo {OAUTH_SECRET} and {OTHER_TOKEN}"),
    );
    let fake = Fake::new(&stdout, "", 0);

    let output = fake.run("review").await.unwrap();

    assert!(!output.0.contains(OAUTH_SECRET), "{}", output.0);
    assert!(!output.0.contains("SOMEOTHERTOKEN"), "{}", output.0);
    assert!(output.0.contains("[redacted]"));
}

#[tokio::test]
async fn the_credential_is_removed_from_unreadable_output_errors() {
    let fake = Fake::new(&format!("garbage {OAUTH_SECRET}"), "", 0);

    let error = fake.run("review").await.unwrap_err();

    assert!(matches!(error, ProviderError::Malformed(_)), "{error:?}");
    assert!(!text_of(&error).contains(OAUTH_SECRET), "{error:?}");
}

#[test]
fn debug_output_of_the_config_and_the_credential_never_shows_the_secret() {
    let credential = Credential::OAuthToken(Secret::new(OAUTH_SECRET));
    let config = ClaudeConfig::new(credential.clone());

    assert!(!format!("{credential:?}").contains(OAUTH_SECRET));
    assert!(!format!("{config:?}").contains(OAUTH_SECRET));
    assert!(!format!("{:?}", Secret::new(OAUTH_SECRET)).contains(OAUTH_SECRET));
}
