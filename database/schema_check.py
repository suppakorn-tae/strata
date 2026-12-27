"""Exercise the strata SQLite stores in memory."""
import sqlite3
import sys
from contextlib import closing
from tempfile import TemporaryDirectory
from pathlib import Path

HERE = Path(__file__).parent
def check_restore(source):
    """Restore a populated snapshot after closing the backup file."""
    with TemporaryDirectory() as directory:
        backup = Path(directory) / "snapshot.db"
        with closing(sqlite3.connect(backup)) as disk:
            source.backup(disk)
        with closing(sqlite3.connect(backup)) as disk, closing(sqlite3.connect(":memory:")) as restored:
            disk.backup(restored)
            restored.execute("PRAGMA foreign_keys = ON")
            assert restored.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
            assert restored.execute("PRAGMA foreign_key_check").fetchall() == []
            assert list(restored.iterdump()) == list(source.iterdump())


def U(n):  # deterministic UUID-shaped ids for the sample rows
    return f"00000000-0000-7000-9000-{n:012d}"

T = 1_797_638_400_000  # 19 Dec 2026, ms
ok = bad = 0

def good(sql, *args):
    global ok
    db.execute(sql, args)
    ok += 1

def refused(label, sql, *args):
    global bad
    try:
        db.execute(sql, args)
    except sqlite3.DatabaseError:
        bad += 1
        return
    raise SystemExit(f"NOT REFUSED: {label}")

# ---------------------------------------------------------------- Strata cluster store (raft.db)
db = sqlite3.connect(":memory:", isolation_level=None)
db.execute("PRAGMA foreign_keys = ON")
db.executescript((HERE / "strata-cluster.sql").read_text())
refused("lease + drift not below the election timeout (D-104)",
        "INSERT INTO cluster (id, cluster_id, name, vip_address, vip_prefix_len, lease_ms, election_timeout_ms, drift_margin_ms, updated_at) VALUES (1,?,?,?,?,?,?,?,?)",
        U(200), "home", "10.0.0.5", 24, 5600, 6000, 500, T)
good("INSERT INTO cluster (id, cluster_id, name, vip_address, vip_prefix_len, updated_at) VALUES (1,?,?,?,?,?)", U(200), "home", "10.0.0.5", 24, T)
for i, (n, role) in enumerate((("forge-1", "voter"), ("forge-2", "voter"), ("atlas", "voter"), ("boreas", "compute"))):
    good("INSERT INTO member (node_id, name, address, role, joined_at) VALUES (?,?,?,?,?)", U(20 + i), n, f"10.0.0.{20 + i}", role, T)
refused("a join as a fourth voter over the target of 3",
        "INSERT INTO member (node_id, name, address, role, joined_at) VALUES (?,?,?,?,?)",
        U(24), "hestia", "10.0.0.24", "voter", T)
refused("a fourth voter over the target of 3", "UPDATE member SET role = 'voter' WHERE node_id = ?", U(23))
good("UPDATE member SET role = 'learner' WHERE node_id = ?", U(23))
assert db.execute("SELECT voters, majority, can_lose FROM v_quorum").fetchone() == (3, 2, 1)
good("INSERT INTO raft_log VALUES (?,?,?,?)", 1, 1, "membership", b"{}")
good("INSERT INTO raft_log VALUES (?,?,?,?)", 2, 1, "nephos", b"changeset")
refused("entry without a known owner", "INSERT INTO raft_log VALUES (?,?,?,?)", 3, 1, "other", b"x")
assert db.execute("SELECT management_mode FROM cluster").fetchone() == ("standalone",)
good("INSERT INTO ca_certificate VALUES (?,?,?,?,?,?,?)", U(130), "-----BEGIN CERTIFICATE-----x", bytes(48), bytes(12), 1, T, T+10)
refused("CA without a sealed key", "INSERT INTO ca_certificate VALUES (?,?,?,?,?,?,?)", U(131), "-----BEGIN CERTIFICATE-----y", None, bytes(12), 1, T, T+10)
good("INSERT INTO join_token(id, token_hash, created_by, created_at, expires_at, disk_device) VALUES (?,?,?,?,?,?)", U(132), "c"*64, "root", T, T+10, "/dev/test")
good("UPDATE join_token SET additional_disk_devices=? WHERE id=?", '["/dev/disk/by-id/second"]', U(132))
refused("non-list join devices", "UPDATE join_token SET additional_disk_devices=? WHERE id=?", '{}', U(132))
good("INSERT INTO join_token(id, token_hash, created_by, created_at, expires_at, disk_device) VALUES (?,?,?,?,?,?)", U(133), "d"*64, "root", T, T+10, "")
assert db.execute("SELECT additional_disk_devices FROM join_token WHERE id=?", (U(133),)).fetchone() == ("[]",)
good("UPDATE join_token SET used_at=?, used_by_node_id=? WHERE used_at IS NULL", T+1, U(23))
assert db.execute("UPDATE join_token SET used_at=? WHERE used_at IS NULL", (T+2,)).rowcount == 0
good("INSERT INTO node_certificate VALUES (?,?,?,?,?,NULL)", "0a1b", U(23), U(130), T, T+10)
refused("skip preparation", "UPDATE cluster SET management_mode='nephos', activation_id=?", U(133))
refused("prepare without durable attempt", "UPDATE cluster SET management_mode='preparing', activation_id=?", U(133))
good("INSERT INTO activation_attempt (id, prepare_index) VALUES (?,?)", U(133), 3)
assert db.execute("SELECT nephos_vip_address, nephos_vip_prefix_len, nephos_vlan_id FROM activation_attempt").fetchone() == (None, None, None)
good("UPDATE cluster SET management_mode='preparing', activation_id=?", U(133))
refused("release before committed outcome", "UPDATE cluster SET management_mode='standalone', activation_id=NULL")
refused("enable before committed outcome", "UPDATE cluster SET management_mode='nephos'")
db.execute("SAVEPOINT interrupted_activation")
good("UPDATE activation_attempt SET finished_index=4, outcome='enabled' WHERE id=?", U(133))
db.execute("ROLLBACK TO interrupted_activation")
db.execute("RELEASE interrupted_activation")
assert db.execute("SELECT outcome FROM activation_attempt WHERE id=?", (U(133),)).fetchone() == (None,)
refused("interrupted outcome cannot release the fence", "UPDATE cluster SET management_mode='nephos'")
db.execute("BEGIN")
good("UPDATE activation_attempt SET finished_index=4, outcome='aborted', blockers='[]' WHERE id=?", U(133))
good("UPDATE cluster SET management_mode='standalone', activation_id=NULL")
db.execute("COMMIT")
refused("reuse a terminal request", "UPDATE cluster SET management_mode='preparing', activation_id=?", U(133))
refused("rewrite a terminal outcome", "UPDATE activation_attempt SET outcome='enabled' WHERE id=?", U(133))
segmented = """INSERT INTO activation_attempt
    (id, prepare_index, nephos_vip_address, nephos_vip_prefix_len, nephos_vlan_id)
    VALUES (?, ?, ?, ?, ?)"""
for address, prefix, vlan in [(None, 24, 20), ("", 24, 20), ("10.0.0.5", 24, 20),
                              ("10.0.1.5", None, 20), ("10.0.1.5", 33, 20),
                              ("10.0.1.5", 24, None), ("10.0.1.5", 24, 0), ("10.0.1.5", 24, 4095)]:
    refused("invalid dedicated address", segmented, U(134), 5, address, prefix, vlan)
good(segmented, U(134), 5, "10.0.1.5", 24, 20)
refused("change VLAN during preparation", "UPDATE activation_attempt SET nephos_vlan_id=30 WHERE id=?", U(134))
good("UPDATE cluster SET management_mode='preparing', activation_id=?", U(134))
refused("finish at preparation index", "UPDATE activation_attempt SET finished_index=prepare_index, outcome='enabled' WHERE id=?", U(134))
db.execute("BEGIN")
good("UPDATE activation_attempt SET finished_index=6, outcome='enabled' WHERE id=?", U(134))
good("UPDATE cluster SET management_mode='nephos'")
db.execute("COMMIT")
assert db.execute("""SELECT vip_address, nephos_vip_address, nephos_vip_prefix_len, nephos_vlan_id
    FROM cluster JOIN activation_attempt ON activation_attempt.id=cluster.activation_id
    WHERE management_mode='nephos' AND outcome='enabled'""").fetchone() == ("10.0.0.5", "10.0.1.5", 24, 20)
refused("controller outage cannot reset mode", "UPDATE cluster SET management_mode='standalone', activation_id=NULL")
good("INSERT INTO revoked_certificate VALUES (?,?,?,?)", "0a1b", U(23), T, T + 1)
refused("removed member that still votes", "UPDATE member SET removed_at = ? WHERE node_id = ?", T, U(20))
check_restore(db)
assert db.execute("PRAGMA foreign_key_check").fetchall() == []
cluster_tables = db.execute("SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'").fetchone()[0]

# ---------------------------------------------------------------- Strata node store (node.db)
db = sqlite3.connect(":memory:", isolation_level=None)
db.execute("PRAGMA foreign_keys = ON")
db.executescript((HERE / "strata-node.sql").read_text())
good("INSERT INTO spec_node VALUES (1, 1, ?, ?)", '{"backupFolder":"/nas"}', T)
good("UPDATE spec_node SET generation=2, config=?, updated_at=?", '{"backupFolder":"/backup"}', T+1)
refused("second node config", "INSERT INTO spec_node VALUES (2, 3, '{}', ?)", T)
refused("older config", "UPDATE spec_node SET generation=1")
refused("reused generation", "UPDATE spec_node SET config='{}'")
refused("non-object config", "UPDATE spec_node SET generation=3, config='[]'")
refused("invalid config", "UPDATE spec_node SET generation=3, config='oops'")
good("INSERT INTO node_identity VALUES (1,?,?,?,?,?,?,?,?,'standalone',0,?,NULL)", U(20), "forge-1", U(200), "a" * 64, "0a1a", T + 5_184_000_000, "1.0.0", None, T)
assert db.execute("SELECT * FROM v_activation_blocker").fetchall() == []
db.execute("SAVEPOINT managed_test")
good("UPDATE node_identity SET management_mode='preparing', mode_index=9, activation_id=?", U(134))
refused("stale abort cannot release a node", "UPDATE node_identity SET management_mode='standalone', mode_index=8, activation_id=NULL")
refused("same-index conflicting result", "UPDATE node_identity SET management_mode='standalone', activation_id=NULL")
good("UPDATE node_identity SET management_mode='nephos', mode_index=10")
refused("replayed preparation cannot replace managed mode", "UPDATE node_identity SET management_mode='preparing', mode_index=9")
refused("managed node cannot return to standalone", "UPDATE node_identity SET management_mode='standalone', mode_index=11, activation_id=NULL")
good("INSERT INTO order_log (received_at,source,resource_type,resource_id,action,payload_sha256) VALUES (?,?,?,?,?,?)", T, "stratactl", "workload", U(70), "stop", "d"*64)
db.execute("ROLLBACK TO managed_test")
db.execute("RELEASE managed_test")
good("INSERT INTO order_log (received_at, source, resource_type, resource_id, action, generation, payload_sha256) VALUES (?,?,?,?,?,?,?)",
     T, "stratactl", "workload", U(70), "apply", 1, "b" * 64)
good("INSERT INTO spec_workload VALUES (?,?,?,?,?,?,?,?,?)", U(70), "vm", '{"resources":{"millivcpu":250,"max_millivcpu":500}}', "running", 1, 1, "stratactl", None, T)
for kind in ("microvm", "container", "vm"):
    good("UPDATE spec_workload SET kind = ? WHERE workload_id = ?", kind, U(70))
for kind in ("orb", "spark", "cube", "unknown"):
    refused("invalid Strata workload kind", "UPDATE spec_workload SET kind = ? WHERE workload_id = ?", kind, U(70))
for invalid in ('{}', '{"resources":{"vcpu":1,"millivcpu":1,"max_millivcpu":2}}',
                '{"resources":{"millivcpu":0,"max_millivcpu":1}}', '{"resources":{"millivcpu":1.5,"max_millivcpu":2}}',
                '{"resources":{"millivcpu":2,"max_millivcpu":1}}', '{"resources":{"millivcpu":1}}'):
    refused("invalid CPU spec", "UPDATE spec_workload SET spec = ? WHERE workload_id = ?", invalid, U(70))
refused("spec that is not JSON", "INSERT INTO spec_workload VALUES (?,?,?,?,?,?,?,?,?)", U(71), "vm", "millivcpu=250", "running", 1, 1, "stratactl", None, T)
assert db.execute("SELECT action FROM v_reconcile_todo WHERE workload_id = ?", (U(70),)).fetchone()[0] == "create"
good("INSERT INTO runtime_unit VALUES (?,?,?,?,?,?,?)", U(70), f"strata-vm-{U(70)}.service", f"/strata.slice/{U(70)}", "/run/strata/a.sock", "/run/strata/a.serial", 4242, T)
refused("workload outside strata.slice (D-63)", "INSERT INTO runtime_unit VALUES (?,?,?,?,?,?,?)", U(70), "x.service", "/system.slice/x", None, None, None, None)
good("INSERT INTO workload_observed VALUES (?,?,?,?,?,?)", U(70), "running", 1, None, T, None)
assert db.execute("SELECT count(*) FROM v_reconcile_todo").fetchone()[0] == 0
good("INSERT INTO thin_pool VALUES (?,?,?,?,?,?,?,?,?)", U(30), "strata", "vmpool", 1 << 40, 1 << 38, 3.5, 80, 90, T)
good("INSERT INTO image_origin VALUES (?,?,?,?,?)", U(40), "/images/base.raw", 1<<31, "a"*64, T)
good("INSERT INTO image_cache VALUES (?,?,?,?,?,?)", U(40), U(30), "img-debian-13", 1 << 31, T, "a"*64)
good("INSERT INTO image_cache VALUES (?,?,?,?,?,?)", U(41), U(30), "img-old", 1 << 31, T, "b"*64)
good("INSERT INTO volume_lv VALUES (?,?,?,?,?,?,?)", U(73), U(70), U(30), "vol-web-1-root", 40 << 30, U(40), T)
assert db.execute("SELECT image_id FROM v_unused_images").fetchall() == [(U(41),)]
refused("drop an image a disk still uses", "DELETE FROM image_cache WHERE image_id = ?", U(40))
good("INSERT INTO snapshot_lv VALUES (?,?,?,?,?)", "snap-1", U(30), U(73), None, T)
assert {r[0] for r in db.execute("SELECT kind FROM v_activation_blocker")} == {"workload","image","cache","volume","snapshot"}
refused("failed task without an error", "INSERT INTO local_task (id, kind, state, order_seq) VALUES (?,?,?,?)", U(100), "backup", "failed", 1)
for metric in ("load_1m", "load_5m", "load_15m"):
    insert_load = "INSERT INTO metric_buffer (target_kind, target_id, metric, ts, value) VALUES (?,?,?,?,?)"
    good(insert_load, "node", U(20), metric, T, 3.21)
    refused("load is node-only", insert_load, "workload", U(70), metric, T, 3.21)
good("INSERT INTO metric_buffer (target_kind, target_id, metric, ts, value) VALUES (?,?,?,?,?)", "workload", U(70), "cpu", T, 0.4)
good("UPDATE spec_workload SET deleted_at = ? WHERE workload_id = ?", T, U(70))
assert db.execute("SELECT action FROM v_reconcile_todo WHERE workload_id = ?", (U(70),)).fetchone()[0] == "destroy"
check_restore(db)
assert db.execute("PRAGMA foreign_key_check").fetchall() == []
assert db.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
node_tables = db.execute("SELECT count(*) FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'").fetchone()[0]

print(f"{ok} good statements accepted, {bad} bad statements refused, foreign_key_check, integrity_check and restore clean")
