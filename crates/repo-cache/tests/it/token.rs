use repo_cache::domain::AccessToken;

#[test]
fn the_debug_output_never_shows_the_token() {
    let token = AccessToken::new("gho_secret".to_owned());

    assert!(!format!("{token:?}").contains("gho_secret"));
    assert_eq!(token.expose(), "gho_secret");
}
