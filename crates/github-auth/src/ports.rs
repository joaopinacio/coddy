use std::future::Future;

use time::OffsetDateTime;

use crate::domain::{
    AccessToken, AuthError, AuthState, DeviceAuthorization, DeviceCode, GithubLogin, PollOutcome,
    RefreshError, RefreshToken, TokenGrant,
};

pub trait GithubOAuth: Send + Sync + 'static {
    fn request_device_code(
        &self,
        scope: &str,
    ) -> impl Future<Output = Result<DeviceAuthorization, AuthError>> + Send;

    fn poll_device_code(
        &self,
        device_code: &DeviceCode,
    ) -> impl Future<Output = Result<PollOutcome, AuthError>> + Send;

    fn refresh(
        &self,
        refresh_token: &RefreshToken,
    ) -> impl Future<Output = Result<TokenGrant, RefreshError>> + Send;

    fn fetch_login(
        &self,
        access_token: &AccessToken,
    ) -> impl Future<Output = Result<GithubLogin, AuthError>> + Send;
}

pub trait AuthStateStore: Send + Sync + 'static {
    fn load(&self) -> impl Future<Output = Result<AuthState, AuthError>> + Send;

    fn save(&self, state: &AuthState) -> impl Future<Output = Result<(), AuthError>> + Send;
}

pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> OffsetDateTime;
}
