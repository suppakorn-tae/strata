//! Read public node identity without certificate material.
use crate::NodeIdentity;
use sqlx::{Row, SqliteConnection};

pub(super) async fn read(db: &mut SqliteConnection) -> Result<Option<NodeIdentity>, sqlx::Error> {
    sqlx::query("SELECT node_id, name, cluster_id, management_mode, mode_index FROM node_identity WHERE id=1")
        .try_map(|r: sqlx::sqlite::SqliteRow| Ok(NodeIdentity {
            node_id: r.try_get("node_id")?, name: r.try_get("name")?,
            cluster_id: r.try_get("cluster_id")?, management_mode: r.try_get("management_mode")?,
            mode_index: r.try_get("mode_index")?,
        })).fetch_optional(db).await
}
