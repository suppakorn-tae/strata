//! Node-local storage operations.
use super::NodeStore;
use crate::StoreError;
use sqlx::SqliteConnection;

pub(super) async fn volumes(db: &mut SqliteConnection) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM volume_lv")
        .fetch_one(db)
        .await
}

pub struct PoolSample {
    pub size_bytes: i64,
    pub used_bytes: i64,
    pub meta_used_pct: f64,
    pub sampled_at_ms: i64,
}

impl NodeStore {
    /// Update an existing thin pool without overwriting its policy thresholds.
    /// Returns false for unknown pools and duplicate or older samples.
    pub async fn record_pool_sample(
        &mut self,
        pool_id: &str,
        sample: PoolSample,
    ) -> Result<bool, StoreError> {
        let result = sqlx::query(
            "UPDATE thin_pool SET size_bytes=?, used_bytes=?, meta_used_pct=?, sampled_at=?
            WHERE pool_id=? AND sampled_at < ?",
        )
        .bind(sample.size_bytes)
        .bind(sample.used_bytes)
        .bind(sample.meta_used_pct)
        .bind(sample.sampled_at_ms)
        .bind(pool_id)
        .bind(sample.sampled_at_ms)
        .execute(&mut self.0)
        .await?;
        Ok(result.rows_affected() == 1)
    }
}
