use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use provider::{Invocation, Limits, Output, Provider, ProviderError};
use provider_claude::{ClaudeConfig, ClaudeProvider, Credential, Prompt, PromptRegistry, Secret};
use tempfile::TempDir;

pub const OAUTH_SECRET: &str = "sk-ant-oat01-TESTONLYtestonlyTESTONLY0123456789abcdefghij";
pub const PROMPT_TEXT: &str = "Review the diff and list every problem you find.";
pub const SCHEMA: &str = r#"{"type":"object","properties":{"findings":{"type":"array"}}}"#;

pub const SUCCESS: &str = r#"{"type":"result","subtype":"success","is_error":false,"api_error_status":null,"duration_ms":4210,"duration_api_ms":3900,"num_turns":3,"result":"Found 2 files","stop_reason":"end_turn","session_id":"session-1","total_cost_usd":0.0421,"usage":{"input_tokens":120,"cache_creation_input_tokens":300,"cache_read_input_tokens":4000,"output_tokens":85,"server_tool_use":{"web_search_requests":0,"web_fetch_requests":0},"service_tier":"standard"},"modelUsage":{},"permission_denials":[],"terminal_reason":"completed","uuid":"u-1"}"#;

pub struct Fake {
    pub dir: TempDir,
    pub work: TempDir,
    pub snapshot: TempDir,
}

pub struct Recorded {
    dir: PathBuf,
}

impl Recorded {
    pub fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    pub fn args(&self) -> Vec<String> {
        self.read("argv").lines().map(str::to_owned).collect()
    }
}

impl Fake {
    pub fn new(stdout: &str, stderr: &str, exit: i32) -> Self {
        Self::with_tail(stdout, stderr, &format!("exit {exit}"))
    }

    pub fn sleeping() -> Self {
        Self::with_tail("", "", "exec sleep 3600")
    }

    fn with_tail(stdout: &str, stderr: &str, tail: &str) -> Self {
        let dir = TempDir::new().unwrap();
        let record = dir.path().join("record");
        std::fs::create_dir(&record).unwrap();
        std::fs::write(dir.path().join("stdout"), stdout).unwrap();
        std::fs::write(dir.path().join("stderr"), stderr).unwrap();
        let script = format!(
            "#!/bin/sh\n\
             rec='{rec}'\n\
             printf '%s\\n' \"$@\" > \"$rec/argv\"\n\
             pwd -P > \"$rec/cwd\"\n\
             printf '%s' \"$HOME\" > \"$rec/home\"\n\
             if [ -d \"$HOME\" ]; then echo yes > \"$rec/home_existed\"; fi\n\
             /usr/bin/env > \"$rec/env\"\n\
             cat > \"$rec/stdin\"\n\
             cat '{dir}/stdout'\n\
             cat '{dir}/stderr' >&2\n\
             {tail}\n",
            rec = record.display(),
            dir = dir.path().display(),
        );
        let program = dir.path().join("claude");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            dir,
            work: TempDir::new().unwrap(),
            snapshot: TempDir::new().unwrap(),
        }
    }

    pub fn program(&self) -> PathBuf {
        self.dir.path().join("claude")
    }

    pub fn recorded(&self) -> Recorded {
        Recorded {
            dir: self.dir.path().join("record"),
        }
    }

    pub fn config(&self) -> ClaudeConfig {
        ClaudeConfig::new(Credential::OAuthToken(Secret::new(OAUTH_SECRET)))
            .program(self.program())
            .work_dir(self.work.path())
    }

    pub fn registry() -> PromptRegistry {
        PromptRegistry::default()
            .with(
                "review",
                Prompt {
                    text: PROMPT_TEXT.to_owned(),
                    json_schema: None,
                },
            )
            .with(
                "structured",
                Prompt {
                    text: PROMPT_TEXT.to_owned(),
                    json_schema: Some(SCHEMA.to_owned()),
                },
            )
    }

    pub async fn run(&self, prompt_id: &str) -> Result<Output, ProviderError> {
        self.run_with(self.config(), prompt_id, Duration::from_secs(20))
            .await
    }

    pub async fn run_with(
        &self,
        config: ClaudeConfig,
        prompt_id: &str,
        timeout: Duration,
    ) -> Result<Output, ProviderError> {
        ClaudeProvider::new(config, Self::registry())
            .run(
                &Invocation {
                    snapshot: self.snapshot.path().to_owned(),
                    prompt_id: prompt_id.to_owned(),
                },
                &Limits {
                    timeout,
                    max_output_bytes: 64 * 1024,
                },
            )
            .await
    }
}

pub fn exists(path: &Path) -> bool {
    path.exists()
}
