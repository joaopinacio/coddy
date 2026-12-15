use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail};
use snapshots::domain::{
    BASE_DIR, ChangeStatus, ChangedFile, HEAD_DIR, Limit, Limits, Side, SkipReason, SkippedEntry,
    SnapshotError,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

use crate::changes::Change;
use crate::git::{Batch, Git};
use crate::store::blocking;
use crate::tree::{Entry, Kind, Verdict, judge};

const HEADER_MAX_BYTES: u64 = 256;

pub(crate) struct Planned {
    side: Side,
    rel: String,
    oid: String,
    size: u64,
}

pub(crate) struct Plan {
    pub(crate) files: Vec<Planned>,
    pub(crate) skipped: Vec<SkippedEntry>,
    pub(crate) changed: Vec<ChangedFile>,
}

fn skip(side: Side, path: &[u8], reason: SkipReason) -> SkippedEntry {
    SkippedEntry {
        side,
        path: String::from_utf8_lossy(path).into_owned(),
        reason,
    }
}

fn reason_for(verdict: &Verdict<'_>) -> Option<SkipReason> {
    match verdict {
        Verdict::Safe(_) => None,
        Verdict::NonUtf8 => Some(SkipReason::NonUtf8Path),
        Verdict::Unsafe => Some(SkipReason::UnsafePath),
    }
}

fn classify(
    side: Side,
    entries: Vec<Entry>,
    wanted: Option<&HashSet<Vec<u8>>>,
    limits: &Limits,
    files: &mut Vec<Planned>,
    skipped: &mut Vec<SkippedEntry>,
) {
    for entry in entries {
        if wanted.is_some_and(|wanted| !wanted.contains(&entry.path)) {
            continue;
        }
        let verdict = judge(&entry.path);
        if let Some(reason) = reason_for(&verdict) {
            skipped.push(skip(side, &entry.path, reason));
            continue;
        }
        let Verdict::Safe(rel) = verdict else {
            continue;
        };
        match entry.kind {
            Kind::Symlink => skipped.push(skip(side, &entry.path, SkipReason::Symlink)),
            Kind::Submodule => skipped.push(skip(side, &entry.path, SkipReason::Submodule)),
            Kind::File if entry.size > limits.max_file_bytes => {
                skipped.push(skip(side, &entry.path, SkipReason::TooLarge));
            }
            Kind::File => files.push(Planned {
                side,
                rel: rel.to_owned(),
                oid: entry.oid,
                size: entry.size,
            }),
        }
    }
}

pub(crate) fn plan(
    head: Vec<Entry>,
    base: Vec<Entry>,
    changes: Vec<Change>,
    limits: &Limits,
) -> Result<Plan, SnapshotError> {
    let mut touched: HashSet<Vec<u8>> = HashSet::new();
    let mut changed = Vec::new();
    let mut change_skips = Vec::new();
    for change in changes {
        let new_side = if change.status == ChangeStatus::Deleted {
            Side::Base
        } else {
            Side::Head
        };
        if change.status != ChangeStatus::Added {
            touched.insert(
                change
                    .old_path
                    .clone()
                    .unwrap_or_else(|| change.path.clone()),
            );
        }
        let new_verdict = judge(&change.path);
        let old_verdict = change.old_path.as_deref().map(judge);
        let problems = [
            (new_side, change.path.as_slice(), reason_for(&new_verdict)),
            (
                Side::Base,
                change.old_path.as_deref().unwrap_or_default(),
                old_verdict.as_ref().and_then(reason_for),
            ),
        ];
        let mut clean = true;
        for (side, path, reason) in problems {
            if let Some(reason) = reason {
                clean = false;
                change_skips.push(skip(side, path, reason));
            }
        }
        if let (true, Verdict::Safe(path)) = (clean, &new_verdict) {
            changed.push(ChangedFile {
                path: (*path).to_owned(),
                old_path: match &old_verdict {
                    Some(Verdict::Safe(old)) => Some((*old).to_owned()),
                    _ => None,
                },
                status: change.status,
                additions: change.additions,
                deletions: change.deletions,
                binary: change.binary,
            });
        }
    }
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    classify(Side::Head, head, None, limits, &mut files, &mut skipped);
    classify(
        Side::Base,
        base,
        Some(&touched),
        limits,
        &mut files,
        &mut skipped,
    );
    skipped.extend(change_skips);
    let mut seen = HashSet::new();
    skipped.retain(|entry| seen.insert(entry.clone()));
    if files.len() > limits.max_files {
        return Err(SnapshotError::TooLarge(Limit::Files));
    }
    let total = files
        .iter()
        .fold(0_u64, |sum, file| sum.saturating_add(file.size));
    if total > limits.max_total_bytes {
        return Err(SnapshotError::TooLarge(Limit::Bytes));
    }
    Ok(Plan {
        files,
        skipped,
        changed,
    })
}

enum Written {
    Done,
    Conflict,
}

fn write_file(root: &Path, rel: &str, bytes: &[u8]) -> std::io::Result<Written> {
    let mut path = root.to_path_buf();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        if parts.peek().is_none() {
            break;
        }
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                if !fs::symlink_metadata(&path)?.is_dir() {
                    return Ok(Written::Conflict);
                }
            }
            Err(error) => return Err(error),
        }
    }
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            file.write_all(bytes)?;
            Ok(Written::Done)
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(Written::Conflict),
        Err(error) => Err(error),
    }
}

async fn read_header(batch: &mut Batch) -> anyhow::Result<(String, String, u64)> {
    let mut line = Vec::new();
    (&mut batch.stdout)
        .take(HEADER_MAX_BYTES)
        .read_until(b'\n', &mut line)
        .await
        .context("reading a git object header")?;
    let text = std::str::from_utf8(&line)
        .ok()
        .and_then(|text| text.strip_suffix('\n'))
        .context("git printed an unreadable object header")?;
    let mut fields = text.split(' ');
    let (oid, kind, size) = (fields.next(), fields.next(), fields.next());
    match (oid, kind, size.and_then(|size| size.parse().ok())) {
        (Some(oid), Some(kind), Some(size)) => Ok((oid.to_owned(), kind.to_owned(), size)),
        _ => bail!("git could not read an object: {text}"),
    }
}

pub(crate) async fn write_all(
    git: &Git<'_>,
    staging: &Path,
    files: Vec<Planned>,
) -> Result<Vec<SkippedEntry>, SnapshotError> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let mut batch = git.spawn_batch()?;
    let mut stdin = batch.stdin.take().context("git stdin is gone")?;
    let wanted: Vec<String> = files.iter().map(|file| file.oid.clone()).collect();
    let feeder = tokio::spawn(async move {
        for oid in wanted {
            if stdin.write_all(oid.as_bytes()).await.is_err()
                || stdin.write_all(b"\n").await.is_err()
            {
                return;
            }
        }
        let _ = stdin.shutdown().await;
    });
    let mut conflicts = Vec::new();
    let roots: HashMap<Side, PathBuf> = HashMap::from([
        (Side::Head, staging.join(HEAD_DIR)),
        (Side::Base, staging.join(BASE_DIR)),
    ]);
    for file in files {
        let (oid, kind, size) = read_header(&mut batch).await?;
        if oid != file.oid || kind != "blob" || size != file.size {
            return Err(SnapshotError::Unexpected(anyhow!(
                "git returned a different object than listed for {}",
                file.rel
            )));
        }
        let mut content = vec![0_u8; usize::try_from(size).context("object size")?];
        batch
            .stdout
            .read_exact(&mut content)
            .await
            .context("reading an object")?;
        let mut newline = [0_u8; 1];
        batch
            .stdout
            .read_exact(&mut newline)
            .await
            .context("reading an object end")?;
        let root = roots.get(&file.side).context("unknown side")?.clone();
        let rel = file.rel.clone();
        let written = blocking(move || write_file(&root, &rel, &content)).await?;
        if matches!(written, Written::Conflict) {
            conflicts.push(skip(file.side, file.rel.as_bytes(), SkipReason::Conflict));
        }
    }
    let _ = feeder.await;
    batch.finish().await?;
    Ok(conflicts)
}
