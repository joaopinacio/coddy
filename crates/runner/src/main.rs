use anyhow::Context;
use provider_claude::{ClaudeProvider, PromptRegistry};
use provider_fake::FakeProvider;
use runner::Runner;
use runner::config::{Config, ProviderChoice};
use runner::http_backend::HttpBackend;
use tokio::signal::unix::{SignalKind, signal};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::from_source(|key| std::env::var(key).ok())?;
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_new(&config.log_filter)?)
        .init();
    let backend = HttpBackend::new(
        config.backend_url.clone(),
        config.token.clone(),
        config.runner_id.clone(),
    )?;
    let mut terminate = signal(SignalKind::terminate()).context("installing SIGTERM handler")?;
    let mut interrupt = signal(SignalKind::interrupt()).context("installing SIGINT handler")?;
    let shutdown = async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    };
    tracing::info!(runner = %config.runner_id, "runner started");
    match config.provider {
        ProviderChoice::Fake(behavior) => {
            Runner::new(
                backend,
                FakeProvider::new(behavior),
                config.snapshot_dir,
                config.poll_interval,
                config.max_output_bytes,
            )
            .run(shutdown)
            .await;
        }
        ProviderChoice::Claude(claude) => {
            tracing::info!("using the claude provider");
            Runner::new(
                backend,
                ClaudeProvider::new(claude, PromptRegistry::bundled()),
                config.snapshot_dir,
                config.poll_interval,
                config.max_output_bytes,
            )
            .run(shutdown)
            .await;
        }
    }
    Ok(())
}
