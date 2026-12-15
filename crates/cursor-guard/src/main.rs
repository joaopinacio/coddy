use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use cursor_guard::{DEFAULT_BASE, Decision, MAX_INPUT_BYTES, Policy, decide};

fn base_from_args() -> PathBuf {
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--base"
            && let Some(value) = args.next()
        {
            return PathBuf::from(value);
        }
    }
    PathBuf::from(DEFAULT_BASE)
}

fn read_input() -> Result<serde_json::Value, String> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "the hook input cannot be read".to_owned())?;
    if u64::try_from(bytes.len()).map_or(true, |length| length > MAX_INPUT_BYTES) {
        return Err("the hook input is too large".to_owned());
    }
    serde_json::from_slice(&bytes).map_err(|_| "the hook input is not valid JSON".to_owned())
}

fn main() -> ExitCode {
    let decision = match (read_input(), std::fs::canonicalize(base_from_args())) {
        (Ok(input), Ok(base)) => decide(&input, &Policy { base }),
        (Err(reason), _) => Decision::Deny(reason),
        (_, Err(_)) => Decision::Deny("the snapshot base cannot be resolved".to_owned()),
    };
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{}", decision.verdict());
    let _ = stdout.flush();
    match decision {
        Decision::Allow => ExitCode::SUCCESS,
        Decision::Deny(_) => ExitCode::from(2),
    }
}
