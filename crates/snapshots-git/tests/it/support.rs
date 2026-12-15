use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use snapshots::domain::{CommitSha, Limits, Repository, Snapshot, SnapshotError, SnapshotRequest};
use snapshots::ports::{RepositoryPaths, Snapshots};
use snapshots_git::{GitSnapshots, GitSnapshotsConfig};
use tempfile::TempDir;
use time::OffsetDateTime;

pub const NOW_UNIX: i64 = 1_800_000_000;

pub fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(NOW_UNIX).unwrap()
}

fn base_command(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com");
    command
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = base_command("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn git_stdin(git_dir: &Path, args: &[&str], input: &[u8]) -> String {
    let mut child = base_command("git")
        .arg("--git-dir")
        .arg(git_dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

pub struct Paths(pub PathBuf);

impl RepositoryPaths for Paths {
    fn git_dir(&self, _repository: &Repository) -> Option<PathBuf> {
        Some(self.0.clone())
    }
}

pub struct Fixture {
    tmp: TempDir,
}

impl Fixture {
    pub fn new() -> Self {
        let fixture = Self {
            tmp: TempDir::new().unwrap(),
        };
        fs::create_dir_all(fixture.outside()).unwrap();
        fs::write(fixture.outside().join("canary.txt"), "untouched").unwrap();
        fixture
    }

    pub fn bare(&self) -> PathBuf {
        self.tmp
            .path()
            .join("cache")
            .join("octocat")
            .join("hello.git")
    }

    pub fn root(&self) -> PathBuf {
        self.tmp.path().join("snapshots")
    }

    pub fn outside(&self) -> PathBuf {
        self.tmp.path().join("outside")
    }

    pub fn config(&self, limits: Limits) -> GitSnapshotsConfig {
        GitSnapshotsConfig::new(self.root(), limits, Duration::from_secs(60))
    }

    pub fn snapshots(&self) -> GitSnapshots<Paths> {
        self.snapshots_with(self.config(Limits::default()))
    }

    pub fn snapshots_with(&self, config: GitSnapshotsConfig) -> GitSnapshots<Paths> {
        GitSnapshots::new(config, Paths(self.bare()))
    }

    pub fn work(&self) -> Work {
        Work::init(&self.bare(), &self.tmp.path().join("work"))
    }

    pub fn raw(&self) -> Raw {
        Raw::init(&self.bare())
    }

    pub fn tmp_listing(&self) -> Vec<String> {
        listing(self.tmp.path())
            .into_iter()
            .filter(|(path, _)| !path.starts_with("snapshots/") && path != "snapshots")
            .map(|(path, kind)| format!("{kind} {path}"))
            .collect()
    }

    pub fn all_symlinks(&self) -> Vec<String> {
        listing(self.tmp.path())
            .into_iter()
            .filter(|(_, kind)| *kind == 'l')
            .map(|(path, _)| path)
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        force_remove(self.tmp.path());
    }
}

pub fn request(base: &str, head: &str) -> SnapshotRequest {
    SnapshotRequest {
        repository: Repository::parse("octocat", "hello").unwrap(),
        base: CommitSha::parse(base).unwrap(),
        head: CommitSha::parse(head).unwrap(),
    }
}

pub async fn create(
    snapshots: &GitSnapshots<Paths>,
    base: &str,
    head: &str,
) -> Result<Snapshot, SnapshotError> {
    snapshots.create(&request(base, head), now()).await
}

pub struct Work {
    dir: PathBuf,
    bare: PathBuf,
}

impl Work {
    fn init(bare: &Path, dir: &Path) -> Self {
        fs::create_dir_all(bare).unwrap();
        git(
            bare,
            &["init", "--quiet", "--bare", "--initial-branch=main"],
        );
        fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "--quiet", "--initial-branch=main"]);
        Self {
            dir: dir.to_path_buf(),
            bare: bare.to_path_buf(),
        }
    }

    pub fn write(&self, path: &str, content: &[u8]) {
        let target = self.dir.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, content).unwrap();
    }

    pub fn remove(&self, path: &str) {
        fs::remove_file(self.dir.join(path)).unwrap();
    }

    pub fn rename(&self, from: &str, to: &str) {
        let target = self.dir.join(to);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::rename(self.dir.join(from), target).unwrap();
    }

    pub fn branch(&self, name: &str, from: &str) {
        git(&self.dir, &["checkout", "--quiet", "-B", name, from]);
    }

    pub fn commit(&self, message: &str) -> String {
        git(&self.dir, &["add", "-A"]);
        git(
            &self.dir,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "--allow-empty",
                "-m",
                message,
            ],
        );
        let sha = git(&self.dir, &["rev-parse", "HEAD"]);
        let bare = self.bare.to_str().unwrap();
        git(
            &self.dir,
            &["push", "--quiet", "--force", bare, "HEAD:refs/heads/work"],
        );
        git(
            &self.dir,
            &[
                "push",
                "--quiet",
                "--force",
                bare,
                &format!("{sha}:refs/heads/{sha}"),
            ],
        );
        sha
    }
}

pub struct Raw {
    bare: PathBuf,
}

pub struct Entry {
    pub mode: &'static str,
    pub name: Vec<u8>,
    pub oid: String,
}

impl Entry {
    pub fn file(name: &str, oid: &str) -> Self {
        Self {
            mode: "100644",
            name: name.as_bytes().to_vec(),
            oid: oid.to_owned(),
        }
    }

    pub fn symlink(name: &str, oid: &str) -> Self {
        Self {
            mode: "120000",
            name: name.as_bytes().to_vec(),
            oid: oid.to_owned(),
        }
    }

    pub fn dir(name: &str, oid: &str) -> Self {
        Self {
            mode: "40000",
            name: name.as_bytes().to_vec(),
            oid: oid.to_owned(),
        }
    }

    pub fn submodule(name: &str, commit: &str) -> Self {
        Self {
            mode: "160000",
            name: name.as_bytes().to_vec(),
            oid: commit.to_owned(),
        }
    }

    pub fn raw_name(mode: &'static str, name: &[u8], oid: &str) -> Self {
        Self {
            mode,
            name: name.to_vec(),
            oid: oid.to_owned(),
        }
    }
}

impl Raw {
    fn init(bare: &Path) -> Self {
        fs::create_dir_all(bare).unwrap();
        git(
            bare,
            &["init", "--quiet", "--bare", "--initial-branch=main"],
        );
        Self {
            bare: bare.to_path_buf(),
        }
    }

    pub fn git_dir(&self) -> &Path {
        &self.bare
    }

    pub fn config(&self, key: &str, value: &str) {
        git(&self.bare, &["config", key, value]);
    }

    pub fn blob(&self, bytes: &[u8]) -> String {
        git_stdin(&self.bare, &["hash-object", "-w", "--stdin"], bytes)
    }

    pub fn tree(&self, entries: &[Entry]) -> String {
        let mut bytes = Vec::new();
        for entry in entries {
            bytes.extend_from_slice(entry.mode.as_bytes());
            bytes.push(b' ');
            bytes.extend_from_slice(&entry.name);
            bytes.push(0);
            bytes.extend_from_slice(&hex_to_bytes(&entry.oid));
        }
        git_stdin(
            &self.bare,
            &["hash-object", "-t", "tree", "--literally", "-w", "--stdin"],
            &bytes,
        )
    }

    pub fn commit(&self, tree: &str, parents: &[&str], message: &str) -> String {
        let mut text = format!("tree {tree}\n");
        for parent in parents {
            text.push_str(&format!("parent {parent}\n"));
        }
        text.push_str("author t <t@example.com> 1 +0000\ncommitter t <t@example.com> 1 +0000\n\n");
        text.push_str(message);
        text.push('\n');
        let sha = git_stdin(
            &self.bare,
            &[
                "hash-object",
                "-t",
                "commit",
                "--literally",
                "-w",
                "--stdin",
            ],
            text.as_bytes(),
        );
        git(
            &self.bare,
            &["update-ref", &format!("refs/heads/{sha}"), &sha],
        );
        sha
    }

    pub fn clean_commit(&self, files: &[(&str, &str)]) -> String {
        let entries: Vec<Entry> = files
            .iter()
            .map(|(name, content)| Entry::file(name, &self.blob(content.as_bytes())))
            .collect();
        let tree = self.tree(&entries);
        self.commit(&tree, &[], "clean")
    }
}

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

pub fn listing(dir: &Path) -> Vec<(String, char)> {
    let mut found = Vec::new();
    walk(dir, dir, &mut found);
    found.sort();
    found
}

fn walk(root: &Path, dir: &Path, found: &mut Vec<(String, char)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let kind = fs::symlink_metadata(&path).unwrap().file_type();
        let letter = if kind.is_symlink() {
            'l'
        } else if kind.is_dir() {
            'd'
        } else {
            'f'
        };
        found.push((
            path.strip_prefix(root).unwrap().display().to_string(),
            letter,
        ));
        if letter == 'd' {
            walk(root, &path, found);
        }
    }
}

pub fn files_under(dir: &Path) -> Vec<String> {
    listing(dir)
        .into_iter()
        .filter(|(_, kind)| *kind == 'f')
        .map(|(path, _)| path)
        .collect()
}

pub fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

pub fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

pub fn json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&read(path)).unwrap()
}

pub fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

pub fn force_remove(path: &Path) {
    fn unlock(dir: &Path) {
        let Ok(meta) = fs::symlink_metadata(dir) else {
            return;
        };
        if meta.is_dir() {
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
            for entry in fs::read_dir(dir).unwrap() {
                unlock(&entry.unwrap().path());
            }
        }
    }
    unlock(path);
    let _ = fs::remove_dir_all(path);
}

pub fn lock(dir: &Path) {
    fn walk(dir: &Path) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                walk(&path);
            }
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
    }
    walk(dir);
}
