use std::time::Duration;

use api::config::Config;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::from_source(|key| std::env::var(key).ok())?;
    platform::telemetry::init(&config.log_filter)?;
    let pool = platform::db::connect(&config.database_url, 10, Duration::from_secs(3)).await?;
    let app = api::app(pool, Duration::from_secs(10));
    let listener = TcpListener::bind(&config.address).await?;
    api::server::serve(listener, app).await?;
    Ok(())
}
