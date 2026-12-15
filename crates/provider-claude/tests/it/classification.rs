use provider::ProviderError;

use crate::support::Fake;

const NO_CREDENTIAL: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":null,"api_error":"no_credential","result":"Not logged in · Please run /login","terminal_reason":"api_error","num_turns":1,"duration_ms":16,"total_cost_usd":0,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const INVALID_KEY: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":401,"api_error_type":"authentication_error","api_error_origin":"first_party","result":"Invalid API key · Fix external API key","terminal_reason":"api_error","num_turns":1,"duration_ms":380,"total_cost_usd":0,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const INVALID_OAUTH: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":401,"api_error_type":"authentication_error","api_error_origin":"first_party","result":"Failed to authenticate. API Error: 401 OAuth access token is invalid.","terminal_reason":"api_error","num_turns":1,"duration_ms":2381,"total_cost_usd":0,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const LOGIN_EXPIRED: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":null,"result":"Login expired · Please run /login","num_turns":1,"duration_ms":5,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const REVOKED: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":401,"result":"Failed to authenticate: OAuth token revoked","num_turns":1,"duration_ms":5,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const FORBIDDEN: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":403,"api_error_type":"permission_error","result":"Your organization has disabled Claude subscription access","num_turns":1,"duration_ms":5,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const ON_HOLD: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error":"account_on_hold","result":"Your account is on hold and can't use Claude Code. View details or appeal: https://claude.ai/restricted","num_turns":1,"duration_ms":5,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const RATE_429: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":429,"api_error_type":"rate_limit_error","result":"Request rejected (429) · rate limit","num_turns":1,"duration_ms":900,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const SESSION_LIMIT: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":null,"result":"You've hit your session limit · resets 3pm","num_turns":1,"duration_ms":50,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const WEEKLY_LIMIT: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error":"rate_limit","result":"You've hit your weekly limit","num_turns":1,"duration_ms":50,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const TEMP_LIMIT: &str = r#"{"type":"result","subtype":"success","is_error":true,"result":"Server is temporarily limiting requests","num_turns":1,"duration_ms":50,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const OVERLOADED_529: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":529,"api_error_type":"overloaded_error","result":"API Error: Repeated 529 Overloaded errors","num_turns":1,"duration_ms":30000,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const HIGH_LOAD: &str = r#"{"type":"result","subtype":"success","is_error":true,"result":"Opus is experiencing high load, please try again later","num_turns":1,"duration_ms":10,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const SERVER_500: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":500,"api_error_type":"api_error","result":"API Error: 500 Internal server error","num_turns":1,"duration_ms":10,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const MAX_TURNS: &str = r#"{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":31,"duration_ms":90000,"total_cost_usd":0.9,"usage":{"input_tokens":10,"output_tokens":10},"errors":[]}"#;
const EXECUTION: &str = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":2,"duration_ms":1000,"usage":{"input_tokens":1,"output_tokens":1},"errors":["tool crashed"]}"#;
const BAD_STRUCTURE: &str = r#"{"type":"result","subtype":"error_max_structured_output_retries","is_error":true,"num_turns":4,"duration_ms":1000,"usage":{"input_tokens":1,"output_tokens":1},"errors":["schema mismatch"]}"#;
const STATUS_429_ONLY: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":429,"result":"boom","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const STATUS_529_ONLY: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":529,"result":"boom","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const STATUS_401_ONLY: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":401,"result":"boom","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const STATUS_403_ONLY: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_status":403,"result":"boom","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const CATEGORY_RATE: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error":"rate_limit","result":"boom","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const CATEGORY_OVERLOADED: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error":"overloaded","result":"boom","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const CATEGORY_AUTH: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error":"authentication_failed","result":"boom","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const KIND_AUTH: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_type":"authentication_error","result":"boom","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const KIND_RATE: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_type":"rate_limit_error","result":"boom","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const KIND_OVERLOADED: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error_type":"overloaded_error","result":"boom","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const UNKNOWN_ERROR: &str = r#"{"type":"result","subtype":"success","is_error":true,"result":"something odd","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const SUBTYPE_ONLY: &str = r#"{"type":"result","subtype":"error_max_turns","is_error":false,"num_turns":9,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const NOT_LOGGED_IN_TEXT: &str = r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const USAGE_LIMIT_TEXT: &str = r#"{"type":"result","subtype":"success","is_error":true,"result":"Usage limit reached · wrapping up","num_turns":1,"duration_ms":1,"usage":{"input_tokens":0,"output_tokens":0}}"#;
const NOT_A_RESULT: &str = r#"{"type":"system","subtype":"init"}"#;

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

#[tokio::test]
async fn every_documented_or_observed_failure_shape_maps_to_its_class_whatever_the_exit_code() {
    let cases: [(&str, &str, &str); 33] = [
        ("no credential (observed)", NO_CREDENTIAL, "auth_failed"),
        ("invalid api key 401 (observed)", INVALID_KEY, "auth_failed"),
        (
            "invalid oauth token 401 (observed)",
            INVALID_OAUTH,
            "auth_failed",
        ),
        ("login expired text", LOGIN_EXPIRED, "auth_failed"),
        ("oauth token revoked", REVOKED, "auth_failed"),
        ("403 subscription access disabled", FORBIDDEN, "auth_failed"),
        ("account on hold", ON_HOLD, "auth_failed"),
        ("429", RATE_429, "rate_limited"),
        ("session limit text", SESSION_LIMIT, "rate_limited"),
        (
            "weekly limit with rate_limit category",
            WEEKLY_LIMIT,
            "rate_limited",
        ),
        ("temporarily limiting requests", TEMP_LIMIT, "rate_limited"),
        ("529", OVERLOADED_529, "overloaded"),
        ("high load text", HIGH_LOAD, "overloaded"),
        ("500", SERVER_500, "failed"),
        ("max turns", MAX_TURNS, "failed"),
        ("error during execution", EXECUTION, "failed"),
        ("structured output retries", BAD_STRUCTURE, "malformed"),
        ("429 with no other hint", STATUS_429_ONLY, "rate_limited"),
        ("529 with no other hint", STATUS_529_ONLY, "overloaded"),
        ("401 with no other hint", STATUS_401_ONLY, "auth_failed"),
        ("403 with no other hint", STATUS_403_ONLY, "auth_failed"),
        (
            "rate_limit category with no other hint",
            CATEGORY_RATE,
            "rate_limited",
        ),
        (
            "overloaded category with no other hint",
            CATEGORY_OVERLOADED,
            "overloaded",
        ),
        (
            "authentication_failed category with no other hint",
            CATEGORY_AUTH,
            "auth_failed",
        ),
        (
            "authentication_error type with no other hint",
            KIND_AUTH,
            "auth_failed",
        ),
        (
            "rate_limit_error type with no other hint",
            KIND_RATE,
            "rate_limited",
        ),
        (
            "overloaded_error type with no other hint",
            KIND_OVERLOADED,
            "overloaded",
        ),
        ("an error nobody planned for", UNKNOWN_ERROR, "failed"),
        ("a failure subtype without is_error", SUBTYPE_ONLY, "failed"),
        ("not logged in text only", NOT_LOGGED_IN_TEXT, "auth_failed"),
        ("usage limit text only", USAGE_LIMIT_TEXT, "rate_limited"),
        ("not a result message", NOT_A_RESULT, "malformed"),
        ("not json", "this is not json", "malformed"),
    ];
    for (name, stdout, expected) in cases {
        for exit in [0, 1] {
            let fake = Fake::new(stdout, "", exit);

            let result = fake.run("review").await;

            let error = result.expect_err(name);
            let expected = if exit == 1 && expected == "malformed" {
                "crashed"
            } else {
                expected
            };
            assert_eq!(
                class(&error),
                expected,
                "{name} with exit {exit}: {error:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_empty_stdout_is_malformed_after_a_clean_exit_and_a_crash_after_a_failed_one() {
    let clean = Fake::new("", "", 0).run("review").await.unwrap_err();
    let failed = Fake::new("", "segfault somewhere", 139)
        .run("review")
        .await
        .unwrap_err();

    assert!(matches!(clean, ProviderError::Malformed(_)), "{clean:?}");
    assert!(
        matches!(failed, ProviderError::Crashed(ref text) if text.contains("exit code 139") && text.contains("segfault somewhere")),
        "{failed:?}"
    );
}

#[tokio::test]
async fn the_message_carries_the_reason_claude_gave() {
    let auth = Fake::new(INVALID_KEY, "", 1)
        .run("review")
        .await
        .unwrap_err();
    let limit = Fake::new(SESSION_LIMIT, "", 1)
        .run("review")
        .await
        .unwrap_err();
    let turns = Fake::new(MAX_TURNS, "", 1).run("review").await.unwrap_err();

    assert!(auth.to_string().contains("Invalid API key"), "{auth}");
    assert!(limit.to_string().contains("session limit"), "{limit}");
    assert!(turns.to_string().contains("turn"), "{turns}");
}

#[tokio::test]
async fn a_success_envelope_with_a_failed_exit_code_is_a_crash() {
    let result = Fake::new(super::support::SUCCESS, "oom", 137)
        .run("review")
        .await;

    assert!(
        matches!(result, Err(ProviderError::Crashed(ref text)) if text.contains("exit code 137")),
        "{result:?}"
    );
}
