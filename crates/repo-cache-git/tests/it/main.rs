#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test] functions may unwrap"
)]

mod failures;
mod hardening;
mod http;
mod support;
mod sync;
