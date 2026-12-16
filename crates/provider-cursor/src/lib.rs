pub mod config;
pub mod credential;
pub mod hooks;
pub mod prompts;
pub mod stream;

mod classify;
mod command;
mod redact;

use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use provider::process;
use provider::{Invocation, Limits, Output, Provider, ProviderError};

pub use config::{ConfigError, CursorConfig, Mode};
pub use credential::{CredentialError, SignIn};
pub use hooks::HooksError;
pub use prompts::{Prompt, PromptRegistry};
pub use stream::{Completion, Usage};

#[derive(Debug, Clone)]
pub struct CursorProvider {
    config: CursorConfig,
    prompts: PromptRegistry,
}

impl CursorProvider {
    pub fn new(config: CursorConfig, prompts: PromptRegistry) -> Self {
        Self { config, prompts }
    }
}

fn setup_error(what: &str, error: &std::io::Error) -> ProviderError {
    ProviderError::Failed(format!("{what}: {error}"))
}

fn private_dir(path: &Path) -> Result<(), ProviderError> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|error| setup_error("creating the private home", &error))
}

fn private_file(path: &Path, bytes: &[u8]) -> Result<(), ProviderError> {
    use std::io::Write;

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|error| setup_error("writing a private file", &error))?;
    file.write_all(bytes)
        .map_err(|error| setup_error("writing a private file", &error))
}

fn prepare_home(home: &Path, sign_in: &SignIn) -> Result<(), ProviderError> {
    std::fs::set_permissions(home, std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .map_err(|error| setup_error("securing the private home", &error))?;
    for dir in [".config/cursor", ".cursor", ".cache", ".local/share", "tmp"] {
        private_dir(&home.join(dir))?;
    }
    private_file(&command::auth_path(home), sign_in.bytes())?;
    private_file(&command::config_path(home), command::CONFIG_FILE.as_bytes())
}

fn crash_text(finished: &process::Finished) -> String {
    let status = process::describe(finished.status);
    if finished.stderr.is_empty() {
        status
    } else {
        format!("{status}: {}", finished.stderr)
    }
}

impl CursorProvider {
    async fn execute(
        &self,
        invocation: &Invocation,
        limits: &Limits,
        prompt: &Prompt,
        sign_in: &SignIn,
    ) -> Result<Output, ProviderError> {
        let home = tempfile::Builder::new()
            .prefix("coddy-cursor-")
            .tempdir_in(&self.config.work_dir)
            .map_err(|error| setup_error("creating the home directory", &error))?;
        prepare_home(home.path(), sign_in)?;
        let spec = command::build(&self.config, prompt, &invocation.snapshot, home.path());
        let stream_limits = Limits {
            timeout: limits.timeout,
            max_output_bytes: limits.max_output_bytes.max(self.config.max_stream_bytes),
        };
        let finished = process::run_to_end(spec, &stream_limits).await?;
        let Some(line) = stream::last_result_line(&finished.stdout) else {
            if finished.status.success() {
                return Err(ProviderError::Malformed(
                    "the stream ended without a result event".to_owned(),
                ));
            }
            return Err(classify::from_text(&finished.stderr)
                .unwrap_or_else(|| ProviderError::Crashed(crash_text(&finished))));
        };
        if let Err(text) = stream::parse_result(line) {
            return Err(classify::from_text(&text)
                .unwrap_or_else(|| ProviderError::Failed(text.chars().take(300).collect())));
        }
        if !finished.status.success() {
            return Err(ProviderError::Crashed(crash_text(&finished)));
        }
        if line.len() > limits.max_output_bytes {
            return Err(ProviderError::OutputTooLarge {
                limit: limits.max_output_bytes,
            });
        }
        Ok(Output(line.to_owned()))
    }
}

impl Provider for CursorProvider {
    async fn run(&self, invocation: &Invocation, limits: &Limits) -> Result<Output, ProviderError> {
        let prompt = self.prompts.get(&invocation.prompt_id).ok_or_else(|| {
            ProviderError::Failed(format!("unknown prompt id {}", invocation.prompt_id))
        })?;
        hooks::verify(&self.config.hooks_file)
            .map_err(|error| ProviderError::Failed(error.to_string()))?;
        let sign_in = SignIn::read(&self.config.auth_file)
            .and_then(|sign_in| {
                sign_in
                    .ensure_fresh((self.config.clock)())
                    .map(|()| sign_in)
            })
            .map_err(|error| ProviderError::AuthFailed(error.to_string()))?;
        let secrets = sign_in.secrets();
        self.execute(invocation, limits, prompt, &sign_in)
            .await
            .map_err(|error| redact::scrub_error(error, secrets))
            .map(|Output(text)| Output(redact::scrub(&text, secrets)))
    }
}
