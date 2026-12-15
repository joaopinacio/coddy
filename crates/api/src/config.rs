use anyhow::Context;
use platform::auth::ApiToken;
use platform::secrets::SecretKey;

pub const DEFAULT_GITHUB_CLIENT_ID: &str = "Ov23liXjUY8hujgeJbNG";

pub struct Config {
    pub address: String,
    pub database_url: String,
    pub log_filter: String,
    pub api_token: ApiToken,
    pub secret_key: SecretKey,
    pub github_client_id: String,
}

impl Config {
    pub fn from_source(source: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let required = |key: &str| source(key).with_context(|| format!("{key} is not set"));
        Ok(Self {
            address: source("ADDRESS").unwrap_or_else(|| "0.0.0.0:3000".to_owned()),
            database_url: required("DATABASE_URL")?,
            log_filter: source("LOG_FILTER").unwrap_or_else(|| "info".to_owned()),
            api_token: ApiToken::parse(&required("CODDY_API_TOKEN")?)
                .context("CODDY_API_TOKEN is invalid")?,
            secret_key: SecretKey::from_hex(&required("CODDY_SECRET_KEY")?)
                .context("CODDY_SECRET_KEY is invalid")?,
            github_client_id: source("CODDY_GITHUB_CLIENT_ID")
                .unwrap_or_else(|| DEFAULT_GITHUB_CLIENT_ID.to_owned()),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Config, DEFAULT_GITHUB_CLIENT_ID};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn values() -> HashMap<&'static str, String> {
        HashMap::from([
            ("DATABASE_URL", "postgres://localhost/coddy".to_owned()),
            ("CODDY_API_TOKEN", TOKEN.to_owned()),
            ("CODDY_SECRET_KEY", "ab".repeat(32)),
        ])
    }

    fn load(values: &HashMap<&'static str, String>) -> anyhow::Result<Config> {
        Config::from_source(|key| values.get(key).cloned())
    }

    #[test]
    fn applies_defaults() {
        let config = load(&values()).unwrap();

        assert_eq!(config.address, "0.0.0.0:3000");
        assert_eq!(config.log_filter, "info");
        assert_eq!(config.github_client_id, DEFAULT_GITHUB_CLIENT_ID);
    }

    #[test]
    fn lets_the_github_client_id_be_overridden() {
        let mut values = values();
        values.insert("CODDY_GITHUB_CLIENT_ID", "own-app".to_owned());

        assert_eq!(load(&values).unwrap().github_client_id, "own-app");
    }

    #[test]
    fn each_required_value_stops_startup_when_missing() {
        for key in ["DATABASE_URL", "CODDY_API_TOKEN", "CODDY_SECRET_KEY"] {
            let mut values = values();
            values.remove(key);

            let error = load(&values).err().expect("startup should fail");

            assert!(error.to_string().contains(key), "{key}: {error}");
        }
    }

    #[test]
    fn a_short_api_token_is_refused() {
        let mut values = values();
        values.insert("CODDY_API_TOKEN", "short".to_owned());

        assert!(load(&values).is_err());
    }

    #[test]
    fn a_malformed_secret_key_is_refused() {
        let mut values = values();
        values.insert("CODDY_SECRET_KEY", "not-hex".to_owned());

        assert!(load(&values).is_err());
    }
}
