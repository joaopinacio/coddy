use provider::ProviderError;

const MASK: &str = "[redacted]";
const TOKEN_PREFIX: &str = "sk-ant-";
const MIN_SECRET_CHARS: usize = 8;

pub(crate) fn scrub(text: &str, secret: &str) -> String {
    let mut clean = if secret.chars().count() >= MIN_SECRET_CHARS {
        text.replace(secret, MASK)
    } else {
        text.to_owned()
    };
    while let Some(start) = clean.find(TOKEN_PREFIX) {
        let tail = &clean[start + TOKEN_PREFIX.len()..];
        let length = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(tail.len());
        clean.replace_range(start..start + TOKEN_PREFIX.len() + length, MASK);
    }
    clean
}

pub(crate) fn scrub_error(error: ProviderError, secret: &str) -> ProviderError {
    let clean = |text: String| scrub(&text, secret);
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
    fn the_exact_secret_and_any_other_anthropic_token_are_masked() {
        let secret = "custom-secret-value-123";

        let clean = scrub(
            &format!("a {secret} b sk-ant-api03-AbC_123-x, c \"sk-ant-oat01-zzz\""),
            secret,
        );

        assert_eq!(clean, "a [redacted] b [redacted], c \"[redacted]\"");
    }

    #[test]
    fn a_short_secret_is_not_replaced_so_ordinary_words_survive() {
        assert_eq!(scrub("a short word", "short"), "a short word");
    }

    #[test]
    fn text_without_tokens_is_unchanged() {
        assert_eq!(scrub("nothing here", "long-enough-secret"), "nothing here");
    }
}
