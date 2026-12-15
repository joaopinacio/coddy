use std::time::Duration;

use api::server::{Shutdown, serve};
use axum::Router;
use tokio::net::TcpListener;
use tokio::time::timeout;

#[tokio::test]
async fn every_waiter_wakes_when_shutdown_is_triggered() {
    let shutdown = Shutdown::new();
    let first = tokio::spawn(shutdown.signal());
    let second = tokio::spawn(shutdown.signal());

    shutdown.trigger();

    timeout(Duration::from_secs(5), first)
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(5), second)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn a_waiter_created_after_the_trigger_wakes_at_once() {
    let shutdown = Shutdown::new();
    shutdown.trigger();

    timeout(Duration::from_secs(5), shutdown.signal())
        .await
        .unwrap();
}

#[tokio::test]
async fn nobody_wakes_before_the_trigger() {
    let shutdown = Shutdown::new();

    let waited = timeout(Duration::from_millis(100), shutdown.signal()).await;

    assert!(waited.is_err());
}

#[tokio::test]
async fn the_server_stops_when_shutdown_is_triggered() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shutdown = Shutdown::new();
    let serving = tokio::spawn(serve(listener, Router::new(), shutdown.signal()));

    shutdown.trigger();

    timeout(Duration::from_secs(5), serving)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
