pub mod config;
pub mod credential;
pub mod envelope;
pub mod prompts;

mod command;
mod redact;

use provider::process;
use provider::{Invocation, Limits, Output, Provider, ProviderError};

pub use config::{ClaudeConfig, ConfigError};
pub use credential::{Credential, CredentialError, Secret};
pub use envelope::{Completion, Usage};
pub use prompts::{Prompt, PromptRegistry};

#[derive(Debug, Clone)]
pub struct ClaudeProvider {
    config: ClaudeConfig,
    prompts: PromptRegistry,
}

impl ClaudeProvider {
    pub fn new(config: ClaudeConfig, prompts: PromptRegistry) -> Self {
        Self { config, prompts }
    }
}

impl ClaudeProvider {
    async fn execute(
        &self,
        invocation: &Invocation,
        limits: &Limits,
    ) -> Result<Output, ProviderError> {
        let prompt = self.prompts.get(&invocation.prompt_id).ok_or_else(|| {
            ProviderError::Failed(format!("unknown prompt id {}", invocation.prompt_id))
        })?;
        let home = tempfile::Builder::new()
            .prefix("coddy-claude-")
            .tempdir_in(&self.config.work_dir)
            .map_err(|error| {
                ProviderError::Failed(format!("creating the home directory: {error}"))
            })?;
        let spec = command::build(&self.config, prompt, &invocation.snapshot, home.path());
        let finished = process::run_to_end(spec, limits).await?;
        let parsed = envelope::parse(&finished.stdout);
        if !finished.status.success() && matches!(parsed, Ok(_) | Err(ProviderError::Malformed(_)))
        {
            return Err(ProviderError::Crashed(crash_text(&finished)));
        }
        let completion = parsed?;
        if prompt.json_schema.is_some() && completion.structured_output.is_none() {
            return Err(ProviderError::Malformed(
                "the prompt needs structured output and Claude returned none".to_owned(),
            ));
        }
        Ok(Output(finished.stdout.trim().to_owned()))
    }
}

fn crash_text(finished: &process::Finished) -> String {
    let status = process::describe(finished.status);
    if finished.stderr.is_empty() {
        status
    } else {
        format!("{status}: {}", finished.stderr)
    }
}

impl Provider for ClaudeProvider {
    async fn run(&self, invocation: &Invocation, limits: &Limits) -> Result<Output, ProviderError> {
        let secret = self.config.credential.secret().expose();
        self.execute(invocation, limits)
            .await
            .map_err(|error| redact::scrub_error(error, secret))
            .map(|Output(text)| Output(redact::scrub(&text, secret)))
    }
}
