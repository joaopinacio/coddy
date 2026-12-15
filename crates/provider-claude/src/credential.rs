use std::fmt;

pub const OAUTH_TOKEN_ENV: &str = "CLAUDE_CODE_OAUTH_TOKEN";
pub const API_KEY_ENV: &str = "ANTHROPIC_API_KEY";

#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

#[derive(Debug, Clone)]
pub enum Credential {
    OAuthToken(Secret),
    ApiKey(Secret),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CredentialError {
    #[error(
        "set CLAUDE_CODE_OAUTH_TOKEN (from `claude setup-token`) or ANTHROPIC_API_KEY (from the Claude Console)"
    )]
    Missing,
    #[error(
        "set only one of CLAUDE_CODE_OAUTH_TOKEN and ANTHROPIC_API_KEY, Claude Code would silently prefer the API key"
    )]
    Both,
}

impl Credential {
    pub fn env_name(&self) -> &'static str {
        match self {
            Self::OAuthToken(_) => OAUTH_TOKEN_ENV,
            Self::ApiKey(_) => API_KEY_ENV,
        }
    }

    pub fn secret(&self) -> &Secret {
        match self {
            Self::OAuthToken(secret) | Self::ApiKey(secret) => secret,
        }
    }

    pub fn from_source(source: impl Fn(&str) -> Option<String>) -> Result<Self, CredentialError> {
        let read = |key: &str| {
            source(key)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        match (read(OAUTH_TOKEN_ENV), read(API_KEY_ENV)) {
            (Some(token), None) => Ok(Self::OAuthToken(Secret::new(token))),
            (None, Some(key)) => Ok(Self::ApiKey(Secret::new(key))),
            (None, None) => Err(CredentialError::Missing),
            (Some(_), Some(_)) => Err(CredentialError::Both),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Credential, CredentialError};

    fn parse(values: &[(&str, &str)]) -> Result<Credential, CredentialError> {
        let map: HashMap<&str, String> =
            values.iter().map(|(k, v)| (*k, (*v).to_owned())).collect();
        Credential::from_source(|key| map.get(key).cloned())
    }

    #[test]
    fn the_oauth_token_is_read_trimmed() {
        let credential = parse(&[("CLAUDE_CODE_OAUTH_TOKEN", "  sk-ant-oat01-abc\n")]).unwrap();

        assert!(
            matches!(credential, Credential::OAuthToken(ref s) if s.expose() == "sk-ant-oat01-abc")
        );
        assert_eq!(credential.env_name(), "CLAUDE_CODE_OAUTH_TOKEN");
    }

    #[test]
    fn the_api_key_is_read_under_its_own_name() {
        let credential = parse(&[("ANTHROPIC_API_KEY", "sk-ant-api03-abc")]).unwrap();

        assert!(
            matches!(credential, Credential::ApiKey(ref s) if s.expose() == "sk-ant-api03-abc")
        );
        assert_eq!(credential.env_name(), "ANTHROPIC_API_KEY");
    }

    #[test]
    fn nothing_set_or_only_blank_values_is_missing() {
        assert_eq!(parse(&[]).unwrap_err(), CredentialError::Missing);
        assert_eq!(
            parse(&[("CLAUDE_CODE_OAUTH_TOKEN", " "), ("ANTHROPIC_API_KEY", "")]).unwrap_err(),
            CredentialError::Missing
        );
    }

    #[test]
    fn both_set_is_refused_because_claude_would_silently_prefer_the_api_key() {
        let error =
            parse(&[("CLAUDE_CODE_OAUTH_TOKEN", "a"), ("ANTHROPIC_API_KEY", "b")]).unwrap_err();

        assert_eq!(error, CredentialError::Both);
    }

    #[test]
    fn error_messages_name_the_variables_and_never_a_value() {
        let missing = CredentialError::Missing.to_string();
        let both = CredentialError::Both.to_string();

        for text in [missing, both] {
            assert!(text.contains("CLAUDE_CODE_OAUTH_TOKEN"), "{text}");
            assert!(text.contains("ANTHROPIC_API_KEY"), "{text}");
        }
    }
}
