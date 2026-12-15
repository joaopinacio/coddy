use github_auth::domain::{
    AccessToken, AuthError, AuthState, DeviceCode, GithubLogin, PendingLogin, RefreshToken, Session,
};
use github_auth::ports::AuthStateStore;
use github_auth_postgres::PgAuthStateStore;
use platform::secrets::{SecretBox, SecretKey};
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};

fn secrets(key: &str) -> SecretBox {
    SecretBox::new(&SecretKey::from_hex(&key.repeat(32)).expect("test key is valid hex"))
}

fn store(pool: &PgPool) -> PgAuthStateStore {
    PgAuthStateStore::new(pool.clone(), secrets("ab"))
}

fn moment() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::days(20_000)
}

fn login() -> GithubLogin {
    GithubLogin("octocat".to_owned())
}

fn connected() -> AuthState {
    AuthState::Connected(Session {
        login: login(),
        access_token: AccessToken::new("access-secret-1".to_owned()),
        access_expires_at: moment() + Duration::hours(8),
        refresh_token: RefreshToken::new("refresh-secret-1".to_owned()),
        refresh_expires_at: moment() + Duration::days(180),
    })
}

fn pending() -> AuthState {
    AuthState::Pending(PendingLogin {
        device_code: DeviceCode::new("device-secret-1".to_owned()),
        user_code: "ABCD-1234".to_owned(),
        verification_uri: "https://github.com/login/device".to_owned(),
        expires_at: moment() + Duration::minutes(15),
        interval: Duration::seconds(10),
    })
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_empty_table_loads_as_disconnected(pool: PgPool) {
    let loaded = store(&pool).load().await.unwrap();

    assert!(matches!(loaded, AuthState::Disconnected));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_connected_session_survives_a_round_trip(pool: PgPool) {
    let store = store(&pool);
    store.save(&connected()).await.unwrap();

    let AuthState::Connected(session) = store.load().await.unwrap() else {
        panic!("session should load as connected");
    };

    assert_eq!(session.login, login());
    assert_eq!(session.access_token.expose(), "access-secret-1");
    assert_eq!(session.refresh_token.expose(), "refresh-secret-1");
    assert_eq!(session.access_expires_at, moment() + Duration::hours(8));
    assert_eq!(session.refresh_expires_at, moment() + Duration::days(180));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_pending_login_survives_a_round_trip(pool: PgPool) {
    let store = store(&pool);
    store.save(&pending()).await.unwrap();

    let AuthState::Pending(login) = store.load().await.unwrap() else {
        panic!("login should load as pending");
    };

    assert_eq!(login.device_code.expose(), "device-secret-1");
    assert_eq!(login.user_code, "ABCD-1234");
    assert_eq!(login.interval, Duration::seconds(10));
    assert_eq!(login.expires_at, moment() + Duration::minutes(15));
}

#[sqlx::test(migrations = "../../migrations")]
async fn reauthentication_required_survives_a_round_trip(pool: PgPool) {
    let store = store(&pool);
    store
        .save(&AuthState::ReauthenticationRequired { login: login() })
        .await
        .unwrap();

    let loaded = store.load().await.unwrap();

    assert!(matches!(
        loaded,
        AuthState::ReauthenticationRequired { login: found } if found == login()
    ));
}

#[sqlx::test(migrations = "../../migrations")]
async fn saving_again_replaces_the_stored_state(pool: PgPool) {
    let store = store(&pool);
    store.save(&pending()).await.unwrap();
    store.save(&connected()).await.unwrap();

    assert!(matches!(
        store.load().await.unwrap(),
        AuthState::Connected(_)
    ));
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM github_auth_state")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn saving_disconnected_removes_the_row(pool: PgPool) {
    let store = store(&pool);
    store.save(&connected()).await.unwrap();

    store.save(&AuthState::Disconnected).await.unwrap();

    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM github_auth_state")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    assert!(matches!(
        store.load().await.unwrap(),
        AuthState::Disconnected
    ));
}

#[sqlx::test(migrations = "../../migrations")]
async fn tokens_are_not_readable_in_the_table(pool: PgPool) {
    store(&pool).save(&connected()).await.unwrap();

    let sealed: Vec<u8> = sqlx::query_scalar("SELECT sealed_state FROM github_auth_state")
        .fetch_one(&pool)
        .await
        .unwrap();

    for secret in [&b"access-secret-1"[..], b"refresh-secret-1", b"octocat"] {
        assert!(!sealed.windows(secret.len()).any(|part| part == secret));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_different_key_cannot_read_the_state(pool: PgPool) {
    store(&pool).save(&connected()).await.unwrap();
    let other = PgAuthStateStore::new(pool.clone(), secrets("cd"));

    let result = other.load().await;

    assert!(matches!(result, Err(AuthError::Unexpected(_))));
}
