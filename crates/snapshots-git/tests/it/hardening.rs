use crate::support::{Fixture, create, read, write_script};

#[tokio::test]
async fn git_runs_with_a_scrubbed_environment_and_hardened_settings() {
    let fixture = Fixture::new();
    let work = fixture.work();
    work.write("a.txt", b"one\n");
    let base = work.commit("base");
    work.write("a.txt", b"two\n");
    let head = work.commit("head");
    let scripts = tempfile::TempDir::new().unwrap();
    let logs = tempfile::TempDir::new().unwrap();
    let probe = write_script(
        scripts.path(),
        "git",
        &format!(
            "(cd / && git config --list) >> {logs}/config.log\nenv >> {logs}/env.log\nexec git \"$@\"",
            logs = logs.path().display()
        ),
    );
    let snapshots = fixture.snapshots_with(fixture.config(Default::default()).with_program(probe));

    create(&snapshots, &base, &head).await.unwrap();

    let config = read(&logs.path().join("config.log"));
    for expected in [
        "core.hookspath=/dev/null",
        "core.attributesfile=/dev/null",
        "core.bigfilethreshold=2097152",
        "protocol.allow=never",
    ] {
        assert!(config.contains(expected), "missing {expected}:\n{config}");
    }
    let env = read(&logs.path().join("env.log"));
    for expected in [
        "GIT_ATTR_NOSYSTEM=1",
        "GIT_CONFIG_NOSYSTEM=1",
        "GIT_CONFIG_GLOBAL=/dev/null",
        "GIT_TERMINAL_PROMPT=0",
    ] {
        assert!(env.contains(expected), "missing {expected}:\n{env}");
    }
    assert!(!env.contains("GIT_AUTHOR"), "{env}");
}
