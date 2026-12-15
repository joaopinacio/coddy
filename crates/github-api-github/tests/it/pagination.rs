use github_api::domain::{Fetched, GithubError, Resource};
use github_api::pagination::get_all;
use github_api::ports::GithubApi;
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

use crate::support::{FakeTokens, client, leak, server};

#[tokio::test]
async fn exposes_the_next_link_and_none_on_the_last_page() {
    let server = server().await;
    let next = format!("{}/items?page=2", server.uri());
    let link = format!(
        "<{next}>; rel=\"next\", <{}/items?page=9>; rel=\"last\"",
        server.uri()
    );
    Mock::given(method("GET"))
        .and(path("/items"))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!("<{}/items?page=1>; rel=\"prev\"", server.uri()).as_str(),
                )
                .set_body_json(json!([])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/items"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", link.as_str())
                .set_body_json(json!([])),
        )
        .mount(&server)
        .await;
    let client = client(&server, leak(FakeTokens::always("t")));

    let Fetched::Modified(first) = client.get(&Resource::path("/items"), None).await.unwrap()
    else {
        panic!("expected a modified response");
    };
    assert_eq!(first.next.expect("next link").as_str(), next);

    let Fetched::Modified(last) = client
        .get(&Resource::path("/items?page=2"), None)
        .await
        .unwrap()
    else {
        panic!("expected a modified response");
    };
    assert!(last.next.is_none());
}

#[tokio::test]
async fn get_all_walks_every_page_over_http() {
    let server = server().await;
    for (page, items, next) in [
        (Some(3), json!([5]), None),
        (Some(2), json!([3, 4]), Some(3)),
        (None, json!([1, 2]), Some(2)),
    ] {
        let mut response = ResponseTemplate::new(200).set_body_json(items);
        if let Some(next) = next {
            response = response.insert_header(
                "link",
                format!("<{}/items?page={next}>; rel=\"next\"", server.uri()).as_str(),
            );
        }
        let mut mock = Mock::given(method("GET")).and(path("/items"));
        if let Some(page) = page {
            mock = mock.and(query_param("page", page.to_string()));
        }
        mock.respond_with(response).mount(&server).await;
    }
    let client = client(&server, leak(FakeTokens::always("t")));

    let items: Vec<u32> = get_all(&client, Resource::path("/items")).await.unwrap();

    assert_eq!(items, vec![1, 2, 3, 4, 5]);
}

#[tokio::test]
async fn never_sends_the_token_to_another_host_through_a_next_link() {
    let server = server().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", "<http://127.0.0.2:1/steal>; rel=\"next\"")
                .set_body_json(json!([1])),
        )
        .mount(&server)
        .await;
    let client = client(&server, leak(FakeTokens::always("t")));

    let result: Result<Vec<u32>, _> = get_all(&client, Resource::path("/items")).await;

    assert!(matches!(result, Err(GithubError::Unexpected(_))));
}
