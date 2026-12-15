use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use github_api::domain::{GithubError, Token};
use github_api::ports::TokenSource;
use github_api_github::GithubClient;
use wiremock::MockServer;

pub struct FakeTokens {
    next: Mutex<Vec<Result<String, GithubError>>>,
    pub calls: AtomicUsize,
}

impl FakeTokens {
    pub fn always(token: &str) -> Self {
        Self::sequence(vec![Ok(token.to_owned())])
    }

    pub fn sequence(tokens: Vec<Result<String, GithubError>>) -> Self {
        Self {
            next: Mutex::new(tokens),
            calls: AtomicUsize::new(0),
        }
    }
}

impl TokenSource for &'static FakeTokens {
    async fn token(&self) -> Result<Token, GithubError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut queue = self.next.lock().expect("lock");
        let item = if queue.len() > 1 {
            queue.remove(0)
        } else {
            match queue.first() {
                Some(Ok(token)) => Ok(token.clone()),
                _ => Err(GithubError::NotConnected),
            }
        };
        item.map(Token::new)
    }
}

pub fn leak(tokens: FakeTokens) -> &'static FakeTokens {
    Box::leak(Box::new(tokens))
}

pub async fn server() -> MockServer {
    MockServer::start().await
}

pub fn client(
    server: &MockServer,
    tokens: &'static FakeTokens,
) -> GithubClient<&'static FakeTokens> {
    GithubClient::new(server.uri(), tokens, Duration::from_secs(5)).expect("client builds")
}
