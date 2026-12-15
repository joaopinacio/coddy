use std::path::{Component, Path, PathBuf};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SnapshotError {
    #[error("the snapshot path is outside the snapshot directory")]
    Outside,
    #[error("the snapshot does not exist")]
    Missing,
}

pub async fn resolve(root: &Path, requested: &str) -> Result<PathBuf, SnapshotError> {
    let requested = Path::new(requested);
    let plain = requested.is_absolute()
        && requested
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)));
    if !plain || !requested.starts_with(root) {
        return Err(SnapshotError::Outside);
    }
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .map_err(|_| SnapshotError::Missing)?;
    let resolved = tokio::fs::canonicalize(requested)
        .await
        .map_err(|_| SnapshotError::Missing)?;
    if resolved.starts_with(&canonical_root) && resolved != canonical_root {
        Ok(resolved)
    } else {
        Err(SnapshotError::Outside)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use tempfile::TempDir;

    use super::{SnapshotError, resolve};

    fn layout() -> (TempDir, std::path::PathBuf) {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("snapshots");
        std::fs::create_dir_all(root.join("a+b+c+d")).unwrap();
        std::fs::create_dir_all(dir.path().join("secret")).unwrap();
        (dir, root)
    }

    #[tokio::test]
    async fn a_snapshot_inside_the_root_resolves() {
        let (_dir, root) = layout();
        let wanted = root.join("a+b+c+d");

        let resolved = resolve(&root, wanted.to_str().unwrap()).await.unwrap();

        assert_eq!(resolved, std::fs::canonicalize(wanted).unwrap());
    }

    #[tokio::test]
    async fn paths_outside_or_with_dot_parts_are_refused() {
        let (dir, root) = layout();
        let outside = dir.path().join("secret");
        let traversal = format!("{}/../secret", root.display());
        let sibling = format!("{}-evil", root.display());

        for (case, requested) in [
            ("outside", outside.to_str().unwrap().to_owned()),
            ("traversal", traversal),
            ("prefix sibling", sibling),
            ("relative", "a+b+c+d".to_owned()),
            ("root itself", root.to_str().unwrap().to_owned()),
        ] {
            let result = resolve(&root, &requested).await;

            assert!(
                matches!(result, Err(SnapshotError::Outside | SnapshotError::Missing)),
                "{case}: {result:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_symlink_that_leaves_the_root_is_refused() {
        let (dir, root) = layout();
        let link = root.join("escape");
        symlink(dir.path().join("secret"), &link).unwrap();

        let result = resolve(&root, link.to_str().unwrap()).await;

        assert_eq!(result, Err(SnapshotError::Outside));
    }

    #[tokio::test]
    async fn a_missing_snapshot_is_reported() {
        let (_dir, root) = layout();
        let wanted = root.join("nope");

        let result = resolve(&root, wanted.to_str().unwrap()).await;

        assert_eq!(result, Err(SnapshotError::Missing));
    }
}
