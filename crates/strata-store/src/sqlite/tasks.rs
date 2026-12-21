//! Node-local tasks operations.
use sqlx::SqliteConnection;

pub(super) async fn active(db: &mut SqliteConnection) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM local_task WHERE state IN ('queued','running')")
        .fetch_one(db)
        .await
}
