use provider_claude::envelope;
use reviews::domain::AgentProvider;
use reviews::domain::Usage;
use reviews::ports::{AgentReport, OutputError, OutputParser};
use reviews::validate::{FinderOutput, RawFinding};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, Default)]
pub struct ClaudeOutputParser;

#[derive(Deserialize)]
struct FindingDto {
    file: String,
    line: i64,
    end_line: Option<i64>,
    severity: String,
    title: String,
    explanation: String,
    evidence: String,
    suggestion: Option<String>,
}

impl From<FindingDto> for RawFinding {
    fn from(dto: FindingDto) -> Self {
        Self {
            file: dto.file,
            line: dto.line,
            end_line: dto.end_line,
            severity: dto.severity,
            title: dto.title,
            explanation: dto.explanation,
            evidence: dto.evidence,
            suggestion: dto.suggestion,
        }
    }
}

fn unusable(text: impl Into<String>) -> OutputError {
    OutputError(text.into())
}

pub fn finder_output(structured: &Value) -> Result<FinderOutput, OutputError> {
    let object = structured
        .as_object()
        .ok_or_else(|| unusable("the structured output is not an object"))?;
    let summary = object
        .get("summary")
        .and_then(Value::as_str)
        .ok_or_else(|| unusable("the structured output has no summary text"))?;
    let entries = object
        .get("findings")
        .and_then(Value::as_array)
        .ok_or_else(|| unusable("the structured output has no findings list"))?;
    let mut findings = Vec::with_capacity(entries.len());
    let mut malformed = 0_u32;
    for entry in entries {
        match serde_json::from_value::<FindingDto>(entry.clone()) {
            Ok(dto) => findings.push(RawFinding::from(dto)),
            Err(_) => malformed = malformed.saturating_add(1),
        }
    }
    Ok(FinderOutput {
        summary: summary.to_owned(),
        findings,
        malformed,
    })
}

impl OutputParser for ClaudeOutputParser {
    fn parse(&self, _provider: AgentProvider, output: &str) -> Result<AgentReport, OutputError> {
        let completion = envelope::parse(output).map_err(|error| unusable(error.to_string()))?;
        let structured = completion
            .structured_output
            .as_ref()
            .ok_or_else(|| unusable("the result has no structured output"))?;
        Ok(AgentReport {
            output: finder_output(structured)?,
            usage: Usage {
                input_tokens: completion.usage.input_tokens,
                output_tokens: completion.usage.output_tokens,
                cache_creation_input_tokens: completion.usage.cache_creation_input_tokens,
                cache_read_input_tokens: completion.usage.cache_read_input_tokens,
            },
            cost_usd: completion.total_cost_usd,
            duration_ms: Some(completion.duration_ms),
            turns: Some(completion.num_turns),
            model: completion.model,
        })
    }
}
