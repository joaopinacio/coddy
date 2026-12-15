use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    pub text: String,
    pub usage: Usage,
    pub duration_ms: u64,
    pub session_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawUsage {
    #[serde(rename = "inputTokens")]
    input_tokens: u64,
    #[serde(rename = "outputTokens")]
    output_tokens: u64,
    #[serde(rename = "cacheReadTokens")]
    cache_read_tokens: u64,
    #[serde(rename = "cacheWriteTokens")]
    cache_write_tokens: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Raw {
    r#type: String,
    subtype: String,
    is_error: bool,
    result: Option<String>,
    duration_ms: u64,
    session_id: Option<String>,
    usage: Option<RawUsage>,
}

pub fn last_result_line(stdout: &str) -> Option<&str> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('{') && line.contains("\"result\""))
        .rfind(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .is_some_and(|value| value.get("type").and_then(Value::as_str) == Some("result"))
        })
}

pub fn parse_result(line: &str) -> Result<Completion, String> {
    let raw: Raw =
        serde_json::from_str(line).map_err(|error| format!("not a JSON result: {error}"))?;
    if raw.r#type != "result" {
        return Err("not a result event".to_owned());
    }
    if raw.is_error || raw.subtype != "success" {
        let text = raw
            .result
            .filter(|text| !text.trim().is_empty())
            .unwrap_or(raw.subtype);
        return Err(text);
    }
    let usage = raw.usage.unwrap_or_default();
    Ok(Completion {
        text: raw.result.unwrap_or_default(),
        usage: Usage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_tokens,
            cache_write_tokens: usage.cache_write_tokens,
        },
        duration_ms: raw.duration_ms,
        session_id: raw.session_id,
    })
}

#[cfg(test)]
mod tests {
    use super::{last_result_line, parse_result};

    const RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":1200,"duration_api_ms":1100,"result":"the answer","session_id":"s-1","request_id":"r-1","usage":{"inputTokens":10,"outputTokens":20,"cacheReadTokens":30,"cacheWriteTokens":40}}"#;

    #[test]
    fn the_last_result_event_wins_over_earlier_lines_and_lookalikes() {
        let stream = format!(
            "{{\"type\":\"system\",\"subtype\":\"init\"}}\n{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{{\\\"type\\\":\\\"result\\\"}}\"}}]}}}}\n\nnot json\n{RESULT}\n"
        );

        assert_eq!(last_result_line(&stream), Some(RESULT));
        let two = format!(
            "{{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"first\"}}\n{RESULT}\n"
        );
        assert_eq!(last_result_line(&two), Some(RESULT));
        assert_eq!(last_result_line("{\"type\":\"assistant\"}\n"), None);
        assert_eq!(last_result_line(""), None);
    }

    #[test]
    fn a_success_event_gives_text_usage_duration_and_session() {
        let completion = parse_result(RESULT).unwrap();

        assert_eq!(completion.text, "the answer");
        assert_eq!(completion.usage.input_tokens, 10);
        assert_eq!(completion.usage.output_tokens, 20);
        assert_eq!(completion.usage.cache_read_tokens, 30);
        assert_eq!(completion.usage.cache_write_tokens, 40);
        assert_eq!(completion.duration_ms, 1200);
        assert_eq!(completion.session_id.as_deref(), Some("s-1"));
    }

    #[test]
    fn usage_is_optional() {
        let completion =
            parse_result(r#"{"type":"result","subtype":"success","is_error":false,"result":"x"}"#)
                .unwrap();

        assert_eq!(completion.usage.input_tokens, 0);
    }

    #[test]
    fn an_error_event_reports_its_text_or_its_subtype() {
        let with_text = parse_result(
            r#"{"type":"result","subtype":"success","is_error":true,"result":"You hit your usage limit"}"#,
        );
        let without = parse_result(r#"{"type":"result","subtype":"error_during_execution"}"#);

        assert_eq!(with_text, Err("You hit your usage limit".to_owned()));
        assert_eq!(without, Err("error_during_execution".to_owned()));
    }
}
