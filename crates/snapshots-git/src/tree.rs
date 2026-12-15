use std::ffi::OsStr;

use anyhow::anyhow;
use snapshots::domain::{Limit, SnapshotError};

use crate::git::Git;

const MAX_PATH_BYTES: usize = 1024;
const LINE_BUDGET_BYTES: u64 = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Symlink,
    Submodule,
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) path: Vec<u8>,
    pub(crate) kind: Kind,
    pub(crate) oid: String,
    pub(crate) size: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict<'a> {
    Safe(&'a str),
    NonUtf8,
    Unsafe,
}

pub(crate) fn judge(path: &[u8]) -> Verdict<'_> {
    let Ok(text) = std::str::from_utf8(path) else {
        return Verdict::NonUtf8;
    };
    let clean_component = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && !part.eq_ignore_ascii_case(".git")
            && !part.contains('\\')
            && !part.chars().any(char::is_control)
    };
    if !text.is_empty() && text.len() <= MAX_PATH_BYTES && text.split('/').all(clean_component) {
        Verdict::Safe(text)
    } else {
        Verdict::Unsafe
    }
}

pub(crate) fn listing_cap(max_files: usize) -> u64 {
    u64::try_from(max_files)
        .unwrap_or(u64::MAX)
        .saturating_mul(LINE_BUDGET_BYTES)
        .saturating_add(LINE_BUDGET_BYTES)
}

pub(crate) async fn list(
    git: &Git<'_>,
    commit: &str,
    max_files: usize,
) -> Result<Vec<Entry>, SnapshotError> {
    let captured = git
        .capture_checked(
            "ls-tree",
            &[
                OsStr::new("ls-tree"),
                OsStr::new("-r"),
                OsStr::new("-z"),
                OsStr::new("--long"),
                OsStr::new(commit),
            ],
            listing_cap(max_files),
        )
        .await?;
    if captured.truncated {
        return Err(SnapshotError::TooLarge(Limit::Files));
    }
    let body = captured
        .stdout
        .strip_suffix(&[0])
        .unwrap_or(&captured.stdout);
    if body.is_empty() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for record in body.split(|&byte| byte == 0) {
        if entries.len() >= max_files {
            return Err(SnapshotError::TooLarge(Limit::Files));
        }
        entries.push(parse_record(record)?);
    }
    Ok(entries)
}

fn parse_record(record: &[u8]) -> Result<Entry, SnapshotError> {
    let malformed = || SnapshotError::Unexpected(anyhow!("git ls-tree printed an unreadable line"));
    let tab = record
        .iter()
        .position(|&byte| byte == b'\t')
        .ok_or_else(malformed)?;
    let header = std::str::from_utf8(&record[..tab]).map_err(|_| malformed())?;
    let mut fields = header.split_ascii_whitespace();
    let (mode, object_type, oid, size) = (
        fields.next().ok_or_else(malformed)?,
        fields.next().ok_or_else(malformed)?,
        fields.next().ok_or_else(malformed)?,
        fields.next().ok_or_else(malformed)?,
    );
    let kind = match (object_type, mode) {
        ("commit", _) => Kind::Submodule,
        ("blob", "120000") => Kind::Symlink,
        ("blob", _) => Kind::File,
        _ => return Err(malformed()),
    };
    let size = if kind == Kind::Submodule {
        0
    } else {
        size.parse().map_err(|_| malformed())?
    };
    Ok(Entry {
        path: record[tab + 1..].to_vec(),
        kind,
        oid: oid.to_owned(),
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::{Verdict, judge};

    #[test]
    fn judges_each_path_by_every_component() {
        let table: [(&[u8], Verdict<'_>); 16] = [
            (b"a.txt", Verdict::Safe("a.txt")),
            (b"dir/sub/file.rs", Verdict::Safe("dir/sub/file.rs")),
            (b".github/ci.yml", Verdict::Safe(".github/ci.yml")),
            (b".gitignore", Verdict::Safe(".gitignore")),
            (b"..", Verdict::Unsafe),
            (b"../x", Verdict::Unsafe),
            (b"a/../b", Verdict::Unsafe),
            (b"/etc/passwd", Verdict::Unsafe),
            (b"a//b", Verdict::Unsafe),
            (b"a/", Verdict::Unsafe),
            (b"./a", Verdict::Unsafe),
            (b".git/config", Verdict::Unsafe),
            (b"x/.GIT/config", Verdict::Unsafe),
            (b"", Verdict::Unsafe),
            (b"a\\b", Verdict::Unsafe),
            (b"b\xffd", Verdict::NonUtf8),
        ];
        for (path, expected) in table {
            assert_eq!(judge(path), expected, "{}", String::from_utf8_lossy(path));
        }
    }

    #[test]
    fn refuses_control_characters_and_long_paths() {
        assert_eq!(judge(b"a\nb"), Verdict::Unsafe);
        assert_eq!(judge(&vec![b'a'; 1025]), Verdict::Unsafe);
        assert_eq!(judge(&vec![b'a'; 1024]), Verdict::Safe(&"a".repeat(1024)));
    }
}
