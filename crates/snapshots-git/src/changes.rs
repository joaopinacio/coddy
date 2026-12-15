use std::ffi::OsStr;

use anyhow::anyhow;
use snapshots::domain::{ChangeStatus, Limit, SnapshotError};

use crate::git::Git;
use crate::tree::listing_cap;

#[derive(Debug)]
pub(crate) struct Change {
    pub(crate) path: Vec<u8>,
    pub(crate) old_path: Option<Vec<u8>>,
    pub(crate) status: ChangeStatus,
    pub(crate) additions: u64,
    pub(crate) deletions: u64,
    pub(crate) binary: bool,
}

struct Named {
    path: Vec<u8>,
    old_path: Option<Vec<u8>>,
    status: ChangeStatus,
}

struct Counted {
    path: Vec<u8>,
    additions: u64,
    deletions: u64,
    binary: bool,
}

fn malformed() -> SnapshotError {
    SnapshotError::Unexpected(anyhow!("git diff printed an unreadable list"))
}

fn tokens(output: &[u8]) -> Vec<&[u8]> {
    let body = output.strip_suffix(&[0]).unwrap_or(output);
    if body.is_empty() {
        Vec::new()
    } else {
        body.split(|&byte| byte == 0).collect()
    }
}

fn parse_names(output: &[u8]) -> Result<Vec<Named>, SnapshotError> {
    let mut parts = tokens(output).into_iter();
    let mut named = Vec::new();
    while let Some(code) = parts.next() {
        let status = match code.first() {
            Some(b'A') => ChangeStatus::Added,
            Some(b'M') => ChangeStatus::Modified,
            Some(b'D') => ChangeStatus::Deleted,
            Some(b'R') => ChangeStatus::Renamed,
            Some(b'T') => ChangeStatus::TypeChanged,
            _ => return Err(malformed()),
        };
        let first = parts.next().ok_or_else(malformed)?.to_vec();
        if status == ChangeStatus::Renamed {
            let second = parts.next().ok_or_else(malformed)?.to_vec();
            named.push(Named {
                path: second,
                old_path: Some(first),
                status,
            });
        } else {
            named.push(Named {
                path: first,
                old_path: None,
                status,
            });
        }
    }
    Ok(named)
}

fn parse_counts(output: &[u8]) -> Result<Vec<Counted>, SnapshotError> {
    let mut parts = tokens(output).into_iter();
    let mut counted = Vec::new();
    while let Some(record) = parts.next() {
        let mut fields = record.splitn(3, |&byte| byte == b'\t');
        let (additions, deletions, rest) = (
            fields.next().ok_or_else(malformed)?,
            fields.next().ok_or_else(malformed)?,
            fields.next().ok_or_else(malformed)?,
        );
        let path = if rest.is_empty() {
            let _old = parts.next().ok_or_else(malformed)?;
            parts.next().ok_or_else(malformed)?.to_vec()
        } else {
            rest.to_vec()
        };
        let binary = additions == b"-" && deletions == b"-";
        let number = |field: &[u8]| -> Result<u64, SnapshotError> {
            if binary {
                return Ok(0);
            }
            std::str::from_utf8(field)
                .ok()
                .and_then(|text| text.parse().ok())
                .ok_or_else(malformed)
        };
        counted.push(Counted {
            path,
            additions: number(additions)?,
            deletions: number(deletions)?,
            binary,
        });
    }
    Ok(counted)
}

fn diff_args<'a>(mode: &'a str, base: &'a str, head: &'a str) -> [&'a OsStr; 9] {
    [
        OsStr::new("diff"),
        OsStr::new(mode),
        OsStr::new("-z"),
        OsStr::new("--find-renames"),
        OsStr::new("--no-color"),
        OsStr::new("--no-ext-diff"),
        OsStr::new("--no-textconv"),
        OsStr::new(base),
        OsStr::new(head),
    ]
}

pub(crate) async fn list(
    git: &Git<'_>,
    base: &str,
    head: &str,
    max_files: usize,
) -> Result<Vec<Change>, SnapshotError> {
    let cap = listing_cap(max_files);
    let names = git
        .capture_checked("diff", &diff_args("--name-status", base, head), cap)
        .await?;
    let counts = git
        .capture_checked("diff", &diff_args("--numstat", base, head), cap)
        .await?;
    if names.truncated || counts.truncated {
        return Err(SnapshotError::TooLarge(Limit::Files));
    }
    let names = parse_names(&names.stdout)?;
    let counts = parse_counts(&counts.stdout)?;
    if names.len() != counts.len() {
        return Err(malformed());
    }
    if names.len() > max_files {
        return Err(SnapshotError::TooLarge(Limit::Files));
    }
    names
        .into_iter()
        .zip(counts)
        .map(|(named, counted)| {
            if named.path == counted.path {
                Ok(Change {
                    path: named.path,
                    old_path: named.old_path,
                    status: named.status,
                    additions: counted.additions,
                    deletions: counted.deletions,
                    binary: counted.binary,
                })
            } else {
                Err(malformed())
            }
        })
        .collect()
}

pub(crate) async fn patch(
    git: &Git<'_>,
    base: &str,
    head: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, SnapshotError> {
    let captured = git
        .capture_checked(
            "diff",
            &[
                OsStr::new("diff"),
                OsStr::new("--patch"),
                OsStr::new("--unified=3"),
                OsStr::new("--find-renames"),
                OsStr::new("--no-color"),
                OsStr::new("--no-ext-diff"),
                OsStr::new("--no-textconv"),
                OsStr::new("--src-prefix=a/"),
                OsStr::new("--dst-prefix=b/"),
                OsStr::new(base),
                OsStr::new(head),
            ],
            max_bytes,
        )
        .await?;
    if captured.truncated {
        Err(SnapshotError::TooLarge(Limit::Diff))
    } else {
        Ok(captured.stdout)
    }
}

#[cfg(test)]
mod tests {
    use snapshots::domain::ChangeStatus;

    use super::{parse_counts, parse_names};

    #[test]
    fn reads_names_with_renames_taking_two_paths() {
        let named = parse_names(b"M\0a.txt\0R100\0old.txt\0new.txt\0D\0gone.txt\0").unwrap();

        let shown: Vec<_> = named
            .iter()
            .map(|n| (n.status, n.path.clone(), n.old_path.clone()))
            .collect();
        assert_eq!(
            shown,
            [
                (ChangeStatus::Modified, b"a.txt".to_vec(), None),
                (
                    ChangeStatus::Renamed,
                    b"new.txt".to_vec(),
                    Some(b"old.txt".to_vec())
                ),
                (ChangeStatus::Deleted, b"gone.txt".to_vec(), None),
            ]
        );
    }

    #[test]
    fn reads_counts_with_binary_markers_and_renames() {
        let counted =
            parse_counts(b"3\t1\ta.txt\0-\t-\timg.bin\x000\t0\t\0old.txt\0new.txt\0").unwrap();

        let shown: Vec<_> = counted
            .iter()
            .map(|c| (c.path.clone(), c.additions, c.deletions, c.binary))
            .collect();
        assert_eq!(
            shown,
            [
                (b"a.txt".to_vec(), 3, 1, false),
                (b"img.bin".to_vec(), 0, 0, true),
                (b"new.txt".to_vec(), 0, 0, false),
            ]
        );
    }

    #[test]
    fn an_empty_diff_has_no_entries() {
        assert!(parse_names(b"").unwrap().is_empty());
        assert!(parse_counts(b"").unwrap().is_empty());
    }

    #[test]
    fn a_truncated_record_is_an_error() {
        assert!(parse_names(b"R100\0old.txt\0").is_err());
        assert!(parse_names(b"X\0a\0").is_err());
        assert!(parse_counts(b"1\t2\0").is_err());
    }
}
