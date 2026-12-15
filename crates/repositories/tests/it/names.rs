use repositories::domain::{InvalidRepositoryName, Owner, RepoName, RepoRef};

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
fn rejects_owners_that_could_escape_a_path_or_an_argument() {
    for owner in [
        "",
        "-x",
        "_x",
        "a/b",
        "a\\b",
        "..",
        ".",
        "a b",
        "a%2Fb",
        "a\0b",
        "ação",
        "a:b",
        "a.b",
        &"a".repeat(40),
    ] {
        assert_eq!(
            Owner::parse(owner),
            Err(InvalidRepositoryName::Owner),
            "owner {owner:?}"
        );
    }
}

#[test]
fn rejects_names_that_could_escape_a_path_or_an_argument() {
    for name in [
        "",
        ".",
        "..",
        "-rf",
        "a/b",
        "../x",
        "a\\b",
        "a b",
        "a%2e",
        "a\0",
        "ação",
        "a:b",
        "a\n",
        &"a".repeat(101),
    ] {
        assert_eq!(
            RepoName::parse(name),
            Err(InvalidRepositoryName::Name),
            "name {name:?}"
        );
    }
}

#[test]
fn accepts_the_longest_allowed_lengths() {
    assert!(Owner::parse(&"a".repeat(39)).is_ok());
    assert!(RepoName::parse(&"a".repeat(100)).is_ok());
}

#[test]
fn a_reference_reports_which_part_is_invalid() {
    assert_eq!(
        RepoRef::parse("octocat", "..").unwrap_err(),
        InvalidRepositoryName::Name
    );
    assert_eq!(
        RepoRef::parse("..", "ok").unwrap_err(),
        InvalidRepositoryName::Owner
    );
}
