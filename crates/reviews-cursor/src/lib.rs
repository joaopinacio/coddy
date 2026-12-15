use provider_cursor::stream;
use reviews::domain::{AgentProvider, Usage};
use reviews::ports::{AgentReport, OutputError, OutputParser};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Default)]
pub struct CursorOutputParser;

fn unusable(text: impl Into<String>) -> OutputError {
    OutputError(text.into())
}

fn unfenced(text: &str) -> Result<&str, OutputError> {
    let text = text.trim();
    let Some(rest) = text.strip_prefix("```") else {
        return Ok(text);
    };
    let Some((tag, body)) = rest.split_once('\n') else {
        return Err(unusable("the answer is an unfinished code fence"));
    };
    if !tag.trim().is_empty() && !tag.trim().eq_ignore_ascii_case("json") {
        return Err(unusable("the answer is a code fence that is not JSON"));
    }
    let body = body
        .trim_end()
        .strip_suffix("```")
        .ok_or_else(|| unusable("the answer is an unfinished code fence"))?;
    Ok(body.trim())
}

pub fn answer_object(text: &str) -> Result<Value, OutputError> {
    let body = unfenced(text)?;
    let value: Value = serde_json::from_str(body)
        .map_err(|error| unusable(format!("the answer is not a single JSON object: {error}")))?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(unusable("the answer is not a JSON object"))
    }
}

impl OutputParser for CursorOutputParser {
    fn parse(&self, _provider: AgentProvider, output: &str) -> Result<AgentReport, OutputError> {
        let completion = stream::parse_result(output.trim())
            .map_err(|reason| unusable(format!("the Cursor result is not usable: {reason}")))?;
        let object = answer_object(&completion.text)?;
        Ok(AgentReport {
            output: reviews_claude::finder_output(&object)?,
            usage: Usage {
                input_tokens: completion.usage.input_tokens,
                output_tokens: completion.usage.output_tokens,
                cache_creation_input_tokens: completion.usage.cache_write_tokens,
                cache_read_input_tokens: completion.usage.cache_read_tokens,
            },
            cost_usd: None,
            duration_ms: Some(completion.duration_ms),
            turns: None,
            model: None,
        })
    }
}
