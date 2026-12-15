use serde_json::json;
use snapshots::domain::{ChangeStatus, ChangedFile};
use time::format_description::well_known::Rfc3339;

use crate::support::{Fixture, create, files_under, json, mode, now, read};

const LIB_BASE: &str = "one\ntwo\nthree\nfour\nfive\n";
const LIB_HEAD: &str = "one\ntwo\nTHREE\nfour\nfive\nsix\n";
const NAME_BODY: &str = "alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\neta\ntheta\n";

fn pull_request(fixture: &Fixture) -> (String, String) {
    let work = fixture.work();
    work.write("src/lib.rs", LIB_BASE.as_bytes());
    work.write("old/name.txt", NAME_BODY.as_bytes());
    work.write("gone.txt", b"bye\nbye\n");
    work.write("keep.txt", b"stays\n");
    work.write("img.bin", b"\x00\x01\x02\x03base");
    let base = work.commit("base");
    work.write("src/lib.rs", LIB_HEAD.as_bytes());
    work.rename("old/name.txt", "new/name.txt");
    work.remove("gone.txt");
    work.write("added/new.txt", b"fresh\nfile\n");
    work.write("img.bin", b"\x00\x01\x02\x03head-longer");
    let head = work.commit("head");
    (base, head)
}

#[tokio::test]
async fn a_modify_add_delete_rename_pull_request_has_the_exact_layout_and_contents() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    let dir = fixture.root().join(snapshot.id.as_str());
    assert_eq!(snapshot.path, dir);
    assert_eq!(
        files_under(&dir),
        [
            "base/gone.txt",
            "base/img.bin",
            "base/old/name.txt",
            "base/src/lib.rs",
            "changed-files.json",
            "diff.patch",
            "head/added/new.txt",
            "head/img.bin",
            "head/keep.txt",
            "head/new/name.txt",
            "head/src/lib.rs",
            "meta.json",
        ]
    );
    assert_eq!(read(&dir.join("head/src/lib.rs")), LIB_HEAD);
    assert_eq!(read(&dir.join("base/src/lib.rs")), LIB_BASE);
    assert_eq!(read(&dir.join("head/new/name.txt")), NAME_BODY);
    assert_eq!(read(&dir.join("base/old/name.txt")), NAME_BODY);
    assert_eq!(read(&dir.join("base/gone.txt")), "bye\nbye\n");
    assert_eq!(read(&dir.join("head/keep.txt")), "stays\n");
    assert_eq!(read(&dir.join("head/added/new.txt")), "fresh\nfile\n");
}

#[tokio::test]
async fn changed_files_list_status_counts_old_path_and_binary_flag() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    let listed = json(&snapshot.changed_files_file());
    let mut entries = listed.as_array().unwrap().clone();
    entries.sort_by_key(|entry| entry["path"].as_str().unwrap().to_owned());
    assert_eq!(
        entries,
        [
            json!({"path": "added/new.txt", "old_path": null, "status": "added", "additions": 2, "deletions": 0, "binary": false}),
            json!({"path": "gone.txt", "old_path": null, "status": "deleted", "additions": 0, "deletions": 2, "binary": false}),
            json!({"path": "img.bin", "old_path": null, "status": "modified", "additions": 0, "deletions": 0, "binary": true}),
            json!({"path": "new/name.txt", "old_path": "old/name.txt", "status": "renamed", "additions": 0, "deletions": 0, "binary": false}),
            json!({"path": "src/lib.rs", "old_path": null, "status": "modified", "additions": 2, "deletions": 1, "binary": false}),
        ]
    );
    let mut returned = snapshot.changed_files.clone();
    returned.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(
        returned[3],
        ChangedFile {
            path: "new/name.txt".to_owned(),
            old_path: Some("old/name.txt".to_owned()),
            status: ChangeStatus::Renamed,
            additions: 0,
            deletions: 0,
            binary: false,
        }
    );
}

#[tokio::test]
async fn the_diff_is_unified_text_without_binary_content() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    let diff = read(&snapshot.diff_file());
    for expected in [
        "diff --git a/src/lib.rs b/src/lib.rs",
        "-three\n+THREE\n",
        "+six\n",
        "diff --git a/old/name.txt b/new/name.txt",
        "rename from old/name.txt\nrename to new/name.txt\n",
        "deleted file mode 100644",
        "new file mode 100644",
        "Binary files a/img.bin and b/img.bin differ\n",
    ] {
        assert!(diff.contains(expected), "missing {expected:?} in:\n{diff}");
    }
    assert!(!diff.contains("GIT binary patch"), "{diff}");
    assert!(!diff.contains("head-longer"), "{diff}");
}

#[tokio::test]
async fn diff_line_numbers_match_the_head_and_base_files() {
    let fixture = Fixture::new();
    let work = fixture.work();
    let original: Vec<String> = (1..=40).map(|n| format!("line {n}")).collect();
    work.write("big.txt", format!("{}\n", original.join("\n")).as_bytes());
    let base = work.commit("base");
    let mut changed = original.clone();
    changed[6] = "line 7 changed".to_owned();
    changed.insert(20, "inserted after 20".to_owned());
    changed.remove(36);
    work.write("big.txt", format!("{}\n", changed.join("\n")).as_bytes());
    let head = work.commit("head");

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    let diff = read(&snapshot.diff_file());
    let head_lines: Vec<String> = read(&snapshot.head_dir().join("big.txt"))
        .lines()
        .map(str::to_owned)
        .collect();
    let base_lines: Vec<String> = read(&snapshot.base_dir().join("big.txt"))
        .lines()
        .map(str::to_owned)
        .collect();
    let mut hunks = 0;
    let (mut old_line, mut new_line) = (0, 0);
    for line in diff.lines() {
        if let Some(header) = line.strip_prefix("@@ -") {
            hunks += 1;
            let (old, rest) = header.split_once(" +").unwrap();
            let new = rest.split(" @@").next().unwrap();
            old_line = old.split(',').next().unwrap().parse::<usize>().unwrap();
            new_line = new.split(',').next().unwrap().parse::<usize>().unwrap();
        } else if hunks > 0 && !line.starts_with("\\") {
            let (sign, text) = line.split_at(1);
            if sign == " " || sign == "-" {
                assert_eq!(base_lines[old_line - 1], text, "base line {old_line}");
                old_line += 1;
            }
            if sign == " " || sign == "+" {
                assert_eq!(head_lines[new_line - 1], text, "head line {new_line}");
                new_line += 1;
            }
        }
    }
    assert!(hunks >= 2, "expected several hunks:\n{diff}");
}

#[tokio::test]
async fn meta_records_the_exact_shas_and_creation_time() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert_eq!(snapshot.base.as_str(), base);
    assert_eq!(snapshot.head.as_str(), head);
    assert_eq!(snapshot.merge_base.as_str(), base);
    assert_eq!(snapshot.created_at, now());
    assert_eq!(
        json(&snapshot.meta_file()),
        json!({
            "repository": "octocat/hello",
            "base_sha": base,
            "head_sha": head,
            "merge_base_sha": base,
            "created_at": now().format(&Rfc3339).unwrap(),
            "skipped": [],
        })
    );
}

#[tokio::test]
async fn the_snapshot_is_read_only_and_the_id_names_the_directory() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    assert_eq!(snapshot.id.as_str(), format!("octocat+hello+{base}+{head}"));
    for (path, kind) in crate::support::listing(&snapshot.path) {
        let full = snapshot.path.join(&path);
        let expected = if kind == 'd' { 0o555 } else { 0o444 };
        assert_eq!(mode(&full), expected, "{path}");
    }
    assert_eq!(mode(&snapshot.path), 0o555);
}

#[tokio::test]
async fn nothing_but_the_snapshot_and_an_empty_incoming_dir_is_left_in_the_root() {
    let fixture = Fixture::new();
    let (base, head) = pull_request(&fixture);

    let snapshot = create(&fixture.snapshots(), &base, &head).await.unwrap();

    let top: Vec<String> = crate::support::listing(&fixture.root())
        .into_iter()
        .filter(|(path, _)| !path.contains('/'))
        .map(|(path, _)| path)
        .collect();
    assert_eq!(top, [".incoming".to_owned(), snapshot.id.to_string()]);
    assert!(crate::support::listing(&fixture.root().join(".incoming")).is_empty());
}
