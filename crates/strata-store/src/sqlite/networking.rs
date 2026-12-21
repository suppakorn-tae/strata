//! Node-local networking operations.
use sqlx::SqliteConnection;

pub(super) async fn vpcs(db: &mut SqliteConnection) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM spec_vpc")
        .fetch_one(db)
        .await
}
