use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::SystemTime;

use snapshots::domain::{
    BASE_DIR, CHANGED_FILES_FILE, ChangedFile, DIFF_FILE, HEAD_DIR, META_FILE, Snapshot,
    SnapshotError, SnapshotId, SnapshotRequest,
};

use crate::meta::{ChangedFileDto, Meta, MetaDto};

const FILE_MODE: u32 = 0o444;
const DIR_MODE: u32 = 0o555;
const OPEN_DIR_MODE: u32 = 0o700;

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T, SnapshotError> {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(SnapshotError::Unexpected(error.into())),
        Err(error) => Err(SnapshotError::Unexpected(
            anyhow::Error::new(error).context("a file task failed"),
        )),
    }
}

pub(crate) fn remove_tree(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            unlock(path)?;
            fs::remove_dir_all(path)
        }
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn unlock(dir: &Path) -> std::io::Result<()> {
    fs::set_permissions(dir, fs::Permissions::from_mode(OPEN_DIR_MODE))?;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if fs::symlink_metadata(&path)?.is_dir() {
            unlock(&path)?;
        }
    }
    Ok(())
}

pub(crate) fn lock_down(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if fs::symlink_metadata(&path)?.is_dir() {
            lock_down(&path)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(DIR_MODE))?;
        } else {
            fs::set_permissions(&path, fs::Permissions::from_mode(FILE_MODE))?;
        }
    }
    Ok(())
}

pub(crate) fn seal_root(dir: &Path) -> std::io::Result<()> {
    fs::set_permissions(dir, fs::Permissions::from_mode(DIR_MODE))
}

pub(crate) fn verify_tree(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let kind = fs::symlink_metadata(&path)?.file_type();
        if kind.is_dir() {
            verify_tree(&path)?;
        } else if !kind.is_file() {
            return Err(std::io::Error::other(format!(
                "{} is neither a file nor a directory",
                path.display()
            )));
        }
    }
    Ok(())
}

pub(crate) fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    fs::write(path, bytes)
}

pub(crate) fn write_documents(
    staging: &Path,
    patch: &[u8],
    changed: &[ChangedFile],
    meta: &Meta,
) -> std::io::Result<()> {
    fs::write(staging.join(DIFF_FILE), patch)?;
    let listed: Vec<ChangedFileDto> = changed.iter().map(ChangedFileDto::from).collect();
    write_json(&staging.join(CHANGED_FILES_FILE), &listed)?;
    write_json(&staging.join(META_FILE), &MetaDto::from(meta))
}

pub(crate) fn load_complete(
    dir: &Path,
    id: &SnapshotId,
    request: &SnapshotRequest,
) -> Option<Snapshot> {
    let has_dirs = [HEAD_DIR, BASE_DIR]
        .iter()
        .all(|name| fs::symlink_metadata(dir.join(name)).is_ok_and(|meta| meta.is_dir()));
    let has_diff = fs::symlink_metadata(dir.join(DIFF_FILE)).is_ok_and(|meta| meta.is_file());
    if !has_dirs || !has_diff {
        return None;
    }
    let meta: MetaDto = serde_json::from_slice(&fs::read(dir.join(META_FILE)).ok()?).ok()?;
    let meta = meta.into_meta()?;
    let changed: Vec<ChangedFileDto> =
        serde_json::from_slice(&fs::read(dir.join(CHANGED_FILES_FILE)).ok()?).ok()?;
    let same = meta
        .repository
        .to_string()
        .eq_ignore_ascii_case(&request.repository.to_string())
        && meta.base == request.base
        && meta.head == request.head;
    same.then(|| Snapshot {
        id: id.clone(),
        path: dir.to_path_buf(),
        repository: meta.repository,
        base: meta.base,
        head: meta.head,
        merge_base: meta.merge_base,
        created_at: meta.created_at,
        changed_files: changed.into_iter().map(ChangedFile::from).collect(),
        skipped: meta.skipped,
    })
}

pub(crate) fn sweep_dir(dir: &Path, cutoff: SystemTime) -> std::io::Result<usize> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let named = entry
            .file_name()
            .to_str()
            .is_some_and(|name| SnapshotId::parse(name).is_some());
        if !named {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())?;
        let old = meta.modified().is_ok_and(|modified| modified < cutoff);
        if meta.is_dir() && old {
            match remove_tree(&entry.path()) {
                Ok(()) => removed += 1,
                Err(error) => {
                    tracing::warn!(%error, path = %entry.path().display(), "could not remove an old snapshot")
                }
            }
        }
    }
    Ok(removed)
}
