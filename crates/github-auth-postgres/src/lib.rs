mod stored;

use anyhow::Context;
use github_auth::domain::{AuthError, AuthState};
use github_auth::ports::AuthStateStore;
use platform::secrets::SecretBox;
use sqlx::PgPool;

use crate::stored::StoredState;

pub struct PgAuthStateStore {
    pool: PgPool,
    secrets: SecretBox,
}

impl PgAuthStateStore {
    pub fn new(pool: PgPool, secrets: SecretBox) -> Self {
        Self { pool, secrets }
    }

    fn seal(&self, stored: &StoredState) -> anyhow::Result<Vec<u8>> {
        let json = serde_json::to_vec(stored).context("encode auth state")?;
        self.secrets.seal(&json)
    }

    fn open(&self, sealed: &[u8]) -> anyhow::Result<AuthState> {
        let json = self.secrets.open(sealed)?;
        let stored: StoredState = serde_json::from_slice(&json).context("decode auth state")?;
        stored.try_into()
    }
}

impl AuthStateStore for PgAuthStateStore {
    async fn load(&self) -> Result<AuthState, AuthError> {
        let sealed: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT sealed_state FROM github_auth_state")
                .fetch_optional(&self.pool)
                .await
                .map_err(|error| {
                    AuthError::Unexpected(anyhow::Error::new(error).context("load auth state"))
                })?;
        match sealed {
            None => Ok(AuthState::Disconnected),
            Some(sealed) => self.open(&sealed).map_err(AuthError::Unexpected),
        }
    }

    async fn save(&self, state: &AuthState) -> Result<(), AuthError> {
        let Some(stored) = StoredState::from_state(state) else {
            sqlx::query("DELETE FROM github_auth_state")
                .execute(&self.pool)
                .await
                .map_err(|error| {
                    AuthError::Unexpected(anyhow::Error::new(error).context("clear auth state"))
                })?;
            return Ok(());
        };
        let sealed = self.seal(&stored).map_err(AuthError::Unexpected)?;
        sqlx::query(
            "INSERT INTO github_auth_state (id, sealed_state) VALUES (true, $1) \
             ON CONFLICT (id) DO UPDATE SET sealed_state = EXCLUDED.sealed_state, updated_at = now()",
        )
        .bind(sealed)
        .execute(&self.pool)
        .await
        .map_err(|error| {
            AuthError::Unexpected(anyhow::Error::new(error).context("save auth state"))
        })?;
        Ok(())
    }
}
