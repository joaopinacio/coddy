use anyhow::Context;
use serde_json::{Value, json};

use crate::domain::{Owner, RepoName, Repository, RepositoryId};

pub const CLONE_JOB_KIND: &str = "repository.clone";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneTask {
    pub repository_id: RepositoryId,
    pub owner: Owner,
    pub name: RepoName,
}

impl CloneTask {
    pub fn for_repository(repository: &Repository) -> Self {
        Self {
            repository_id: repository.id,
            owner: repository.owner.clone(),
            name: repository.name.clone(),
        }
    }

    pub fn dedup_key(&self) -> String {
        format!("repository:{}", self.repository_id.0)
    }

    pub fn payload(&self) -> Value {
        json!({
            "repository_id": self.repository_id.0,
            "owner": self.owner.as_str(),
            "name": self.name.as_str(),
        })
    }

    pub fn from_payload(payload: &Value) -> anyhow::Result<Self> {
        let text = |key: &str| {
            payload
                .get(key)
                .and_then(Value::as_str)
                .with_context(|| format!("clone payload has no text field {key}"))
        };
        Ok(Self {
            repository_id: RepositoryId(
                payload
                    .get("repository_id")
                    .and_then(Value::as_i64)
                    .context("clone payload has no repository_id")?,
            ),
            owner: Owner::parse(text("owner")?)?,
            name: RepoName::parse(text("name")?)?,
        })
    }
}
