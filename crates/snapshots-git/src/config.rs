use std::path::PathBuf;
use std::time::Duration;

use snapshots::domain::Limits;

#[derive(Debug, Clone)]
pub struct GitSnapshotsConfig {
    pub(crate) root: PathBuf,
    pub(crate) limits: Limits,
    pub(crate) timeout: Duration,
    pub(crate) program: PathBuf,
}

impl GitSnapshotsConfig {
    pub fn new(root: impl Into<PathBuf>, limits: Limits, timeout: Duration) -> Self {
        Self {
            root: root.into(),
            limits,
            timeout,
            program: PathBuf::from("git"),
        }
    }

    #[must_use]
    pub fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = program.into();
        self
    }
}
