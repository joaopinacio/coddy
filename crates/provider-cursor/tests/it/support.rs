use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use provider::{Invocation, Limits, Output, Provider, ProviderError};
use provider_cursor::{CursorConfig, CursorProvider, Prompt, PromptRegistry};
use tempfile::TempDir;

pub const NOW: u64 = 1_800_000_000;
pub const ACCESS_EXP: u64 = NOW + 86_400;
pub const PROMPT_TEXT: &str = "Review the diff and list every problem you find.";

pub fn now() -> u64 {
    NOW
}

fn b64(text: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in text.as_bytes().chunks(3) {
        let mut block = [0_u8; 3];
        block[..chunk.len()].copy_from_slice(chunk);
        let n = (u32::from(block[0]) << 16) | (u32::from(block[1]) << 8) | u32::from(block[2]);
        for index in 0..=chunk.len() {
            out.push(ALPHABET[((n >> (18 - 6 * index)) & 63) as usize] as char);
        }
    }
    out
}

pub fn jwt(label: &str, exp: u64) -> String {
    format!(
        "{}.{}.{}",
        b64(r#"{"alg":"none","typ":"JWT"}"#),
        b64(&format!(r#"{{"sub":"{label}","exp":{exp}}}"#)),
        b64("sigsigsigsigsig")
    )
}

pub fn access_token() -> String {
    jwt("TESTONLY-access", ACCESS_EXP)
}

pub fn refresh_token() -> String {
    jwt("TESTONLY-refresh", ACCESS_EXP + 86_400)
}

pub fn auth_json(access_exp: u64, refresh_exp: u64) -> String {
    format!(
        r#"{{"accessToken":"{}","refreshToken":"{}","dpopKey":"TESTONLY-dpop-private-key"}}"#,
        jwt("TESTONLY-access", access_exp),
        jwt("TESTONLY-refresh", refresh_exp)
    )
}

pub const SUCCESS_STREAM: &str = r#"{"type":"system","subtype":"init","apiKeySource":"login","cwd":"/snap","session_id":"s-1","model":"Auto","permissionMode":"default"}
{"type":"user","message":{"role":"user","content":[{"type":"text","text":"Review"}]},"session_id":"s-1"}
{"type":"tool_call","subtype":"started","call_id":"c1","tool_call":{"readToolCall":{"args":{"path":"head/a.rs"}}},"session_id":"s-1"}
{"type":"tool_call","subtype":"completed","call_id":"c1","tool_call":{"readToolCall":{"args":{"path":"head/a.rs"},"result":{"success":{"content":"// You hit your usage limit 429 Unauthorized please log in again"}}}},"session_id":"s-1"}
{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"{\"summary\":\"s\",\"findings\":[]}"}]},"session_id":"s-1"}
{"type":"result","subtype":"success","is_error":false,"duration_ms":4210,"duration_api_ms":4000,"result":"{\"summary\":\"s\",\"findings\":[]}","session_id":"s-1","request_id":"r-1","usage":{"inputTokens":120,"outputTokens":85,"cacheReadTokens":4000,"cacheWriteTokens":300}}
"#;

pub struct Fake {
    pub dir: TempDir,
    pub work: TempDir,
    pub snapshot: TempDir,
    pub auth: PathBuf,
    pub hooks: PathBuf,
}

pub fn hooks_json(guard: &str) -> String {
    let entry = serde_json::json!([{"command": guard, "timeout": 10, "failClosed": true}]);
    serde_json::json!({
        "version": 1,
        "hooks": {
            "preToolUse": entry,
            "beforeReadFile": entry,
            "beforeShellExecution": entry,
            "beforeMCPExecution": entry,
            "subagentStart": entry,
        }
    })
    .to_string()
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

    pub fn env_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .read("env")
            .lines()
            .filter_map(|line| line.split_once('=').map(|(key, _)| key.to_owned()))
            .collect();
        keys.sort();
        keys
    }

    pub fn env(&self, key: &str) -> Option<String> {
        self.read("env")
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")).map(str::to_owned))
    }

    pub fn ran(&self) -> bool {
        self.dir.join("argv").exists()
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
             /usr/bin/env > \"$rec/env\"\n\
             cat > \"$rec/stdin\"\n\
             a=\"$XDG_CONFIG_HOME/cursor/auth.json\"\n\
             if [ -f \"$a\" ]; then cp \"$a\" \"$rec/auth.json\"; (stat -c '%a' \"$a\" 2>/dev/null || stat -f '%Lp' \"$a\") > \"$rec/auth.mode\"; fi\n\
             c=\"$CURSOR_CONFIG_DIR/cli-config.json\"\n\
             if [ -f \"$c\" ]; then cp \"$c\" \"$rec/cli-config.json\"; fi\n\
             (stat -c '%a' \"$HOME\" 2>/dev/null || stat -f '%Lp' \"$HOME\") > \"$rec/home.mode\"\n\
             cat '{dir}/stdout'\n\
             cat '{dir}/stderr' >&2\n\
             {tail}\n",
            rec = record.display(),
            dir = dir.path().display(),
        );
        let program = dir.path().join("cursor-agent");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let auth = dir.path().join("auth.json");
        std::fs::write(&auth, auth_json(ACCESS_EXP, ACCESS_EXP + 86_400)).unwrap();
        let guard = dir.path().join("guard");
        std::fs::write(&guard, "#!/bin/sh\nexit 2\n").unwrap();
        std::fs::set_permissions(&guard, std::fs::Permissions::from_mode(0o755)).unwrap();
        let hooks = dir.path().join("hooks.json");
        std::fs::write(&hooks, hooks_json(guard.to_str().unwrap())).unwrap();
        Self {
            dir,
            work: TempDir::new().unwrap(),
            snapshot: TempDir::new().unwrap(),
            auth,
            hooks,
        }
    }

    pub fn program(&self) -> PathBuf {
        self.dir.path().join("cursor-agent")
    }

    pub fn recorded(&self) -> Recorded {
        Recorded {
            dir: self.dir.path().join("record"),
        }
    }

    pub fn config(&self) -> CursorConfig {
        CursorConfig::new(&self.auth)
            .program(self.program())
            .work_dir(self.work.path())
            .hooks_file(&self.hooks)
            .clock(now)
    }

    pub fn registry() -> PromptRegistry {
        PromptRegistry::default().with(
            "review",
            Prompt {
                text: PROMPT_TEXT.to_owned(),
            },
        )
    }

    pub async fn run(&self) -> Result<Output, ProviderError> {
        self.run_with(self.config(), Duration::from_secs(20)).await
    }

    pub async fn run_with(
        &self,
        config: CursorConfig,
        timeout: Duration,
    ) -> Result<Output, ProviderError> {
        self.run_limits(
            config,
            Limits {
                timeout,
                max_output_bytes: 64 * 1024,
            },
        )
        .await
    }

    pub async fn run_limits(
        &self,
        config: CursorConfig,
        limits: Limits,
    ) -> Result<Output, ProviderError> {
        CursorProvider::new(config, Self::registry())
            .run(
                &Invocation {
                    snapshot: self.snapshot.path().to_owned(),
                    prompt_id: "review".to_owned(),
                },
                &limits,
            )
            .await
    }
}
