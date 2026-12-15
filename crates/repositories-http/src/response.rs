use repositories::domain::{AvailableRepository, MonitoredRepository, Repository};
use serde::Serialize;
use time::OffsetDateTime;

#[derive(Serialize)]
pub struct AvailableList {
    repositories: Vec<AvailableResponse>,
}

impl From<Vec<AvailableRepository>> for AvailableList {
    fn from(available: Vec<AvailableRepository>) -> Self {
        Self {
            repositories: available.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Serialize)]
struct AvailableResponse {
    id: i64,
    owner: String,
    name: String,
    default_branch: String,
    private: bool,
    fork: bool,
    monitored: bool,
}

impl From<AvailableRepository> for AvailableResponse {
    fn from(available: AvailableRepository) -> Self {
        let Repository {
            id,
            owner,
            name,
            default_branch,
            private,
            fork,
        } = available.repository;
        Self {
            id: id.0,
            owner: owner.as_str().to_owned(),
            name: name.as_str().to_owned(),
            default_branch,
            private,
            fork,
            monitored: available.monitored,
        }
    }
}

#[derive(Serialize)]
pub struct MonitoredResponse {
    id: i64,
    owner: String,
    name: String,
    default_branch: String,
    private: bool,
    fork: bool,
    #[serde(with = "time::serde::rfc3339")]
    selected_at: OffsetDateTime,
}

impl From<MonitoredRepository> for MonitoredResponse {
    fn from(monitored: MonitoredRepository) -> Self {
        let repository = monitored.repository;
        Self {
            id: repository.id.0,
            owner: repository.owner.as_str().to_owned(),
            name: repository.name.as_str().to_owned(),
            default_branch: repository.default_branch,
            private: repository.private,
            fork: repository.fork,
            selected_at: monitored.selected_at,
        }
    }
}
