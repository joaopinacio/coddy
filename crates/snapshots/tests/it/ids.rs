use snapshots::domain::{CommitSha, Repository, SnapshotId, SnapshotRequest};

const BASE: &str = "1111111111111111111111111111111111111111";
const HEAD: &str = "2222222222222222222222222222222222222222";

fn request(owner: &str, name: &str, base: &str, head: &str) -> SnapshotRequest {
    SnapshotRequest {
        repository: Repository::parse(owner, name).unwrap(),
        base: CommitSha::parse(base).unwrap(),
        head: CommitSha::parse(head).unwrap(),
    }
}

#[test]
fn a_commit_sha_has_exactly_forty_hex_digits_and_is_lowercased() {
    let upper = "ABCDEF0123456789ABCDEF0123456789ABCDEF01";

    assert_eq!(
        CommitSha::parse(upper).unwrap().as_str(),
        upper.to_ascii_lowercase()
    );
    for bad in [
        "",
        "abc",
        &"a".repeat(39),
        &"a".repeat(41),
        &"a".repeat(64),
        &"g".repeat(40),
        "main",
        &format!("{}\n", "a".repeat(39)),
    ] {
        assert!(CommitSha::parse(bad).is_err(), "accepted {bad:?}");
    }
}

#[test]
fn a_repository_rejects_names_that_could_escape_a_directory() {
    for (owner, name) in [
        ("octocat", "hello"),
        ("Octo-Cat_1", "Hello.World_2-x"),
        ("a", ".github"),
    ] {
        assert!(Repository::parse(owner, name).is_ok(), "{owner}/{name}");
    }
    for (owner, name) in [
        ("", "hello"),
        ("octocat", ""),
        ("..", "hello"),
        ("octocat", ".."),
        ("octocat", "."),
        ("octo/cat", "hello"),
        ("octocat", "he/llo"),
        ("octocat", "-hello"),
        ("-octo", "hello"),
        ("octo+cat", "hello"),
        ("octocat", "he+llo"),
        ("octocat", "hé"),
        (&"o".repeat(40), "hello"),
        ("octocat", &"n".repeat(101)),
    ] {
        assert!(
            Repository::parse(owner, name).is_err(),
            "accepted {owner:?}/{name:?}"
        );
    }
}

#[test]
fn the_id_is_derived_from_repository_and_shas_and_ignores_case() {
    let first = SnapshotId::for_request(&request("Octocat", "Hello", BASE, HEAD));
    let again = SnapshotId::for_request(&request("octocat", "hello", BASE, HEAD));
    let other_head = SnapshotId::for_request(&request(
        "octocat",
        "hello",
        BASE,
        "3333333333333333333333333333333333333333",
    ));
    let other_repo = SnapshotId::for_request(&request("octocat", "hello2", BASE, HEAD));

    assert_eq!(first, again);
    assert_eq!(first.as_str(), format!("octocat+hello+{BASE}+{HEAD}"));
    assert_ne!(first, other_head);
    assert_ne!(first, other_repo);
}

#[test]
fn an_id_parses_back_and_refuses_anything_else() {
    let id = SnapshotId::for_request(&request("octocat", "hello", BASE, HEAD));

    assert_eq!(SnapshotId::parse(id.as_str()), Some(id));
    for bad in [
        "",
        ".incoming",
        "..",
        "octocat+hello",
        &format!("octocat+hello+{BASE}"),
        &format!("octocat+hello+{BASE}+{HEAD}+extra"),
        &format!("../octocat+hello+{BASE}+{HEAD}"),
        &format!("octocat+hello+{BASE}+{HEAD}/x"),
        &format!("octocat+he llo+{BASE}+{HEAD}"),
        &format!("Octocat+hello+{BASE}+{HEAD}"),
        &format!("octocat+hello+{BASE}+{}", "G".repeat(40)),
    ] {
        assert_eq!(SnapshotId::parse(bad), None, "accepted {bad:?}");
    }
}
