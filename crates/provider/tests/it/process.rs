use std::path::Path;
use std::time::{Duration, Instant};

use nix::sys::signal::kill;
use nix::unistd::Pid;
use provider::process::{ProcessSpec, run, run_to_end};
use provider::{Limits, Output, ProviderError};
use tempfile::TempDir;

fn limits(timeout_ms: u64, max_output_bytes: usize) -> Limits {
    Limits {
        timeout: Duration::from_millis(timeout_ms),
        max_output_bytes,
    }
}

fn shell(script: &str) -> ProcessSpec {
    ProcessSpec::new("/bin/sh").arg("-c").arg(script)
}

fn alive(pid: i32) -> bool {
    kill(Pid::from_raw(pid), None).is_ok()
}

async fn read_pid(file: &Path) -> i32 {
    for _ in 0..100 {
        if let Some(pid) = std::fs::read_to_string(file)
            .ok()
            .and_then(|text| text.trim().parse().ok())
        {
            return pid;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the child never wrote its pid");
}

async fn gone(pid: i32) -> bool {
    for _ in 0..100 {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

#[tokio::test]
async fn captured_stdout_is_the_output() {
    let output = run(shell("printf 'hello %s' world"), &limits(5000, 1024)).await;

    assert_eq!(output, Ok(Output("hello world".to_owned())));
}

#[tokio::test]
async fn a_nonzero_exit_is_a_crash_with_the_stderr_tail() {
    let output = run(shell("echo boom >&2; exit 3"), &limits(5000, 1024)).await;

    assert_eq!(
        output,
        Err(ProviderError::Crashed("exit code 3: boom".to_owned()))
    );
}

#[tokio::test]
async fn a_signal_death_is_a_crash() {
    let output = run(shell("kill -9 $$"), &limits(5000, 1024)).await;

    assert!(matches!(output, Err(ProviderError::Crashed(ref text)) if text.contains("signal 9")));
}

#[tokio::test]
async fn output_over_the_cap_kills_the_provider_and_is_refused() {
    let started = Instant::now();

    let output = run(shell("yes aaaaaaaaaaaaaaaa"), &limits(30_000, 4096)).await;

    assert_eq!(output, Err(ProviderError::OutputTooLarge { limit: 4096 }));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn a_timeout_kills_the_whole_process_group() {
    let dir = TempDir::new().unwrap();
    let pid_file = dir.path().join("grandchild.pid");
    let script = format!("sleep 600 & echo $! > {}; wait", pid_file.to_str().unwrap());

    let output = run(shell(&script), &limits(500, 1024)).await;

    assert_eq!(output, Err(ProviderError::Timeout));
    let grandchild = read_pid(&pid_file).await;
    assert!(gone(grandchild).await, "grandchild {grandchild} survived");
}

#[tokio::test]
async fn dropping_the_run_kills_the_whole_process_group() {
    let dir = TempDir::new().unwrap();
    let pid_file = dir.path().join("grandchild.pid");
    let script = format!("sleep 600 & echo $! > {}; wait", pid_file.to_str().unwrap());

    let running = tokio::spawn(async move { run(shell(&script), &limits(60_000, 1024)).await });
    let grandchild = read_pid(&pid_file).await;
    running.abort();
    let _ = running.await;

    assert!(gone(grandchild).await, "grandchild {grandchild} survived");
}

#[tokio::test]
async fn a_background_process_left_by_a_finished_provider_is_killed() {
    let dir = TempDir::new().unwrap();
    let pid_file = dir.path().join("straggler.pid");
    let script = format!(
        "sleep 600 & echo $! > {}; echo done",
        pid_file.to_str().unwrap()
    );

    let output = run(shell(&script), &limits(5000, 1024)).await;

    assert_eq!(output, Ok(Output("done\n".to_owned())));
    let straggler = read_pid(&pid_file).await;
    assert!(gone(straggler).await, "straggler {straggler} survived");
}

#[tokio::test]
async fn the_provider_sees_only_the_environment_it_is_given() {
    let output = run(
        shell("printf '%s|%s' \"${CODDY_RUNNER_TOKEN-unset}\" \"$FROM_SPEC\""),
        &limits(5000, 1024),
    )
    .await;
    let with_spec = run(
        shell("printf '%s|%s' \"${CODDY_RUNNER_TOKEN-unset}\" \"$FROM_SPEC\"")
            .env("FROM_SPEC", "yes"),
        &limits(5000, 1024),
    )
    .await;

    assert_eq!(output, Ok(Output("unset|".to_owned())));
    assert_eq!(with_spec, Ok(Output("unset|yes".to_owned())));
}

#[tokio::test]
async fn a_program_that_cannot_start_is_a_provider_failure() {
    let output = run(
        ProcessSpec::new("/nonexistent/provider"),
        &limits(5000, 1024),
    )
    .await;

    assert!(matches!(output, Err(ProviderError::Failed(_))));
}

#[tokio::test]
async fn output_that_is_not_utf8_is_a_provider_failure() {
    let output = run(shell("printf '\\377\\376'"), &limits(5000, 1024)).await;

    assert!(matches!(output, Err(ProviderError::Failed(_))));
}

#[tokio::test]
async fn stdin_bytes_reach_the_child() {
    let spec = shell("cat").stdin(b"prompt text".to_vec());

    let output = run(spec, &limits(5000, 1024)).await;

    assert_eq!(output, Ok(Output("prompt text".to_owned())));
}

#[tokio::test]
async fn a_large_stdin_does_not_deadlock_against_the_output_pipe() {
    let spec = shell("cat | wc -c | tr -d ' '").stdin(vec![b'x'; 4 * 1024 * 1024]);

    let output = run(spec, &limits(20_000, 1024)).await;

    assert_eq!(output, Ok(Output("4194304\n".to_owned())));
}

#[tokio::test]
async fn a_child_that_never_reads_stdin_still_succeeds() {
    let spec = shell("printf done").stdin(vec![b'x'; 4 * 1024 * 1024]);

    let output = run(spec, &limits(5000, 1024)).await;

    assert_eq!(output, Ok(Output("done".to_owned())));
}

#[tokio::test]
async fn without_stdin_the_child_sees_end_of_file() {
    let output = run(shell("cat; printf end"), &limits(5000, 1024)).await;

    assert_eq!(output, Ok(Output("end".to_owned())));
}

#[tokio::test]
async fn run_to_end_keeps_stdout_and_stderr_when_the_child_fails() {
    let finished = run_to_end(
        shell("printf out; echo err >&2; exit 3"),
        &limits(5000, 1024),
    )
    .await
    .unwrap();

    assert_eq!(finished.stdout, "out");
    assert_eq!(finished.stderr, "err");
    assert_eq!(finished.status.code(), Some(3));
}

#[tokio::test]
async fn run_to_end_still_enforces_the_timeout_and_the_output_cap() {
    let slow = run_to_end(shell("sleep 30"), &limits(300, 1024)).await;
    let large = run_to_end(shell("yes aaaaaaaaaaaaaaaa"), &limits(30_000, 4096)).await;

    assert_eq!(slow.unwrap_err(), ProviderError::Timeout);
    assert_eq!(
        large.unwrap_err(),
        ProviderError::OutputTooLarge { limit: 4096 }
    );
}
