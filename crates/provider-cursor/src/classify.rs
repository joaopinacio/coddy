use provider::ProviderError;

const REASON_CHARS: usize = 300;

fn has_status(text: &str, code: &str) -> bool {
    let mut from = 0;
    while let Some(offset) = text[from..].find(code) {
        let start = from + offset;
        let end = start + code.len();
        let before = text[..start].chars().next_back();
        let after = text[end..].chars().next();
        if !before.is_some_and(|c| c.is_ascii_alphanumeric())
            && !after.is_some_and(|c| c.is_ascii_alphanumeric())
        {
            return true;
        }
        from = end;
    }
    false
}

fn reason(text: &str) -> String {
    text.trim().chars().take(REASON_CHARS).collect()
}

pub(crate) fn from_text(text: &str) -> Option<ProviderError> {
    let lower = text.to_lowercase();
    let detail = reason(text);
    if has_status(&lower, "429")
        || [
            "usage limit",
            "rate limit",
            "rate-limit",
            "too many requests",
            "out of usage",
            "resource_exhausted",
            "resource exhausted",
            "spend limit",
            "usage cap",
        ]
        .iter()
        .any(|phrase| lower.contains(phrase))
        || (lower.contains("hit your") && lower.contains("limit"))
    {
        return Some(ProviderError::RateLimited(detail));
    }
    if has_status(&lower, "503")
        || has_status(&lower, "529")
        || [
            "overloaded",
            "high load",
            "service unavailable",
            "temporarily unavailable",
            "at capacity",
        ]
        .iter()
        .any(|phrase| lower.contains(phrase))
    {
        return Some(ProviderError::Overloaded(detail));
    }
    if has_status(&lower, "401")
        || has_status(&lower, "403")
        || [
            "stored authentication is invalid",
            "log in again",
            "login again",
            "authentication required",
            "not logged in",
            "session has ended",
            "could not be refreshed",
            "unauthenticated",
            "unauthorized",
            "invalid token",
            "token expired",
            "session expired",
            "agent login",
        ]
        .iter()
        .any(|phrase| lower.contains(phrase))
    {
        return Some(ProviderError::AuthFailed(detail));
    }
    None
}
