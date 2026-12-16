#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test] functions may unwrap"
)]

mod classification;
mod command;
mod config;
mod credential;
mod hooks;
mod redaction;
mod support;
