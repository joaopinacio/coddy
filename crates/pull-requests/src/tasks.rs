use anyhow::Context;
use serde_json::{Value, json};

use crate::domain::{Branch, PullNumber, PullRequest, RepositoryId, RepositoryRef, Sha};

pub const POLL_JOB_KIND: &str = "pull_request.poll";
pub const REVIEW_JOB_KIND: &str = "pull_request.review";

fn text<'a>(payload: &'a Value, key: &str) -> anyhow::Result<&'a str> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("payload has no text field {key}"))
}

fn number(payload: &Value, key: &str) -> anyhow::Result<i64> {
    payload
        .get(key)
        .and_then(Value::as_i64)
        .with_context(|| format!("payload has no number field {key}"))
}

fn repository(payload: &Value) -> anyhow::Result<RepositoryRef> {
    Ok(RepositoryRef::parse(
        number(payload, "repository_id")?,
        text(payload, "owner")?,
        text(payload, "name")?,
    )?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollTask {
    pub repository: RepositoryRef,
    pub bucket: i64,
}

impl PollTask {
    pub fn dedup_key(&self) -> String {
        format!("poll:{}:{}", self.repository.id.0, self.bucket)
    }

    pub fn payload(&self) -> Value {
        json!({
            "repository_id": self.repository.id.0,
            "owner": self.repository.owner.as_str(),
            "name": self.repository.name.as_str(),
            "bucket": self.bucket,
        })
    }

    pub fn from_payload(payload: &Value) -> anyhow::Result<Self> {
        Ok(Self {
            repository: repository(payload)?,
            bucket: number(payload, "bucket")?,
        })
    }
}

pub fn review_dedup_key(repository: RepositoryId, number: PullNumber, head: &Sha) -> String {
    format!("review:{}:{}:{head}", repository.0, number.get())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewTask {
    pub repository: RepositoryRef,
    pub number: PullNumber,
    pub base: Branch,
    pub head: Branch,
}

impl ReviewTask {
    pub fn for_pull_request(repository: &RepositoryRef, pull_request: &PullRequest) -> Self {
        Self {
            repository: repository.clone(),
            number: pull_request.number,
            base: pull_request.base.clone(),
            head: pull_request.head.clone(),
        }
    }

    pub fn dedup_key(&self) -> String {
        review_dedup_key(self.repository.id, self.number, &self.head.sha)
    }

    pub fn payload(&self) -> Value {
        json!({
            "repository_id": self.repository.id.0,
            "owner": self.repository.owner.as_str(),
            "name": self.repository.name.as_str(),
            "number": self.number.get(),
            "base_ref": self.base.name,
            "base_sha": self.base.sha.as_str(),
            "head_ref": self.head.name,
            "head_sha": self.head.sha.as_str(),
        })
    }

    pub fn from_payload(payload: &Value) -> anyhow::Result<Self> {
        let branch = |prefix: &str| -> anyhow::Result<Branch> {
            Ok(Branch::new(
                text(payload, &format!("{prefix}_ref"))?,
                text(payload, &format!("{prefix}_sha"))?,
            )?)
        };
        Ok(Self {
            repository: repository(payload)?,
            number: PullNumber::new(number(payload, "number")?)?,
            base: branch("base")?,
            head: branch("head")?,
        })
    }
}
