use repo_cache::domain::{AccessToken, CacheError};

const STDERR_TAIL_BYTES: usize = 2000;

pub(crate) fn failure(action: &str, stderr: &[u8], token: Option<&AccessToken>) -> CacheError {
    let text = String::from_utf8_lossy(stderr);
    let redacted = redact(&text, token);
    let shown = tail(&redacted);
    let lower = text.to_ascii_lowercase();
    let has = |needle: &str| lower.contains(needle);
    let cause = || anyhow::anyhow!("git {action} failed: {}", shown.trim());
    if has("repository not found")
        || has("does not appear to be a git repository")
        || (has("repository '") && has("' not found"))
        || has("returned error: 404")
    {
        CacheError::NotFound
    } else if has("authentication failed")
        || has("terminal prompts disabled")
        || has("could not read username")
        || has("could not read password")
        || has("invalid username or token")
        || has("returned error: 401")
        || has("returned error: 403")
    {
        CacheError::Unauthorized
    } else if has("unable to access")
        || has("the remote end hung up")
        || has("early eof")
        || has("unexpected disconnect")
        || has("could not resolve host")
    {
        CacheError::Unavailable(cause())
    } else {
        CacheError::Unexpected(cause())
    }
}

fn redact(text: &str, token: Option<&AccessToken>) -> String {
    match token {
        Some(token) if !token.expose().is_empty() => text.replace(token.expose(), "<redacted>"),
        _ => text.to_owned(),
    }
}

fn tail(text: &str) -> &str {
    if text.len() <= STDERR_TAIL_BYTES {
        text
    } else {
        &text[text.ceil_char_boundary(text.len() - STDERR_TAIL_BYTES)..]
    }
}
