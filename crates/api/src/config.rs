use anyhow::Context;

pub struct Config {
    pub address: String,
    pub database_url: String,
    pub log_filter: String,
}

impl Config {
    pub fn from_source(source: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        Ok(Self {
            address: source("ADDRESS").unwrap_or_else(|| "0.0.0.0:3000".to_owned()),
            database_url: source("DATABASE_URL").context("DATABASE_URL is not set")?,
            log_filter: source("LOG_FILTER").unwrap_or_else(|| "info".to_owned()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn fails_without_a_database_url() {
        assert!(Config::from_source(|_| None).is_err());
    }

    #[test]
    fn applies_defaults() {
        let config = Config::from_source(|key| {
            (key == "DATABASE_URL").then(|| "postgres://localhost/coddy".to_owned())
        })
        .unwrap();

        assert_eq!(config.address, "0.0.0.0:3000");
        assert_eq!(config.log_filter, "info");
    }
}
