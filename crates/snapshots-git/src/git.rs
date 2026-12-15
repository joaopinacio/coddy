use std::ffi::OsStr;
use std::path::Path;
use std::process::{ExitStatus, Stdio};

use anyhow::Context;
use snapshots::domain::SnapshotError;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::task::JoinHandle;

use crate::config::GitSnapshotsConfig;

const CHILD_PATH: &str = "/usr/local/bin:/usr/bin:/bin";
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const STDERR_KEEP_BYTES: usize = 2000;

pub(crate) struct Git<'a> {
    config: &'a GitSnapshotsConfig,
    git_dir: &'a Path,
}

pub(crate) struct Captured {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: String,
    pub(crate) truncated: bool,
}

pub(crate) struct Batch {
    child: Child,
    pub(crate) stdin: Option<ChildStdin>,
    pub(crate) stdout: tokio::io::BufReader<ChildStdout>,
    stderr: JoinHandle<String>,
}

impl<'a> Git<'a> {
    pub(crate) fn new(config: &'a GitSnapshotsConfig, git_dir: &'a Path) -> Self {
        Self { config, git_dir }
    }

    fn settings(&self) -> Vec<(&'static str, String)> {
        vec![
            ("core.hooksPath", "/dev/null".to_owned()),
            ("core.attributesFile", "/dev/null".to_owned()),
            ("attr.tree", EMPTY_TREE.to_owned()),
            (
                "core.bigFileThreshold",
                self.config.limits.max_file_bytes.to_string(),
            ),
            ("protocol.allow", "never".to_owned()),
        ]
    }

    fn command(&self, args: &[&OsStr]) -> Command {
        let pairs = self.settings();
        let mut command = Command::new(&self.config.program);
        command
            .env_clear()
            .env("PATH", CHILD_PATH)
            .env("LC_ALL", "C")
            .env("LANG", "C")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_PROTOCOL_FROM_USER", "0")
            .env("GIT_CONFIG_COUNT", pairs.len().to_string());
        for (index, (key, value)) in pairs.iter().enumerate() {
            command
                .env(format!("GIT_CONFIG_KEY_{index}"), key)
                .env(format!("GIT_CONFIG_VALUE_{index}"), value);
        }
        command
            .arg("--no-replace-objects")
            .arg("--no-optional-locks")
            .arg("--git-dir")
            .arg(self.git_dir)
            .args(args)
            .kill_on_drop(true);
        command
    }

    pub(crate) async fn capture(
        &self,
        args: &[&OsStr],
        max_stdout: u64,
    ) -> Result<Captured, SnapshotError> {
        let mut child = self
            .command(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting git")?;
        let stderr = child.stderr.take().context("git stderr was not piped")?;
        let stderr = tokio::spawn(read_head(stderr));
        let stdout = child.stdout.take().context("git stdout was not piped")?;
        let mut collected = Vec::new();
        stdout
            .take(max_stdout.saturating_add(1))
            .read_to_end(&mut collected)
            .await
            .context("reading git output")?;
        let truncated = u64::try_from(collected.len()).is_ok_and(|len| len > max_stdout);
        if truncated {
            collected.truncate(usize::try_from(max_stdout).unwrap_or(usize::MAX));
            child.kill().await.context("stopping git")?;
        }
        let status = child.wait().await.context("waiting for git")?;
        let stderr = stderr.await.context("reading git errors")?;
        Ok(Captured {
            status,
            stdout: collected,
            stderr,
            truncated,
        })
    }

    pub(crate) async fn capture_checked(
        &self,
        action: &str,
        args: &[&OsStr],
        max_stdout: u64,
    ) -> Result<Captured, SnapshotError> {
        let captured = self.capture(args, max_stdout).await?;
        if captured.truncated || captured.status.success() {
            Ok(captured)
        } else {
            Err(failure(action, &captured.stderr))
        }
    }

    pub(crate) fn spawn_batch(&self) -> Result<Batch, SnapshotError> {
        let mut child = self
            .command(&[OsStr::new("cat-file"), OsStr::new("--batch")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting git")?;
        let stdin = child.stdin.take().context("git stdin was not piped")?;
        let stdout = child.stdout.take().context("git stdout was not piped")?;
        let stderr = child.stderr.take().context("git stderr was not piped")?;
        Ok(Batch {
            child,
            stdin: Some(stdin),
            stdout: tokio::io::BufReader::new(stdout),
            stderr: tokio::spawn(read_head(stderr)),
        })
    }
}

impl Batch {
    pub(crate) async fn finish(self) -> Result<(), SnapshotError> {
        let Self {
            mut child,
            stdin,
            stdout,
            stderr,
        } = self;
        drop(stdin);
        drop(stdout);
        let status = child.wait().await.context("waiting for git")?;
        let stderr = stderr.await.context("reading git errors")?;
        if status.success() {
            Ok(())
        } else {
            Err(failure("cat-file", &stderr))
        }
    }
}

pub(crate) fn failure(action: &str, stderr: &str) -> SnapshotError {
    SnapshotError::Unexpected(anyhow::anyhow!("git {action} failed: {}", stderr.trim()))
}

async fn read_head(mut reader: impl AsyncRead + Unpin) -> String {
    let mut kept = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let room = STDERR_KEEP_BYTES.saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..read.min(room)]);
            }
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}
