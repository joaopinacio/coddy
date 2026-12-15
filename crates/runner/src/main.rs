use anyhow::Context;
use provider_claude::ClaudeProvider;
use provider_cursor::CursorProvider;
use provider_fake::FakeProvider;
use runner::config::{Config, ProviderChoice};
use runner::http_backend::HttpBackend;
use runner::{ProviderName, Providers, Runner};
use tokio::signal::unix::{SignalKind, signal};

fn providers(choice: ProviderChoice) -> Providers {
    match choice {
        ProviderChoice::Fake(behavior) => {
            Providers::single(ProviderName::Claude, FakeProvider::new(behavior))
        }
        ProviderChoice::Real { claude, cursor } => {
            let mut providers = Providers::new();
            if let Some(config) = claude {
                providers = providers.with(
                    ProviderName::Claude,
                    ClaudeProvider::new(*config, provider_claude::PromptRegistry::bundled()),
                );
            }
            if let Some(config) = cursor {
                providers = providers.with(
                    ProviderName::Cursor,
                    CursorProvider::new(*config, provider_cursor::PromptRegistry::bundled()),
                );
            }
            providers
        }
    }
}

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
    let providers = providers(config.provider);
    tracing::info!(
        runner = %config.runner_id,
        providers = ?providers.names(),
        "runner started"
    );
    Runner::new(
        backend,
        providers,
        config.snapshot_dir,
        config.poll_interval,
        config.max_output_bytes,
    )
    .run(shutdown)
    .await;
    Ok(())
}
