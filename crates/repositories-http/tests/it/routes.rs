use axum::http::{Method, StatusCode};

use crate::support::{app, repository, send};

#[tokio::test]
async fn available_lists_repositories_and_flags_the_monitored_ones() {
    let app = app(vec![
        repository(1, "octocat", "one"),
        repository(2, "octocat", "two"),
    ]);
    send(&app.router, Method::PUT, "/repositories/octocat/two").await;

    let (status, body) = send(&app.router, Method::GET, "/repositories/available").await;

    assert_eq!(status, StatusCode::OK);
    let items = body["repositories"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], 1);
    assert_eq!(items[0]["owner"], "octocat");
    assert_eq!(items[0]["name"], "one");
    assert_eq!(items[0]["default_branch"], "main");
    assert_eq!(items[0]["private"], false);
    assert_eq!(items[0]["fork"], false);
    assert_eq!(items[0]["monitored"], false);
    assert_eq!(items[1]["monitored"], true);
}

#[tokio::test]
async fn put_selects_the_repository_and_returns_it() {
    let app = app(vec![repository(1, "octocat", "one")]);

    let (status, body) = send(&app.router, Method::PUT, "/repositories/octocat/one").await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], 1);
    assert_eq!(body["owner"], "octocat");
    assert_eq!(body["name"], "one");
    assert_eq!(body["default_branch"], "main");
    assert_eq!(body["fork"], false);
    assert_eq!(body["selected_at"], "2024-10-04T00:00:00Z");
    assert_eq!(app.scheduler.count(), 1);
}

#[tokio::test]
async fn put_twice_answers_the_same_and_schedules_once() {
    let app = app(vec![repository(1, "octocat", "one")]);

    let first = send(&app.router, Method::PUT, "/repositories/octocat/one").await;
    let second = send(&app.router, Method::PUT, "/repositories/octocat/one").await;

    assert_eq!(first, second);
    assert_eq!(app.scheduler.count(), 1);
}

#[tokio::test]
async fn delete_unselects_and_is_idempotent() {
    let app = app(vec![repository(1, "octocat", "one")]);
    send(&app.router, Method::PUT, "/repositories/octocat/one").await;

    let first = send(&app.router, Method::DELETE, "/repositories/octocat/one").await;
    let second = send(&app.router, Method::DELETE, "/repositories/octocat/one").await;
    let (_, listed) = send(&app.router, Method::GET, "/repositories/available").await;

    assert_eq!(first.0, StatusCode::NO_CONTENT);
    assert_eq!(second.0, StatusCode::NO_CONTENT);
    assert_eq!(listed["repositories"][0]["monitored"], false);
}

#[tokio::test]
async fn unsafe_names_are_rejected_before_any_work() {
    let app = app(vec![repository(1, "octocat", "one")]);
    let uris = [
        "/repositories/octocat/..",
        "/repositories/octocat/%2E%2E",
        "/repositories/..%2Foctocat/one",
        "/repositories/a%2Fb/one",
        "/repositories/octocat/a%2Fb",
        "/repositories/-x/one",
        "/repositories/octocat/-rf",
        "/repositories/octocat/a%20b",
        "/repositories/octocat/%00",
    ];
    for uri in uris {
        for method in [Method::PUT, Method::DELETE] {
            let (status, body) = send(&app.router, method.clone(), uri).await;

            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri}");
            assert_eq!(body["code"], "invalid_repository", "{method} {uri}");
        }
    }
    assert_eq!(app.scheduler.count(), 0);
}
