use std::time::Duration;

use github_auth_github::{GithubOAuthClient, GithubUrls};
use wiremock::MockServer;

pub const CLIENT_ID: &str = "test-client-id";

pub async fn server() -> MockServer {
    MockServer::start().await
}

pub fn client(server: &MockServer) -> GithubOAuthClient {
    client_with_timeout(server, Duration::from_secs(5))
}

pub fn client_with_timeout(server: &MockServer, timeout: Duration) -> GithubOAuthClient {
    GithubOAuthClient::new(
        CLIENT_ID.to_owned(),
        GithubUrls {
            web: server.uri(),
            api: server.uri(),
        },
        timeout,
    )
    .expect("client builds")
}
