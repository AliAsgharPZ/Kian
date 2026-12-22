import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { CapabilityRegistry, KianError } from "@kian/core";
import {
  DATA_CAPABILITIES,
  openDatabase,
  registerDataCapabilities,
  type Database,
} from "../src/index.ts";

function codeOf(fn: () => unknown): string {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError, String(err));
    return err.code;
  }
  assert.fail("expected throw");
}

function mem(poolSize = 2): Database {
  return openDatabase({ path: ":memory:", poolSize });
}

test("data 1. CRUD and all value types round-trip", () => {
  const db = mem();
  db.execute(
    "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, score REAL, data BLOB, note TEXT)",
  );
  const ins = db.execute("INSERT INTO t (name, score, data, note) VALUES (?, ?, ?, ?)", [
    "héllo 🌍",
    1.5,
    new Uint8Array([0, 1, 255]),
    null,
  ]);
  assert.equal(ins.changes, 1);
  assert.equal(ins.lastInsertRowid, 1);
  const row = db.queryOne("SELECT * FROM t WHERE id = ?", [1]);
  assert.deepEqual({ ...row }, {
    id: 1,
    name: "héllo 🌍",
    score: 1.5,
    data: new Uint8Array([0, 1, 255]),
    note: null,
  });
  assert.equal(Object.getPrototypeOf(row), null);
  assert.equal(db.queryOne("SELECT * FROM t WHERE id = ?", [99]), null);
  const upd = db.execute("UPDATE t SET score = ? WHERE id = ?", [2, 1]);
  assert.equal(upd.changes, 1);
  assert.equal(db.queryOne("SELECT score FROM t")?.score, 2);
  assert.equal(db.execute("SELECT * FROM t").changes, 0);
  db.close();
});

test("data 2. big integers keep precision, safe ones read as number", () => {
  const db = mem();
  const row = db.queryOne("SELECT 9007199254740993 AS big, 42 AS small, -9007199254740993 AS neg");
  assert.equal(row?.big, 9007199254740993n);
  assert.equal(row?.small, 42);
  assert.equal(row?.neg, -9007199254740993n);
  assert.equal(db.queryOne("SELECT ? AS v", [9223372036854775807n])?.v, 9223372036854775807n);
  assert.equal(codeOf(() => db.query("SELECT ?", [9223372036854775808n])), "data.invalid");
  db.close();
});

test("data 3. option validation order and bounds", () => {
  assert.equal(codeOf(() => openDatabase({ path: "" })), "data.invalid");
  assert.equal(codeOf(() => openDatabase({ path: "a\0b" })), "data.invalid");
  assert.equal(codeOf(() => openDatabase({ path: ":memory:", poolSize: 0 })), "data.invalid");
  assert.equal(codeOf(() => openDatabase({ path: ":memory:", poolSize: 65 })), "data.invalid");
  assert.equal(codeOf(() => openDatabase({ path: ":memory:", poolSize: 1.5 })), "data.invalid");
  assert.equal(
    codeOf(() => openDatabase({ path: ":memory:", busyTimeoutMs: -1 })),
    "data.invalid",
  );
  assert.equal(
    codeOf(() => openDatabase({ path: "/nonexistent-dir-xyz/db.sqlite" })),
    "data.open_failed",
  );
});

test("data 4. statement shape: empty, multi, tx-control, named/numbered params", () => {
  const db = mem();
  assert.equal(codeOf(() => db.query("")), "data.invalid");
  assert.equal(codeOf(() => db.query("  -- only a comment\n")), "data.invalid");
  assert.equal(codeOf(() => db.query("SELECT 1; SELECT 2")), "data.invalid");
  assert.equal(db.query("SELECT 1 AS one; -- trailing\n")[0]?.one, 1);
  assert.equal(db.query("SELECT ';' AS s")[0]?.s, ";");
  for (const sql of ["BEGIN", "commit", "ROLLBACK", "SAVEPOINT x", "RELEASE x", "END"]) {
    assert.equal(codeOf(() => db.execute(sql)), "data.invalid", sql);
  }
  assert.equal(codeOf(() => db.query("SELECT @x", [1])), "data.invalid");
  assert.equal(codeOf(() => db.query("SELECT :x", [1])), "data.invalid");
  assert.equal(codeOf(() => db.query("SELECT ?1", [1])), "data.invalid");
  db.close();
});

test("data 5. param count mismatch and bad param types", () => {
  const db = mem();
  let err: KianError | undefined;
  try {
    db.query("SELECT ?, ?", [1]);
  } catch (e) {
    err = e as KianError;
  }
  assert.equal(err?.code, "data.invalid");
  assert.deepEqual(err?.details, { expected: "2", actual: "1" });
  assert.equal(codeOf(() => db.query("SELECT ?", [1, 2])), "data.invalid");
  assert.equal(codeOf(() => db.query("SELECT ?", [Number.NaN])), "data.invalid");
  assert.equal(codeOf(() => db.query("SELECT ?", [Infinity])), "data.invalid");
  assert.equal(
    codeOf(() => db.query("SELECT ?", [true as never])),
    "data.invalid",
  );
  assert.equal(
    codeOf(() => db.query("SELECT ?", [undefined as never])),
    "data.invalid",
  );
  db.close();
});

test("data 6. constraint and query errors are structured", () => {
  const db = mem();
  db.execute("CREATE TABLE u (id INTEGER PRIMARY KEY, email TEXT UNIQUE)");
  db.execute("INSERT INTO u VALUES (1, 'a@x')");
  let err: KianError | undefined;
  try {
    db.execute("INSERT INTO u VALUES (2, 'a@x')");
  } catch (e) {
    err = e as KianError;
  }
  assert.equal(err?.code, "data.constraint");
  assert.match(err?.message ?? "", /UNIQUE constraint failed/);
  assert.ok(Number(err?.details.sqliteCode) > 0);
  assert.equal(codeOf(() => db.query("SELECT * FROM missing")), "data.query_failed");
  assert.equal(codeOf(() => db.query("SELEC oops")), "data.query_failed");
  db.close();
});

test("data 7. transaction commit, rollback, return value", () => {
  const db = mem();
  db.execute("CREATE TABLE t (v INTEGER)");
  const out = db.transaction((tx) => {
    tx.execute("INSERT INTO t VALUES (?)", [1]);
    return "done";
  });
  assert.equal(out, "done");
  assert.equal(db.queryOne("SELECT count(*) AS c FROM t")?.c, 1);
  assert.throws(
    () =>
      db.transaction((tx) => {
        tx.execute("INSERT INTO t VALUES (?)", [2]);
        throw new Error("boom");
      }),
    /boom/,
  );
  assert.equal(db.queryOne("SELECT count(*) AS c FROM t")?.c, 1);
  db.close();
});

test("data 8. nested transaction is a savepoint", () => {
  const db = mem();
  db.execute("CREATE TABLE t (v INTEGER)");
  db.transaction((tx) => {
    tx.execute("INSERT INTO t VALUES (1)");
    assert.throws(() =>
      tx.transaction((inner) => {
        inner.execute("INSERT INTO t VALUES (2)");
        throw new Error("inner boom");
      }),
    );
    tx.execute("INSERT INTO t VALUES (3)");
  });
  assert.deepEqual(
    db.query("SELECT v FROM t ORDER BY v").map((r) => r.v),
    [1, 3],
  );
  db.close();
});

test("data 9. async transaction fn rolls back and is data.invalid", () => {
  const db = mem();
  db.execute("CREATE TABLE t (v INTEGER)");
  assert.equal(
    codeOf(() =>
      db.transaction(async (tx) => {
        tx.execute("INSERT INTO t VALUES (1)");
      }),
    ),
    "data.invalid",
  );
  assert.equal(db.queryOne("SELECT count(*) AS c FROM t")?.c, 0);
  db.close();
});

test("data 10. pool exhaustion and :memory: shared across pool", () => {
  const db = mem(1);
  db.execute("CREATE TABLE t (v INTEGER)");
  assert.equal(
    codeOf(() =>
      db.transaction(() => {
        db.transaction(() => undefined);
      }),
    ),
    "data.pool_exhausted",
  );
  db.close();

  const shared = mem(3);
  shared.execute("CREATE TABLE s (v INTEGER)");
  shared.transaction((tx) => tx.execute("INSERT INTO s VALUES (7)"));
  assert.equal(shared.queryOne("SELECT v FROM s")?.v, 7);
  shared.close();
});

test("data 11. file database persists, WAL, foreign keys on", () => {
  const dir = mkdtempSync(join(tmpdir(), "kian-data-"));
  const path = join(dir, "app.db");
  try {
    const db = openDatabase({ path, poolSize: 2 });
    assert.equal(db.queryOne("PRAGMA journal_mode")?.journal_mode, "wal");
    assert.equal(db.queryOne("PRAGMA foreign_keys")?.foreign_keys, 1);
    db.execute("CREATE TABLE parent (id INTEGER PRIMARY KEY)");
    db.execute(
      "CREATE TABLE child (id INTEGER PRIMARY KEY, pid INTEGER REFERENCES parent(id))",
    );
    assert.equal(
      codeOf(() => db.execute("INSERT INTO child VALUES (1, 404)")),
      "data.constraint",
    );
    db.execute("INSERT INTO parent VALUES (1)");
    db.close();
    const reopened = openDatabase({ path, poolSize: 1 });
    assert.equal(reopened.queryOne("SELECT count(*) AS c FROM parent")?.c, 1);
    reopened.close();
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("data 12. close idempotent, use after close, close inside transaction", () => {
  const db = mem();
  db.execute("CREATE TABLE t (v INTEGER)");
  assert.equal(
    codeOf(() =>
      db.transaction(() => {
        db.close();
      }),
    ),
    "data.invalid",
  );
  assert.equal(db.closed, false);
  db.close();
  db.close();
  assert.equal(db.closed, true);
  assert.equal(codeOf(() => db.query("SELECT 1")), "data.closed");
  assert.equal(codeOf(() => db.execute("SELECT 1")), "data.closed");
  assert.equal(codeOf(() => db.transaction(() => 1)), "data.closed");
});

test("data 13. CREATE TRIGGER is one statement; duplicate columns last wins", () => {
  const db = mem();
  db.execute("CREATE TABLE t (v INTEGER)");
  db.execute("CREATE TABLE log (v INTEGER)");
  db.execute(
    "CREATE TRIGGER trg AFTER INSERT ON t BEGIN INSERT INTO log VALUES (NEW.v); INSERT INTO log VALUES (NEW.v + 100); END",
  );
  db.execute("INSERT INTO t VALUES (5)");
  assert.deepEqual(
    db.query("SELECT v FROM log ORDER BY v").map((r) => r.v),
    [5, 105],
  );
  assert.equal(db.queryOne("SELECT 1 AS x, 2 AS x")?.x, 2);
  db.close();
});

test("data 14. capabilities register once", () => {
  const registry = new CapabilityRegistry();
  registerDataCapabilities(registry);
  for (const name of DATA_CAPABILITIES) assert.equal(registry.has(name), true);
  assert.equal(codeOf(() => registerDataCapabilities(registry)), "capability.duplicate");
});
