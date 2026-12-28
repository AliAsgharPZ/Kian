import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { CapabilityRegistry, KianError, s } from "@kian/core";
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

// --- Slice 7 re-review vectors (FireFox parity review, group msg 421).
// The same vectors run in the Rust edition's tests/data.rs.

function errOf(fn: () => unknown): KianError {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError, String(err));
    return err;
  }
  assert.fail("expected throw");
}

test("data 15. integer parameters bind as INTEGER, not REAL", () => {
  const db = mem();
  const probe = (value: never) => db.queryOne("SELECT typeof(?) AS t, ? AS v", [value, value]);
  assert.deepEqual({ ...probe(2 as never) }, { t: "integer", v: 2 });
  const negZero = probe(-0 as never);
  assert.equal(negZero?.t, "integer");
  assert.equal(negZero?.v, 0);
  assert.deepEqual({ ...probe(9007199254740992 as never) }, {
    t: "integer",
    v: 9007199254740992n,
  });
  assert.deepEqual({ ...probe(1e21 as never) }, { t: "real", v: 1e21 });
  assert.deepEqual({ ...probe(2.5 as never) }, { t: "real", v: 2.5 });
  assert.deepEqual({ ...probe(-9223372036854775808 as never) }, {
    t: "integer",
    v: -9223372036854775808n,
  });
  db.close();
});

test("data 16. changes only for INSERT/UPDATE/DELETE, never stale", () => {
  const db = mem();
  db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, v INTEGER)");
  assert.equal(db.execute("INSERT INTO t (v) VALUES (1)").changes, 1);
  assert.equal(
    db.execute("WITH x AS (SELECT 2 AS v) INSERT INTO t (v) SELECT v FROM x RETURNING id")
      .changes,
    1,
  );
  assert.equal(
    db.execute("WITH x AS (SELECT 9 AS v) UPDATE t SET v = (SELECT v FROM x) RETURNING id")
      .changes,
    2,
  );
  assert.equal(db.execute("WITH x AS (SELECT 1 AS id) DELETE FROM t WHERE id IN (SELECT id FROM x) RETURNING id").changes, 1);
  const rowid = db.execute("INSERT INTO t (v) VALUES (3)").lastInsertRowid;
  for (const sql of [
    "PRAGMA foreign_keys = ON",
    "PRAGMA journal_mode = WAL",
    "EXPLAIN INSERT INTO t (v) VALUES (4)",
    "CREATE TABLE u (x INTEGER)",
    "SELECT * FROM t",
  ]) {
    const result = db.execute(sql);
    assert.equal(result.changes, 0, sql);
    assert.equal(result.lastInsertRowid, rowid, sql);
  }
  // REPLACE is not in the canonical changes set: changes = 0 (its
  // lastInsertRowid still moves, as SQLite reports it, in both editions).
  assert.equal(db.execute("REPLACE INTO t (id, v) VALUES (1, 5)").changes, 0);
  assert.equal(
    db.execute(
      "WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM cnt WHERE x < 3) " +
        "INSERT INTO t (v) SELECT x FROM cnt",
    ).changes,
    3,
  );
  assert.equal(db.execute("UPDATE t SET v = 0 WHERE id = 404").changes, 0);
  assert.equal(db.execute("DELETE FROM t WHERE id = 404").changes, 0);
  // Direct DML only: trigger and FK-cascade side effects do not count.
  db.execute("CREATE TABLE src (id INTEGER PRIMARY KEY)");
  db.execute("CREATE TABLE log (v INTEGER)");
  db.execute(
    "CREATE TRIGGER trg AFTER INSERT ON src BEGIN INSERT INTO log VALUES (1); INSERT INTO log VALUES (2); END",
  );
  assert.equal(db.execute("INSERT INTO src VALUES (1)").changes, 1);
  db.execute("CREATE TABLE parent (id INTEGER PRIMARY KEY)");
  db.execute(
    "CREATE TABLE child (id INTEGER PRIMARY KEY, pid INTEGER REFERENCES parent(id) ON DELETE CASCADE)",
  );
  db.execute("INSERT INTO parent VALUES (1)");
  db.execute("INSERT INTO child VALUES (1, 1)");
  db.execute("INSERT INTO child VALUES (2, 1)");
  assert.equal(db.execute("DELETE FROM parent WHERE id = 1").changes, 1);
  assert.equal(db.queryOne("SELECT count(*) AS c FROM child")?.c, 0);
  db.close();
});

test("data 17. LIFO pool: TEMP tables and PRAGMAs are connection-scoped", () => {
  const db = mem(2);
  db.execute("CREATE TEMP TABLE temp_t (v INTEGER)");
  db.execute("INSERT INTO temp_t VALUES (7)");
  assert.equal(db.queryOne("SELECT v FROM temp_t")?.v, 7);
  db.execute("PRAGMA foreign_keys = OFF");
  assert.equal(db.queryOne("PRAGMA foreign_keys")?.foreign_keys, 0);
  db.execute("PRAGMA foreign_keys = ON");
  assert.equal(db.queryOne("PRAGMA foreign_keys")?.foreign_keys, 1);
  db.close();
});

test("data 18. deferred FK commit failure rolls back, pool recovers", () => {
  const db = mem(2);
  db.execute("CREATE TABLE parent (id INTEGER PRIMARY KEY)");
  db.execute(
    "CREATE TABLE child (id INTEGER PRIMARY KEY, pid INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED)",
  );
  const err = errOf(() =>
    db.transaction((tx) => {
      tx.execute("INSERT INTO child VALUES (1, 404)");
    }),
  );
  assert.equal(err.code, "data.constraint");
  assert.equal(db.queryOne("SELECT count(*) AS c FROM child")?.c, 0);
  // The connection is clean again: the next transaction works.
  db.transaction((tx) => {
    tx.execute("INSERT INTO parent VALUES (404)");
    tx.execute("INSERT INTO child VALUES (1, 404)");
  });
  assert.equal(db.queryOne("SELECT count(*) AS c FROM child")?.c, 1);
  db.close();
});

test("data 19. validation faults win over prepare faults", () => {
  const db = mem();
  db.execute("CREATE TABLE t (v INTEGER)");
  let err = errOf(() => db.query("SELECT * FROM missing WHERE x = ?", []));
  assert.equal(err.code, "data.invalid");
  assert.deepEqual(err.details, { expected: "1", actual: "0" });
  err = errOf(() => db.query("SELECT * FROM missing WHERE x = @x", [1]));
  assert.equal(err.code, "data.invalid");
  assert.match(err.message, /Named parameters/);
  assert.deepEqual(err.details, { expected: "0", actual: "1" });
  err = errOf(() => db.execute("SELECT * FROM missing; SELECT 2"));
  assert.equal(err.code, "data.invalid");
  assert.equal(err.message, "Only one SQL statement is allowed.");
  err = errOf(() => db.query("SELECT * FROM missing WHERE x = ?", [Number.NaN]));
  assert.equal(err.code, "data.invalid");
  assert.equal(err.message, "Numeric parameter must be finite.");
  err = errOf(() => db.query("SELEC ? ?", [1]));
  assert.equal(err.code, "data.invalid");
  assert.deepEqual(err.details, { expected: "2", actual: "1" });
  assert.equal(codeOf(() => db.query("BEGIN1")), "data.query_failed");
  err = errOf(() => db.query("SELECT ?0", []));
  assert.equal(err.code, "data.invalid");
  assert.deepEqual(err.details, { expected: "0", actual: "0" });
  err = errOf(() => db.query("SELECT ?0", [1]));
  assert.deepEqual(err.details, { expected: "0", actual: "1" });
  err = errOf(() => db.execute("INSERT INTO t VALUES (1)\0garbage"));
  assert.equal(err.code, "data.invalid");
  assert.equal(err.message, "SQL must not contain NUL characters.");
  assert.equal(db.queryOne("SELECT count(*) AS c FROM t")?.c, 0);
  // First fault in scan order wins.
  err = errOf(() => db.query("SELECT 1; SELECT @x", [1]));
  assert.equal(err.message, "Only one SQL statement is allowed.");
  err = errOf(() => db.execute("BEGIN @x"));
  assert.match(err.message, /Transaction control \(BEGIN\)/);
  db.close();
});

test("data 20. trigger body: begin/end columns, CASE, second statement", () => {
  const db = mem();
  db.execute("CREATE TABLE src (x INTEGER)");
  db.execute('CREATE TABLE log ("end" INTEGER, "begin" INTEGER)');
  db.execute(
    "CREATE TRIGGER trg AFTER INSERT ON src BEGIN " +
      "INSERT INTO log(end, begin) VALUES (NEW.x, NEW.x + 1); " +
      "INSERT INTO log(end) VALUES (CASE WHEN NEW.x > 0 THEN 100 ELSE 200 END); " +
      "END",
  );
  db.execute("INSERT INTO src VALUES (5)");
  assert.deepEqual(
    db.query("SELECT end, begin FROM log ORDER BY rowid").map((r) => ({ ...r })),
    [
      { end: 5, begin: 6 },
      { end: 100, begin: null },
    ],
  );
  // WHEN clause with its own CASE ... END before the body BEGIN.
  db.execute(
    "CREATE TRIGGER trg_when AFTER INSERT ON src " +
      "WHEN CASE WHEN NEW.x > 10 THEN 1 ELSE 0 END " +
      "BEGIN INSERT INTO log(end) VALUES (999); END",
  );
  db.execute("INSERT INTO src VALUES (20)");
  assert.equal(db.queryOne("SELECT count(*) AS c FROM log WHERE end = 999")?.c, 1);
  // A second statement after the trigger's END is not silently ignored.
  const err = errOf(() =>
    db.execute(
      "CREATE TRIGGER trg2 AFTER INSERT ON src BEGIN INSERT INTO log(end) VALUES (1); END; SELECT 1",
    ),
  );
  assert.equal(err.code, "data.invalid");
  assert.equal(err.message, "Only one SQL statement is allowed.");
  db.close();
});

test("data 21. file: URI paths rejected; open_failed details", () => {
  const dir = mkdtempSync(join(tmpdir(), "kian-data-"));
  try {
    for (const path of ["file:x?mode=memory", "FILE:x", `file:${join(dir, "x.db")}?mode=ro`]) {
      const err = errOf(() => openDatabase({ path }));
      assert.equal(err.code, "data.invalid", path);
      assert.deepEqual(err.details, { key: "path" });
    }
    let err = errOf(() => openDatabase({ path: dir, poolSize: 2 }));
    assert.equal(err.code, "data.open_failed");
    assert.equal(err.details.path, dir);
    assert.ok(err.details.sqliteCode !== undefined);
    const corrupt = join(dir, "corrupt.db");
    writeFileSync(corrupt, "not a database at all".repeat(10));
    err = errOf(() => openDatabase({ path: corrupt, poolSize: 2 }));
    assert.equal(err.code, "data.open_failed");
    assert.equal(err.details.path, corrupt);
    assert.ok(err.details.sqliteCode !== undefined);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("data 22. transaction facade expires with the transaction", async () => {
  const db = mem(2);
  db.execute("CREATE TABLE t (v INTEGER)");
  let stored: { execute: (sql: string) => unknown } | undefined;
  db.transaction((tx) => {
    stored = tx;
    tx.execute("INSERT INTO t VALUES (1)");
  });
  assert.equal(codeOf(() => stored?.execute("INSERT INTO t VALUES (2)")), "data.invalid");
  assert.throws(
    () =>
      db.transaction((tx) => {
        stored = tx;
        throw new Error("boom");
      }),
    /boom/,
  );
  assert.equal(codeOf(() => stored?.execute("INSERT INTO t VALUES (2)")), "data.invalid");
  // Nested facade dies at the savepoint; the outer stays alive.
  db.transaction((tx) => {
    let inner: { execute: (sql: string) => unknown } | undefined;
    tx.transaction((nested) => {
      inner = nested;
      nested.execute("INSERT INTO t VALUES (3)");
    });
    assert.equal(codeOf(() => inner?.execute("INSERT INTO t VALUES (4)")), "data.invalid");
    tx.execute("INSERT INTO t VALUES (5)");
  });
  // Async continuation after rejection cannot write.
  let continuationCode = "";
  const err = errOf(() =>
    db.transaction((tx) =>
      Promise.resolve().then(() => {
        try {
          tx.execute("INSERT INTO t VALUES (6)");
        } catch (e) {
          continuationCode = (e as KianError).code;
        }
      }),
    ),
  );
  assert.equal(err.code, "data.invalid");
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(continuationCode, "data.invalid");
  // A thenable whose `then` getter throws rolls back and rethrows.
  const evil: Record<string, unknown> = {};
  Object.defineProperty(evil, "then", {
    get() {
      throw new Error("getter boom");
    },
  });
  assert.throws(
    () =>
      db.transaction((tx) => {
        tx.execute("INSERT INTO t VALUES (7)");
        return evil;
      }),
    /getter boom/,
  );
  assert.deepEqual(
    db.query("SELECT v FROM t ORDER BY v").map((r) => r.v),
    [1, 3, 5],
  );
  db.transaction((tx) => {
    stored = tx;
  });
  db.close();
  assert.equal(codeOf(() => stored?.execute("INSERT INTO t VALUES (8)")), "data.closed");
});

test("data 23. shared parity vectors: empty values, order, modes, privacy", () => {
  const db = mem(2);
  db.execute("CREATE TABLE t (s TEXT, b BLOB)");
  db.execute("INSERT INTO t VALUES (?, ?)", ["", new Uint8Array(0)]);
  const row = db.queryOne("SELECT s, b, s IS NULL AS sn, b IS NULL AS bn FROM t");
  assert.equal(row?.s, "");
  assert.deepEqual(row?.b, new Uint8Array(0));
  assert.equal(row?.sn, 0);
  assert.equal(row?.bn, 0);
  // RETURNING through query().
  db.execute("CREATE TABLE r (id INTEGER PRIMARY KEY, v TEXT)");
  assert.equal(db.query("INSERT INTO r (v) VALUES (?) RETURNING id, v", ["x"])[0]?.v, "x");
  // Exact constraint code.
  db.execute("CREATE TABLE u (email TEXT UNIQUE)");
  db.execute("INSERT INTO u VALUES ('a@x')");
  assert.equal(errOf(() => db.execute("INSERT INTO u VALUES ('a@x')")).details.sqliteCode, "2067");
  // $name and ?2 carry expected/actual details.
  for (const sql of ["SELECT $name", "SELECT ?2", "SELECT @name", "SELECT :name"]) {
    const err = errOf(() => db.query(sql, [1]));
    assert.equal(err.code, "data.invalid", sql);
    assert.deepEqual(err.details, { expected: "0", actual: "1" }, sql);
  }
  // Transaction modes.
  for (const mode of ["deferred", "immediate", "exclusive"] as const) {
    db.transaction((tx) => tx.execute("INSERT INTO r (v) VALUES (?)", [mode]), { mode });
  }
  // :memory: is private per Database.
  const other = mem(1);
  assert.equal(codeOf(() => other.query("SELECT * FROM t")), "data.query_failed");
  other.close();
  db.close();
  // Validation order and details keys; inclusive bounds.
  assert.deepEqual(errOf(() => openDatabase({ path: "", poolSize: 0 })).details, { key: "path" });
  assert.deepEqual(
    errOf(() => openDatabase({ path: ":memory:", poolSize: 0, busyTimeoutMs: -1 })).details,
    { key: "poolSize" },
  );
  assert.deepEqual(
    errOf(() => openDatabase({ path: ":memory:", busyTimeoutMs: -1 })).details,
    { key: "busyTimeoutMs" },
  );
  openDatabase({ path: ":memory:", poolSize: 1, busyTimeoutMs: 0 }).close();
  openDatabase({ path: ":memory:", poolSize: 64, busyTimeoutMs: 2147483647 }).close();
  // File database pragma readbacks, custom busy timeout.
  const dir = mkdtempSync(join(tmpdir(), "kian-data-"));
  try {
    const file = openDatabase({ path: join(dir, "app.db"), poolSize: 2, busyTimeoutMs: 1234 });
    assert.equal(file.queryOne("PRAGMA busy_timeout")?.timeout, 1234);
    assert.equal(file.queryOne("PRAGMA synchronous")?.synchronous, 1);
    assert.equal(file.queryOne("PRAGMA journal_mode")?.journal_mode, "wal");
    assert.equal(file.queryOne("PRAGMA foreign_keys")?.foreign_keys, 1);
    file.close();
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("data 24. big lastInsertRowid; pool_exhausted message and remediation", () => {
  const db = mem(1);
  db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)");
  const result = db.execute("INSERT INTO t (id) VALUES (?)", [9007199254740993n]);
  assert.equal(result.changes, 1);
  assert.equal(result.lastInsertRowid, 9007199254740993n);
  let exhausted: KianError | undefined;
  db.transaction(() => {
    exhausted = errOf(() => db.transaction(() => undefined));
  });
  assert.equal(exhausted?.code, "data.pool_exhausted");
  assert.equal(exhausted?.message, "All pooled connections are busy.");
  assert.equal(
    exhausted?.remediation,
    "Increase the pool size or finish the open transaction first.",
  );
  db.close();
});

test("data 25. Amendment 2: BOM, whitespace set, non-ASCII idents/params", () => {
  const db = mem();
  db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, v INTEGER)");
  // Leading BOM is whitespace in the scanner (SQLite skips it too):
  // tx-control is still rejected, DML verb/changes are seen.
  for (const sql of ["\uFEFFBEGIN", "\uFEFFCOMMIT", "\uFEFFROLLBACK"]) {
    const err = errOf(() => db.execute(sql));
    assert.equal(err.code, "data.invalid", JSON.stringify(sql));
    assert.match(err.message, /Transaction control/);
  }
  assert.equal(db.execute("\uFEFFINSERT INTO t (v) VALUES (1)").changes, 1);
  // BOM before CREATE TRIGGER is one statement, not a false multi.
  db.execute("CREATE TABLE src (x INTEGER)");
  db.execute("CREATE TABLE log (v INTEGER)");
  db.execute(
    "\uFEFFCREATE TRIGGER trg_bom AFTER INSERT ON src BEGIN INSERT INTO log VALUES (NEW.x); END",
  );
  db.execute("INSERT INTO src VALUES (3)");
  assert.equal(db.queryOne("SELECT v FROM log")?.v, 3);
  // SQLite whitespace only [space \t\n\f\r]: NBSP is an identifier
  // character and VT is not whitespace, so neither reaches the
  // tx-control guard; both are prepare-time syntax errors.
  assert.equal(codeOf(() => db.execute("\u00A0BEGIN")), "data.query_failed");
  assert.equal(codeOf(() => db.execute("\vBEGIN")), "data.query_failed");
  // Non-ASCII CTE names tokenize as one identifier: verb is INSERT.
  assert.equal(
    db.execute("WITH é AS (SELECT 2 AS v) INSERT INTO t (v) SELECT v FROM é").changes,
    1,
  );
  assert.equal(
    db.execute("WITH aé AS (SELECT 3 AS v) INSERT INTO t (v) SELECT v FROM aé").changes,
    1,
  );
  // Digit-start and non-ASCII named params: data.invalid, never NULL.
  for (const sql of [
    "SELECT @1",
    "SELECT :123",
    "SELECT $1",
    "SELECT @é",
    "SELECT :é",
    "SELECT $é1",
  ]) {
    const err = errOf(() => db.query(sql));
    assert.equal(err.code, "data.invalid", sql);
    assert.match(err.message, /Named parameters/);
    assert.deepEqual(err.details, { expected: "0", actual: "0" }, sql);
  }
  assert.deepEqual(errOf(() => db.query("SELECT @1", [1])).details, {
    expected: "0",
    actual: "1",
  });
  // REPLACE: changes = 0 but lastInsertRowid moves when the conflict
  // physically deletes + re-inserts; VALUES: changes = 0. So `changes`
  // is not a general "did anything change" measure.
  db.execute("CREATE TABLE u (id INTEGER PRIMARY KEY, email TEXT UNIQUE)");
  const before = db.execute("INSERT INTO u VALUES (1, 'a@x')");
  const replaced = db.execute("REPLACE INTO u VALUES (2, 'a@x')");
  assert.equal(replaced.changes, 0);
  assert.equal(before.lastInsertRowid, 1);
  assert.equal(replaced.lastInsertRowid, 2);
  assert.equal(db.queryOne("SELECT id FROM u")?.id, 2);
  const values = db.execute("VALUES (1), (2)");
  assert.equal(values.changes, 0);
  assert.equal(values.lastInsertRowid, replaced.lastInsertRowid);
  // Bare column named end inside CASE in a trigger body is an
  // identifier (THEN end ELSE / ELSE end), not a CASE closer.
  db.execute('CREATE TABLE vals ("end" INTEGER)');
  db.execute("INSERT INTO vals VALUES (42)");
  db.execute(
    "CREATE TRIGGER trg_end AFTER INSERT ON src BEGIN " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN end ELSE 0 END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x < 0 THEN 0 ELSE end END FROM vals; " +
      "INSERT INTO log(v) VALUES (7); END",
  );
  db.execute("INSERT INTO src VALUES (1)");
  assert.deepEqual(
    db.query("SELECT v FROM log ORDER BY rowid").map((r) => r.v),
    [3, 42, 42, 7, 1]  // trg_bom fires too (inserts NEW.x = 1),
  );
  db.close();
  // Unicode file path opens normally (byte-wise file: check).
  const dir = mkdtempSync(join(tmpdir(), "kian-data-"));
  try {
    const unicode = openDatabase({ path: join(dir, "ééé.db"), poolSize: 2 });
    unicode.execute("CREATE TABLE t (v INTEGER)");
    unicode.execute("INSERT INTO t VALUES (9)");
    assert.equal(unicode.queryOne("SELECT v FROM t")?.v, 9);
    unicode.close();
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("data 26. Amendment 3: BOM at any token, $-params, by/like columns", () => {
  const db = mem();
  db.execute("CREATE TABLE t (v INTEGER)");
  // BOM is skipped at the start of any token, not only at offset 0:
  // tx-control stays rejected, the DML verb/changes are seen, and a
  // trailing BOM after the semicolon is trivia, not a 2nd statement.
  for (const sql of [
    " \uFEFFBEGIN",
    "\uFEFF\uFEFFBEGIN",
    "/*x*/\uFEFFBEGIN",
    "--x\n\uFEFFBEGIN",
    " \uFEFFCOMMIT",
  ]) {
    const err = errOf(() => db.execute(sql));
    assert.equal(err.code, "data.invalid", JSON.stringify(sql));
    assert.match(err.message, /Transaction control/);
  }
  assert.equal(db.execute(" \uFEFFINSERT INTO t VALUES (1)").changes, 1);
  assert.equal(db.execute("\uFEFF\uFEFFINSERT INTO t VALUES (2)").changes, 1);
  assert.equal(db.queryOne("SELECT \uFEFF3 AS v")?.v, 3);
  assert.equal(db.queryOne("SELECT 4 AS v;\uFEFF")?.v, 4);
  // $-start named params are parameters too: data.invalid, never NULL.
  for (const sql of [
    "SELECT $$",
    "SELECT @$",
    "SELECT :$",
    "SELECT @$$",
    "SELECT :$$",
    "SELECT $$$",
  ]) {
    const err = errOf(() => db.query(sql));
    assert.equal(err.code, "data.invalid", sql);
    assert.match(err.message, /Named parameters/);
    assert.deepEqual(err.details, { expected: "0", actual: "0" }, sql);
  }
  // by/like/glob/regexp/match are valid column names: THEN by END
  // closes the CASE (the statement after it must not be swallowed),
  // while ORDER/GROUP/PARTITION BY end and <operand> [NOT] LIKE/GLOB
  // end / <pattern> ESCAPE end keep end as the operand.
  db.execute("CREATE TABLE src (x INTEGER)");
  db.execute("CREATE TABLE log (v INTEGER)");
  db.execute(
    'CREATE TABLE vals ("by" INTEGER, "like" INTEGER, "glob" INTEGER, ' +
      '"regexp" INTEGER, "match" INTEGER, "end" INTEGER)',
  );
  db.execute("INSERT INTO vals VALUES (11, 22, 33, 44, 55, 6)");
  db.execute(
    "CREATE TRIGGER trg_a3 AFTER INSERT ON src BEGIN " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN like END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN glob END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN regexp END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN match END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN NOT like END FROM vals; " +
      "INSERT INTO log(v) SELECT end FROM vals ORDER BY end; " +
      "INSERT INTO log(v) SELECT end FROM vals GROUP BY end; " +
      "INSERT INTO log(v) SELECT row_number() OVER (PARTITION BY end) FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN by LIKE end THEN 1 ELSE 2 END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN by NOT LIKE end THEN 3 ELSE 4 END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN by GLOB end THEN 5 ELSE 6 END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN by LIKE like ESCAPE end THEN 7 ELSE 8 END FROM vals; " +
      "INSERT INTO log(v) VALUES (99); END",
  );
  db.execute("INSERT INTO src VALUES (1)");
  assert.deepEqual(
    db.query("SELECT v FROM log ORDER BY rowid").map((r) => r.v),
    [11, 22, 33, 44, 55, 0, 6, 6, 1, 2, 3, 6, 8, 99],
  );
  // A table named end inside a trigger body: FROM end / INTO end.
  db.execute("CREATE TABLE src2 (x INTEGER)");
  db.execute('CREATE TABLE "end" (x INTEGER)');
  db.execute('INSERT INTO "end" VALUES (70)');
  db.execute(
    "CREATE TRIGGER trg_a3b AFTER INSERT ON src2 BEGIN " +
      "INSERT INTO log(v) SELECT x FROM end; " +
      "INSERT INTO end VALUES (77); " +
      "INSERT INTO log(v) VALUES (100); END",
  );
  db.execute("INSERT INTO src2 VALUES (1)");
  assert.deepEqual(
    db.query("SELECT v FROM log ORDER BY rowid").map((r) => r.v).slice(-2),
    [70, 100],
  );
  assert.deepEqual(
    db.query('SELECT x FROM "end" ORDER BY rowid').map((r) => r.x),
    [70, 77],
  );
  db.close();
  // INDEXED BY end (index named end) inside a trigger body.
  const db2 = mem();
  db2.execute("CREATE TABLE src (x INTEGER)");
  db2.execute("CREATE TABLE log (v INTEGER)");
  db2.execute('CREATE TABLE vals ("by" INTEGER, "end" INTEGER)');
  db2.execute("INSERT INTO vals VALUES (11, 66)");
  db2.execute('CREATE INDEX "end" ON vals ("by")');
  db2.execute(
    "CREATE TRIGGER trg_a3c AFTER INSERT ON src BEGIN " +
      "INSERT INTO log(v) SELECT end FROM vals INDEXED BY end; " +
      "INSERT INTO log(v) VALUES (5); END",
  );
  db2.execute("INSERT INTO src VALUES (1)");
  assert.deepEqual(
    db2.query("SELECT v FROM log ORDER BY rowid").map((r) => r.v),
    [66, 5],
  );
  db2.close();
});

test("data 27. Amendment 4: like/glob column as pattern/escape before CASE END", () => {
  const db = mem();
  db.execute("CREATE TABLE src (x INTEGER)");
  db.execute("CREATE TABLE log (v)");
  db.execute(
    'CREATE TABLE vals ("by" TEXT, "like" TEXT, "glob" TEXT, "end" TEXT)',
  );
  db.execute("INSERT INTO vals VALUES ('1x', '!', '1*', 'a%')");
  db.execute('CREATE TABLE "end" (x INTEGER)');
  db.execute('INSERT INTO "end" VALUES (70)');
  // A like/glob column as the pattern or escape-char right before the
  // CASE-closing END: that END closes the CASE (it is not the pattern),
  // so the next trigger statement is not swallowed. like LIKE end
  // keeps end as the pattern; COLLATE end / JOIN end / UPDATE end
  // keep end as the collation/table name.
  db.execute(
    "CREATE TRIGGER trg_a4 AFTER INSERT ON src BEGIN " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by LIKE '1%' ESCAPE like END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by LIKE like END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by NOT LIKE like END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by GLOB glob END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN 'a' COLLATE nocase END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN 'a' COLLATE end END FROM vals; " +
      "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN like LIKE end END FROM vals; " +
      "INSERT INTO log(v) SELECT x FROM vals JOIN end ON end.x = 70; " +
      "UPDATE end SET x = 71; " +
      "INSERT INTO log(v) SELECT x FROM end; " +
      "INSERT INTO log(v) VALUES (99); END",
  );
  db.execute("INSERT INTO src VALUES (1)");
  assert.deepEqual(
    db.query("SELECT v FROM log ORDER BY rowid").map((r) => r.v),
    [1, 0, 1, 1, "a", "a", 0, 70, 71, 99],
  );
  // A second statement after such a trigger is rejected, not
  // silently swallowed (identical in both editions).
  const err = errOf(() =>
    db.execute(
      "CREATE TRIGGER trg_a4x AFTER INSERT ON src BEGIN " +
        "INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by LIKE '1%' ESCAPE like END FROM vals; " +
        "INSERT INTO log(v) VALUES (123); END; " +
        "INSERT INTO log(v) VALUES (124)",
    ),
  );
  assert.equal(err.code, "data.invalid");
  assert.equal(err.message, "Only one SQL statement is allowed.");
  assert.deepEqual(
    db.query("SELECT v FROM log ORDER BY rowid").map((r) => r.v).slice(-1),
    [99],
  );
  db.close();
});

// --- Slice 8 shared vectors: migrations. The same vectors run in the
// Rust edition's tests.

test("data 28. migrations apply, rerun skips, incremental applies only new", () => {
  const db = mem();
  const first = {
    id: "001-create-users",
    statements: [
      "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)",
      "INSERT INTO users (name) VALUES ('a')",
    ],
  };
  const second = {
    id: "002-create-posts",
    statements: ["CREATE TABLE posts (id INTEGER PRIMARY KEY, title TEXT)"],
  };
  assert.deepEqual(db.migrate([first, second]), {
    applied: ["001-create-users", "002-create-posts"],
    skipped: [],
  });
  assert.equal(db.queryOne("SELECT name FROM users")?.name, "a");
  assert.deepEqual(
    db.query("SELECT id, seq FROM _kian_migrations ORDER BY seq").map((r) => ({ ...r })),
    [
      { id: "001-create-users", seq: 1 },
      { id: "002-create-posts", seq: 2 },
    ],
  );
  assert.deepEqual(
    db.query("PRAGMA table_info(_kian_migrations)").map((r) => ({
      name: r.name,
      type: r.type,
      notnull: r.notnull,
      pk: r.pk,
    })),
    [
      { name: "id", type: "TEXT", notnull: 0, pk: 1 },
      { name: "seq", type: "INTEGER", notnull: 1, pk: 0 },
    ],
  );
  // Re-running the same list applies nothing; result order is the
  // supplied order even when the list is reordered.
  assert.deepEqual(db.migrate([first, second]), {
    applied: [],
    skipped: ["001-create-users", "002-create-posts"],
  });
  assert.deepEqual(db.migrate([second, first]), {
    applied: [],
    skipped: ["002-create-posts", "001-create-users"],
  });
  const third = {
    id: "003-add-email",
    statements: ["ALTER TABLE users ADD COLUMN email TEXT"],
  };
  assert.deepEqual(db.migrate([first, second, third]), {
    applied: ["003-add-email"],
    skipped: ["001-create-users", "002-create-posts"],
  });
  assert.equal(
    db.queryOne("SELECT seq FROM _kian_migrations WHERE id = ?", ["003-add-email"])?.seq,
    3,
  );
  db.close();
});

test("data 29. failing migration rolls back fully; earlier stays, later not attempted", () => {
  const db = mem();
  const err = errOf(() =>
    db.migrate([
      { id: "001-ok", statements: ["CREATE TABLE ok_t (v INTEGER)"] },
      {
        id: "002-bad",
        statements: [
          "CREATE TABLE bad_t (v INTEGER)",
          "INSERT INTO bad_t VALUES (1)",
          "INSERT INTO missing_t VALUES (1)",
        ],
      },
      { id: "003-later", statements: ["CREATE TABLE later_t (v INTEGER)"] },
    ]),
  );
  // Original error code/message propagate unchanged.
  assert.equal(err.code, "data.query_failed");
  assert.match(err.message, /missing_t/);
  const tables = db
    .query("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
    .map((r) => r.name);
  assert.deepEqual(tables, ["_kian_migrations", "ok_t"]);
  assert.deepEqual(
    db.query("SELECT id, seq FROM _kian_migrations").map((r) => ({ ...r })),
    [{ id: "001-ok", seq: 1 }],
  );
  // A ? placeholder is the executor's count-mismatch data.invalid and
  // also rolls the migration back.
  const paramErr = errOf(() =>
    db.migrate([
      { id: "001-ok", statements: ["CREATE TABLE ok_t (v INTEGER)"] },
      { id: "002-param", statements: ["CREATE TABLE p_t (v INTEGER)", "INSERT INTO p_t VALUES (?)"] },
    ]),
  );
  assert.equal(paramErr.code, "data.invalid");
  assert.deepEqual(paramErr.details, { expected: "1", actual: "0" });
  assert.equal(codeOf(() => db.query("SELECT * FROM p_t")), "data.query_failed");
  assert.equal(db.queryOne("SELECT count(*) AS c FROM _kian_migrations")?.c, 1);
  db.close();
});

test("data 30. migration list validation: id, duplicate, statements, order", () => {
  const db = mem();
  const ok = ["CREATE TABLE t (v INTEGER)"];
  for (const id of ["", "-x", ".x", "_x", "a b", "a/b", "é", "a".repeat(129)]) {
    const err = errOf(() => db.migrate([{ id, statements: ok }]));
    assert.equal(err.code, "data.invalid", JSON.stringify(id));
    assert.equal(err.message, "Migration id is invalid.");
    assert.deepEqual(err.details, { key: "id" });
  }
  assert.equal(
    errOf(() => db.migrate([{ id: 1 as never, statements: ok }])).message,
    "Migration id is invalid.",
  );
  // Boundary-valid ids: 1 char and 128 chars, with . _ - inside.
  db.migrate([
    { id: "a", statements: ok },
    { id: `b${".-_x".repeat(31)}yzz`, statements: ["CREATE TABLE u (v INTEGER)"] },
  ]);
  // Duplicate wins over empty statements within the same migration.
  let err = errOf(() =>
    db.migrate([
      { id: "dup", statements: ok },
      { id: "dup", statements: [] },
    ]),
  );
  assert.equal(err.code, "data.invalid");
  assert.equal(err.message, "Migration ids must be unique.");
  assert.deepEqual(err.details, { key: "id" });
  // Invalid id wins over empty statements within the same migration.
  err = errOf(() => db.migrate([{ id: "-bad", statements: [] }]));
  assert.equal(err.message, "Migration id is invalid.");
  // Empty / non-array / non-string statements.
  for (const statements of [[], "CREATE TABLE x (v INTEGER)", [1], [null]] as never[]) {
    err = errOf(() => db.migrate([{ id: "m1", statements }]));
    assert.equal(err.code, "data.invalid");
    assert.equal(err.message, "Migration statements must be a non-empty list.");
    assert.deepEqual(err.details, { key: "statements" });
  }
  db.close();

  // Validation runs before any write: an invalid list creates no
  // tracking table, and a valid new migration ahead of the defect is
  // not applied.
  const fresh = mem();
  errOf(() =>
    fresh.migrate([
      { id: "001-new", statements: ["CREATE TABLE new_t (v INTEGER)"] },
      { id: "-bad", statements: ok },
    ]),
  );
  assert.deepEqual(
    fresh.query("SELECT name FROM sqlite_master WHERE type = 'table'").map((r) => r.name),
    [],
  );
  fresh.close();
});

test("data 31. unknown applied id, empty list, closed database, capability", () => {
  const db = mem();
  // Empty list is valid: creates the tracking table, applies nothing.
  assert.deepEqual(db.migrate([]), { applied: [], skipped: [] });
  assert.deepEqual(
    db.query("SELECT name FROM sqlite_master WHERE type = 'table'").map((r) => r.name),
    ["_kian_migrations"],
  );
  db.migrate([
    { id: "001-a", statements: ["CREATE TABLE a_t (v INTEGER)"] },
    { id: "002-b", statements: ["CREATE TABLE b_t (v INTEGER)"] },
  ]);
  // Unknown applied id fails before applying anything new; the first
  // unknown in seq order is reported.
  let err = errOf(() =>
    db.migrate([
      { id: "002-b", statements: ["CREATE TABLE b_t (v INTEGER)"] },
      { id: "003-c", statements: ["CREATE TABLE c_t (v INTEGER)"] },
    ]),
  );
  assert.equal(err.code, "data.invalid");
  assert.equal(err.message, "Applied migration is not in the migration list.");
  assert.deepEqual(err.details, { key: "id", migration: "001-a" });
  assert.equal(codeOf(() => db.query("SELECT * FROM c_t")), "data.query_failed");
  // Rule 3 still applies to an empty list.
  err = errOf(() => db.migrate([]));
  assert.equal(err.code, "data.invalid");
  assert.deepEqual(err.details, { key: "id", migration: "001-a" });
  db.close();

  // Closed database: validation first, then data.closed for a valid list.
  const closed = mem();
  closed.close();
  err = errOf(() => closed.migrate([{ id: "-bad", statements: ["SELECT 1"] }]));
  assert.equal(err.code, "data.invalid");
  assert.equal(err.message, "Migration id is invalid.");
  err = errOf(() => closed.migrate([{ id: "001-a", statements: ["SELECT 1"] }]));
  assert.equal(err.code, "data.closed");
  assert.equal(err.message, "Database is closed.");
  assert.equal(errOf(() => closed.migrate([])).code, "data.closed");

  // Capability registered.
  assert.ok(DATA_CAPABILITIES.includes("data.migrations"));
  const registry = new CapabilityRegistry();
  registerDataCapabilities(registry);
  assert.equal(registry.has("data.migrations"), true);
});

// --- Slice 9 typed-query vectors (18 mirrored vectors, 2026-12-28).
// The same vectors run in the Rust edition's tests/data.rs. Canonical
// schema, field order fixed: id integer, name string, score number
// nullable, tag string with default "none".
const typedSchema = s.object({
  id: s.integer(),
  name: s.string(),
  score: s.number().nullable(),
  tag: s.string().default("none"),
});

function typedErr(db: Database, sql: string): KianError {
  return errOf(() => db.queryTyped(sql, [], typedSchema));
}

test("data 32. typed happy path, determinism, empty and queryOne", () => {
  const db = mem();
  // Vector 1: exact objects in row order, default applied where the tag
  // column is absent, NULL score preserved. (One statement cannot omit
  // a column per row, so the absent-column row is its own select.)
  const run = () => [
    ...db.queryTyped(
      "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag",
      [],
      typedSchema,
    ),
    ...db.queryTyped("SELECT 2 AS id, 'b' AS name, NULL AS score", [], typedSchema),
  ];
  assert.deepEqual(run(), [
    { id: 1, name: "a", score: 1.5, tag: "x" },
    { id: 2, name: "b", score: null, tag: "none" },
  ]);
  // Vector 2: rerun is byte-identical.
  assert.equal(JSON.stringify(run()), JSON.stringify(run()));
  // Params go through the same executor path.
  assert.deepEqual(
    db.queryTyped("SELECT ? AS id, ? AS name, ? AS score, ? AS tag", [3, "c", 2.5, "y"], typedSchema),
    [{ id: 3, name: "c", score: 2.5, tag: "y" }],
  );
  // Vector 10: empty result.
  assert.deepEqual(
    db.queryTyped(
      "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag WHERE 0",
      [],
      typedSchema,
    ),
    [],
  );
  assert.equal(
    db.queryOneTyped(
      "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag WHERE 0",
      [],
      typedSchema,
    ),
    null,
  );
  db.close();
});

test("data 33. typed no-coercion, unknown, missing, NULL, case sensitivity", () => {
  const db = mem();
  // Vector 3: TEXT '1' is not an integer.
  let err = typedErr(db, "SELECT '1' AS id, 'a' AS name, 1.5 AS score, 'x' AS tag");
  assert.equal(err.code, "validation.failed");
  assert.deepEqual(err.details, {
    errorCount: "1",
    firstPath: "id",
    firstCode: "validation.type",
    row: "0",
  });
  // Vector 4: INTEGER 7 is not a string.
  err = typedErr(db, "SELECT 1 AS id, 7 AS name, 1.5 AS score, 'x' AS tag");
  assert.deepEqual(err.details, {
    errorCount: "1",
    firstPath: "name",
    firstCode: "validation.type",
    row: "0",
  });
  // Vector 5: unknown column.
  err = typedErr(
    db,
    "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag, 9 AS extra",
  );
  assert.deepEqual(err.details, {
    errorCount: "1",
    firstPath: "extra",
    firstCode: "validation.unknown_field",
    row: "0",
  });
  // Vector 6: missing required column.
  err = typedErr(db, "SELECT 1 AS id, 1.5 AS score, 'x' AS tag");
  assert.deepEqual(err.details, {
    errorCount: "1",
    firstPath: "name",
    firstCode: "validation.required",
    row: "0",
  });
  // Vector 7: NULL into a non-nullable field.
  err = typedErr(db, "SELECT 1 AS id, NULL AS name, 1.5 AS score, 'x' AS tag");
  assert.deepEqual(err.details, {
    errorCount: "1",
    firstPath: "name",
    firstCode: "validation.type",
    row: "0",
  });
  // Vector 18: column names are case-sensitive; ID is unknown and id is
  // missing, first defect in slice-2 order is the required id.
  err = typedErr(db, "SELECT 1 AS ID, 'a' AS name, 1.5 AS score, 'x' AS tag");
  assert.deepEqual(err.details, {
    errorCount: "2",
    firstPath: "id",
    firstCode: "validation.required",
    row: "0",
  });
  db.close();
});

test("data 34. typed duplicate columns, second row, queryOne, BLOB, bounds", () => {
  const db = mem();
  // Vector 8: duplicate columns rejected before schema validation, even
  // when the duplicated values would fail the schema, and even with no
  // rows (the check uses the statement's column list).
  for (const sql of [
    "SELECT 1 AS id, 2 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag",
    "SELECT 'x' AS id, 'y' AS id, 'a' AS name, 1.5 AS score, 'x' AS tag",
    "SELECT 1 AS id, 2 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag WHERE 0",
  ]) {
    const err = typedErr(db, sql);
    assert.equal(err.code, "data.invalid", sql);
    assert.equal(
      err.message,
      "Duplicate column names are not allowed in typed queries.",
    );
    assert.deepEqual(err.details, { key: "columns" });
  }
  // Vector 9: second-row failure reports row 1, no partial result.
  let err = typedErr(
    db,
    "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag " +
      "UNION ALL SELECT 2, NULL, 2.5, 'y'",
  );
  assert.equal(err.code, "validation.failed");
  assert.deepEqual(err.details, {
    errorCount: "1",
    firstPath: "name",
    firstCode: "validation.type",
    row: "1",
  });
  // Vector 11: queryOneTyped validates the first row only.
  assert.deepEqual(
    db.queryOneTyped(
      "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag " +
        "UNION ALL SELECT 2, NULL, 2.5, 'y'",
      [],
      typedSchema,
    ),
    { id: 1, name: "a", score: 1.5, tag: "x" },
  );
  err = errOf(() =>
    db.queryOneTyped(
      "SELECT 2 AS id, NULL AS name, 2.5 AS score, 'y' AS tag " +
        "UNION ALL SELECT 1, 'a', 1.5, 'x'",
      [],
      typedSchema,
    ),
  );
  assert.equal(err.details.row, "0");
  assert.equal(err.details.firstPath, "name");
  // Vector 12: BLOB is never decoded into a string.
  err = typedErr(db, "SELECT 1 AS id, x'00ff' AS name, 1.5 AS score, 'x' AS tag");
  assert.deepEqual(err.details, {
    errorCount: "1",
    firstPath: "name",
    firstCode: "validation.type",
    row: "0",
  });
  // Vector 13: 2^53 is a range failure, 2^53-1 is exact, REAL -0 is 0.
  err = typedErr(
    db,
    "SELECT 9007199254740992 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag",
  );
  assert.deepEqual(err.details, {
    errorCount: "1",
    firstPath: "id",
    firstCode: "validation.range",
    row: "0",
  });
  const bounded = db.queryOneTyped(
    "SELECT 9007199254740991 AS id, 'a' AS name, -0.0 AS score, 'x' AS tag",
    [],
    typedSchema,
  );
  assert.equal(bounded?.id, 9007199254740991);
  assert.ok(Object.is(bounded?.score, 0));
  // Beyond-bound INTEGER into a number (not just integer) field is also
  // range, never a lossy float; into a string field it stays type; a
  // BLOB into a boolean field is type. Same in the Rust edition.
  const mixed = s.object({
    amount: s.number(),
    label: s.string(),
    flag: s.boolean(),
  });
  err = errOf(() =>
    db.queryTyped(
      "SELECT 9007199254740992 AS amount, 'a' AS label, 1 AS flag",
      [],
      mixed,
    ),
  );
  assert.equal(err.details.firstCode, "validation.range");
  assert.equal(err.details.firstPath, "amount");
  err = errOf(() =>
    db.queryTyped(
      "SELECT 1.5 AS amount, 9007199254740992 AS label, 1 AS flag",
      [],
      mixed,
    ),
  );
  assert.equal(err.details.firstCode, "validation.type");
  assert.equal(err.details.firstPath, "label");
  err = errOf(() =>
    db.queryTyped("SELECT 1.5 AS amount, 'a' AS label, x'01' AS flag", [], mixed),
  );
  assert.equal(err.details.firstCode, "validation.type");
  assert.equal(err.details.firstPath, "flag");
  // A dotted field name keeps its escaped path in the range error.
  const dotted = s.object({ "a.b": s.integer() });
  err = errOf(() =>
    db.queryTyped('SELECT 9007199254740992 AS "a.b"', [], dotted),
  );
  assert.equal(err.details.firstCode, "validation.range");
  assert.equal(err.details.firstPath, "a\\.b");
  db.close();
});

test("data 35. typed capability, executor errors, SQL precedence, closed", () => {
  const db = mem();
  // Vector 14: capability list, exact order.
  assert.deepEqual(DATA_CAPABILITIES, [
    "data.sql",
    "data.sqlite",
    "data.migrations",
    "data.typed_queries",
  ]);
  const registry = new CapabilityRegistry();
  registerDataCapabilities(registry);
  assert.equal(registry.has("data.typed_queries"), true);
  // Vector 15: executor errors unchanged from raw query().
  let err = errOf(() => db.queryTyped("SELECT :id AS id", [1], typedSchema));
  assert.equal(err.code, "data.invalid");
  assert.deepEqual(err.details, { expected: "0", actual: "1" });
  assert.equal(typedErr(db, "BEGIN").code, "data.invalid");
  assert.equal(
    typedErr(db, "SELECT 1 AS id; SELECT 2 AS id").code,
    "data.invalid",
  );
  // A SQL error outranks validation.
  err = typedErr(db, "SELECT 'x' AS id FROM no_such_table");
  assert.equal(err.code, "data.query_failed");
  db.close();
  // Vector 16: closed database.
  err = errOf(() =>
    db.queryTyped("SELECT 1 AS id, 'a' AS name, 1.5 AS score", [], typedSchema),
  );
  assert.equal(err.code, "data.closed");
  assert.equal(err.message, "Database is closed.");
});

test("data 36. typed queries inside transactions, facade expiry", () => {
  const db = mem();
  db.execute("CREATE TABLE t (id INTEGER, name TEXT, score REAL, tag TEXT)");
  // Vector 17: sees the uncommitted row; rollback removes it.
  assert.throws(
    () =>
      db.transaction((tx) => {
        tx.execute("INSERT INTO t VALUES (1, 'a', 1.5, 'x')");
        assert.deepEqual(tx.queryTyped("SELECT * FROM t", [], typedSchema), [
          { id: 1, name: "a", score: 1.5, tag: "x" },
        ]);
        assert.deepEqual(tx.queryOneTyped("SELECT * FROM t", [], typedSchema), {
          id: 1,
          name: "a",
          score: 1.5,
          tag: "x",
        });
        throw new Error("roll back");
      }),
    /roll back/,
  );
  assert.deepEqual(db.queryTyped("SELECT * FROM t", [], typedSchema), []);
  // Nested savepoint facade gets the same methods.
  db.transaction((tx) => {
    tx.execute("INSERT INTO t VALUES (2, 'b', NULL, 'y')");
    tx.transaction((inner) => {
      assert.equal(inner.queryTyped("SELECT * FROM t", [], typedSchema).length, 1);
    });
  });
  assert.equal(db.queryTyped("SELECT * FROM t", [], typedSchema).length, 1);
  // Expired facade matches slice 7 (TS-only; Rust borrows prevent it).
  let captured: Parameters<Parameters<Database["transaction"]>[0]>[0] | undefined;
  db.transaction((tx) => {
    captured = tx;
  });
  assert.equal(
    codeOf(() => captured?.queryTyped("SELECT * FROM t", [], typedSchema)),
    "data.invalid",
  );
  db.close();
  assert.equal(
    codeOf(() => captured?.queryTyped("SELECT * FROM t", [], typedSchema)),
    "data.closed",
  );
});

// --- Slice 8 amendment vectors (Sam review): transaction control in a
// migration is rejected before any statement of that migration runs.
// The same vectors run in the Rust edition's tests/data.rs.
test("data 37. migration transaction control rejected before execution", () => {
  const create = "CREATE TABLE t1 (v INTEGER)";
  const cases: Array<[string[], string]> = [
    // COMMIT mid-migration, before a failing statement (Sam's vector).
    [[create, "COMMIT", "INSERT INTO missing_t VALUES (1)"], "COMMIT"],
    [[create, "ROLLBACK"], "ROLLBACK"],
    // Trailing COMMIT / END (SQLite's COMMIT synonym).
    [[create, "COMMIT"], "COMMIT"],
    [[create, "COMMIT TRANSACTION"], "COMMIT"],
    [[create, "END TRANSACTION"], "END"],
    [[create, "BEGIN IMMEDIATE"], "BEGIN"],
    [[create, "SAVEPOINT s", "RELEASE s"], "SAVEPOINT"],
    [[create, "RELEASE s"], "RELEASE"],
    [[create, "RELEASE SAVEPOINT s"], "RELEASE"],
    [[create, "ROLLBACK TO s"], "ROLLBACK"],
    // Detection: comments, BOM, whitespace and case before the keyword.
    [[create, "-- note\ncommit"], "COMMIT"],
    [[create, "/* note */ COMMIT"], "COMMIT"],
    [[create, "\uFEFFCOMMIT"], "COMMIT"],
    [[create, "  CoMmIt"], "COMMIT"],
  ];
  for (const [statements, keyword] of cases) {
    const db = mem();
    const err = errOf(() => db.migrate([{ id: "001-tx", statements }]));
    assert.equal(err.code, "data.invalid", JSON.stringify(statements));
    assert.equal(
      err.message,
      `Transaction control (${keyword}) is not allowed in a migration statement.`,
    );
    // Nothing of the migration ran: no t1, tracking untouched.
    assert.deepEqual(
      db.query("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name").map((r) => r.name),
      ["_kian_migrations"],
      JSON.stringify(statements),
    );
    assert.deepEqual(db.query("SELECT id, seq FROM _kian_migrations"), []);
    db.close();
  }

  // A multi-statement string hiding COMMIT is the executor's
  // one-statement data.invalid, also with no partial state.
  const multi = mem();
  const multiErr = errOf(() =>
    multi.migrate([{ id: "001-multi", statements: ["CREATE TABLE t1 (v INTEGER); COMMIT"] }]),
  );
  assert.equal(multiErr.code, "data.invalid");
  assert.equal(multiErr.message, "Only one SQL statement is allowed.");
  assert.deepEqual(
    multi.query("SELECT name FROM sqlite_master WHERE type = 'table'").map((r) => r.name),
    ["_kian_migrations"],
  );
  assert.deepEqual(multi.query("SELECT id, seq FROM _kian_migrations"), []);
  multi.close();

  // Earlier migrations stay applied; the rejected one leaves nothing.
  const db = mem();
  const err = errOf(() =>
    db.migrate([
      { id: "001-ok", statements: ["CREATE TABLE ok_t (v INTEGER)"] },
      { id: "002-tx", statements: [create, "COMMIT"] },
      { id: "003-later", statements: ["CREATE TABLE later_t (v INTEGER)"] },
    ]),
  );
  assert.equal(err.code, "data.invalid");
  assert.deepEqual(
    db.query("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name").map((r) => r.name),
    ["_kian_migrations", "ok_t"],
  );
  assert.deepEqual(
    db.query("SELECT id, seq FROM _kian_migrations").map((r) => ({ ...r })),
    [{ id: "001-ok", seq: 1 }],
  );
  // Already-applied migrations are skipped without re-scanning their
  // (never executed) statements.
  assert.deepEqual(db.migrate([{ id: "001-ok", statements: ["COMMIT"] }]), {
    applied: [],
    skipped: ["001-ok"],
  });
  db.close();

  // No false positives: columns/literals named like the keywords and a
  // trigger's BEGIN...END apply normally.
  const fine = mem();
  assert.deepEqual(
    fine.migrate([
      {
        id: "001-fine",
        statements: [
          'CREATE TABLE t ("commit" INTEGER, begin TEXT, release TEXT)',
          "INSERT INTO t VALUES (1, 'COMMIT', 'ROLLBACK')",
          "CREATE TABLE log (v TEXT)",
          "CREATE TRIGGER trg AFTER INSERT ON t BEGIN INSERT INTO log VALUES (NEW.begin); END",
        ],
      },
    ]),
    { applied: ["001-fine"], skipped: [] },
  );
  assert.equal(fine.queryOne('SELECT "commit" AS c, begin AS b FROM t')?.b, "COMMIT");
  fine.close();
});
