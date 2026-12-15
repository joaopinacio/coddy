use std::time::Duration;

use api::config::Config;
use github_auth_github::GithubUrls;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::from_source(|key| std::env::var(key).ok())?;
    platform::telemetry::init(&config.log_filter)?;
    let pool = platform::db::connect(&config.database_url, 10, Duration::from_secs(3)).await?;
    api::migrate(&pool).await?;
    let urls = GithubUrls::github_com();
    let github_api_url = urls.api.clone();
    let github = api::github_auth(
        pool.clone(),
        &config.secret_key,
        config.github_client_id,
        urls,
    )?;
    let poller = tokio::spawn(api::poll_github_login(github.clone()));
    let app = api::app(
        pool,
        github,
        github_api_url,
        config.api_token,
        Duration::from_secs(10),
    )?;
    let listener = TcpListener::bind(&config.address).await?;
    let served = api::server::serve(listener, app).await;
    poller.abort();
    served?;
    Ok(())
}
