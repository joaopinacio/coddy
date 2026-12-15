use serde::de::DeserializeOwned;

use crate::domain::{Fetched, GithubError, Resource};
use crate::ports::GithubApi;

pub async fn get_all<A: GithubApi, T: DeserializeOwned>(
    api: &A,
    first: Resource,
) -> Result<Vec<T>, GithubError> {
    let mut items = Vec::new();
    let mut resource = first;
    loop {
        let response = match api.get(&resource, None).await? {
            Fetched::Modified(response) => response,
            Fetched::NotModified { .. } => {
                return Err(GithubError::Unexpected(anyhow::anyhow!(
                    "github answered not modified to an unconditional request"
                )));
            }
        };
        items.extend(response.json::<Vec<T>>()?);
        match response.next {
            Some(next) => resource = next,
            None => return Ok(items),
        }
    }
}
