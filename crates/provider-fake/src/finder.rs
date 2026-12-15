use std::path::Path;

use provider::{Limits, Output, ProviderError};
use serde_json::{Value, json};

use crate::Behavior;

const INVENTED_EVIDENCE: &str = "this text is not in any file of the pull request";
const INVENTED_LINE: u64 = 9999;

struct Spot {
    file: String,
    line: u64,
}

pub(crate) fn output(
    behavior: Behavior,
    snapshot: &Path,
    limits: &Limits,
) -> Result<Output, ProviderError> {
    let text = match behavior {
        Behavior::FinderInvalid => {
            "I looked at the pull request and found nothing to report.".to_owned()
        }
        _ => envelope(behavior, snapshot)?,
    };
    if text.len() > limits.max_output_bytes {
        return Err(ProviderError::OutputTooLarge {
            limit: limits.max_output_bytes,
        });
    }
    Ok(Output(text))
}

fn envelope(behavior: Behavior, snapshot: &Path) -> Result<String, ProviderError> {
    let mut findings = Vec::new();
    if let Some(spot) = first_added_line(snapshot)? {
        let evidence = line_of(snapshot, &spot)?;
        findings.push(json!({
            "file": spot.file,
            "line": spot.line,
            "severity": "medium",
            "title": format!("Fake finding on {}", spot.file),
            "explanation": "A deterministic finding produced by the fake provider.",
            "evidence": evidence,
        }));
        if behavior == Behavior::FinderFabricated {
            findings.push(json!({
                "file": spot.file,
                "line": INVENTED_LINE,
                "severity": "high",
                "title": "Invented finding",
                "explanation": "The line and the evidence do not exist.",
                "evidence": INVENTED_EVIDENCE,
            }));
        }
    }
    Ok(json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": "fake review done",
        "structured_output": {
            "summary": "A fake review of the pull request.",
            "findings": findings,
        },
        "usage": {
            "input_tokens": 1200,
            "output_tokens": 300,
            "cache_creation_input_tokens": 0,
            "cache_read_input_tokens": 0,
        },
        "total_cost_usd": 0.01,
        "duration_ms": 10,
        "num_turns": 3,
        "session_id": "fake-session",
        "modelUsage": { "fake-model": {} },
    })
    .to_string())
}

fn unreadable(what: &str, error: impl std::fmt::Display) -> ProviderError {
    ProviderError::Crashed(format!("the fake finder cannot read {what}: {error}"))
}

fn first_added_line(snapshot: &Path) -> Result<Option<Spot>, ProviderError> {
    let changed = std::fs::read_to_string(snapshot.join("changed-files.json"))
        .map_err(|error| unreadable("changed-files.json", error))?;
    let changed: Value =
        serde_json::from_str(&changed).map_err(|error| unreadable("changed-files.json", error))?;
    let live: Vec<&str> = changed
        .as_array()
        .map(|files| {
            files
                .iter()
                .filter(|file| file["status"] != "deleted")
                .filter_map(|file| file["path"].as_str())
                .collect()
        })
        .unwrap_or_default();
    let diff = std::fs::read_to_string(snapshot.join("diff.patch"))
        .map_err(|error| unreadable("diff.patch", error))?;
    let mut file: Option<String> = None;
    let mut in_hunk = false;
    let mut next_line = 0_u64;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            in_hunk = false;
            file = None;
        } else if !in_hunk && let Some(path) = line.strip_prefix("+++ b/") {
            file = Some(path.trim_end_matches('\t').to_owned());
        } else if line.starts_with("@@ ") {
            in_hunk = true;
            next_line = line
                .split_whitespace()
                .find_map(|part| part.strip_prefix('+'))
                .and_then(|range| range.split(',').next())
                .and_then(|start| start.parse().ok())
                .unwrap_or(0);
        } else if in_hunk {
            match line.as_bytes().first() {
                Some(b'+') => {
                    if let Some(path) = file.as_deref().filter(|path| live.contains(path))
                        && !line[1..].trim().is_empty()
                    {
                        return Ok(Some(Spot {
                            file: path.to_owned(),
                            line: next_line,
                        }));
                    }
                    next_line += 1;
                }
                Some(b'-' | b'\\') => {}
                _ => next_line += 1,
            }
        }
    }
    Ok(None)
}

fn line_of(snapshot: &Path, spot: &Spot) -> Result<String, ProviderError> {
    let path = snapshot.join("head").join(&spot.file);
    let content = std::fs::read_to_string(&path).map_err(|error| unreadable(&spot.file, error))?;
    let index = usize::try_from(spot.line.saturating_sub(1)).unwrap_or(usize::MAX);
    content
        .lines()
        .nth(index)
        .map(|line| line.trim().to_owned())
        .ok_or_else(|| unreadable(&spot.file, "the line is missing"))
}
