-- Affected tables and view from the unversioned node schema.
-- Run after installing the unaffected parts of the current schema.
DROP VIEW v_activation_blocker;
DROP TABLE local_task;
DROP TABLE order_restart;
DROP TABLE order_receipt;
DROP TABLE order_fence;
DROP TABLE order_log;
DROP TABLE node_status_cursor;
PRAGMA user_version = 0;

CREATE TABLE order_log (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    received_at    INTEGER NOT NULL,
    source         TEXT    NOT NULL CHECK (source IN ('nephos', 'stratactl')),
    resource_type  TEXT    NOT NULL CHECK (resource_type IN ('workload', 'vpc', 'node', 'volume', 'task')),
    resource_id    TEXT    NOT NULL,
    action         TEXT    NOT NULL CHECK (action IN ('apply', 'start', 'stop', 'restart', 'delete', 'stop_all', 'run_task')),
    generation     INTEGER,                                               -- Nephos's spec generation, when from Nephos
    payload_sha256 TEXT    NOT NULL CHECK (length(payload_sha256) = 64)
) STRICT;
CREATE INDEX order_log_resource_ix ON order_log (resource_type, resource_id, seq);

CREATE TABLE local_task (
    id            TEXT    NOT NULL PRIMARY KEY CHECK (length(id) = 36),   -- Nephos job id when Nephos sent it
    kind          TEXT    NOT NULL CHECK (kind IN ('snapshot_create', 'snapshot_delete', 'snapshot_rollback', 'backup', 'restore', 'backup_delete', 'move_out', 'move_in', 'image_pull', 'image_import', 'db_copy', 'upgrade', 'destination_probe', 'system_backup')),
    resource_id   TEXT,
    state         TEXT    NOT NULL CHECK (state IN ('queued', 'running', 'succeeded', 'failed')),
    progress_pct  REAL    CHECK (progress_pct IS NULL OR progress_pct BETWEEN 0 AND 100),
    order_seq     INTEGER NOT NULL,
    started_at    INTEGER,
    finished_at   INTEGER,
    error         TEXT,
    reported_at   INTEGER,
    CHECK (state <> 'failed' OR error IS NOT NULL)
) STRICT;
CREATE INDEX local_task_state_ix ON local_task (state);

CREATE VIEW v_activation_blocker(kind, resource_id) AS
SELECT 'workload', workload_id FROM spec_workload
UNION ALL SELECT 'network', vpc_id FROM spec_vpc
UNION ALL SELECT 'volume', volume_id FROM volume_lv
UNION ALL SELECT 'snapshot', coalesce(snapshot_id, pool_id || '/' || lv_name) FROM snapshot_lv
UNION ALL SELECT 'image', image_id FROM image_origin
UNION ALL SELECT 'cache', image_id FROM image_cache
UNION ALL SELECT 'task', id FROM local_task WHERE state IN ('queued','running');
