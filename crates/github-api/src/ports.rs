use std::future::Future;

use crate::domain::{Etag, Fetched, GithubError, Resource, Token};

pub trait TokenSource: Send + Sync + 'static {
    fn token(&self) -> impl Future<Output = Result<Token, GithubError>> + Send;
}

pub trait GithubApi: Send + Sync + 'static {
    fn get(
        &self,
        resource: &Resource,
        etag: Option<&Etag>,
    ) -> impl Future<Output = Result<Fetched, GithubError>> + Send;
}
