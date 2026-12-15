#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test] functions may unwrap"
)]

mod classification;
mod command;
mod config;
mod credential;
mod redaction;
mod support;
