-- =====================================================================
-- Strata node store — SQLite schema
-- File: /var/lib/strata/node.db, on every node.
-- Source of truth: strata-nephos-design.tex (decisions through D-115)
--
-- What it holds
--   * The local spec: what this node should run, as the newest orders left
--     it, so it keeps running and recovers without Nephos (H-1, H-7, H-10, H-40).
--   * Runtime facts only this node knows: systemd units and cgroups, logical
--     volumes, cached images, thin pools, PCI devices, running tasks (D-14,
--     D-51, D-63, D-70, H-36, H-47).
--   * Status and metrics waiting to be reported to Nephos (H-25, H-41).
--
-- stratactl reads status and sends orders over the local socket, with
-- source 'stratactl'; it has no tables of its own (H-40, D-64).
--
-- Kept outside the database: the node's private key and certificate
-- (/etc/strata/pki), the cluster secret on control nodes
-- (/etc/strata/cluster.key), and local settings such as the VM disk device
-- (/etc/strata/strata.toml, D-51).
--
-- Ids are the ones Nephos uses (workload, volume, vpc, image, snapshot), so
-- a row here and its Nephos row share a key across the two stores.
-- Conventions as in schema.sql: STRICT, INTEGER Unix ms in UTC (D-111).
-- =====================================================================

PRAGMA foreign_keys = ON;
PRAGMA user_version = 1;

-- Who this node is. One row, written at join (H-26).
CREATE TABLE node_identity (
    id                INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    node_id           TEXT    NOT NULL CHECK (length(node_id) = 36),
    name              TEXT    NOT NULL,
    cluster_id        TEXT    NOT NULL CHECK (length(cluster_id) = 36),
    ca_sha256         TEXT    NOT NULL CHECK (length(ca_sha256) = 64),    -- pins the cluster CA
    cert_serial       TEXT    NOT NULL,
    cert_not_after    INTEGER NOT NULL,                                   -- renewed every 2 months (H-27)
    strata_version    TEXT    NOT NULL,
    previous_version  TEXT,                                               -- rollback target (H-8, H-39)
    management_mode   TEXT NOT NULL DEFAULT 'standalone' CHECK (management_mode IN ('standalone','preparing','nephos')),
    mode_index        INTEGER NOT NULL DEFAULT 0 CHECK (mode_index >= 0),
    joined_at         INTEGER NOT NULL,
    activation_id     TEXT CHECK (length(activation_id) = 36),
    CHECK ((management_mode='standalone') = (activation_id IS NULL))
) STRICT;

CREATE TRIGGER node_identity_mode_index BEFORE UPDATE OF management_mode, mode_index, activation_id ON node_identity
WHEN NEW.mode_index < OLD.mode_index OR
     (OLD.management_mode='nephos' AND
      (NEW.management_mode<>'nephos' OR NEW.activation_id IS NOT OLD.activation_id)) OR
     (NEW.mode_index = OLD.mode_index AND
      (NEW.management_mode <> OLD.management_mode OR NEW.activation_id IS NOT OLD.activation_id))
BEGIN SELECT RAISE(ABORT, 'stale or conflicting management outcome'); END;

-- Every order received, newest last (H-40). Kept for a bounded time for
-- stratactl and debugging; the spec rows below hold the result.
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

-- Desired state of each workload on this node (H-10). The newest order wins,
-- whoever sent it (H-40). A delete is final, also after a reconnect (H-11).
CREATE TABLE spec_workload (
    workload_id    TEXT    NOT NULL PRIMARY KEY CHECK (length(workload_id) = 36),
    kind           TEXT    NOT NULL CHECK (kind IN ('vm', 'microvm', 'container')),
    -- Store normalized integer millicores for every kind, including standalone VMs.
    spec           TEXT    NOT NULL CHECK (
        json_valid(spec)
        AND json_type(spec, '$.resources.vcpu') IS NULL
        AND json_type(spec, '$.resources.max_vcpu') IS NULL
        AND json_type(spec, '$.resources.millivcpu') IS 'integer'
        AND json_extract(spec, '$.resources.millivcpu') BETWEEN 1 AND 4294967295
        AND json_type(spec, '$.resources.max_millivcpu') IS 'integer'
        AND json_extract(spec, '$.resources.max_millivcpu') BETWEEN json_extract(spec, '$.resources.millivcpu') AND 4294967295
    ),
    desired_power  TEXT    NOT NULL CHECK (desired_power IN ('running', 'stopped')),
    generation     INTEGER NOT NULL CHECK (generation >= 0),
    order_seq      INTEGER NOT NULL,                            -- the order that set this row
    order_source   TEXT    NOT NULL CHECK (order_source IN ('nephos', 'stratactl')),
    deleted_at     INTEGER,                                     -- tombstone until destroyed
    updated_at     INTEGER NOT NULL
) STRICT;

-- Latest NodeConfig, written with its order before acknowledging Nephos.
-- Keep credentials sealed. Local workload commands never replace this row.
CREATE TABLE spec_node (
    singleton   INTEGER NOT NULL PRIMARY KEY CHECK (singleton = 1),
    generation  INTEGER NOT NULL CHECK (generation >= 0),
    config      TEXT NOT NULL CHECK (json_valid(config) AND json_type(config) = 'object'),
    updated_at  INTEGER NOT NULL
) STRICT;

CREATE TRIGGER spec_node_newer BEFORE UPDATE ON spec_node
WHEN NEW.generation <= OLD.generation
BEGIN
    SELECT RAISE(ABORT, 'node configuration must advance the generation');
END;

-- VPC config, present only while this node hosts one of the VPC's workloads
-- (H-24): gateway, DHCP, DNS names, FDB and neighbor entries, security group
-- sets, virtual IPs, peering routes, NAT (D-40, D-43, H-14, H-43, H-50).
CREATE TABLE spec_vpc (
    vpc_id      TEXT    NOT NULL PRIMARY KEY CHECK (length(vpc_id) = 36),
    vni         INTEGER NOT NULL UNIQUE CHECK (vni BETWEEN 1 AND 16777215),
    config      TEXT    NOT NULL CHECK (json_valid(config)),
    generation  INTEGER NOT NULL CHECK (generation >= 0),
    order_seq   INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
) STRICT;

-- How each workload runs here: its own systemd unit under strata.slice and its
-- cgroup named by the workload id (D-14, D-63); sockets for the hypervisor API
-- and the serial console (H-38).
CREATE TABLE runtime_unit (
    workload_id    TEXT    NOT NULL PRIMARY KEY REFERENCES spec_workload (workload_id) ON DELETE RESTRICT,
    unit_name      TEXT    NOT NULL UNIQUE CHECK (unit_name LIKE '%.service' OR unit_name LIKE '%.scope'),
    cgroup_path    TEXT    NOT NULL UNIQUE CHECK (cgroup_path LIKE '/strata.slice/%'),
    api_socket     TEXT,                                        -- Cloud Hypervisor or Podman (D-22)
    serial_socket  TEXT,                                        -- 16550A routed to a Unix socket (H-38)
    pid            INTEGER CHECK (pid IS NULL OR pid > 0),
    started_at     INTEGER
) STRICT;

-- What the reconcile loop sees, and whether Nephos has been told (H-25, H-40).
CREATE TABLE workload_observed (
    workload_id          TEXT    NOT NULL PRIMARY KEY REFERENCES spec_workload (workload_id) ON DELETE CASCADE,
    state                TEXT    NOT NULL CHECK (state IN ('creating', 'running', 'stopped', 'failed', 'deleting')),
    observed_generation  INTEGER NOT NULL CHECK (observed_generation >= 0),
    message              TEXT,
    changed_at           INTEGER NOT NULL,
    reported_at          INTEGER                                -- NULL = not yet reported to Nephos
) STRICT;
CREATE INDEX workload_observed_unreported_ix ON workload_observed (changed_at) WHERE reported_at IS NULL;

-- Thin pools on this node, watched by Strata (H-36, D-51).
CREATE TABLE thin_pool (
    pool_id       TEXT    NOT NULL PRIMARY KEY CHECK (length(pool_id) = 36),  -- Nephos storage_pool.id
    vg_name       TEXT    NOT NULL,
    lv_name       TEXT    NOT NULL,
    size_bytes    INTEGER NOT NULL CHECK (size_bytes > 0),
    used_bytes    INTEGER NOT NULL CHECK (used_bytes >= 0),
    meta_used_pct REAL    NOT NULL CHECK (meta_used_pct BETWEEN 0 AND 100),
    warn_pct      INTEGER NOT NULL DEFAULT 80 CHECK (warn_pct BETWEEN 1 AND 100),   -- pushed by Nephos
    block_pct     INTEGER NOT NULL DEFAULT 90 CHECK (block_pct BETWEEN 1 AND 100),
    sampled_at    INTEGER NOT NULL,
    UNIQUE (vg_name, lv_name),
    CHECK (warn_pct < block_pct)
) STRICT;

-- Owned originals survive eviction of disposable thin-volume caches.
CREATE TABLE image_origin (
    image_id TEXT NOT NULL PRIMARY KEY CHECK (length(image_id)=36),
    path TEXT NOT NULL UNIQUE,
    size_bytes INTEGER NOT NULL CHECK (size_bytes > 0),
    sha256 TEXT NOT NULL CHECK (length(sha256)=64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    imported_at INTEGER NOT NULL
) STRICT;

-- Base images cached on this node (H-33). Dropped once no volume here uses
-- one (D-70); the view below finds them.
CREATE TABLE image_cache (
    image_id      TEXT    NOT NULL PRIMARY KEY CHECK (length(image_id) = 36),
    pool_id       TEXT    NOT NULL REFERENCES thin_pool (pool_id) ON DELETE RESTRICT,
    lv_name       TEXT    NOT NULL,
    size_bytes    INTEGER NOT NULL CHECK (size_bytes > 0),
    pulled_at     INTEGER NOT NULL,
    sha256        TEXT NOT NULL CHECK (length(sha256)=64 AND sha256 NOT GLOB '*[^0-9a-f]*'),
    UNIQUE (pool_id, lv_name)
) STRICT;

-- Each Nephos volume as a thin volume here: a thin snapshot of a cached image
-- (linked clone, H-31, D-51) or a full copy (D-69).
CREATE TABLE volume_lv (
    volume_id     TEXT    NOT NULL PRIMARY KEY CHECK (length(volume_id) = 36),
    workload_id   TEXT    REFERENCES spec_workload (workload_id) ON DELETE SET NULL,
    pool_id       TEXT    NOT NULL REFERENCES thin_pool (pool_id) ON DELETE RESTRICT,
    lv_name       TEXT    NOT NULL,
    size_bytes    INTEGER NOT NULL CHECK (size_bytes > 0),
    base_image_id TEXT    REFERENCES image_cache (image_id) ON DELETE RESTRICT,  -- NULL = full clone or blank
    created_at    INTEGER NOT NULL,
    UNIQUE (pool_id, lv_name)
) STRICT;
CREATE INDEX volume_lv_workload_ix ON volume_lv (workload_id);
CREATE INDEX volume_lv_image_ix ON volume_lv (base_image_id);

-- User snapshots (H-22), and the short-lived snapshot a backup reads (D-93).
CREATE TABLE snapshot_lv (
    lv_name      TEXT    NOT NULL,
    pool_id      TEXT    NOT NULL REFERENCES thin_pool (pool_id) ON DELETE RESTRICT,
    volume_id    TEXT    NOT NULL REFERENCES volume_lv (volume_id) ON DELETE CASCADE,
    snapshot_id  TEXT    UNIQUE CHECK (snapshot_id IS NULL OR length(snapshot_id) = 36),  -- Nephos snapshot.id; NULL = backup's own
    created_at   INTEGER NOT NULL,
    PRIMARY KEY (pool_id, lv_name)
) STRICT;
CREATE INDEX snapshot_lv_volume_ix ON snapshot_lv (volume_id);

-- PCI devices found on this node (H-47).
CREATE TABLE local_device (
    pci_address           TEXT    NOT NULL PRIMARY KEY,
    vendor_id             TEXT    NOT NULL CHECK (length(vendor_id) = 4),
    device_id             TEXT    NOT NULL CHECK (length(device_id) = 4),
    iommu_group           INTEGER,
    driver                TEXT,                                 -- vfio-pci when handed out
    attached_workload_id  TEXT    UNIQUE REFERENCES spec_workload (workload_id) ON DELETE SET NULL
) STRICT;

-- Long-running work this node does for an order: backups and restores
-- (D-93), cold moves out and in (D-71), image pulls (H-32), copies of
-- Nephos's database (D-92), Strata upgrades (H-39). The order receipt and
-- normalized inputs are committed before the queued reply.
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

-- Samples read from cgroup v2 and /proc/loadavg about every 10 s (H-41, D-14), kept until
-- Nephos acknowledges them; bounded, oldest dropped first.
CREATE TABLE metric_buffer (
    seq          INTEGER PRIMARY KEY AUTOINCREMENT,
    target_kind  TEXT    NOT NULL CHECK (target_kind IN ('node', 'workload')),
    target_id    TEXT    NOT NULL,
    metric       TEXT    NOT NULL CHECK (metric IN ('cpu', 'memory', 'disk', 'cpu_steal', 'disk_read_bytes', 'disk_write_bytes', 'disk_read_ops', 'disk_write_ops', 'net_rx_bytes', 'net_tx_bytes', 'uptime', 'load_1m', 'load_5m', 'load_15m')),
    ts           INTEGER NOT NULL,
    value        REAL    NOT NULL,
    CHECK (metric NOT IN ('load_1m', 'load_5m', 'load_15m') OR target_kind = 'node')
) STRICT;

-- A cached image no volume on this node uses any more can go (D-70).
CREATE VIEW v_unused_images AS
SELECT ic.image_id FROM image_cache ic
WHERE NOT EXISTS (SELECT 1 FROM volume_lv v WHERE v.base_image_id = ic.image_id);

-- Workloads the reconcile loop still has to act on.
CREATE VIEW v_reconcile_todo AS
SELECT s.workload_id,
       CASE WHEN s.deleted_at IS NOT NULL THEN 'destroy'
            WHEN o.workload_id IS NULL THEN 'create'
            WHEN o.observed_generation < s.generation THEN 'update'
            WHEN s.desired_power = 'running' AND o.state IN ('stopped', 'failed') THEN 'start'
            WHEN s.desired_power = 'stopped' AND o.state = 'running' THEN 'stop'
       END AS action
FROM spec_workload s LEFT JOIN workload_observed o ON o.workload_id = s.workload_id
WHERE s.deleted_at IS NOT NULL OR o.workload_id IS NULL OR o.observed_generation < s.generation
   OR (s.desired_power = 'running' AND o.state IN ('stopped', 'failed'))
   OR (s.desired_power = 'stopped' AND o.state = 'running');

-- D-113. Also inspect live runtime and storage under the activation fence.
CREATE VIEW v_activation_blocker(kind, resource_id) AS
SELECT 'workload', workload_id FROM spec_workload
UNION ALL SELECT 'network', vpc_id FROM spec_vpc
UNION ALL SELECT 'volume', volume_id FROM volume_lv
UNION ALL SELECT 'snapshot', coalesce(snapshot_id, pool_id || '/' || lv_name) FROM snapshot_lv
UNION ALL SELECT 'image', image_id FROM image_origin
UNION ALL SELECT 'cache', image_id FROM image_cache
UNION ALL SELECT 'task', id FROM local_task WHERE state IN ('queued','running');
