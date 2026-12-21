//! Count runtime units independently of desired specs awaiting destruction.
use sqlx::SqliteConnection;

pub(super) async fn counts(db: &mut SqliteConnection) -> Result<(i64, i64), sqlx::Error> {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM spec_workload WHERE deleted_at IS NULL),
                           (SELECT count(*) FROM runtime_unit)",
    )
    .fetch_one(db)
    .await
}
