use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::{Limits, Output, ProviderError};

const STDERR_KEEP_BYTES: usize = 2048;
const READ_CHUNK_BYTES: usize = 8192;
const SAFE_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

#[derive(Debug, Clone)]
pub struct ProcessSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
    pub stdin: Option<Vec<u8>>,
}

impl ProcessSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
            cwd: None,
            stdin: None,
        }
    }

    #[must_use]
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    #[must_use]
    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.env.push((key.to_owned(), value.to_owned()));
        self
    }

    #[must_use]
    pub fn stdin(mut self, bytes: Vec<u8>) -> Self {
        self.stdin = Some(bytes);
        self
    }

    #[must_use]
    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }
}

struct GroupGuard(Option<Pid>);

impl GroupGuard {
    fn kill(&self) {
        if let Some(group) = self.0 {
            let _ = killpg(group, Signal::SIGKILL);
        }
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

enum Capped {
    Complete(Vec<u8>),
    Overflow,
}

impl Capped {
    fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Complete(bytes) => bytes,
            Self::Overflow => Vec::new(),
        }
    }
}

async fn read_capped(
    mut reader: impl AsyncRead + Unpin,
    cap: usize,
    on_overflow: Option<&GroupGuard>,
) -> Capped {
    let mut kept = Vec::new();
    let mut chunk = [0_u8; READ_CHUNK_BYTES];
    let mut overflowed = false;
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if kept.len() + read > cap {
                    overflowed = true;
                    if let Some(guard) = on_overflow {
                        guard.kill();
                        break;
                    }
                    kept.extend_from_slice(&chunk[..cap - kept.len()]);
                } else {
                    kept.extend_from_slice(&chunk[..read]);
                }
            }
        }
    }
    if overflowed && on_overflow.is_some() {
        Capped::Overflow
    } else {
        Capped::Complete(kept)
    }
}

pub fn describe(status: ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;

    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exit code {code}"),
        (None, Some(signal)) => format!("signal {signal}"),
        (None, None) => "unknown exit status".to_owned(),
    }
}

#[derive(Debug, Clone)]
pub struct Finished {
    pub stdout: String,
    pub stderr: String,
    pub status: ExitStatus,
}

pub async fn run(spec: ProcessSpec, limits: &Limits) -> Result<Output, ProviderError> {
    let finished = run_to_end(spec, limits).await?;
    if finished.status.success() {
        return Ok(Output(finished.stdout));
    }
    let detail = finished.stderr.trim();
    Err(ProviderError::Crashed(if detail.is_empty() {
        describe(finished.status)
    } else {
        format!("{}: {detail}", describe(finished.status))
    }))
}

pub async fn run_to_end(spec: ProcessSpec, limits: &Limits) -> Result<Finished, ProviderError> {
    let mut command = Command::new(&spec.program);
    command
        .env_clear()
        .env("PATH", SAFE_PATH)
        .args(&spec.args)
        .stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    for (key, value) in &spec.env {
        command.env(key, value);
    }
    if let Some(dir) = &spec.cwd {
        command.current_dir(dir);
    }
    let mut child = command
        .spawn()
        .map_err(|error| ProviderError::Failed(format!("starting the provider: {error}")))?;
    let guard = GroupGuard(
        child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .map(Pid::from_raw),
    );
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(ProviderError::Failed(
            "provider pipes are missing".to_owned(),
        ));
    };
    let stdin = child.stdin.take();
    let feed = async {
        if let (Some(mut pipe), Some(bytes)) = (stdin, spec.stdin.as_deref()) {
            let _ = pipe.write_all(bytes).await;
        }
    };
    let running = async {
        let wait = async {
            let status = child.wait().await;
            guard.kill();
            status
        };
        let (status, stdout, stderr, ()) = tokio::join!(
            wait,
            read_capped(stdout, limits.max_output_bytes, Some(&guard)),
            read_capped(stderr, STDERR_KEEP_BYTES, None),
            feed,
        );
        (status, stdout, stderr)
    };
    let Ok((status, stdout, stderr)) = tokio::time::timeout(limits.timeout, running).await else {
        guard.kill();
        let _ = child.wait().await;
        return Err(ProviderError::Timeout);
    };
    let Capped::Complete(stdout) = stdout else {
        return Err(ProviderError::OutputTooLarge {
            limit: limits.max_output_bytes,
        });
    };
    let status = status.map_err(|error| ProviderError::Failed(format!("waiting: {error}")))?;
    let stdout = String::from_utf8(stdout)
        .map_err(|_| ProviderError::Failed("the provider wrote invalid UTF-8".to_owned()))?;
    Ok(Finished {
        stdout,
        stderr: String::from_utf8_lossy(&stderr.into_bytes())
            .trim()
            .to_owned(),
        status,
    })
}
