use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::Value;

pub const DEFAULT_HOOKS_FILE: &str = "/etc/cursor/hooks.json";
const MAX_HOOKS_BYTES: u64 = 64 * 1024;
const GUARDED_EVENTS: [&str; 5] = [
    "preToolUse",
    "beforeReadFile",
    "beforeShellExecution",
    "beforeMCPExecution",
    "subagentStart",
];

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HooksError {
    #[error("the Cursor tool guard is not installed: {0} does not exist")]
    Missing(PathBuf),
    #[error("the Cursor tool guard is not installed: {0} cannot be read")]
    Unreadable(PathBuf),
    #[error("the Cursor tool guard hooks file is not a JSON object with hooks")]
    NotHooks,
    #[error("the Cursor tool guard does not cover {0} with fail-closed hooks")]
    Unguarded(&'static str),
    #[error("the Cursor tool guard program {0} is not an executable file")]
    NotExecutable(PathBuf),
}

fn executable(program: &str) -> Result<(), HooksError> {
    let path = PathBuf::from(program);
    let runnable = path.is_absolute()
        && std::fs::metadata(&path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0);
    if runnable {
        Ok(())
    } else {
        Err(HooksError::NotExecutable(path))
    }
}

pub fn verify(path: &Path) -> Result<(), HooksError> {
    let file = std::fs::File::open(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => HooksError::Missing(path.to_path_buf()),
        _ => HooksError::Unreadable(path.to_path_buf()),
    })?;
    let mut raw = Vec::new();
    file.take(MAX_HOOKS_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|_| HooksError::Unreadable(path.to_path_buf()))?;
    if u64::try_from(raw.len()).map_or(true, |length| length > MAX_HOOKS_BYTES) {
        return Err(HooksError::NotHooks);
    }
    let value: Value = serde_json::from_slice(&raw).map_err(|_| HooksError::NotHooks)?;
    let hooks = value
        .get("hooks")
        .and_then(Value::as_object)
        .ok_or(HooksError::NotHooks)?;
    for event in GUARDED_EVENTS {
        let entries = hooks
            .get(event)
            .and_then(Value::as_array)
            .filter(|entries| !entries.is_empty())
            .ok_or(HooksError::Unguarded(event))?;
        for entry in entries {
            let closed = entry.get("failClosed") == Some(&Value::Bool(true));
            let program = entry
                .get("command")
                .and_then(Value::as_str)
                .and_then(|command| command.split_whitespace().next());
            let (true, Some(program)) = (closed, program) else {
                return Err(HooksError::Unguarded(event));
            };
            executable(program)?;
        }
    }
    Ok(())
}
