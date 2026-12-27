"""Node schema upgrade and durable outcomes against real SQLite files."""
import sqlite3
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import TestCase


DATABASE = Path(__file__).resolve().parents[1] / "database"
SCHEMA = (DATABASE / "strata-node.sql").read_text()
LEGACY = (DATABASE / "fixtures/node-v0.sql").read_text()
MIGRATION = (DATABASE / "migrations/001_node_orders_and_tasks.sql").read_text()
ORDER_ID = "00000000-0000-7000-9000-000000000001"
TASK_ID = "00000000-0000-7000-9000-000000000002"
TERM = (1 << 63).to_bytes(8, "big")
DIGEST = "a" * 64


def connect(path):
    db = sqlite3.connect(path)
    db.execute("PRAGMA foreign_keys = ON")
    return db


def audit(db, action, digest=DIGEST):
    return db.execute(
        "INSERT INTO order_log (received_at, source, resource_type, resource_id, action, payload_sha256) "
        "VALUES (1000, 'nephos', 'workload', ?, ?, ?)", (TASK_ID, action, digest)
    ).lastrowid


def receipt(db, seq, rpc, reply, term=TERM, digest=DIGEST):
    db.execute("INSERT INTO order_receipt VALUES (?, 'nephos', ?, ?, ?, ?, 1, ?, 604801000)",
               (seq, ORDER_ID, rpc, term, digest, reply))


class NodeMigrationTests(TestCase):
    def test_upgrade_preserves_terminal_work_and_log_high_water_mark(self):
        with closing(connect(":memory:")) as db:
            db.executescript(SCHEMA + LEGACY)
            seq = audit(db, "apply")
            discarded_seq = audit(db, "restart")
            db.execute("DELETE FROM order_log WHERE seq=?", (discarded_seq,))
            db.execute("INSERT INTO local_task (id,kind,state,order_seq) VALUES (?,'restore','running',?)",
                       (TASK_ID, seq))
            db.execute(
                "INSERT INTO local_task (id,kind,state,order_seq,finished_at,reported_at) "
                "VALUES (?,'backup','succeeded',?,1000,2000)", (ORDER_ID, seq)
            )
            db.commit()
            db.executescript("BEGIN IMMEDIATE;\n" + MIGRATION + "\nCOMMIT;")
            self.assertEqual(db.execute("PRAGMA user_version").fetchone(), (1,))
            self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])
            self.assertEqual(db.execute("SELECT seq FROM order_log").fetchall(), [(seq,)])
            self.assertGreater(audit(db, "cancel_task"), discarded_seq)
            rows = db.execute("SELECT id,state,error,finished_at,reported_at FROM local_task ORDER BY id").fetchall()
            self.assertEqual(rows[0], (ORDER_ID, "succeeded", None, 1000, 2000))
            self.assertEqual(rows[1][0:2], (TASK_ID, "failed"))
            self.assertTrue(rows[1][2].startswith("RECOVERY_INPUTS_MISSING"))
            self.assertGreater(rows[1][3], 0)
            self.assertIsNone(rows[1][4])
            self.assertEqual(db.execute("SELECT * FROM v_activation_blocker").fetchall(), [])

            with closing(connect(":memory:")) as fresh:
                fresh.executescript(SCHEMA)
                objects = "SELECT name,sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name"
                self.assertEqual(db.execute(objects).fetchall(), fresh.execute(objects).fetchall())

    def test_mixed_receipt_and_restart_survive_reopen_and_log_pruning(self):
        reply = b'{"results":[{"outcome":"accepted"},{"outcome":"rejected","reason_code":"POOL_FULL"}]}'
        with TemporaryDirectory() as directory:
            path = Path(directory) / "node.db"
            with closing(connect(path)) as db:
                db.executescript(SCHEMA)
                with self.assertRaises(RuntimeError):
                    with db:
                        db.execute("UPDATE order_fence SET highest_term=?", (TERM,))
                        seq = audit(db, "apply")
                        receipt(db, seq, "apply", reply)
                        raise RuntimeError("interrupted before commit")
                self.assertEqual(db.execute("SELECT count(*) FROM order_receipt").fetchone(), (0,))
                with db:
                    db.execute("UPDATE order_fence SET highest_term=?", (TERM,))
                    seq = audit(db, "apply")
                    receipt(db, seq, "apply", reply)
                    db.execute("INSERT INTO order_restart (order_seq,change_index,workload_id,state) VALUES (?,0,?,'pending')",
                               (seq, TASK_ID))
            with closing(connect(path)) as db:
                self.assertEqual(db.execute("SELECT payload_sha256,reply FROM order_receipt WHERE order_id=?",
                                            (ORDER_ID,)).fetchone(), (DIGEST, reply))
                self.assertEqual(db.execute("SELECT count(*) FROM order_restart").fetchone(), (1,))
                with self.assertRaises(sqlite3.IntegrityError):
                    changed = "b" * 64
                    receipt(db, audit(db, "apply", changed), "apply", reply, digest=changed)
                with self.assertRaises(sqlite3.IntegrityError):
                    receipt(db, audit(db, "apply"), "apply", reply, term=b"\0" * 8)
                with self.assertRaises(sqlite3.IntegrityError):
                    db.execute("UPDATE order_fence SET highest_term=zeroblob(8)")
                db.execute("DELETE FROM order_log WHERE seq=?", (seq,))
                db.execute("UPDATE order_receipt SET reply=NULL WHERE replay_until<=604801000")
                self.assertEqual(db.execute("SELECT payload_sha256,reply FROM order_receipt").fetchone(),
                                 (DIGEST, None))
                with self.assertRaises(sqlite3.IntegrityError):
                    receipt(db, audit(db, "apply"), "apply", reply)

    def test_cancel_and_completion_have_one_terminal_result(self):
        for winner, loser in (("cancelled", "succeeded"), ("succeeded", "cancelled")):
            with self.subTest(winner=winner), TemporaryDirectory() as directory:
                path = Path(directory) / "node.db"
                with closing(connect(path)) as db:
                    db.executescript(SCHEMA)
                    with db:
                        db.execute("UPDATE order_fence SET highest_term=?", (TERM,))
                        seq = audit(db, "run_task")
                        receipt(db, seq, "run_task", b"queued")
                        db.execute(
                            "INSERT INTO local_task (id,kind,state,order_seq,record_version,input) "
                            "VALUES (?,'restore','queued',?,1,?)",
                            (TASK_ID, seq, '{"target":"saved-workload","destination_revision":3}')
                        )
                        if winner == "succeeded":
                            db.execute("UPDATE local_task SET state='running' WHERE id=?", (TASK_ID,))
                with closing(connect(path)) as db, closing(connect(path)) as competing:
                    with db:
                        db.execute("UPDATE node_status_cursor SET last_seq=2")
                        self.assertEqual(db.execute(
                            "UPDATE local_task SET state=?,finished_at=2000,result=?,status_seq=2 "
                            "WHERE id=? AND state IN ('queued','running')",
                            (winner, '{"manifest":"saved"}', TASK_ID)
                        ).rowcount, 1)
                    with competing:
                        self.assertEqual(competing.execute(
                            "UPDATE local_task SET state=? WHERE id=? AND state IN ('queued','running')",
                            (loser, TASK_ID)
                        ).rowcount, 0)
                        with self.assertRaises(sqlite3.IntegrityError):
                            competing.execute("UPDATE local_task SET state=?", (loser,))
                        with self.assertRaises(sqlite3.IntegrityError):
                            competing.execute("UPDATE local_task SET input='{}'")
                with closing(connect(path)) as db:
                    self.assertEqual(db.execute(
                        "SELECT state,input,status_seq,result,reported_at FROM local_task"
                    ).fetchone(), (winner, '{"target":"saved-workload","destination_revision":3}',
                                   2, '{"manifest":"saved"}', None))
                    self.assertEqual(db.execute("SELECT * FROM v_activation_blocker").fetchall(), [])
                    stale_ack = db.execute("UPDATE local_task SET reported_at=3000 WHERE status_seq<=1")
                    self.assertEqual(stale_ack.rowcount, 0)
                    with db:
                        self.assertEqual(db.execute(
                            "UPDATE local_task SET reported_at=3000 WHERE status_seq<=2"
                        ).rowcount, 1)


class ClusterVipMigrationTests(TestCase):
    def test_existing_activations_keep_the_shared_vip(self):
        migration = (DATABASE / "migrations/001_cluster_nephos_vip.sql").read_text()
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "raft.db"
            with closing(connect(path)) as db:
                db.executescript("""
                    CREATE TABLE cluster (id INTEGER PRIMARY KEY, vip_address TEXT NOT NULL) STRICT;
                    INSERT INTO cluster VALUES (1, '192.168.10.100');
                    CREATE TABLE activation_attempt (
                        id TEXT PRIMARY KEY, prepare_index INTEGER UNIQUE NOT NULL,
                        finished_index INTEGER, outcome TEXT, blockers TEXT NOT NULL DEFAULT '[]'
                    ) STRICT;
                    CREATE TRIGGER activation_attempt_immutable BEFORE UPDATE ON activation_attempt
                    WHEN OLD.outcome IS NOT NULL OR OLD.id <> NEW.id OR OLD.prepare_index <> NEW.prepare_index
                    BEGIN SELECT RAISE(ABORT, 'immutable'); END;
                    INSERT INTO activation_attempt VALUES ('done', 1, 2, 'enabled', '[]');
                    INSERT INTO activation_attempt VALUES ('pending', 3, NULL, NULL, '[]');
                """)
                db.executescript("BEGIN IMMEDIATE;\n" + migration + "\nCOMMIT;")
            with closing(connect(path)) as db:
                rows = db.execute("""SELECT id, outcome, nephos_vip_address, nephos_vip_prefix_len,
                                     nephos_vlan_id FROM activation_attempt ORDER BY prepare_index""")
                self.assertEqual(rows.fetchall(), [('done', 'enabled', None, None, None),
                                                   ('pending', None, None, None, None)])
                with self.assertRaises(sqlite3.IntegrityError):
                    db.execute("UPDATE activation_attempt SET outcome='aborted' WHERE id='done'")
                with self.assertRaises(sqlite3.IntegrityError):
                    db.execute("""UPDATE activation_attempt SET nephos_vip_address='192.168.20.100',
                                  nephos_vip_prefix_len=24, nephos_vlan_id=20 WHERE id='pending'""")
                db.execute("UPDATE activation_attempt SET outcome='aborted', finished_index=4 WHERE id='pending'")
                insert = """INSERT INTO activation_attempt
                            (id, prepare_index, nephos_vip_address, nephos_vip_prefix_len, nephos_vlan_id)
                            VALUES ('new', 5, ?, 24, ?)"""
                for address, vlan in [('192.168.10.100', 20), ('192.168.20.100', None)]:
                    with self.assertRaises(sqlite3.IntegrityError):
                        db.execute(insert, (address, vlan))
                db.execute(insert, ('192.168.20.100', 20))
                self.assertEqual(db.execute("PRAGMA integrity_check").fetchone(), ('ok',))
