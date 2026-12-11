use health::ports::DatabaseProbe;
use health_postgres::PgDatabaseProbe;
use sqlx::PgPool;

#[sqlx::test(migrations = "../../migrations")]
async fn pings_a_live_database(pool: PgPool) {
    PgDatabaseProbe::new(pool).ping().await.unwrap();
}
