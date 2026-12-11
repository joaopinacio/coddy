use health::domain::HealthError;
use health::ports::DatabaseProbe;
use sqlx::PgPool;

pub struct PgDatabaseProbe {
    pool: PgPool,
}

impl PgDatabaseProbe {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl DatabaseProbe for PgDatabaseProbe {
    async fn ping(&self) -> Result<(), HealthError> {
        sqlx::query("SELECT 1")
            .execute(&self.pool)
            .await
            .map(|_| ())
            .map_err(|error| anyhow::Error::new(error).context("ping database").into())
    }
}
