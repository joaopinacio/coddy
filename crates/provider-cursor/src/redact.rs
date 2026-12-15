use provider::ProviderError;

const MASK: &str = "[redacted]";
const MIN_SECRET_CHARS: usize = 8;
const JWT_PREFIX: &str = "eyJ";

fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

pub(crate) fn scrub(text: &str, secrets: &[String]) -> String {
    let mut clean = text.to_owned();
    for secret in secrets {
        if secret.chars().count() >= MIN_SECRET_CHARS {
            clean = clean.replace(secret.as_str(), MASK);
        }
    }
    let mut from = 0;
    while let Some(offset) = clean[from..].find(JWT_PREFIX) {
        let start = from + offset;
        let tail = &clean[start..];
        let length = tail.find(|c: char| !token_char(c)).unwrap_or(tail.len());
        if tail[..length].matches('.').count() >= 2 {
            clean.replace_range(start..start + length, MASK);
            from = start + MASK.len();
        } else {
            from = start + JWT_PREFIX.len();
        }
    }
    clean
}

pub(crate) fn scrub_error(error: ProviderError, secrets: &[String]) -> ProviderError {
    let clean = |text: String| scrub(&text, secrets);
    match error {
        ProviderError::Crashed(text) => ProviderError::Crashed(clean(text)),
        ProviderError::Failed(text) => ProviderError::Failed(clean(text)),
        ProviderError::Malformed(text) => ProviderError::Malformed(clean(text)),
        ProviderError::AuthFailed(text) => ProviderError::AuthFailed(clean(text)),
        ProviderError::RateLimited(text) => ProviderError::RateLimited(clean(text)),
        ProviderError::Overloaded(text) => ProviderError::Overloaded(clean(text)),
        ProviderError::Timeout | ProviderError::OutputTooLarge { .. } => error,
    }
}

#[cfg(test)]
mod tests {
    use super::scrub;

    #[test]
    fn exact_secrets_and_any_jwt_shaped_text_are_masked() {
        let secrets = vec!["custom-secret-value-123".to_owned()];

        let clean = scrub(
            "a custom-secret-value-123 b eyJhbGciOiJub25lIn0.eyJleHAiOjF9.c2ln, c \"eyJa.b.c\"",
            &secrets,
        );

        assert_eq!(clean, "a [redacted] b [redacted], c \"[redacted]\"");
    }

    #[test]
    fn short_secrets_and_jwt_lookalikes_without_three_parts_survive() {
        let secrets = vec!["short".to_owned()];

        assert_eq!(
            scrub("a short word eyJ only eyJ.x", &secrets),
            "a short word eyJ only eyJ.x"
        );
    }

    #[test]
    fn several_tokens_in_one_text_are_all_masked() {
        let text = "eyJa.b.c and eyJd.e.f";

        assert_eq!(scrub(text, &[]), "[redacted] and [redacted]");
    }
}
