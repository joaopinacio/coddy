use axum::http::{Method, StatusCode};
use repositories::domain::RepositoryError;

use crate::support::{app, failing_app, send};

type Failure = fn() -> RepositoryError;

#[tokio::test]
async fn an_inaccessible_repository_is_a_404_problem() {
    let (status, body) = send(
        &app(vec![]).router,
        Method::PUT,
        "/repositories/octocat/gone",
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "repository_not_found");
}

#[tokio::test]
async fn domain_errors_map_to_problem_codes() {
    let cases: [(Failure, StatusCode, &str); 4] = [
        (
            || RepositoryError::NotConnected,
            StatusCode::NOT_FOUND,
            "github_not_connected",
        ),
        (
            || RepositoryError::ReauthenticationRequired,
            StatusCode::CONFLICT,
            "reauthentication_required",
        ),
        (
            || RepositoryError::Unavailable(anyhow::anyhow!("boom")),
            StatusCode::SERVICE_UNAVAILABLE,
            "github_unavailable",
        ),
        (
            || RepositoryError::Unexpected(anyhow::anyhow!("postgres://user:password@host")),
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
        ),
    ];
    for (failure, expected_status, expected_code) in cases {
        let app = failing_app(failure);
        for (method, uri) in [
            (Method::GET, "/repositories/available"),
            (Method::PUT, "/repositories/octocat/one"),
        ] {
            let (status, body) = send(&app.router, method.clone(), uri).await;

            assert_eq!(status, expected_status, "{method} {uri}");
            assert_eq!(body["code"], expected_code, "{method} {uri}");
            assert!(!body.to_string().contains("password"), "{method} {uri}");
        }
    }
}
