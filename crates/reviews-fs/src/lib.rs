use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use anyhow::Context;
use reviews::ports::{MaterialError, SnapshotReader};
use reviews::validate::{ChangedPath, Material};
use serde::Deserialize;

const CHANGED_FILES: &str = "changed-files.json";
const DIFF: &str = "diff.patch";
const HEAD: &str = "head";
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DIFF_BYTES: u64 = 16 * 1024 * 1024;
const MAX_LIST_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct FsSnapshotReader {
    root: PathBuf,
}

#[derive(Deserialize)]
struct ChangedDto {
    path: String,
    status: String,
}

impl FsSnapshotReader {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root: std::path::absolute(&root).unwrap_or(root),
        }
    }
}

fn read_limited(path: &Path, limit: u64) -> anyhow::Result<Option<Vec<u8>>> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    Ok((u64::try_from(bytes.len()).unwrap_or(u64::MAX) <= limit).then_some(bytes))
}

fn plain_relative(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn load_blocking(
    root: &Path,
    snapshot: &str,
    cited: &BTreeSet<String>,
) -> anyhow::Result<Material> {
    let snapshot = Path::new(snapshot);
    anyhow::ensure!(
        snapshot.is_absolute()
            && snapshot
                .components()
                .all(|component| !matches!(component, Component::ParentDir | Component::CurDir))
            && snapshot.starts_with(root)
            && snapshot != root,
        "the snapshot is not inside the snapshot directory"
    );
    let listing = read_limited(&snapshot.join(CHANGED_FILES), MAX_LIST_BYTES)
        .context("reading the changed files")?
        .context("the changed files list is not a regular file or is too large")?;
    let changed: Vec<ChangedDto> =
        serde_json::from_slice(&listing).context("parsing the changed files")?;
    let diff = read_limited(&snapshot.join(DIFF), MAX_DIFF_BYTES)
        .context("reading the diff")?
        .context("the diff is not a regular file or is too large")?;
    let changed: Vec<ChangedPath> = changed
        .into_iter()
        .map(|file| ChangedPath {
            deleted: file.status == "deleted",
            path: file.path,
        })
        .collect();
    let mut head_files = HashMap::new();
    for file in changed.iter().filter(|file| !file.deleted) {
        if !cited.contains(&file.path) || !plain_relative(&file.path) {
            continue;
        }
        let path = snapshot.join(HEAD).join(&file.path);
        if let Ok(Some(bytes)) = read_limited(&path, MAX_FILE_BYTES)
            && let Ok(text) = String::from_utf8(bytes)
        {
            head_files.insert(file.path.clone(), text);
        }
    }
    Ok(Material {
        changed,
        diff: String::from_utf8_lossy(&diff).into_owned(),
        head_files,
    })
}

impl SnapshotReader for FsSnapshotReader {
    async fn load(
        &self,
        snapshot_path: &str,
        cited: &BTreeSet<String>,
    ) -> Result<Material, MaterialError> {
        let root = self.root.clone();
        let snapshot = snapshot_path.to_owned();
        let cited = cited.clone();
        tokio::task::spawn_blocking(move || load_blocking(&root, &snapshot, &cited))
            .await
            .map_err(|error| MaterialError::Unreadable(error.into()))?
            .map_err(MaterialError::Unreadable)
    }
}
