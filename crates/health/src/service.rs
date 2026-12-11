use crate::domain::Health;
use crate::ports::DatabaseProbe;

pub struct HealthService<D> {
    database: D,
}

impl<D: DatabaseProbe> HealthService<D> {
    pub fn new(database: D) -> Self {
        Self { database }
    }

    pub async fn check(&self) -> Health {
        match self.database.ping().await {
            Ok(()) => Health::Up,
            Err(error) => {
                tracing::warn!(%error, "database probe failed");
                Health::Degraded
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::HealthService;
    use crate::domain::{Health, HealthError};
    use crate::ports::DatabaseProbe;

    struct Reachable;
    struct Unreachable;

    impl DatabaseProbe for Reachable {
        async fn ping(&self) -> Result<(), HealthError> {
            Ok(())
        }
    }

    impl DatabaseProbe for Unreachable {
        async fn ping(&self) -> Result<(), HealthError> {
            Err(anyhow::anyhow!("connection refused").into())
        }
    }

    #[tokio::test]
    async fn reports_up_when_the_database_answers() {
        assert_eq!(HealthService::new(Reachable).check().await, Health::Up);
    }

    #[tokio::test]
    async fn reports_degraded_when_the_database_fails() {
        assert_eq!(
            HealthService::new(Unreachable).check().await,
            Health::Degraded
        );
    }
}
