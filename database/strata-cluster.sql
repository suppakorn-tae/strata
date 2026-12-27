-- =====================================================================
-- Strata cluster store — SQLite schema
-- File: /var/lib/strata/raft.db, on every control node (Raft voter or learner).
-- Source of truth: strata-nephos-design.tex (decisions through D-115)
--
-- What it holds
--   * openraft's log store: the vote, the log and its compaction point (D-98).
--   * Strata's own state machine (owner 'strata'): cluster settings, members
--     and roles, revoked certificates (D-54, D-56..D-60, D-87, H-27).
--   * Snapshot and applied-index bookkeeping for both owners (D-61).
--
-- The log is shared: every entry carries its owner. Strata applies 'strata'
-- and 'membership' entries here; 'nephos' entries are SQLite changesets that
-- Strata applies to that node's copy of nephos.db, so every control node keeps
-- one only in managed mode, even when Nephos runs elsewhere (D-55, D-61).
--
-- Not stored on purpose: the leader lease and who holds the virtual IP right
-- now (memory only, so a restart can never resurrect an old lease, D-38), and
-- how long a voter has been silent (the leader's own timer for D-59).
--
-- Conventions are the same as schema.sql: STRICT, UUIDv7 text ids, INTEGER
-- Unix milliseconds in UTC (D-111), values supplied by the writer.
-- =====================================================================

PRAGMA foreign_keys = ON;

-- ---------------------------------------------------------------------
-- 1. openraft log store
-- ---------------------------------------------------------------------

-- The node's last vote (openraft save_vote). One row.
CREATE TABLE raft_vote (
    id             INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    term           INTEGER NOT NULL CHECK (term >= 0),
    voted_for      TEXT    CHECK (voted_for IS NULL OR length(voted_for) = 36),  -- member id
    committed      INTEGER NOT NULL DEFAULT 0 CHECK (committed IN (0, 1)),
    commit_index   INTEGER NOT NULL DEFAULT 0 CHECK (commit_index >= 0),
    commit_term    INTEGER NOT NULL DEFAULT 0 CHECK (commit_term >= 0)
) STRICT;

-- The replicated log. owner tags each entry (D-61).
CREATE TABLE raft_log (
    log_index  INTEGER NOT NULL PRIMARY KEY CHECK (log_index >= 1),
    term       INTEGER NOT NULL CHECK (term >= 0),
    owner      TEXT    NOT NULL CHECK (owner IN ('strata', 'nephos', 'membership', 'blank')),
    payload    BLOB    NOT NULL                -- strata command, nephos changeset, or membership config
) STRICT;

-- Everything up to here has been compacted away after snapshots (D-61).
CREATE TABLE raft_purged (
    id           INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    last_index   INTEGER NOT NULL CHECK (last_index >= 0),
    last_term    INTEGER NOT NULL CHECK (last_term >= 0)
) STRICT;

-- Each owner supplies a file for the published snapshot (D-61). Compaction
-- requires a complete bundle at one log index, with Strata alone in standalone mode.
CREATE TABLE raft_snapshot (
    owner        TEXT    NOT NULL PRIMARY KEY CHECK (owner IN ('strata', 'nephos')),
    last_index   INTEGER NOT NULL CHECK (last_index >= 0),
    last_term    INTEGER NOT NULL CHECK (last_term >= 0),
    path         TEXT    NOT NULL,             -- file beside raft.db
    size_bytes   INTEGER NOT NULL CHECK (size_bytes >= 0),
    sha256       TEXT    NOT NULL CHECK (length(sha256) = 64),
    taken_at     INTEGER NOT NULL
) STRICT;

-- Last entry applied to Strata's state machine. The Nephos side keeps its own
-- applied index inside nephos.db (store_applied), in the same transaction.
CREATE TABLE sm_applied (
    id                 INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    last_index         INTEGER NOT NULL CHECK (last_index >= 0),
    last_term          INTEGER NOT NULL CHECK (last_term >= 0),
    membership_index   INTEGER NOT NULL CHECK (membership_index >= 0)  -- entry of the current membership
) STRICT;

-- ---------------------------------------------------------------------
-- 2. Strata's state machine (owner 'strata')
-- ---------------------------------------------------------------------

-- Durable request and result for standalone-to-Nephos activation (D-113).
CREATE TABLE activation_attempt (
    id             TEXT    NOT NULL PRIMARY KEY CHECK (length(id) = 36),
    prepare_index  INTEGER NOT NULL UNIQUE CHECK (prepare_index > 0),
    finished_index INTEGER UNIQUE CHECK (finished_index > prepare_index),
    outcome        TEXT    CHECK (outcome IN ('aborted', 'enabled')),
    blockers       TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(blockers) AND json_type(blockers) = 'array'),
    -- All NULL selects the management VIP. Strata validates IPv4 and routing before prepare.
    nephos_vip_address TEXT,
    nephos_vip_prefix_len INTEGER,
    nephos_vlan_id INTEGER CHECK (
        (nephos_vip_address IS NULL AND nephos_vip_prefix_len IS NULL AND nephos_vlan_id IS NULL)
        OR (nephos_vip_address IS NOT NULL AND length(trim(nephos_vip_address)) > 0
            AND nephos_vip_prefix_len IS NOT NULL AND nephos_vip_prefix_len BETWEEN 1 AND 32
            AND nephos_vlan_id IS NOT NULL AND nephos_vlan_id BETWEEN 1 AND 4094)
    ),
    CHECK ((finished_index IS NULL) = (outcome IS NULL)),
    CHECK (outcome IS 'aborted' OR json_array_length(blockers) = 0)
) STRICT;

-- Cluster-wide settings Strata needs while Nephos is down. One row.
CREATE TABLE cluster (
    id                   INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    activation_id        TEXT REFERENCES activation_attempt (id) ON DELETE RESTRICT,
    management_mode      TEXT NOT NULL DEFAULT 'standalone' CHECK (management_mode IN ('standalone','preparing','nephos')),
    cluster_id           TEXT    NOT NULL CHECK (length(cluster_id) = 36),
    name                 TEXT    NOT NULL,
    vip_address          TEXT    NOT NULL,                                 -- the cluster's address (D-12)
    vip_prefix_len       INTEGER NOT NULL CHECK (vip_prefix_len BETWEEN 1 AND 32),
    voter_target         INTEGER NOT NULL DEFAULT 3 CHECK (voter_target >= 1),          -- D-56
    promotion_wait_ms    INTEGER NOT NULL DEFAULT 300000 CHECK (promotion_wait_ms > 0),  -- 5 min (D-59)
    lease_ms             INTEGER NOT NULL DEFAULT 4000 CHECK (lease_ms > 0),             -- L (D-38, D-87)
    election_timeout_ms  INTEGER NOT NULL DEFAULT 6000 CHECK (election_timeout_ms > 0),  -- E
    drift_margin_ms      INTEGER NOT NULL DEFAULT 500 CHECK (drift_margin_ms >= 0),
    underlay_mtu         INTEGER NOT NULL DEFAULT 1500 CHECK (underlay_mtu IN (1500, 9000)), -- D-41, D-45
    updated_at           INTEGER NOT NULL,
    CHECK ((management_mode='standalone') = (activation_id IS NULL)),
    CHECK (lease_ms + drift_margin_ms < election_timeout_ms)               -- D-104
) STRICT;

-- The leader verifies the live inventory under a write barrier before commit.
CREATE TRIGGER cluster_start_standalone BEFORE INSERT ON cluster
WHEN NEW.management_mode <> 'standalone'
BEGIN SELECT RAISE(ABORT, 'bootstrap in standalone mode'); END;

CREATE TRIGGER cluster_mode_transition BEFORE UPDATE OF management_mode ON cluster
WHEN NEW.management_mode <> OLD.management_mode AND
     NOT ((OLD.management_mode='standalone' AND NEW.management_mode='preparing')
       OR (OLD.management_mode='preparing' AND NEW.management_mode IN ('standalone','nephos')))
BEGIN SELECT RAISE(ABORT, 'invalid management transition'); END;

CREATE TRIGGER cluster_activation_transition BEFORE UPDATE OF management_mode, activation_id ON cluster
WHEN (NEW.management_mode <> OLD.management_mode OR NEW.activation_id IS NOT OLD.activation_id) AND NOT (
     (OLD.management_mode='standalone' AND NEW.management_mode='preparing'
       AND EXISTS (SELECT 1 FROM activation_attempt WHERE id=NEW.activation_id AND outcome IS NULL))
  OR (OLD.management_mode='preparing' AND NEW.management_mode='standalone'
       AND EXISTS (SELECT 1 FROM activation_attempt WHERE id=OLD.activation_id AND outcome='aborted'))
  OR (OLD.management_mode='preparing' AND NEW.management_mode='nephos'
       AND NEW.activation_id=OLD.activation_id
       AND EXISTS (SELECT 1 FROM activation_attempt WHERE id=OLD.activation_id AND outcome='enabled'))
)
BEGIN SELECT RAISE(ABORT, 'activation transition requires the matching recorded attempt and outcome'); END;

CREATE TRIGGER activation_distinct_vip BEFORE INSERT ON activation_attempt
WHEN NEW.nephos_vip_address = (SELECT vip_address FROM cluster WHERE id=1)
BEGIN SELECT RAISE(ABORT, 'dedicated Nephos VIP must differ from the Strata VIP'); END;

CREATE TRIGGER activation_attempt_immutable BEFORE UPDATE ON activation_attempt
WHEN OLD.outcome IS NOT NULL OR OLD.id <> NEW.id OR OLD.prepare_index <> NEW.prepare_index
  OR OLD.nephos_vip_address IS NOT NEW.nephos_vip_address
  OR OLD.nephos_vip_prefix_len IS NOT NEW.nephos_vip_prefix_len
  OR OLD.nephos_vlan_id IS NOT NEW.nephos_vlan_id
BEGIN SELECT RAISE(ABORT, 'activation result and request identity are immutable'); END;

-- Every node in the cluster (D-54). The id is the same as Nephos's node.id
-- and the node's own node_identity.node_id.
CREATE TABLE member (
    node_id        TEXT    NOT NULL PRIMARY KEY CHECK (length(node_id) = 36),
    name           TEXT    NOT NULL UNIQUE CHECK (length(name) BETWEEN 1 AND 63),
    address        TEXT    NOT NULL UNIQUE,                 -- management IP; gRPC + mTLS (D-80)
    grpc_port      INTEGER NOT NULL DEFAULT 7443 CHECK (grpc_port BETWEEN 1 AND 65535),
    role           TEXT    NOT NULL CHECK (role IN ('voter', 'learner', 'compute')),
    preferred      INTEGER NOT NULL DEFAULT 0 CHECK (preferred IN (0, 1)),   -- D-57, D-60
    leader_rank    INTEGER NOT NULL DEFAULT 100 CHECK (leader_rank >= 0),    -- lower = higher rank (D-58)
    joined_at      INTEGER NOT NULL,
    removed_at     INTEGER,                                 -- removed by admin (H-27)
    CHECK (removed_at IS NULL OR role = 'compute')
) STRICT;
CREATE INDEX member_role_ix ON member (role) WHERE removed_at IS NULL;

-- One-time join tokens (H-26). Hash only.
CREATE TABLE join_token (
    id               TEXT    NOT NULL PRIMARY KEY CHECK (length(id) = 36),
    token_hash       TEXT    NOT NULL UNIQUE CHECK (length(token_hash) = 64),
    created_by       TEXT    NOT NULL, -- issuer label: local root or optional controller
    created_at       INTEGER NOT NULL,
    expires_at       INTEGER NOT NULL CHECK (expires_at > created_at),
    node_name TEXT,
    disk_device TEXT NOT NULL, -- Empty string for interactive discovery.
    additional_disk_devices TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(additional_disk_devices) AND json_type(additional_disk_devices) = 'array'),
    used_at          INTEGER,
    used_by_node_id  TEXT    REFERENCES member (node_id) ON DELETE RESTRICT,
    CHECK ((used_at IS NULL) = (used_by_node_id IS NULL))
) STRICT;

-- Strata owns its cluster CA. Only control nodes hold the sealing key.
CREATE TABLE ca_certificate (
    id          TEXT    NOT NULL PRIMARY KEY CHECK (length(id) = 36),
    cert_pem    TEXT    NOT NULL CHECK (cert_pem LIKE '-----BEGIN CERTIFICATE-----%'),
    sealed_key  BLOB    NOT NULL CHECK (length(sealed_key) > 0),
    nonce       BLOB    NOT NULL CHECK (length(nonce) = 12),
    key_version INTEGER NOT NULL CHECK (key_version >= 1),
    not_before  INTEGER NOT NULL,
    not_after   INTEGER NOT NULL CHECK (not_after > not_before)   -- 10 years (H-27)
) STRICT;

-- Node certificates: 2 months, renewed automatically, revoked on removal (H-27).
CREATE TABLE node_certificate (
    serial      TEXT    NOT NULL PRIMARY KEY,
    node_id     TEXT    NOT NULL REFERENCES member (node_id) ON DELETE RESTRICT,
    ca_id       TEXT    NOT NULL REFERENCES ca_certificate (id) ON DELETE RESTRICT,
    issued_at   INTEGER NOT NULL,
    not_after   INTEGER NOT NULL CHECK (not_after > issued_at),
    revoked_at  INTEGER
) STRICT;
CREATE INDEX node_certificate_node_ix ON node_certificate (node_id);
CREATE INDEX node_certificate_ca_ix ON node_certificate (ca_id);

-- Certificates Strata refuses (H-27). Strata, as the CA, writes a 'strata'
-- entry when it revokes one; every control node enforces the list.
CREATE TABLE revoked_certificate (
    serial      TEXT    NOT NULL PRIMARY KEY,
    node_id     TEXT    NOT NULL REFERENCES member (node_id) ON DELETE RESTRICT,
    revoked_at  INTEGER NOT NULL,
    not_after   INTEGER NOT NULL            -- the row can be dropped once the certificate expires
) STRICT;
CREATE INDEX revoked_certificate_node_ix ON revoked_certificate (node_id);

-- A join or promotion cannot add a voter when the target is already met.
-- The target can temporarily be below the existing count during a resize.
CREATE TRIGGER member_voter_cap_insert BEFORE INSERT ON member
WHEN NEW.role = 'voter'
 AND (SELECT count(*) FROM member WHERE role = 'voter' AND removed_at IS NULL) >= (SELECT voter_target FROM cluster)
BEGIN SELECT RAISE(ABORT, 'voter count would exceed the cluster''s voter target'); END;

CREATE TRIGGER member_voter_cap BEFORE UPDATE OF role ON member
WHEN NEW.role = 'voter' AND OLD.role <> 'voter'
 AND (SELECT count(*) FROM member WHERE role = 'voter' AND removed_at IS NULL) >= (SELECT voter_target FROM cluster)
BEGIN SELECT RAISE(ABORT, 'voter count would exceed the cluster''s voter target'); END;

-- Raft's rule (D-56): with v voters the cluster needs a majority q and can lose f.
CREATE VIEW v_quorum AS
SELECT count(*) AS voters,
       count(*) / 2 + 1 AS majority,
       (count(*) - 1) / 2 AS can_lose
FROM member WHERE role = 'voter' AND removed_at IS NULL;

-- Seed rows: written by the first node at bootstrap.
INSERT INTO raft_vote (id, term) VALUES (1, 0);
INSERT INTO raft_purged (id, last_index, last_term) VALUES (1, 0, 0);
INSERT INTO sm_applied (id, last_index, last_term, membership_index) VALUES (1, 0, 0, 0);
