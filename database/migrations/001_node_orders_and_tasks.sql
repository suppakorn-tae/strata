-- Upgrade the previously unversioned node store under BEGIN IMMEDIATE.
-- Copy the old high-water mark as the bounded log may have discarded its newest row.
ALTER TABLE order_log RENAME TO order_log_v0;
DROP INDEX order_log_resource_ix;

CREATE TABLE order_log (
    seq            INTEGER PRIMARY KEY AUTOINCREMENT,
    received_at    INTEGER NOT NULL,
    source         TEXT    NOT NULL CHECK (source IN ('nephos', 'stratactl')),
    resource_type  TEXT    NOT NULL CHECK (resource_type IN ('workload', 'vpc', 'node', 'volume', 'task')),
    resource_id    TEXT    NOT NULL,
    action         TEXT    NOT NULL CHECK (action IN ('apply', 'start', 'stop', 'restart', 'delete', 'stop_all', 'run_task', 'cancel_task')),
    generation     INTEGER,                                               -- Nephos's spec generation, when from Nephos
    payload_sha256 TEXT    NOT NULL CHECK (length(payload_sha256) = 64)
) STRICT;
CREATE INDEX order_log_resource_ix ON order_log (resource_type, resource_id, seq);

INSERT INTO order_log SELECT * FROM order_log_v0;
INSERT INTO sqlite_sequence (name, seq)
SELECT 'order_log', seq FROM sqlite_sequence WHERE name = 'order_log_v0'
AND NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'order_log');
UPDATE sqlite_sequence SET seq = max(seq, coalesce(
    (SELECT seq FROM sqlite_sequence WHERE name = 'order_log_v0'), seq))
WHERE name = 'order_log';
DROP TABLE order_log_v0;

-- Raft term is a big-endian unsigned 64-bit value so SQLite orders the full wire range.
CREATE TABLE order_fence (
    id           INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    highest_term BLOB NOT NULL CHECK (length(highest_term) = 8)
) STRICT;
INSERT INTO order_fence VALUES (1, X'0000000000000000');

CREATE TRIGGER order_fence_no_regression BEFORE UPDATE OF highest_term ON order_fence
WHEN NEW.highest_term < OLD.highest_term
BEGIN SELECT RAISE(ABORT, 'order term cannot regress'); END;

-- The identity and digest outlive the bounded audit log and replay reply.
-- A NULL reply is an expired receipt. It still fences use of that order ID.
CREATE TABLE order_receipt (
    order_seq      INTEGER NOT NULL PRIMARY KEY CHECK (order_seq > 0),
    issuer         TEXT NOT NULL CHECK (issuer IN ('nephos', 'stratactl')),
    order_id       TEXT NOT NULL CHECK (length(order_id) = 36),
    rpc            TEXT NOT NULL CHECK (rpc IN ('apply', 'replace_node_spec', 'run_task', 'cancel_task')),
    leader_term    BLOB NOT NULL CHECK (length(leader_term) = 8),
    payload_sha256 TEXT NOT NULL CHECK (length(payload_sha256) = 64 AND payload_sha256 NOT GLOB '*[^0-9a-f]*'),
    record_version INTEGER NOT NULL CHECK (record_version > 0),
    reply          BLOB,
    replay_until   INTEGER NOT NULL,
    UNIQUE (issuer, order_id)
) STRICT;
CREATE INDEX order_receipt_replay_ix ON order_receipt (replay_until) WHERE reply IS NOT NULL;

CREATE TRIGGER order_receipt_accept BEFORE INSERT ON order_receipt
WHEN NEW.reply IS NULL OR
     EXISTS (SELECT 1 FROM order_receipt WHERE order_seq = NEW.order_seq OR
         (issuer = NEW.issuer AND order_id = NEW.order_id)) OR
     (NEW.issuer = 'nephos' AND NOT EXISTS (
         SELECT 1 FROM order_fence WHERE id = 1 AND highest_term = NEW.leader_term)) OR
     NOT EXISTS (SELECT 1 FROM order_log
         WHERE seq = NEW.order_seq AND source = NEW.issuer AND payload_sha256 = NEW.payload_sha256)
BEGIN SELECT RAISE(ABORT, 'receipt requires a reply, matching order and current term'); END;

CREATE TRIGGER order_receipt_immutable BEFORE UPDATE ON order_receipt
WHEN NEW.order_seq <> OLD.order_seq OR NEW.issuer <> OLD.issuer OR NEW.order_id <> OLD.order_id OR
     NEW.rpc <> OLD.rpc OR NEW.leader_term <> OLD.leader_term OR NEW.payload_sha256 <> OLD.payload_sha256 OR
     NEW.record_version <> OLD.record_version OR NEW.replay_until <> OLD.replay_until OR
     (NEW.reply IS NOT NULL AND NEW.reply IS NOT OLD.reply)
BEGIN SELECT RAISE(ABORT, 'order receipt is immutable except for reply expiry'); END;

CREATE TRIGGER order_receipt_no_delete BEFORE DELETE ON order_receipt
BEGIN SELECT RAISE(ABORT, 'order identity outlives reply expiry'); END;

-- Each accepted restart has one durable reconcile intent. Record the original
-- runtime incarnation before asking it to stop and the target identity before starting.
CREATE TABLE order_restart (
    order_seq        INTEGER NOT NULL REFERENCES order_receipt (order_seq) ON DELETE RESTRICT,
    change_index     INTEGER NOT NULL CHECK (change_index >= 0),
    workload_id      TEXT NOT NULL CHECK (length(workload_id) = 36),
    state            TEXT NOT NULL CHECK (state IN ('pending', 'stopping', 'starting', 'done', 'failed')),
    prior_invocation TEXT,
    next_invocation  TEXT,
    PRIMARY KEY (order_seq, change_index)
) STRICT;

DROP VIEW v_activation_blocker;
ALTER TABLE local_task RENAME TO local_task_v0;
DROP INDEX local_task_state_ix;

CREATE TABLE local_task (
    id            TEXT    NOT NULL PRIMARY KEY CHECK (length(id) = 36),   -- Nephos job id when Nephos sent it
    kind          TEXT    NOT NULL CHECK (kind IN ('snapshot_create', 'snapshot_delete', 'snapshot_rollback', 'backup', 'restore', 'backup_delete', 'move_out', 'move_in', 'image_pull', 'image_import', 'db_copy', 'upgrade', 'destination_probe', 'system_backup')),
    resource_id   TEXT,
    state         TEXT    NOT NULL CHECK (state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    progress_pct  REAL    CHECK (progress_pct IS NULL OR progress_pct BETWEEN 0 AND 100),
    order_seq     INTEGER NOT NULL,
    started_at    INTEGER,
    finished_at   INTEGER,
    error         TEXT,
    reported_at   INTEGER,
    record_version INTEGER CHECK (record_version > 0),
    input          TEXT CHECK (json_valid(input) AND json_type(input) = 'object'),
    checkpoint     TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(checkpoint) AND json_type(checkpoint) = 'object'),
    step           TEXT,
    result         TEXT CHECK (json_valid(result) AND json_type(result) = 'object'),
    status_seq     INTEGER UNIQUE CHECK (status_seq > 0),
    CHECK (state <> 'failed' OR error IS NOT NULL),
    CHECK ((record_version IS NULL) = (input IS NULL)),
    CHECK (state NOT IN ('queued', 'running') OR
        (record_version IS NOT NULL AND finished_at IS NULL AND result IS NULL AND status_seq IS NULL AND reported_at IS NULL)),
    CHECK (record_version IS NULL OR state IN ('queued', 'running') OR
        (finished_at IS NOT NULL AND result IS NOT NULL AND status_seq IS NOT NULL))
) STRICT;
CREATE INDEX local_task_state_ix ON local_task (state);

-- Old active tasks never recorded execution inputs. Keep their identity and
-- report a terminal recovery error instead of guessing what to run.
INSERT INTO local_task (id, kind, resource_id, state, progress_pct, order_seq,
                        started_at, finished_at, error, reported_at)
SELECT id, kind, resource_id,
       CASE WHEN state IN ('queued', 'running') THEN 'failed' ELSE state END,
       progress_pct, order_seq, started_at,
       CASE WHEN state IN ('queued', 'running')
            THEN coalesce(finished_at, unixepoch() * 1000) ELSE finished_at END,
       CASE WHEN state IN ('queued', 'running')
            THEN 'RECOVERY_INPUTS_MISSING: task predates durable execution inputs' ELSE error END,
       CASE WHEN state IN ('queued', 'running') THEN NULL ELSE reported_at END
FROM local_task_v0;
DROP TABLE local_task_v0;

CREATE TRIGGER local_task_require_input BEFORE INSERT ON local_task
WHEN NEW.record_version IS NULL OR EXISTS (SELECT 1 FROM local_task WHERE id = NEW.id) OR NOT EXISTS (
    SELECT 1 FROM order_receipt WHERE order_seq = NEW.order_seq AND rpc = 'run_task')
BEGIN SELECT RAISE(ABORT, 'new tasks require versioned inputs and a RunTask receipt'); END;

CREATE TRIGGER local_task_inputs_immutable BEFORE UPDATE ON local_task
WHEN NEW.id <> OLD.id OR NEW.kind <> OLD.kind OR NEW.resource_id IS NOT OLD.resource_id OR
     NEW.order_seq <> OLD.order_seq OR NEW.record_version IS NOT OLD.record_version OR
     NEW.input IS NOT OLD.input
BEGIN SELECT RAISE(ABORT, 'task identity and inputs are immutable'); END;

CREATE TRIGGER local_task_no_requeue BEFORE UPDATE OF state ON local_task
WHEN OLD.state = 'running' AND NEW.state = 'queued'
BEGIN SELECT RAISE(ABORT, 'running task must resume in place'); END;

CREATE TRIGGER local_task_terminal_immutable BEFORE UPDATE ON local_task
WHEN OLD.state IN ('succeeded', 'failed', 'cancelled') AND
     (NEW.state <> OLD.state OR NEW.progress_pct IS NOT OLD.progress_pct OR
      NEW.started_at IS NOT OLD.started_at OR NEW.finished_at IS NOT OLD.finished_at OR
      NEW.error IS NOT OLD.error OR NEW.checkpoint <> OLD.checkpoint OR
      NEW.step IS NOT OLD.step OR NEW.result IS NOT OLD.result OR
      (OLD.status_seq IS NOT NULL AND NEW.status_seq IS NOT OLD.status_seq) OR
      (OLD.reported_at IS NOT NULL AND NEW.reported_at IS NOT OLD.reported_at))
BEGIN SELECT RAISE(ABORT, 'terminal task outcome is immutable'); END;

-- StatusService assigns stream sequence numbers by advancing this durable cursor.
CREATE TABLE node_status_cursor (
    id        INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    last_seq  INTEGER NOT NULL CHECK (last_seq >= 0)
) STRICT;
INSERT INTO node_status_cursor VALUES (1, 0);

CREATE TRIGGER node_status_cursor_no_regression BEFORE UPDATE OF last_seq ON node_status_cursor
WHEN NEW.last_seq < OLD.last_seq
BEGIN SELECT RAISE(ABORT, 'status cursor cannot regress'); END;

-- D-113. Also inspect live runtime and storage under the activation fence.
CREATE VIEW v_activation_blocker(kind, resource_id) AS
SELECT 'workload', workload_id FROM spec_workload
UNION ALL SELECT 'network', vpc_id FROM spec_vpc
UNION ALL SELECT 'volume', volume_id FROM volume_lv
UNION ALL SELECT 'snapshot', coalesce(snapshot_id, pool_id || '/' || lv_name) FROM snapshot_lv
UNION ALL SELECT 'image', image_id FROM image_origin
UNION ALL SELECT 'cache', image_id FROM image_cache
UNION ALL SELECT 'task', id FROM local_task WHERE state IN ('queued','running');

PRAGMA user_version = 1;
