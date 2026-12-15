use std::collections::BTreeSet;
use std::path::Path;

use reviews::ports::SnapshotReader;
use reviews_fs::FsSnapshotReader;
use tempfile::TempDir;

const CHANGED: &str = r#"[
  {"path":"src/lib.rs","old_path":null,"status":"modified","additions":1,"deletions":0,"binary":false},
  {"path":"src/new.rs","old_path":null,"status":"added","additions":1,"deletions":0,"binary":false},
  {"path":"gone.rs","old_path":null,"status":"deleted","additions":0,"deletions":1,"binary":false},
  {"path":"bin.dat","old_path":null,"status":"modified","additions":0,"deletions":0,"binary":true}
]"#;

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let fixture = Self { dir };
        let snapshot = fixture.snapshot();
        std::fs::create_dir_all(snapshot.join("head/src")).unwrap();
        std::fs::write(snapshot.join("changed-files.json"), CHANGED).unwrap();
        std::fs::write(snapshot.join("diff.patch"), "diff --git a/x b/x\n").unwrap();
        std::fs::write(snapshot.join("head/src/lib.rs"), "fn a() {}\n").unwrap();
        std::fs::write(snapshot.join("head/src/new.rs"), "fn b() {}\n").unwrap();
        std::fs::write(snapshot.join("head/secret.txt"), "not changed\n").unwrap();
        std::fs::write(snapshot.join("head/gone.rs"), "deleted but present\n").unwrap();
        fixture
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn snapshot(&self) -> std::path::PathBuf {
        self.dir.path().join("octocat+hello+b+h")
    }

    fn reader(&self) -> FsSnapshotReader {
        FsSnapshotReader::new(self.root().to_path_buf())
    }

    async fn load(
        &self,
        cited: &[&str],
    ) -> Result<reviews::validate::Material, reviews::ports::MaterialError> {
        let cited: BTreeSet<String> = cited.iter().map(|path| (*path).to_owned()).collect();
        self.reader()
            .load(self.snapshot().to_str().unwrap(), &cited)
            .await
    }
}

#[tokio::test]
async fn the_changed_files_the_diff_and_the_cited_head_files_are_loaded() {
    let fixture = Fixture::new();

    let material = fixture.load(&["src/lib.rs", "src/new.rs"]).await.unwrap();

    let changed: Vec<_> = material
        .changed
        .iter()
        .map(|file| (file.path.as_str(), file.deleted))
        .collect();
    assert_eq!(
        changed,
        [
            ("src/lib.rs", false),
            ("src/new.rs", false),
            ("gone.rs", true),
            ("bin.dat", false)
        ]
    );
    assert_eq!(material.diff, "diff --git a/x b/x\n");
    assert_eq!(material.head_files.len(), 2);
    assert_eq!(material.head_files["src/lib.rs"], "fn a() {}\n");
    assert_eq!(material.head_files["src/new.rs"], "fn b() {}\n");
}

#[tokio::test]
async fn only_cited_files_are_read() {
    let fixture = Fixture::new();

    let material = fixture.load(&["src/lib.rs"]).await.unwrap();

    assert_eq!(
        material.head_files.keys().collect::<Vec<_>>(),
        ["src/lib.rs"]
    );
}

#[tokio::test]
async fn a_cited_file_that_the_pull_request_does_not_change_is_never_read() {
    let fixture = Fixture::new();

    let material = fixture
        .load(&[
            "secret.txt",
            "../secret.txt",
            "/etc/passwd",
            "src/../secret.txt",
        ])
        .await
        .unwrap();

    assert!(material.head_files.is_empty());
}

#[tokio::test]
async fn a_deleted_file_is_never_read_even_when_something_is_left_in_head() {
    let fixture = Fixture::new();

    let material = fixture.load(&["gone.rs"]).await.unwrap();

    assert!(material.head_files.is_empty());
}

#[tokio::test]
async fn files_that_are_not_readable_text_are_left_out() {
    let fixture = Fixture::new();
    let head = fixture.snapshot().join("head");
    std::fs::write(head.join("bin.dat"), [0xff, 0xfe, 0x00, 0x01]).unwrap();
    std::fs::write(head.join("src/lib.rs"), vec![b'a'; 2 * 1024 * 1024 + 1]).unwrap();
    std::fs::remove_file(head.join("src/new.rs")).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", head.join("src/new.rs")).unwrap();

    let material = fixture
        .load(&["bin.dat", "src/lib.rs", "src/new.rs"])
        .await
        .unwrap();

    assert!(
        material.head_files.is_empty(),
        "{:?}",
        material.head_files.keys()
    );
}

#[tokio::test]
async fn a_snapshot_outside_the_root_is_refused() {
    let fixture = Fixture::new();
    let reader = fixture.reader();
    let cited = BTreeSet::new();
    let outside = TempDir::new().unwrap();
    std::fs::write(outside.path().join("changed-files.json"), "[]").unwrap();
    std::fs::write(outside.path().join("diff.patch"), "").unwrap();
    let dotted = format!("{}/../elsewhere", fixture.snapshot().display());

    for path in [
        outside.path().to_str().unwrap(),
        "relative/path",
        "/etc",
        dotted.as_str(),
        "",
    ] {
        assert!(reader.load(path, &cited).await.is_err(), "{path}");
    }
}

#[tokio::test]
async fn a_missing_or_broken_snapshot_is_an_error() {
    let fixture = Fixture::new();
    let reader = fixture.reader();
    let cited = BTreeSet::new();

    let missing = fixture.root().join("nope");
    assert!(
        reader
            .load(missing.to_str().unwrap(), &cited)
            .await
            .is_err()
    );

    std::fs::write(fixture.snapshot().join("changed-files.json"), "{not json").unwrap();
    assert!(
        reader
            .load(fixture.snapshot().to_str().unwrap(), &cited)
            .await
            .is_err()
    );
}
