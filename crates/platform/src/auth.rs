use std::fmt;

use anyhow::bail;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};

use crate::problem::problem;

const MIN_TOKEN_CHARS: usize = 32;

#[derive(Clone)]
pub struct ApiToken(String);

impl ApiToken {
    pub fn parse(value: &str) -> anyhow::Result<Self> {
        let value = value.trim();
        if value.chars().count() < MIN_TOKEN_CHARS {
            bail!("api token must have at least {MIN_TOKEN_CHARS} characters");
        }
        Ok(Self(value.to_owned()))
    }

    fn matches(&self, presented: &str) -> bool {
        let expected = self.0.as_bytes();
        let presented = presented.as_bytes();
        if expected.len() != presented.len() {
            return false;
        }
        expected
            .iter()
            .zip(presented)
            .fold(0_u8, |difference, (left, right)| {
                difference | (left ^ right)
            })
            == 0
    }
}

impl fmt::Debug for ApiToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiToken(<redacted>)")
    }
}

pub fn require_bearer(router: Router, token: ApiToken) -> Router {
    router.layer(from_fn_with_state(token, check))
}

async fn check(State(token): State<ApiToken>, request: Request, next: Next) -> Response {
    let presented = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    match presented {
        Some(presented) if token.matches(presented) => next.run(request).await,
        _ => {
            let mut response = problem(StatusCode::UNAUTHORIZED, "unauthorized").into_response();
            response
                .headers_mut()
                .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            response
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::routing::get;
    use tower::ServiceExt;

    use super::{ApiToken, require_bearer};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn app() -> Router {
        require_bearer(
            Router::new().route("/secret", get(|| async { "ok" })),
            ApiToken::parse(TOKEN).unwrap(),
        )
    }

    async fn status(authorization: Option<&str>) -> StatusCode {
        let mut request = Request::get("/secret");
        if let Some(value) = authorization {
            request = request.header("authorization", value);
        }
        app()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
            .status()
    }

    #[tokio::test]
    async fn lets_a_matching_bearer_token_through() {
        assert_eq!(
            status(Some(&format!("Bearer {TOKEN}"))).await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn rejects_a_missing_header() {
        assert_eq!(status(None).await, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn rejects_a_wrong_token() {
        let wrong = "Bearer 0123456789abcdef0123456789abcdeX";
        assert_eq!(status(Some(wrong)).await, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn rejects_a_token_that_is_only_a_prefix() {
        assert_eq!(
            status(Some("Bearer 0123456789abcdef")).await,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn rejects_another_scheme() {
        assert_eq!(
            status(Some(&format!("Basic {TOKEN}"))).await,
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn refuses_a_short_token() {
        assert!(ApiToken::parse("short").is_err());
    }

    #[test]
    fn debug_output_hides_the_token() {
        assert_eq!(
            format!("{:?}", ApiToken::parse(TOKEN).unwrap()),
            "ApiToken(<redacted>)"
        );
    }
}
