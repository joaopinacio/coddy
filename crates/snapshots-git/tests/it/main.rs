#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test] functions may unwrap"
)]

mod attributes;
mod caps;
mod crash;
mod hardening;
mod hostile;
mod layout;
mod lifecycle;
mod merge_base;
mod missing;
mod support;
