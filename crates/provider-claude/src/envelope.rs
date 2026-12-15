use provider::ProviderError;
use serde::Deserialize;
use serde_json::Value;

const REASON_CHARS: usize = 300;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    pub text: String,
    pub structured_output: Option<Value>,
    pub usage: Usage,
    pub total_cost_usd: Option<f64>,
    pub duration_ms: u64,
    pub duration_api_ms: Option<u64>,
    pub num_turns: u32,
    pub session_id: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawUsage {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Raw {
    r#type: String,
    subtype: String,
    is_error: bool,
    result: Option<String>,
    structured_output: Option<Value>,
    api_error_status: Option<u16>,
    api_error: Option<String>,
    api_error_type: Option<String>,
    errors: Vec<String>,
    usage: RawUsage,
    total_cost_usd: Option<f64>,
    duration_ms: u64,
    duration_api_ms: Option<u64>,
    num_turns: u32,
    session_id: Option<String>,
    #[serde(rename = "modelUsage")]
    model_usage: Option<serde_json::Map<String, Value>>,
}

pub fn parse(stdout: &str) -> Result<Completion, ProviderError> {
    let raw: Raw = serde_json::from_str(stdout.trim())
        .map_err(|error| ProviderError::Malformed(format!("not a JSON result: {error}")))?;
    if raw.r#type != "result" {
        return Err(ProviderError::Malformed(
            "the output is not a result message".to_owned(),
        ));
    }
    if raw.is_error || raw.subtype != "success" {
        return Err(classify(&raw));
    }
    Ok(Completion {
        text: raw.result.unwrap_or_default(),
        structured_output: raw.structured_output,
        usage: Usage {
            input_tokens: raw.usage.input_tokens,
            output_tokens: raw.usage.output_tokens,
            cache_creation_input_tokens: raw.usage.cache_creation_input_tokens,
            cache_read_input_tokens: raw.usage.cache_read_input_tokens,
        },
        total_cost_usd: raw.total_cost_usd,
        duration_ms: raw.duration_ms,
        duration_api_ms: raw.duration_api_ms,
        num_turns: raw.num_turns,
        session_id: raw.session_id,
        model: raw
            .model_usage
            .and_then(|usage| usage.keys().next().cloned()),
    })
}

fn reason(raw: &Raw) -> String {
    let text = match raw.result.as_deref().map(str::trim) {
        Some(result) if !result.is_empty() => result.to_owned(),
        _ if !raw.errors.is_empty() => raw.errors.join("; "),
        _ => raw.subtype.clone(),
    };
    text.chars().take(REASON_CHARS).collect()
}

fn classify(raw: &Raw) -> ProviderError {
    let reason = reason(raw);
    match raw.subtype.as_str() {
        "error_max_turns" => {
            return ProviderError::Failed(format!(
                "the turn limit was reached after {} turns",
                raw.num_turns
            ));
        }
        "error_max_structured_output_retries" => {
            return ProviderError::Malformed(format!(
                "no valid structured output after retries: {reason}"
            ));
        }
        "error_max_budget_usd" | "error_during_execution" => {
            return ProviderError::Failed(format!("{}: {reason}", raw.subtype));
        }
        _ => {}
    }
    let status = raw.api_error_status;
    let category = raw.api_error.as_deref().unwrap_or_default();
    let kind = raw.api_error_type.as_deref().unwrap_or_default();
    let text = reason.to_lowercase();
    let detail = match status {
        Some(status) => format!("{reason} (HTTP {status})"),
        None => reason.clone(),
    };
    if status == Some(429)
        || category == "rate_limit"
        || kind == "rate_limit_error"
        || text.contains("usage limit")
        || (text.contains("hit your") && text.contains("limit"))
        || text.contains("temporarily limiting requests")
        || text.contains("request rejected (429)")
    {
        return ProviderError::RateLimited(detail);
    }
    if status == Some(529)
        || category == "overloaded"
        || kind == "overloaded_error"
        || text.contains("overloaded")
        || text.contains("high load")
    {
        return ProviderError::Overloaded(detail);
    }
    if matches!(status, Some(401 | 403))
        || matches!(
            category,
            "no_credential"
                | "authentication_failed"
                | "oauth_org_not_allowed"
                | "account_on_hold"
                | "billing_error"
                | "cloud_credential_error"
        )
        || matches!(kind, "authentication_error" | "permission_error")
        || [
            "not logged in",
            "login expired",
            "login reached its time limit",
            "invalid api key",
            "token revoked",
            "oauth session expired",
            "failed to authenticate",
            "authentication required",
            "account is on hold",
            "credit balance is too low",
        ]
        .iter()
        .any(|phrase| text.contains(phrase))
    {
        return ProviderError::AuthFailed(detail);
    }
    ProviderError::Failed(detail)
}

#[cfg(test)]
mod tests {
    use provider::ProviderError;

    use super::parse;

    #[test]
    fn missing_optional_fields_default_instead_of_failing() {
        let completion =
            parse(r#"{"type":"result","subtype":"success","is_error":false,"result":"ok"}"#)
                .unwrap();

        assert_eq!(completion.text, "ok");
        assert_eq!(completion.usage.input_tokens, 0);
        assert_eq!(completion.total_cost_usd, None);
        assert_eq!(completion.num_turns, 0);
    }

    #[test]
    fn the_model_comes_from_the_per_model_usage_when_present() {
        let with = parse(
            r#"{"type":"result","subtype":"success","modelUsage":{"claude-b":{},"claude-a":{}}}"#,
        )
        .unwrap();
        let without = parse(r#"{"type":"result","subtype":"success"}"#).unwrap();

        assert_eq!(with.model.as_deref(), Some("claude-a"));
        assert_eq!(without.model, None);
    }

    #[test]
    fn surrounding_whitespace_is_ignored_and_other_types_are_refused() {
        assert!(parse("  {\"type\":\"result\",\"subtype\":\"success\"}\n").is_ok());
        assert!(matches!(
            parse(r#"{"type":"assistant"}"#),
            Err(ProviderError::Malformed(_))
        ));
    }

    #[test]
    fn a_long_reason_is_cut() {
        let long = "x".repeat(5000);
        let text =
            format!(r#"{{"type":"result","subtype":"success","is_error":true,"result":"{long}"}}"#);

        let ProviderError::Failed(message) = parse(&text).unwrap_err() else {
            panic!("expected a generic failure");
        };

        assert_eq!(message.chars().count(), 300);
    }
}
