use repo_cache::domain::{CommitSha, InvalidName, Owner, RepoKey, RepoName};

#[test]
fn accepts_names_github_allows() {
    for owner in ["octocat", "Octo-Cat", "a", "user_corp", "o1"] {
        assert!(Owner::parse(owner).is_ok(), "owner {owner:?}");
    }
    for name in [
        "hello-world",
        "Hello_World.rs",
        ".github",
        "a",
        "x.y.z",
        "..a",
    ] {
        assert!(RepoName::parse(name).is_ok(), "name {name:?}");
    }
}

#[test]
fn rejects_owners_that_could_escape_the_cache_root() {
    for owner in [
        "",
        "-x",
        "_x",
        ".hidden",
        "a/b",
        "a\\b",
        "..",
        ".",
        "a b",
        "a%2Fb",
        "a\0b",
        "a:b",
        "a.b",
        &"a".repeat(40),
    ] {
        assert_eq!(
            Owner::parse(owner),
            Err(InvalidName::Owner),
            "owner {owner:?}"
        );
    }
}

#[test]
fn rejects_names_that_could_escape_the_cache_root_or_act_as_an_option() {
    for name in [
        "",
        ".",
        "..",
        "-x",
        "--upload-pack=x",
        "a/b",
        "../x",
        "a\\b",
        "a b",
        "a\0b",
        "a:b",
        &"a".repeat(101),
    ] {
        assert_eq!(
            RepoName::parse(name),
            Err(InvalidName::Name),
            "name {name:?}"
        );
    }
}

#[test]
fn a_key_is_valid_only_when_both_parts_are() {
    assert!(RepoKey::parse("octocat", "hello").is_ok());
    assert_eq!(RepoKey::parse("..", "hello"), Err(InvalidName::Owner));
    assert_eq!(RepoKey::parse("octocat", ".."), Err(InvalidName::Name));
}

#[test]
fn a_cache_directory_name_ignores_case() {
    let upper = RepoKey::parse("Octo-Cat", "Hello.RS").unwrap();
    let lower = RepoKey::parse("octo-cat", "hello.rs").unwrap();

    assert_eq!(upper.owner_dir(), lower.owner_dir());
    assert_eq!(upper.repo_dir(), lower.repo_dir());
    assert_eq!(upper.repo_dir(), "hello.rs.git");
}

#[test]
fn accepts_full_hex_object_ids() {
    assert!(CommitSha::parse(&"a".repeat(40)).is_ok());
    assert!(CommitSha::parse(&"0F".repeat(32)).is_ok());
}

#[test]
fn rejects_anything_but_a_full_hex_object_id() {
    for sha in [
        "",
        "abc123",
        "main",
        "HEAD",
        "--all",
        "-n",
        &"g".repeat(40),
        &format!("{}\n", "a".repeat(40)),
        &"a".repeat(41),
        &"a".repeat(65),
    ] {
        assert!(CommitSha::parse(sha).is_err(), "sha {sha:?}");
    }
}

#[test]
fn a_commit_sha_is_stored_in_lower_case() {
    assert_eq!(
        CommitSha::parse(&"AB".repeat(20)).unwrap().as_str(),
        "ab".repeat(20)
    );
}
