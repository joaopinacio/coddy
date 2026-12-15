use std::collections::HashMap;
use std::sync::Mutex;

use github_api::domain::{Etag, Fetched, GithubError, RateLimit, Resource, Response};
use github_api::pagination::get_all;
use github_api::ports::GithubApi;

struct FakeApi {
    pages: HashMap<String, (String, Option<String>)>,
    requested: Mutex<Vec<String>>,
}

impl FakeApi {
    fn new(pages: &[(&str, &str, Option<&str>)]) -> Self {
        Self {
            pages: pages
                .iter()
                .map(|(path, body, next)| {
                    (
                        (*path).to_owned(),
                        ((*body).to_owned(), next.map(str::to_owned)),
                    )
                })
                .collect(),
            requested: Mutex::new(Vec::new()),
        }
    }
}

impl GithubApi for FakeApi {
    async fn get(&self, resource: &Resource, etag: Option<&Etag>) -> Result<Fetched, GithubError> {
        assert!(etag.is_none(), "pagination must not send an etag");
        self.requested
            .lock()
            .expect("lock")
            .push(resource.as_str().to_owned());
        let (body, next) = self
            .pages
            .get(resource.as_str())
            .ok_or(GithubError::NotFound)?;
        Ok(Fetched::Modified(Response {
            body: body.clone().into_bytes(),
            etag: None,
            next: next.clone().map(Resource::path),
            rate_limit: RateLimit::default(),
            poll_interval: None,
        }))
    }
}

#[tokio::test]
async fn follows_next_links_until_the_last_page() {
    let api = FakeApi::new(&[
        ("/items", "[1,2]", Some("/items?page=2")),
        ("/items?page=2", "[3]", Some("/items?page=3")),
        ("/items?page=3", "[4,5]", None),
    ]);

    let items: Vec<u32> = get_all(&api, Resource::path("/items")).await.unwrap();

    assert_eq!(items, vec![1, 2, 3, 4, 5]);
    assert_eq!(
        *api.requested.lock().unwrap(),
        vec!["/items", "/items?page=2", "/items?page=3"]
    );
}

#[tokio::test]
async fn a_single_page_makes_one_request() {
    let api = FakeApi::new(&[("/items", "[]", None)]);

    let items: Vec<u32> = get_all(&api, Resource::path("/items")).await.unwrap();

    assert!(items.is_empty());
    assert_eq!(api.requested.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failing_page_fails_the_whole_listing() {
    let api = FakeApi::new(&[("/items", "[1]", Some("/missing"))]);

    let result: Result<Vec<u32>, _> = get_all(&api, Resource::path("/items")).await;

    assert!(matches!(result, Err(GithubError::NotFound)));
}

#[tokio::test]
async fn a_body_that_is_not_a_list_is_unexpected() {
    let api = FakeApi::new(&[("/items", "{\"a\":1}", None)]);

    let result: Result<Vec<u32>, _> = get_all(&api, Resource::path("/items")).await;

    assert!(matches!(result, Err(GithubError::Unexpected(_))));
}
