//! Slice 7 vectors (same list as the TypeScript edition): open/validation
//! order, CRUD + all value types, parameter rules, statement shape,
//! constraint/query errors, transactions/savepoints, pool exhaustion,
//! :memory: sharing, file persistence + WAL, foreign keys, close,
//! capability registration.

use kian_core::{builtin_registry, ErrorCode, KianError, Schema, Value};
use kian_data::{
    register_data_capabilities, Database, Migration, PoolConfig, SqlValue, TransactionMode,
    DATA_CAPABILITIES,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

fn memory(pool_size: usize) -> Database {
    Database::open(
        ":memory:",
        PoolConfig {
            pool_size,
            ..PoolConfig::default()
        },
    )
    .expect("open :memory:")
}

fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_string())
}

fn err<T>(result: Result<T, KianError>) -> KianError {
    result.err().expect("expected an error")
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDb {
    path: PathBuf,
}

impl TempDb {
    fn new() -> TempDb {
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "kian-data-test-{}-{}.db",
            std::process::id(),
            unique
        ));
        TempDb { path }
    }

    fn path_str(&self) -> &str {
        self.path.to_str().expect("temp path is UTF-8")
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut path = self.path.clone().into_os_string();
            path.push(suffix);
            let _ = std::fs::remove_file(path);
        }
    }
}

#[test]
fn open_validation_order_and_bounds() {
    // Path is validated before pool size, pool size before busy timeout.
    let error = err(Database::open(
        "",
        PoolConfig {
            pool_size: 0,
            busy_timeout_ms: -1,
        },
    ));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.detail("key"), Some("path"));

    let error = err(Database::open("a\0b", PoolConfig::default()));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.detail("key"), Some("path"));

    for pool_size in [0, 65] {
        let error = err(Database::open(
            ":memory:",
            PoolConfig {
                pool_size,
                busy_timeout_ms: -1,
            },
        ));
        assert_eq!(error.code, ErrorCode::DataInvalid);
        assert_eq!(error.detail("key"), Some("poolSize"));
    }
    for busy_timeout_ms in [-1, 2_147_483_648] {
        let error = err(Database::open(
            ":memory:",
            PoolConfig {
                pool_size: 1,
                busy_timeout_ms,
            },
        ));
        assert_eq!(error.code, ErrorCode::DataInvalid);
        assert_eq!(error.detail("key"), Some("busyTimeoutMs"));
    }
    // Bounds are inclusive.
    Database::open(
        ":memory:",
        PoolConfig {
            pool_size: 1,
            busy_timeout_ms: 0,
        },
    )
    .expect("lower bounds")
    .close()
    .expect("close");
    Database::open(
        ":memory:",
        PoolConfig {
            pool_size: 64,
            busy_timeout_ms: 2_147_483_647,
        },
    )
    .expect("upper bounds")
    .close()
    .expect("close");
    assert_eq!(PoolConfig::default().pool_size, 4);
    assert_eq!(PoolConfig::default().busy_timeout_ms, 5000);
}

#[test]
fn open_failure_is_data_open_failed() {
    let error = err(Database::open(
        "/nonexistent-kian-dir-xyz/db.sqlite",
        PoolConfig::default(),
    ));
    assert_eq!(error.code, ErrorCode::DataOpenFailed);
    assert!(error.detail("sqliteCode").is_some());
}

#[test]
fn crud_and_all_value_types_round_trip() {
    let db = memory(2);
    db.execute(
        "CREATE TABLE t (id INTEGER PRIMARY KEY, i INTEGER, r REAL, s TEXT, b BLOB, n TEXT)",
        &[],
    )
    .expect("create");
    let big: i64 = 9_007_199_254_740_993; // 2^53 + 1
    let inserted = db
        .execute(
            "INSERT INTO t (i, r, s, b, n) VALUES (?, ?, ?, ?, ?)",
            &[
                SqlValue::Integer(big),
                SqlValue::Real(1.5),
                text("سلام 🌍"),
                SqlValue::Blob(vec![0, 1, 255]),
                SqlValue::Null,
            ],
        )
        .expect("insert");
    assert_eq!(inserted.changes, 1);
    assert_eq!(inserted.last_insert_rowid, 1);

    // Empty text and empty blob stay distinct from NULL.
    db.execute(
        "INSERT INTO t (i, r, s, b, n) VALUES (?, ?, ?, ?, ?)",
        &[
            SqlValue::Integer(-42),
            SqlValue::Real(-0.25),
            text(""),
            SqlValue::Blob(Vec::new()),
            text("x"),
        ],
    )
    .expect("insert empty values");

    let rows = db
        .query("SELECT id, i, r, s, b, n FROM t ORDER BY id", &[])
        .expect("select");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].get("i"), Some(&SqlValue::Integer(big)));
    assert_eq!(rows[0].get("r"), Some(&SqlValue::Real(1.5)));
    assert_eq!(rows[0].get("s"), Some(&text("سلام 🌍")));
    assert_eq!(rows[0].get("b"), Some(&SqlValue::Blob(vec![0, 1, 255])));
    assert_eq!(rows[0].get("n"), Some(&SqlValue::Null));
    assert_eq!(rows[1].get("s"), Some(&text("")));
    assert_eq!(rows[1].get("b"), Some(&SqlValue::Blob(Vec::new())));
    assert_eq!(rows[0].get("missing"), None);

    let one = db
        .query_one("SELECT s FROM t WHERE id = ?", &[SqlValue::Integer(2)])
        .expect("query_one")
        .expect("row exists");
    assert_eq!(one.get("s"), Some(&text("")));
    assert_eq!(
        db.query_one("SELECT s FROM t WHERE id = ?", &[SqlValue::Integer(99)])
            .expect("query_one empty"),
        None
    );

    // Duplicate column names: get returns the last.
    let dup = db
        .query_one("SELECT 1 AS x, 2 AS x", &[])
        .expect("dup")
        .expect("row");
    assert_eq!(dup.len(), 2);
    assert_eq!(dup.get("x"), Some(&SqlValue::Integer(2)));

    // query on a writing statement runs it and returns its rows;
    // execute on a SELECT runs it with changes = 0.
    let returned = db
        .query(
            "INSERT INTO t (s) VALUES (?) RETURNING id, s",
            &[text("via query")],
        )
        .expect("insert returning");
    assert_eq!(returned[0].get("s"), Some(&text("via query")));
    let selected = db.execute("SELECT * FROM t", &[]).expect("execute select");
    assert_eq!(selected.changes, 0);

    let updated = db
        .execute(
            "UPDATE t SET s = ? WHERE id = ?",
            &[text("changed"), SqlValue::Integer(1)],
        )
        .expect("update");
    assert_eq!(updated.changes, 1);
    let deleted = db
        .execute("DELETE FROM t WHERE id = ?", &[SqlValue::Integer(1)])
        .expect("delete");
    assert_eq!(deleted.changes, 1);
}

#[test]
fn parameter_count_and_named_parameters() {
    let db = memory(1);
    let error = err(db.query("SELECT ?, ?", &[SqlValue::Integer(1)]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.detail("expected"), Some("2"));
    assert_eq!(error.detail("actual"), Some("1"));

    let error = err(db.query("SELECT ?", &[SqlValue::Integer(1), SqlValue::Integer(2)]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.detail("expected"), Some("1"));
    assert_eq!(error.detail("actual"), Some("2"));

    // Named and numbered parameters are rejected, never silently NULL,
    // whatever the parameter count.
    for sql in [
        "SELECT :a",
        "SELECT @a",
        "SELECT $a",
        "SELECT ?1",
        "SELECT ?2",
    ] {
        for params in [&[][..], &[SqlValue::Integer(1)][..]] {
            let error = err(db.query(sql, params));
            assert_eq!(error.code, ErrorCode::DataInvalid, "{sql}");
        }
    }
    // ...but parameter-looking text inside strings/comments/identifiers
    // is not a parameter.
    let row = db
        .query_one("SELECT ':a ?1 @x' AS s /* :b ?2 */ -- $c\n", &[])
        .expect("literal params")
        .expect("row");
    assert_eq!(row.get("s"), Some(&text(":a ?1 @x")));
    let row = db
        .query_one("SELECT 7 AS \"?1\"", &[])
        .expect("quoted identifier")
        .expect("row");
    assert_eq!(row.get("?1"), Some(&SqlValue::Integer(7)));

    // Non-finite reals cannot bind.
    for value in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        let error = err(db.query("SELECT ?", &[SqlValue::Real(value)]));
        assert_eq!(error.code, ErrorCode::DataInvalid);
    }
}

#[test]
fn statement_shape_rules() {
    let db = memory(1);
    for sql in ["", "   ", "-- only a comment", "/* only */", ";", " ; ; "] {
        let error = err(db.query(sql, &[]));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{sql:?}");
    }
    for sql in [
        "SELECT 1; SELECT 2",
        "SELECT 1; -- comment\nSELECT 2",
        "CREATE TABLE a (x); CREATE TABLE b (y)",
    ] {
        let error = err(db.execute(sql, &[]));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{sql:?}");
    }
    // Trailing semicolons and comments are fine.
    db.query("SELECT 1; -- done\n", &[]).expect("trailing");
    db.query("SELECT 1 /* done */ ; ;", &[])
        .expect("trailing 2");

    // Transaction control as the statement is rejected (first keyword,
    // case-insensitive, after leading whitespace/comments).
    for sql in [
        "BEGIN",
        "begin immediate",
        "COMMIT",
        "END",
        "ROLLBACK",
        "SAVEPOINT x",
        "RELEASE x",
        "  -- lead\n/* x */ BeGiN",
    ] {
        let error = err(db.execute(sql, &[]));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{sql:?}");
    }

    // A CREATE TRIGGER body (BEGIN...END) is one statement.
    db.execute("CREATE TABLE src (x INTEGER)", &[])
        .expect("src");
    db.execute("CREATE TABLE log (x INTEGER)", &[])
        .expect("log");
    db.execute(
        "CREATE TRIGGER trg AFTER INSERT ON src BEGIN \
         INSERT INTO log VALUES (NEW.x); INSERT INTO log VALUES (NEW.x + 1); END",
        &[],
    )
    .expect("trigger");
    db.execute("INSERT INTO src VALUES (?)", &[SqlValue::Integer(10)])
        .expect("insert src");
    let rows = db.query("SELECT x FROM log ORDER BY x", &[]).expect("log");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].get("x"), Some(&SqlValue::Integer(11)));
}

#[test]
fn constraint_and_query_failed_errors() {
    let db = memory(1);
    db.execute(
        "CREATE TABLE u (id INTEGER PRIMARY KEY, name TEXT UNIQUE)",
        &[],
    )
    .expect("create");
    db.execute("INSERT INTO u (name) VALUES (?)", &[text("a")])
        .expect("insert");
    let error = err(db.execute("INSERT INTO u (name) VALUES (?)", &[text("a")]));
    assert_eq!(error.code, ErrorCode::DataConstraint);
    // SQLITE_CONSTRAINT_UNIQUE extended code, SQLite's message verbatim.
    assert_eq!(error.detail("sqliteCode"), Some("2067"));
    assert!(
        error.message.contains("UNIQUE constraint failed"),
        "{}",
        error.message
    );

    let error = err(db.query("SELECT * FROM no_such_table", &[]));
    assert_eq!(error.code, ErrorCode::DataQueryFailed);
    assert_eq!(error.detail("sqliteCode"), Some("1"));
    assert_eq!(error.message, "no such table: no_such_table");

    let error = err(db.query("SELEC 1", &[]));
    assert_eq!(error.code, ErrorCode::DataQueryFailed);
    assert!(error.detail("sqliteCode").is_some());
}

#[test]
fn foreign_keys_are_enforced() {
    let db = memory(2);
    let row = db
        .query_one("PRAGMA foreign_keys", &[])
        .expect("pragma")
        .expect("row");
    assert_eq!(row.columns()[0].1, SqlValue::Integer(1));
    let row = db
        .query_one("PRAGMA busy_timeout", &[])
        .expect("pragma")
        .expect("row");
    assert_eq!(row.columns()[0].1, SqlValue::Integer(5000));

    db.execute("CREATE TABLE parent (id INTEGER PRIMARY KEY)", &[])
        .expect("parent");
    db.execute(
        "CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES parent(id))",
        &[],
    )
    .expect("child");
    let error = err(db.execute(
        "INSERT INTO child (parent_id) VALUES (?)",
        &[SqlValue::Integer(404)],
    ));
    assert_eq!(error.code, ErrorCode::DataConstraint);
    assert_eq!(error.detail("sqliteCode"), Some("787")); // CONSTRAINT_FOREIGNKEY
}

#[test]
fn transaction_commit_rollback_and_modes() {
    let db = memory(2);
    db.execute("CREATE TABLE t (x INTEGER)", &[])
        .expect("create");

    let value = db
        .transaction(TransactionMode::Immediate, |tx| {
            tx.execute("INSERT INTO t VALUES (?)", &[SqlValue::Integer(1)])?;
            Ok(42)
        })
        .expect("commit");
    assert_eq!(value, 42);

    let error = err(db.transaction(TransactionMode::Deferred, |tx| {
        tx.execute("INSERT INTO t VALUES (?)", &[SqlValue::Integer(2)])?;
        Err::<(), _>(KianError::new(ErrorCode::HandlerError, "boom"))
    }));
    assert_eq!(error.code, ErrorCode::HandlerError);
    assert_eq!(error.message, "boom");

    db.transaction(TransactionMode::Exclusive, |tx| {
        tx.execute("INSERT INTO t VALUES (?)", &[SqlValue::Integer(3)])?;
        Ok(())
    })
    .expect("exclusive commit");
    assert_eq!(TransactionMode::default(), TransactionMode::Immediate);

    let rows = db.query("SELECT x FROM t ORDER BY x", &[]).expect("select");
    let values: Vec<_> = rows.iter().map(|row| row.get("x").cloned()).collect();
    assert_eq!(
        values,
        vec![Some(SqlValue::Integer(1)), Some(SqlValue::Integer(3))]
    );
}

#[test]
fn nested_transaction_is_a_savepoint() {
    let db = memory(1);
    db.execute("CREATE TABLE t (x INTEGER)", &[])
        .expect("create");
    db.transaction(TransactionMode::Immediate, |tx| {
        tx.execute("INSERT INTO t VALUES (1)", &[])?;
        // Inner failure rolls back to the savepoint only; outer continues.
        let inner = tx.transaction(|inner| {
            inner.execute("INSERT INTO t VALUES (2)", &[])?;
            Err::<(), _>(KianError::new(ErrorCode::HandlerError, "inner boom"))
        });
        assert_eq!(err(inner).message, "inner boom");
        tx.transaction(|inner| {
            inner.execute("INSERT INTO t VALUES (3)", &[])?;
            inner.transaction(|innermost| {
                innermost.execute("INSERT INTO t VALUES (4)", &[])?;
                Ok(())
            })
        })?;
        tx.execute("INSERT INTO t VALUES (5)", &[])?;
        Ok(())
    })
    .expect("outer commit");

    // Inner success inside an outer rollback is rolled back too.
    let _ = db.transaction(TransactionMode::Immediate, |tx| {
        tx.transaction(|inner| {
            inner.execute("INSERT INTO t VALUES (6)", &[])?;
            Ok(())
        })?;
        Err::<(), _>(KianError::new(ErrorCode::HandlerError, "outer boom"))
    });

    let rows = db.query("SELECT x FROM t ORDER BY x", &[]).expect("select");
    let values: Vec<_> = rows.iter().map(|row| row.get("x").cloned()).collect();
    assert_eq!(
        values,
        vec![
            Some(SqlValue::Integer(1)),
            Some(SqlValue::Integer(3)),
            Some(SqlValue::Integer(4)),
            Some(SqlValue::Integer(5)),
        ]
    );
}

#[test]
fn pool_exhaustion_and_close_inside_transaction() {
    let db = memory(1);
    db.execute("CREATE TABLE t (x INTEGER)", &[])
        .expect("create");
    db.transaction(TransactionMode::Immediate, |tx| {
        tx.execute("INSERT INTO t VALUES (1)", &[])?;
        // Re-entrant transaction with the only connection checked out:
        // pool exhausted, not a deadlock. Same for a plain query.
        let error = err(db.transaction(TransactionMode::Immediate, |_| Ok(())));
        assert_eq!(error.code, ErrorCode::DataPoolExhausted);
        let error = err(db.query("SELECT x FROM t", &[]));
        assert_eq!(error.code, ErrorCode::DataPoolExhausted);
        // Closing from inside the transaction is invalid; pool stays open.
        let error = err(db.close());
        assert_eq!(error.code, ErrorCode::DataInvalid);
        assert_eq!(error.message, "Cannot close database inside a transaction.");
        Ok(())
    })
    .expect("outer transaction still commits");
    assert!(!db.is_closed());
    let rows = db.query("SELECT x FROM t", &[]).expect("select after");
    assert_eq!(rows.len(), 1);
}

#[test]
fn memory_database_is_shared_across_the_pool_and_private() {
    let db = memory(2);
    db.execute("CREATE TABLE t (x INTEGER)", &[])
        .expect("create");
    db.execute("INSERT INTO t VALUES (7)", &[]).expect("insert");
    db.transaction(TransactionMode::Immediate, |tx| {
        // tx holds one connection; db.query uses the other one and sees
        // the same in-memory database (shared cache), not a private one.
        let via_tx = tx.query_one("SELECT x FROM t", &[])?.expect("row");
        assert_eq!(via_tx.get("x"), Some(&SqlValue::Integer(7)));
        let via_pool = db.query_one("SELECT x FROM t", &[])?.expect("row");
        assert_eq!(via_pool.get("x"), Some(&SqlValue::Integer(7)));
        Ok(())
    })
    .expect("transaction");

    // A second :memory: Database is a different, empty database.
    let other = memory(1);
    let error = err(other.query("SELECT x FROM t", &[]));
    assert_eq!(error.code, ErrorCode::DataQueryFailed);
}

#[test]
fn file_database_persists_and_uses_wal() {
    let temp = TempDb::new();
    {
        let db = Database::open(temp.path_str(), PoolConfig::default()).expect("open file");
        let row = db
            .query_one("PRAGMA journal_mode", &[])
            .expect("pragma")
            .expect("row");
        assert_eq!(row.columns()[0].1, text("wal"));
        let row = db
            .query_one("PRAGMA synchronous", &[])
            .expect("pragma")
            .expect("row");
        assert_eq!(row.columns()[0].1, SqlValue::Integer(1)); // NORMAL
        db.execute("CREATE TABLE t (x TEXT)", &[]).expect("create");
        db.execute("INSERT INTO t VALUES (?)", &[text("persisted")])
            .expect("insert");
        db.close().expect("close");
    }
    let db = Database::open(temp.path_str(), PoolConfig::default()).expect("reopen file");
    let row = db
        .query_one("SELECT x FROM t", &[])
        .expect("select")
        .expect("row");
    assert_eq!(row.get("x"), Some(&text("persisted")));
    db.close().expect("close");
}

#[test]
fn close_is_idempotent_and_use_after_close_is_data_closed() {
    let db = memory(2);
    db.execute("CREATE TABLE t (x INTEGER)", &[])
        .expect("create");
    db.close().expect("first close");
    db.close().expect("second close is fine");
    assert!(db.is_closed());
    assert_eq!(err(db.query("SELECT 1", &[])).code, ErrorCode::DataClosed);
    assert_eq!(
        err(db.execute("INSERT INTO t VALUES (1)", &[])).code,
        ErrorCode::DataClosed
    );
    assert_eq!(
        err(db.transaction(TransactionMode::Immediate, |_| Ok(()))).code,
        ErrorCode::DataClosed
    );
}

#[test]
fn capability_registration() {
    assert_eq!(
        DATA_CAPABILITIES,
        [
            "data.sql",
            "data.sqlite",
            "data.migrations",
            "data.typed_queries"
        ]
    );
    let mut registry = builtin_registry();
    assert!(!registry.has("data.sql"));
    register_data_capabilities(&mut registry).expect("register");
    assert!(registry.has("data.sql"));
    assert!(registry.has("data.sqlite"));
    assert!(registry.has("data.migrations"));
    registry.require("data.sql").expect("require");
    let error = err(register_data_capabilities(&mut registry));
    assert_eq!(error.code, ErrorCode::CapabilityDuplicate);
}

// --- Slice 7 re-review vectors (FireFox parity review, group msg 421).
// The same vectors run in the TypeScript edition's test/data.test.ts.
// (The transaction-facade-expiry vector is TypeScript-only: in Rust the
// borrow checker makes a stored facade unrepresentable.)

#[test]
fn integer_parameters_bind_as_integer_not_real() {
    let db = memory(2);
    let probe = |value: SqlValue| {
        db.query_one("SELECT typeof(?) AS t, ? AS v", &[value.clone(), value])
            .expect("probe")
            .expect("row")
    };
    let row = probe(SqlValue::Integer(2));
    assert_eq!(row.get("t"), Some(&text("integer")));
    assert_eq!(row.get("v"), Some(&SqlValue::Integer(2)));
    let row = probe(SqlValue::Integer(0));
    assert_eq!(row.get("t"), Some(&text("integer")));
    assert_eq!(row.get("v"), Some(&SqlValue::Integer(0)));
    let row = probe(SqlValue::Integer(9_007_199_254_740_992));
    assert_eq!(row.get("t"), Some(&text("integer")));
    assert_eq!(
        row.get("v"),
        Some(&SqlValue::Integer(9_007_199_254_740_992))
    );
    let row = probe(SqlValue::Real(1e21));
    assert_eq!(row.get("t"), Some(&text("real")));
    assert_eq!(row.get("v"), Some(&SqlValue::Real(1e21)));
    let row = probe(SqlValue::Real(2.5));
    assert_eq!(row.get("t"), Some(&text("real")));
    let row = probe(SqlValue::Integer(i64::MIN));
    assert_eq!(row.get("t"), Some(&text("integer")));
    assert_eq!(row.get("v"), Some(&SqlValue::Integer(i64::MIN)));
}

#[test]
fn changes_only_for_insert_update_delete_never_stale() {
    let db = memory(2);
    db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, v INTEGER)", &[])
        .expect("create");
    assert_eq!(
        db.execute("INSERT INTO t (v) VALUES (1)", &[])
            .expect("ins")
            .changes,
        1
    );
    assert_eq!(
        db.execute(
            "WITH x AS (SELECT 2 AS v) INSERT INTO t (v) SELECT v FROM x RETURNING id",
            &[],
        )
        .expect("with insert")
        .changes,
        1
    );
    assert_eq!(
        db.execute(
            "WITH x AS (SELECT 9 AS v) UPDATE t SET v = (SELECT v FROM x) RETURNING id",
            &[],
        )
        .expect("with update")
        .changes,
        2
    );
    assert_eq!(
        db.execute(
            "WITH x AS (SELECT 1 AS id) DELETE FROM t WHERE id IN (SELECT id FROM x) RETURNING id",
            &[],
        )
        .expect("with delete")
        .changes,
        1
    );
    let rowid = db
        .execute("INSERT INTO t (v) VALUES (3)", &[])
        .expect("ins")
        .last_insert_rowid;
    for sql in [
        "PRAGMA foreign_keys = ON",
        "PRAGMA journal_mode = WAL",
        "EXPLAIN INSERT INTO t (v) VALUES (4)",
        "CREATE TABLE u (x INTEGER)",
        "SELECT * FROM t",
    ] {
        let result = db.execute(sql, &[]).expect(sql);
        assert_eq!(result.changes, 0, "{sql}");
        assert_eq!(result.last_insert_rowid, rowid, "{sql}");
    }
    // REPLACE is not in the canonical changes set: changes = 0 (its
    // last_insert_rowid still moves, as SQLite reports it, both editions).
    assert_eq!(
        db.execute("REPLACE INTO t (id, v) VALUES (1, 5)", &[])
            .expect("replace")
            .changes,
        0
    );
    assert_eq!(
        db.execute(
            "WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM cnt WHERE x < 3) \
             INSERT INTO t (v) SELECT x FROM cnt",
            &[],
        )
        .expect("recursive with insert")
        .changes,
        3
    );
    assert_eq!(
        db.execute("UPDATE t SET v = 0 WHERE id = 404", &[])
            .expect("upd")
            .changes,
        0
    );
    assert_eq!(
        db.execute("DELETE FROM t WHERE id = 404", &[])
            .expect("del")
            .changes,
        0
    );
    // Direct DML only: trigger and FK-cascade side effects do not count.
    db.execute("CREATE TABLE src (id INTEGER PRIMARY KEY)", &[])
        .expect("src");
    db.execute("CREATE TABLE log (v INTEGER)", &[])
        .expect("log");
    db.execute(
        "CREATE TRIGGER trg AFTER INSERT ON src BEGIN \
         INSERT INTO log VALUES (1); INSERT INTO log VALUES (2); END",
        &[],
    )
    .expect("trigger");
    assert_eq!(
        db.execute("INSERT INTO src VALUES (1)", &[])
            .expect("ins")
            .changes,
        1
    );
    db.execute("CREATE TABLE parent (id INTEGER PRIMARY KEY)", &[])
        .expect("parent");
    db.execute(
        "CREATE TABLE child (id INTEGER PRIMARY KEY, \
         pid INTEGER REFERENCES parent(id) ON DELETE CASCADE)",
        &[],
    )
    .expect("child");
    db.execute("INSERT INTO parent VALUES (1)", &[])
        .expect("parent row");
    db.execute("INSERT INTO child VALUES (1, 1)", &[])
        .expect("child 1");
    db.execute("INSERT INTO child VALUES (2, 1)", &[])
        .expect("child 2");
    assert_eq!(
        db.execute("DELETE FROM parent WHERE id = 1", &[])
            .expect("cascade delete")
            .changes,
        1
    );
    let row = db
        .query_one("SELECT count(*) AS c FROM child", &[])
        .expect("count")
        .expect("row");
    assert_eq!(row.get("c"), Some(&SqlValue::Integer(0)));
}

#[test]
fn lifo_pool_temp_tables_and_pragmas_are_connection_scoped() {
    let db = memory(2);
    db.execute("CREATE TEMP TABLE temp_t (v INTEGER)", &[])
        .expect("temp create");
    db.execute("INSERT INTO temp_t VALUES (7)", &[])
        .expect("temp insert");
    let row = db
        .query_one("SELECT v FROM temp_t", &[])
        .expect("temp select")
        .expect("row");
    assert_eq!(row.get("v"), Some(&SqlValue::Integer(7)));
    db.execute("PRAGMA foreign_keys = OFF", &[])
        .expect("fk off");
    let row = db
        .query_one("PRAGMA foreign_keys", &[])
        .expect("fk")
        .expect("row");
    assert_eq!(row.columns()[0].1, SqlValue::Integer(0));
    db.execute("PRAGMA foreign_keys = ON", &[]).expect("fk on");
    let row = db
        .query_one("PRAGMA foreign_keys", &[])
        .expect("fk")
        .expect("row");
    assert_eq!(row.columns()[0].1, SqlValue::Integer(1));
}

#[test]
fn deferred_fk_commit_failure_rolls_back_pool_recovers() {
    let db = memory(2);
    db.execute("CREATE TABLE parent (id INTEGER PRIMARY KEY)", &[])
        .expect("parent");
    db.execute(
        "CREATE TABLE child (id INTEGER PRIMARY KEY, pid INTEGER REFERENCES parent(id) \
         DEFERRABLE INITIALLY DEFERRED)",
        &[],
    )
    .expect("child");
    let error = err(db.transaction(TransactionMode::Immediate, |tx| {
        tx.execute("INSERT INTO child VALUES (1, 404)", &[])?;
        Ok(())
    }));
    assert_eq!(error.code, ErrorCode::DataConstraint);
    let row = db
        .query_one("SELECT count(*) AS c FROM child", &[])
        .expect("count")
        .expect("row");
    assert_eq!(row.get("c"), Some(&SqlValue::Integer(0)));
    // The connection is clean again: the next transaction works.
    db.transaction(TransactionMode::Immediate, |tx| {
        tx.execute("INSERT INTO parent VALUES (404)", &[])?;
        tx.execute("INSERT INTO child VALUES (1, 404)", &[])?;
        Ok(())
    })
    .expect("recovery transaction");
    let row = db
        .query_one("SELECT count(*) AS c FROM child", &[])
        .expect("count")
        .expect("row");
    assert_eq!(row.get("c"), Some(&SqlValue::Integer(1)));
}

#[test]
fn validation_faults_win_over_prepare_faults() {
    let db = memory(2);
    db.execute("CREATE TABLE t (v INTEGER)", &[])
        .expect("create");
    let error = err(db.query("SELECT * FROM missing WHERE x = ?", &[]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.detail("expected"), Some("1"));
    assert_eq!(error.detail("actual"), Some("0"));
    let error = err(db.query(
        "SELECT * FROM missing WHERE x = @x",
        &[SqlValue::Integer(1)],
    ));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert!(
        error.message.contains("Named parameters"),
        "{}",
        error.message
    );
    assert_eq!(error.detail("expected"), Some("0"));
    assert_eq!(error.detail("actual"), Some("1"));
    let error = err(db.execute("SELECT * FROM missing; SELECT 2", &[]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.message, "Only one SQL statement is allowed.");
    let error = err(db.query(
        "SELECT * FROM missing WHERE x = ?",
        &[SqlValue::Real(f64::NAN)],
    ));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.message, "Numeric parameter must be finite.");
    let error = err(db.query("SELEC ? ?", &[SqlValue::Integer(1)]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.detail("expected"), Some("2"));
    assert_eq!(error.detail("actual"), Some("1"));
    let error = err(db.query("BEGIN1", &[]));
    assert_eq!(error.code, ErrorCode::DataQueryFailed);
    let error = err(db.query("SELECT ?0", &[]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.detail("expected"), Some("0"));
    assert_eq!(error.detail("actual"), Some("0"));
    let error = err(db.query("SELECT ?0", &[SqlValue::Integer(1)]));
    assert_eq!(error.detail("actual"), Some("1"));
    let error = err(db.execute("INSERT INTO t VALUES (1)\0garbage", &[]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.message, "SQL must not contain NUL characters.");
    let row = db
        .query_one("SELECT count(*) AS c FROM t", &[])
        .expect("count")
        .expect("row");
    assert_eq!(row.get("c"), Some(&SqlValue::Integer(0)));
    // First fault in scan order wins.
    let error = err(db.query("SELECT 1; SELECT @x", &[SqlValue::Integer(1)]));
    assert_eq!(error.message, "Only one SQL statement is allowed.");
    let error = err(db.execute("BEGIN @x", &[]));
    assert!(
        error.message.contains("Transaction control (BEGIN)"),
        "{}",
        error.message
    );
}

#[test]
fn trigger_body_begin_end_columns_case_second_statement() {
    let db = memory(2);
    db.execute("CREATE TABLE src (x INTEGER)", &[])
        .expect("src");
    db.execute("CREATE TABLE log (\"end\" INTEGER, \"begin\" INTEGER)", &[])
        .expect("log");
    db.execute(
        "CREATE TRIGGER trg AFTER INSERT ON src BEGIN \
         INSERT INTO log(end, begin) VALUES (NEW.x, NEW.x + 1); \
         INSERT INTO log(end) VALUES (CASE WHEN NEW.x > 0 THEN 100 ELSE 200 END); \
         END",
        &[],
    )
    .expect("trigger");
    db.execute("INSERT INTO src VALUES (5)", &[])
        .expect("insert");
    let rows = db
        .query("SELECT end, begin FROM log ORDER BY rowid", &[])
        .expect("log rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].get("end"), Some(&SqlValue::Integer(5)));
    assert_eq!(rows[0].get("begin"), Some(&SqlValue::Integer(6)));
    assert_eq!(rows[1].get("end"), Some(&SqlValue::Integer(100)));
    assert_eq!(rows[1].get("begin"), Some(&SqlValue::Null));
    // WHEN clause with its own CASE ... END before the body BEGIN.
    db.execute(
        "CREATE TRIGGER trg_when AFTER INSERT ON src \
         WHEN CASE WHEN NEW.x > 10 THEN 1 ELSE 0 END \
         BEGIN INSERT INTO log(end) VALUES (999); END",
        &[],
    )
    .expect("when-case trigger");
    db.execute("INSERT INTO src VALUES (20)", &[])
        .expect("insert 20");
    let row = db
        .query_one("SELECT count(*) AS c FROM log WHERE end = 999", &[])
        .expect("count")
        .expect("row");
    assert_eq!(row.get("c"), Some(&SqlValue::Integer(1)));
    // A second statement after the trigger's END is not silently ignored.
    let error = err(db.execute(
        "CREATE TRIGGER trg2 AFTER INSERT ON src BEGIN \
         INSERT INTO log(end) VALUES (1); END; SELECT 1",
        &[],
    ));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.message, "Only one SQL statement is allowed.");
}

#[test]
fn file_uri_paths_rejected_open_failed_details() {
    for path in ["file:x?mode=memory", "FILE:x", "file:/tmp/x.db?mode=ro"] {
        let error = err(Database::open(path, PoolConfig::default()));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{path}");
        assert_eq!(error.detail("key"), Some("path"));
    }
    // A directory cannot be opened.
    let dir = std::env::temp_dir();
    let error = err(Database::open(
        dir.to_str().expect("temp dir is UTF-8"),
        PoolConfig {
            pool_size: 2,
            ..PoolConfig::default()
        },
    ));
    assert_eq!(error.code, ErrorCode::DataOpenFailed);
    assert_eq!(error.detail("path"), dir.to_str());
    assert!(error.detail("sqliteCode").is_some());
    // A corrupt file fails at open (pragma stage), not first query.
    let temp = TempDb::new();
    std::fs::write(&temp.path, "not a database at all".repeat(10)).expect("write corrupt");
    let error = err(Database::open(
        temp.path_str(),
        PoolConfig {
            pool_size: 2,
            ..PoolConfig::default()
        },
    ));
    assert_eq!(error.code, ErrorCode::DataOpenFailed);
    assert_eq!(error.detail("path"), Some(temp.path_str()));
    assert!(error.detail("sqliteCode").is_some());
}

#[test]
fn close_from_another_thread_mid_transaction_rejected() {
    use std::sync::{mpsc, Arc};
    let db = Arc::new(memory(2));
    db.execute("CREATE TABLE t (v INTEGER)", &[])
        .expect("create");
    let (inside_tx, inside_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let worker_db = Arc::clone(&db);
    let worker = std::thread::spawn(move || {
        worker_db
            .transaction(TransactionMode::Immediate, |tx| {
                tx.execute("INSERT INTO t VALUES (1)", &[])?;
                inside_tx.send(()).expect("signal inside");
                release_rx.recv().expect("wait for release");
                Ok(())
            })
            .expect("worker transaction commits")
    });
    inside_rx.recv().expect("worker is inside its transaction");
    let error = err(db.close());
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.message, "Cannot close database inside a transaction.");
    assert!(!db.is_closed());
    release_tx.send(()).expect("release worker");
    worker.join().expect("worker thread");
    let row = db
        .query_one("SELECT count(*) AS c FROM t", &[])
        .expect("count")
        .expect("row");
    assert_eq!(row.get("c"), Some(&SqlValue::Integer(1)));
    db.close().expect("close after transaction");
}

#[test]
fn shared_parity_vectors_empty_order_modes_privacy() {
    let db = memory(2);
    db.execute("CREATE TABLE t (s TEXT, b BLOB)", &[])
        .expect("create");
    db.execute(
        "INSERT INTO t VALUES (?, ?)",
        &[text(""), SqlValue::Blob(Vec::new())],
    )
    .expect("insert empty");
    let row = db
        .query_one("SELECT s, b, s IS NULL AS sn, b IS NULL AS bn FROM t", &[])
        .expect("select")
        .expect("row");
    assert_eq!(row.get("s"), Some(&text("")));
    assert_eq!(row.get("b"), Some(&SqlValue::Blob(Vec::new())));
    assert_eq!(row.get("sn"), Some(&SqlValue::Integer(0)));
    assert_eq!(row.get("bn"), Some(&SqlValue::Integer(0)));
    // RETURNING through query().
    db.execute("CREATE TABLE r (id INTEGER PRIMARY KEY, v TEXT)", &[])
        .expect("r");
    let rows = db
        .query("INSERT INTO r (v) VALUES (?) RETURNING id, v", &[text("x")])
        .expect("returning");
    assert_eq!(rows[0].get("v"), Some(&text("x")));
    // Exact constraint code.
    db.execute("CREATE TABLE u (email TEXT UNIQUE)", &[])
        .expect("u");
    db.execute("INSERT INTO u VALUES ('a@x')", &[])
        .expect("insert");
    let error = err(db.execute("INSERT INTO u VALUES ('a@x')", &[]));
    assert_eq!(error.detail("sqliteCode"), Some("2067"));
    // $name and ?2 carry expected/actual details.
    for sql in ["SELECT $name", "SELECT ?2", "SELECT @name", "SELECT :name"] {
        let error = err(db.query(sql, &[SqlValue::Integer(1)]));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{sql}");
        assert_eq!(error.detail("expected"), Some("0"), "{sql}");
        assert_eq!(error.detail("actual"), Some("1"), "{sql}");
    }
    // Transaction modes.
    for mode in [
        TransactionMode::Deferred,
        TransactionMode::Immediate,
        TransactionMode::Exclusive,
    ] {
        db.transaction(mode, |tx| {
            tx.execute("INSERT INTO r (v) VALUES ('mode')", &[])?;
            Ok(())
        })
        .expect("mode transaction");
    }
    // :memory: is private per Database.
    let other = memory(1);
    let error = err(other.query("SELECT * FROM t", &[]));
    assert_eq!(error.code, ErrorCode::DataQueryFailed);
    // File database pragma readbacks, custom busy timeout.
    let temp = TempDb::new();
    let file = Database::open(
        temp.path_str(),
        PoolConfig {
            pool_size: 2,
            busy_timeout_ms: 1234,
        },
    )
    .expect("open file");
    let row = file
        .query_one("PRAGMA busy_timeout", &[])
        .expect("pragma")
        .expect("row");
    assert_eq!(row.columns()[0].1, SqlValue::Integer(1234));
    let row = file
        .query_one("PRAGMA synchronous", &[])
        .expect("pragma")
        .expect("row");
    assert_eq!(row.columns()[0].1, SqlValue::Integer(1));
    let row = file
        .query_one("PRAGMA journal_mode", &[])
        .expect("pragma")
        .expect("row");
    assert_eq!(row.columns()[0].1, text("wal"));
    let row = file
        .query_one("PRAGMA foreign_keys", &[])
        .expect("pragma")
        .expect("row");
    assert_eq!(row.columns()[0].1, SqlValue::Integer(1));
    file.close().expect("close file");
}

#[test]
fn big_last_insert_rowid_pool_exhausted_message_remediation() {
    let db = memory(1);
    db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY)", &[])
        .expect("create");
    let result = db
        .execute(
            "INSERT INTO t (id) VALUES (?)",
            &[SqlValue::Integer(9_007_199_254_740_993)],
        )
        .expect("insert big id");
    assert_eq!(result.changes, 1);
    assert_eq!(result.last_insert_rowid, 9_007_199_254_740_993);
    let mut exhausted = None;
    db.transaction(TransactionMode::Immediate, |_tx| {
        exhausted = Some(err(db.transaction(TransactionMode::Immediate, |_| Ok(()))));
        Ok(())
    })
    .expect("outer transaction");
    let exhausted = exhausted.expect("captured error");
    assert_eq!(exhausted.code, ErrorCode::DataPoolExhausted);
    assert_eq!(exhausted.message, "All pooled connections are busy.");
    assert_eq!(
        exhausted.remediation.as_deref(),
        Some("Increase the pool size or finish the open transaction first.")
    );
}

#[test]
fn amendment2_bom_whitespace_non_ascii_idents_params() {
    let db = memory(2);
    db.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, v INTEGER)", &[])
        .expect("create t");
    // Leading BOM is whitespace in the scanner (SQLite skips it too):
    // tx-control is still rejected, DML verb/changes are seen.
    for sql in ["\u{FEFF}BEGIN", "\u{FEFF}COMMIT", "\u{FEFF}ROLLBACK"] {
        let error = err(db.execute(sql, &[]));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{sql:?}");
        assert!(error.message.contains("Transaction control"), "{sql:?}");
    }
    assert_eq!(
        db.execute("\u{FEFF}INSERT INTO t (v) VALUES (1)", &[])
            .expect("bom insert")
            .changes,
        1
    );
    // BOM before CREATE TRIGGER is one statement, not a false multi.
    db.execute("CREATE TABLE src (x INTEGER)", &[])
        .expect("src");
    db.execute("CREATE TABLE log (v INTEGER)", &[])
        .expect("log");
    db.execute(
        "\u{FEFF}CREATE TRIGGER trg_bom AFTER INSERT ON src BEGIN INSERT INTO log VALUES (NEW.x); END",
        &[],
    )
    .expect("bom trigger");
    db.execute("INSERT INTO src VALUES (3)", &[])
        .expect("src 3");
    assert_eq!(
        db.query_one("SELECT v FROM log", &[])
            .expect("log row")
            .expect("row")
            .get("v"),
        Some(&SqlValue::Integer(3))
    );
    // SQLite whitespace only [space \t\n\f\r]: NBSP is an identifier
    // character and VT is not whitespace, so neither reaches the
    // tx-control guard; both are prepare-time syntax errors.
    assert_eq!(
        err(db.execute("\u{00A0}BEGIN", &[])).code,
        ErrorCode::DataQueryFailed
    );
    assert_eq!(
        err(db.execute("\u{000B}BEGIN", &[])).code,
        ErrorCode::DataQueryFailed
    );
    // Non-ASCII CTE names tokenize as one identifier: verb is INSERT.
    assert_eq!(
        db.execute(
            "WITH é AS (SELECT 2 AS v) INSERT INTO t (v) SELECT v FROM é",
            &[]
        )
        .expect("cte é")
        .changes,
        1
    );
    assert_eq!(
        db.execute(
            "WITH aé AS (SELECT 3 AS v) INSERT INTO t (v) SELECT v FROM aé",
            &[]
        )
        .expect("cte aé")
        .changes,
        1
    );
    // Digit-start and non-ASCII named params: data.invalid, never NULL.
    for sql in [
        "SELECT @1",
        "SELECT :123",
        "SELECT $1",
        "SELECT @é",
        "SELECT :é",
        "SELECT $é1",
    ] {
        let error = err(db.query(sql, &[]));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{sql}");
        assert!(error.message.contains("Named parameters"), "{sql}");
        assert_eq!(error.detail("expected"), Some("0"), "{sql}");
        assert_eq!(error.detail("actual"), Some("0"), "{sql}");
    }
    let error = err(db.query("SELECT @1", &[SqlValue::Integer(1)]));
    assert_eq!(error.detail("expected"), Some("0"));
    assert_eq!(error.detail("actual"), Some("1"));
    // REPLACE: changes = 0 but last_insert_rowid moves when the
    // conflict physically deletes + re-inserts; VALUES: changes = 0.
    // So `changes` is not a general "did anything change" measure.
    db.execute(
        "CREATE TABLE u (id INTEGER PRIMARY KEY, email TEXT UNIQUE)",
        &[],
    )
    .expect("u");
    let before = db
        .execute("INSERT INTO u VALUES (1, 'a@x')", &[])
        .expect("insert u");
    let replaced = db
        .execute("REPLACE INTO u VALUES (2, 'a@x')", &[])
        .expect("replace");
    assert_eq!(replaced.changes, 0);
    assert_eq!(before.last_insert_rowid, 1);
    assert_eq!(replaced.last_insert_rowid, 2);
    assert_eq!(
        db.query_one("SELECT id FROM u", &[])
            .expect("u row")
            .expect("row")
            .get("id"),
        Some(&SqlValue::Integer(2))
    );
    let values = db.execute("VALUES (1), (2)", &[]).expect("values");
    assert_eq!(values.changes, 0);
    assert_eq!(values.last_insert_rowid, replaced.last_insert_rowid);
    // Bare column named end inside CASE in a trigger body is an
    // identifier (THEN end ELSE / ELSE end), not a CASE closer.
    db.execute("CREATE TABLE vals (\"end\" INTEGER)", &[])
        .expect("vals");
    db.execute("INSERT INTO vals VALUES (42)", &[]).expect("42");
    db.execute(
        "CREATE TRIGGER trg_end AFTER INSERT ON src BEGIN \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN end ELSE 0 END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x < 0 THEN 0 ELSE end END FROM vals; \
         INSERT INTO log(v) VALUES (7); END",
        &[],
    )
    .expect("trg_end");
    db.execute("INSERT INTO src VALUES (1)", &[])
        .expect("src 1");
    let logged: Vec<SqlValue> = db
        .query("SELECT v FROM log ORDER BY rowid", &[])
        .expect("log rows")
        .iter()
        .map(|row| row.get("v").expect("v").clone())
        .collect();
    // trg_bom fires too (inserts NEW.x = 1).
    assert_eq!(
        logged,
        vec![
            SqlValue::Integer(3),
            SqlValue::Integer(42),
            SqlValue::Integer(42),
            SqlValue::Integer(7),
            SqlValue::Integer(1),
        ]
    );
    db.close().expect("close");
    // Unicode file path opens normally (byte-wise file: check).
    let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "kian-data-unicode-{}-{}",
        std::process::id(),
        unique
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("ééé.db");
    let unicode = Database::open(
        path.to_str().expect("utf8 path"),
        PoolConfig {
            pool_size: 2,
            ..PoolConfig::default()
        },
    )
    .expect("open unicode path");
    unicode
        .execute("CREATE TABLE t (v INTEGER)", &[])
        .expect("create");
    unicode
        .execute("INSERT INTO t VALUES (9)", &[])
        .expect("insert");
    assert_eq!(
        unicode
            .query_one("SELECT v FROM t", &[])
            .expect("row")
            .expect("row")
            .get("v"),
        Some(&SqlValue::Integer(9))
    );
    unicode.close().expect("close unicode");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn amendment3_bom_any_token_dollar_params_by_like_columns() {
    let db = memory(2);
    db.execute("CREATE TABLE t (v INTEGER)", &[]).expect("t");
    // BOM is skipped at the start of any token, not only at offset 0:
    // tx-control stays rejected, the DML verb/changes are seen, and a
    // trailing BOM after the semicolon is trivia, not a 2nd statement.
    for sql in [
        " \u{FEFF}BEGIN",
        "\u{FEFF}\u{FEFF}BEGIN",
        "/*x*/\u{FEFF}BEGIN",
        "--x\n\u{FEFF}BEGIN",
        " \u{FEFF}COMMIT",
    ] {
        let error = err(db.execute(sql, &[]));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{sql:?}");
        assert!(error.message.contains("Transaction control"), "{sql:?}");
    }
    assert_eq!(
        db.execute(" \u{FEFF}INSERT INTO t VALUES (1)", &[])
            .expect("bom insert")
            .changes,
        1
    );
    assert_eq!(
        db.execute("\u{FEFF}\u{FEFF}INSERT INTO t VALUES (2)", &[])
            .expect("double bom insert")
            .changes,
        1
    );
    assert_eq!(
        db.query_one("SELECT \u{FEFF}3 AS v", &[])
            .expect("bom select")
            .expect("row")
            .get("v"),
        Some(&SqlValue::Integer(3))
    );
    assert_eq!(
        db.query_one("SELECT 4 AS v;\u{FEFF}", &[])
            .expect("trailing bom")
            .expect("row")
            .get("v"),
        Some(&SqlValue::Integer(4))
    );
    // $-start named params are parameters too: data.invalid, never NULL.
    for sql in [
        "SELECT $$",
        "SELECT @$",
        "SELECT :$",
        "SELECT @$$",
        "SELECT :$$",
        "SELECT $$$",
    ] {
        let error = err(db.query(sql, &[]));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{sql}");
        assert!(error.message.contains("Named parameters"), "{sql}");
        assert_eq!(error.detail("expected"), Some("0"), "{sql}");
        assert_eq!(error.detail("actual"), Some("0"), "{sql}");
    }
    // by/like/glob/regexp/match are valid column names: THEN by END
    // closes the CASE (the statement after it must not be swallowed),
    // while ORDER/GROUP/PARTITION BY end and <operand> [NOT] LIKE/GLOB
    // end / <pattern> ESCAPE end keep end as the operand.
    db.execute("CREATE TABLE src (x INTEGER)", &[])
        .expect("src");
    db.execute("CREATE TABLE log (v INTEGER)", &[])
        .expect("log");
    db.execute(
        "CREATE TABLE vals (\"by\" INTEGER, \"like\" INTEGER, \"glob\" INTEGER, \
         \"regexp\" INTEGER, \"match\" INTEGER, \"end\" INTEGER)",
        &[],
    )
    .expect("vals");
    db.execute("INSERT INTO vals VALUES (11, 22, 33, 44, 55, 6)", &[])
        .expect("vals row");
    db.execute(
        "CREATE TRIGGER trg_a3 AFTER INSERT ON src BEGIN \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN like END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN glob END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN regexp END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN match END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN NOT like END FROM vals; \
         INSERT INTO log(v) SELECT end FROM vals ORDER BY end; \
         INSERT INTO log(v) SELECT end FROM vals GROUP BY end; \
         INSERT INTO log(v) SELECT row_number() OVER (PARTITION BY end) FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN by LIKE end THEN 1 ELSE 2 END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN by NOT LIKE end THEN 3 ELSE 4 END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN by GLOB end THEN 5 ELSE 6 END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN by LIKE like ESCAPE end THEN 7 ELSE 8 END FROM vals; \
         INSERT INTO log(v) VALUES (99); END",
        &[],
    )
    .expect("trg_a3");
    db.execute("INSERT INTO src VALUES (1)", &[])
        .expect("src 1");
    let logged: Vec<Option<SqlValue>> = db
        .query("SELECT v FROM log ORDER BY rowid", &[])
        .expect("log rows")
        .iter()
        .map(|row| row.get("v").cloned())
        .collect();
    assert_eq!(
        logged,
        [11, 22, 33, 44, 55, 0, 6, 6, 1, 2, 3, 6, 8, 99]
            .iter()
            .map(|v| Some(SqlValue::Integer(*v)))
            .collect::<Vec<_>>()
    );
    // A table named end inside a trigger body: FROM end / INTO end.
    db.execute("CREATE TABLE src2 (x INTEGER)", &[])
        .expect("src2");
    db.execute("CREATE TABLE \"end\" (x INTEGER)", &[])
        .expect("end table");
    db.execute("INSERT INTO \"end\" VALUES (70)", &[])
        .expect("end 70");
    db.execute(
        "CREATE TRIGGER trg_a3b AFTER INSERT ON src2 BEGIN \
         INSERT INTO log(v) SELECT x FROM end; \
         INSERT INTO end VALUES (77); \
         INSERT INTO log(v) VALUES (100); END",
        &[],
    )
    .expect("trg_a3b");
    db.execute("INSERT INTO src2 VALUES (1)", &[])
        .expect("src2 1");
    let logged: Vec<Option<SqlValue>> = db
        .query("SELECT v FROM log ORDER BY rowid", &[])
        .expect("log rows")
        .iter()
        .map(|row| row.get("v").cloned())
        .collect();
    assert_eq!(
        logged[logged.len() - 2..],
        [Some(SqlValue::Integer(70)), Some(SqlValue::Integer(100))]
    );
    let ends: Vec<Option<SqlValue>> = db
        .query("SELECT x FROM \"end\" ORDER BY rowid", &[])
        .expect("end rows")
        .iter()
        .map(|row| row.get("x").cloned())
        .collect();
    assert_eq!(
        ends,
        vec![Some(SqlValue::Integer(70)), Some(SqlValue::Integer(77))]
    );
    db.close().expect("close");
    // INDEXED BY end (index named end) inside a trigger body.
    let db2 = memory(2);
    db2.execute("CREATE TABLE src (x INTEGER)", &[])
        .expect("src");
    db2.execute("CREATE TABLE log (v INTEGER)", &[])
        .expect("log");
    db2.execute("CREATE TABLE vals (\"by\" INTEGER, \"end\" INTEGER)", &[])
        .expect("vals");
    db2.execute("INSERT INTO vals VALUES (11, 66)", &[])
        .expect("vals row");
    db2.execute("CREATE INDEX \"end\" ON vals (\"by\")", &[])
        .expect("index end");
    db2.execute(
        "CREATE TRIGGER trg_a3c AFTER INSERT ON src BEGIN \
         INSERT INTO log(v) SELECT end FROM vals INDEXED BY end; \
         INSERT INTO log(v) VALUES (5); END",
        &[],
    )
    .expect("trg_a3c");
    db2.execute("INSERT INTO src VALUES (1)", &[])
        .expect("src 1");
    let logged: Vec<Option<SqlValue>> = db2
        .query("SELECT v FROM log ORDER BY rowid", &[])
        .expect("log rows")
        .iter()
        .map(|row| row.get("v").cloned())
        .collect();
    assert_eq!(
        logged,
        vec![Some(SqlValue::Integer(66)), Some(SqlValue::Integer(5))]
    );
    db2.close().expect("close db2");
}

#[test]
fn amendment4_like_glob_column_as_pattern_escape_before_case_end() {
    let db = memory(2);
    db.execute("CREATE TABLE src (x INTEGER)", &[])
        .expect("src");
    db.execute("CREATE TABLE log (v)", &[]).expect("log");
    db.execute(
        "CREATE TABLE vals (\"by\" TEXT, \"like\" TEXT, \"glob\" TEXT, \"end\" TEXT)",
        &[],
    )
    .expect("vals");
    db.execute("INSERT INTO vals VALUES ('1x', '!', '1*', 'a%')", &[])
        .expect("vals row");
    db.execute("CREATE TABLE \"end\" (x INTEGER)", &[])
        .expect("end table");
    db.execute("INSERT INTO \"end\" VALUES (70)", &[])
        .expect("end 70");
    // A like/glob column as the pattern or escape-char right before
    // the CASE-closing END: that END closes the CASE (it is not the
    // pattern), so the next trigger statement is not swallowed.
    // like LIKE end keeps end as the pattern; COLLATE end / JOIN end
    // / UPDATE end keep end as the collation/table name.
    db.execute(
        "CREATE TRIGGER trg_a4 AFTER INSERT ON src BEGIN \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by LIKE '1%' ESCAPE like END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by LIKE like END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by NOT LIKE like END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by GLOB glob END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN 'a' COLLATE nocase END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN 'a' COLLATE end END FROM vals; \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN like LIKE end END FROM vals; \
         INSERT INTO log(v) SELECT x FROM vals JOIN end ON end.x = 70; \
         UPDATE end SET x = 71; \
         INSERT INTO log(v) SELECT x FROM end; \
         INSERT INTO log(v) VALUES (99); END",
        &[],
    )
    .expect("trg_a4");
    db.execute("INSERT INTO src VALUES (1)", &[])
        .expect("src 1");
    let logged: Vec<Option<SqlValue>> = db
        .query("SELECT v FROM log ORDER BY rowid", &[])
        .expect("log rows")
        .iter()
        .map(|row| row.get("v").cloned())
        .collect();
    assert_eq!(
        logged,
        vec![
            Some(SqlValue::Integer(1)),
            Some(SqlValue::Integer(0)),
            Some(SqlValue::Integer(1)),
            Some(SqlValue::Integer(1)),
            Some(text("a")),
            Some(text("a")),
            Some(SqlValue::Integer(0)),
            Some(SqlValue::Integer(70)),
            Some(SqlValue::Integer(71)),
            Some(SqlValue::Integer(99)),
        ]
    );
    // A second statement after such a trigger is rejected, not
    // silently swallowed (identical in both editions).
    let error = err(db.execute(
        "CREATE TRIGGER trg_a4x AFTER INSERT ON src BEGIN \
         INSERT INTO log(v) SELECT CASE WHEN NEW.x > 0 THEN by LIKE '1%' ESCAPE like END FROM vals; \
         INSERT INTO log(v) VALUES (123); END; \
         INSERT INTO log(v) VALUES (124)",
        &[],
    ));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.message, "Only one SQL statement is allowed.");
    let logged: Vec<Option<SqlValue>> = db
        .query("SELECT v FROM log ORDER BY rowid", &[])
        .expect("log rows after")
        .iter()
        .map(|row| row.get("v").cloned())
        .collect();
    assert_eq!(logged[logged.len() - 1], Some(SqlValue::Integer(99)));
    db.close().expect("close");
}

// --- Slice 8 vectors (migrations; same list as the TypeScript edition):
// apply two, rerun skips, incremental third, failing migration rolls
// back, invalid/duplicate id, empty statements, unknown applied id,
// empty list, closed database, capability registration.

fn migration(id: &str, statements: &[&str]) -> Migration {
    Migration {
        id: id.to_string(),
        statements: statements.iter().map(|sql| sql.to_string()).collect(),
    }
}

fn applied_rows(db: &Database) -> Vec<(Option<SqlValue>, Option<SqlValue>)> {
    db.query("SELECT id, seq FROM _kian_migrations ORDER BY seq", &[])
        .expect("tracking rows")
        .iter()
        .map(|row| (row.get("id").cloned(), row.get("seq").cloned()))
        .collect()
}

#[test]
fn migrations_apply_rerun_skip_and_incremental() {
    let db = memory(2);
    let first_two = [
        migration(
            "001_create_users",
            &["CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)"],
        ),
        migration(
            "002_seed_users",
            &[
                "INSERT INTO users (name) VALUES ('ali')",
                "CREATE TABLE posts (id INTEGER PRIMARY KEY)",
            ],
        ),
    ];
    let result = db.migrate(&first_two).expect("apply two");
    assert_eq!(result.applied, ["001_create_users", "002_seed_users"]);
    assert!(result.skipped.is_empty());
    // Table + insert are visible; tracking rows carry seq 1/2.
    let row = db
        .query_one("SELECT name FROM users", &[])
        .expect("users")
        .expect("seeded row");
    assert_eq!(row.get("name"), Some(&text("ali")));
    assert_eq!(
        applied_rows(&db),
        vec![
            (Some(text("001_create_users")), Some(SqlValue::Integer(1))),
            (Some(text("002_seed_users")), Some(SqlValue::Integer(2))),
        ]
    );

    // Re-running the same list applies nothing.
    let result = db.migrate(&first_two).expect("rerun");
    assert!(result.applied.is_empty());
    assert_eq!(result.skipped, ["001_create_users", "002_seed_users"]);

    // Incremental: only the new third migration applies (seq 3).
    let three = [
        first_two[0].clone(),
        first_two[1].clone(),
        migration(
            "003_add_email",
            &["ALTER TABLE users ADD COLUMN email TEXT"],
        ),
    ];
    let result = db.migrate(&three).expect("incremental third");
    assert_eq!(result.applied, ["003_add_email"]);
    assert_eq!(result.skipped, ["001_create_users", "002_seed_users"]);
    assert_eq!(
        applied_rows(&db)[2],
        (Some(text("003_add_email")), Some(SqlValue::Integer(3)))
    );
    db.execute("INSERT INTO users (name, email) VALUES ('a', 'a@x')", &[])
        .expect("email column exists");
}

#[test]
fn migrations_failing_second_rolls_back_first_stays_third_not_attempted() {
    let db = memory(2);
    let error = err(db.migrate(&[
        migration("001_ok", &["CREATE TABLE ok_t (x INTEGER)"]),
        migration(
            "002_bad",
            &[
                "CREATE TABLE bad_t (x INTEGER)",
                "INSERT INTO bad_t VALUES (1)",
                "INSERT INTO missing_t VALUES (1)",
            ],
        ),
        migration("003_never", &["CREATE TABLE never_t (x INTEGER)"]),
    ]));
    // The original executor error propagates unchanged.
    assert_eq!(error.code, ErrorCode::DataQueryFailed);
    assert_eq!(error.message, "no such table: missing_t");
    // First stays applied; the failing migration's DDL/DML and tracking
    // row rolled back; the third was not attempted.
    db.execute("INSERT INTO ok_t VALUES (1)", &[])
        .expect("first migration table exists");
    assert_eq!(
        err(db.query("SELECT x FROM bad_t", &[])).code,
        ErrorCode::DataQueryFailed
    );
    assert_eq!(
        err(db.query("SELECT x FROM never_t", &[])).code,
        ErrorCode::DataQueryFailed
    );
    assert_eq!(
        applied_rows(&db),
        vec![(Some(text("001_ok")), Some(SqlValue::Integer(1)))]
    );
    // A `?` placeholder is the executor's count-mismatch data.invalid,
    // and that migration rolls back too.
    let error = err(db.migrate(&[
        migration("001_ok", &["CREATE TABLE ok_t (x INTEGER)"]),
        migration(
            "002_param",
            &[
                "CREATE TABLE param_t (x INTEGER)",
                "INSERT INTO param_t VALUES (?)",
            ],
        ),
    ]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.detail("expected"), Some("1"));
    assert_eq!(error.detail("actual"), Some("0"));
    assert_eq!(
        err(db.query("SELECT x FROM param_t", &[])).code,
        ErrorCode::DataQueryFailed
    );
    assert_eq!(applied_rows(&db).len(), 1);
}

#[test]
fn migrations_list_validation() {
    let db = memory(1);
    for id in [
        "",
        "-leading",
        ".leading",
        "_leading",
        "has space",
        "slash/id",
        "é",
    ] {
        let error = err(db.migrate(&[migration(id, &["CREATE TABLE t (x INTEGER)"])]));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{id:?}");
        assert_eq!(error.message, "Migration id is invalid.", "{id:?}");
        assert_eq!(error.detail("key"), Some("id"), "{id:?}");
    }
    // 128 chars is the maximum; 129 is invalid.
    let longest = "a".repeat(128);
    let too_long = "a".repeat(129);
    let error = err(db.migrate(&[migration(&too_long, &["CREATE TABLE t (x INTEGER)"])]));
    assert_eq!(error.message, "Migration id is invalid.");
    // An invalid list creates no tracking table.
    assert_eq!(
        err(db.query("SELECT id FROM _kian_migrations", &[])).code,
        ErrorCode::DataQueryFailed
    );
    db.migrate(&[migration(&longest, &["CREATE TABLE t (x INTEGER)"])])
        .expect("128-char id applies");

    // Duplicate id (checked before the duplicate's statements).
    let db = memory(1);
    let error = err(db.migrate(&[
        migration("001_a", &["CREATE TABLE a (x INTEGER)"]),
        migration("001_a", &[]),
    ]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.message, "Migration ids must be unique.");
    assert_eq!(error.detail("key"), Some("id"));

    // Empty statements.
    let error = err(db.migrate(&[migration("001_a", &[])]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(
        error.message,
        "Migration statements must be a non-empty list."
    );
    assert_eq!(error.detail("key"), Some("statements"));
    assert_eq!(
        err(db.query("SELECT id FROM _kian_migrations", &[])).code,
        ErrorCode::DataQueryFailed
    );

    // First defect in list order wins.
    let error = err(db.migrate(&[
        migration("001_a", &[]),
        migration("bad id", &["CREATE TABLE b (x INTEGER)"]),
    ]));
    assert_eq!(error.detail("key"), Some("statements"));
}

#[test]
fn migrations_unknown_applied_empty_list_and_closed() {
    let db = memory(1);
    // Empty list is valid: creates the tracking table, nothing applied.
    let result = db.migrate(&[]).expect("empty list");
    assert!(result.applied.is_empty());
    assert!(result.skipped.is_empty());
    assert!(applied_rows(&db).is_empty());

    db.migrate(&[
        migration("001_a", &["CREATE TABLE a (x INTEGER)"]),
        migration("002_b", &["CREATE TABLE b (x INTEGER)"]),
    ])
    .expect("apply two");
    // An applied id absent from the list fails before applying anything
    // new; the first unknown id in seq order is reported.
    let error = err(db.migrate(&[migration("003_c", &["CREATE TABLE c (x INTEGER)"])]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(
        error.message,
        "Applied migration is not in the migration list."
    );
    assert_eq!(error.detail("key"), Some("id"));
    assert_eq!(error.detail("migration"), Some("001_a"));
    assert_eq!(
        err(db.query("SELECT x FROM c", &[])).code,
        ErrorCode::DataQueryFailed
    );
    // Rule 3 still applies to an empty list.
    let error = err(db.migrate(&[]));
    assert_eq!(error.detail("migration"), Some("001_a"));

    // Closed database: validation first, then data.closed.
    let closed = memory(1);
    closed.close().expect("close");
    let error = err(closed.migrate(&[migration("bad id", &["CREATE TABLE t (x INTEGER)"])]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.message, "Migration id is invalid.");
    let error = err(closed.migrate(&[migration("001_a", &["CREATE TABLE t (x INTEGER)"])]));
    assert_eq!(error.code, ErrorCode::DataClosed);
    assert_eq!(error.message, "Database is closed.");
    let error = err(closed.migrate(&[]));
    assert_eq!(error.code, ErrorCode::DataClosed);
}

#[test]
fn migrations_capability_registered() {
    assert!(DATA_CAPABILITIES.contains(&"data.migrations"));
    let mut registry = builtin_registry();
    assert!(!registry.has("data.migrations"));
    register_data_capabilities(&mut registry).expect("register");
    assert!(registry.has("data.migrations"));
    registry.require("data.migrations").expect("require");
}

// --- Slice 9 typed-query vectors (18 mirrored vectors, 2026-12-28).
// The same vectors run in the TypeScript edition's test/data.test.ts.
// Canonical schema, field order fixed: id integer, name string, score
// number nullable, tag string with default "none".
fn typed_schema() -> Schema {
    Schema::object(vec![
        ("id", Schema::integer()),
        ("name", Schema::string()),
        ("score", Schema::number().nullable()),
        (
            "tag",
            Schema::string()
                .default(Value::String("none".to_string()))
                .expect("default"),
        ),
    ])
    .expect("schema")
}

fn typed_object(id: f64, name: &str, score: Value, tag: &str) -> Value {
    Value::Object(vec![
        ("id".to_string(), Value::Number(id)),
        ("name".to_string(), Value::String(name.to_string())),
        ("score".to_string(), score),
        ("tag".to_string(), Value::String(tag.to_string())),
    ])
}

fn typed_err(db: &Database, sql: &str) -> KianError {
    err(db.query_typed(sql, &[], &typed_schema()))
}

fn assert_typed_details(
    error: &KianError,
    error_count: &str,
    first_path: &str,
    first_code: &str,
    row: &str,
) {
    assert_eq!(error.code, ErrorCode::ValidationFailed);
    assert_eq!(error.detail("errorCount"), Some(error_count));
    assert_eq!(error.detail("firstPath"), Some(first_path));
    assert_eq!(error.detail("firstCode"), Some(first_code));
    assert_eq!(error.detail("row"), Some(row));
}

#[test]
fn typed_happy_path_determinism_empty_and_query_one() {
    let db = memory(2);
    let schema = typed_schema();
    // Vector 1: exact objects in row order, default applied where the
    // tag column is absent, NULL score preserved. (One statement cannot
    // omit a column per row, so the absent-column row is its own select.)
    let run = || {
        let mut rows = db
            .query_typed(
                "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag",
                &[],
                &schema,
            )
            .expect("typed");
        rows.extend(
            db.query_typed("SELECT 2 AS id, 'b' AS name, NULL AS score", &[], &schema)
                .expect("typed default"),
        );
        rows
    };
    assert_eq!(
        run(),
        vec![
            typed_object(1.0, "a", Value::Number(1.5), "x"),
            typed_object(2.0, "b", Value::Null, "none"),
        ]
    );
    // Vector 2: rerun is identical.
    assert_eq!(run(), run());
    // Params go through the same executor path.
    assert_eq!(
        db.query_typed(
            "SELECT ? AS id, ? AS name, ? AS score, ? AS tag",
            &[
                SqlValue::Integer(3),
                text("c"),
                SqlValue::Real(2.5),
                text("y"),
            ],
            &schema,
        )
        .expect("typed params"),
        vec![typed_object(3.0, "c", Value::Number(2.5), "y")]
    );
    // Vector 10: empty result.
    assert!(db
        .query_typed(
            "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag WHERE 0",
            &[],
            &schema,
        )
        .expect("typed empty")
        .is_empty());
    assert_eq!(
        db.query_one_typed(
            "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag WHERE 0",
            &[],
            &schema,
        )
        .expect("typed one empty"),
        None
    );
    db.close().expect("close");
}

#[test]
fn typed_no_coercion_unknown_missing_null_case_sensitivity() {
    let db = memory(2);
    // Vector 3: TEXT '1' is not an integer.
    assert_typed_details(
        &typed_err(
            &db,
            "SELECT '1' AS id, 'a' AS name, 1.5 AS score, 'x' AS tag",
        ),
        "1",
        "id",
        "validation.type",
        "0",
    );
    // Vector 4: INTEGER 7 is not a string.
    assert_typed_details(
        &typed_err(&db, "SELECT 1 AS id, 7 AS name, 1.5 AS score, 'x' AS tag"),
        "1",
        "name",
        "validation.type",
        "0",
    );
    // Vector 5: unknown column.
    assert_typed_details(
        &typed_err(
            &db,
            "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag, 9 AS extra",
        ),
        "1",
        "extra",
        "validation.unknown_field",
        "0",
    );
    // Vector 6: missing required column.
    assert_typed_details(
        &typed_err(&db, "SELECT 1 AS id, 1.5 AS score, 'x' AS tag"),
        "1",
        "name",
        "validation.required",
        "0",
    );
    // Vector 7: NULL into a non-nullable field.
    assert_typed_details(
        &typed_err(
            &db,
            "SELECT 1 AS id, NULL AS name, 1.5 AS score, 'x' AS tag",
        ),
        "1",
        "name",
        "validation.type",
        "0",
    );
    // Vector 18: column names are case-sensitive; ID is unknown and id
    // is missing, first defect in slice-2 order is the required id.
    assert_typed_details(
        &typed_err(&db, "SELECT 1 AS ID, 'a' AS name, 1.5 AS score, 'x' AS tag"),
        "2",
        "id",
        "validation.required",
        "0",
    );
    db.close().expect("close");
}

#[test]
fn typed_duplicate_second_row_query_one_blob_bounds() {
    let db = memory(2);
    let schema = typed_schema();
    // Vector 8: duplicate columns rejected before schema validation,
    // even when the duplicated values would fail the schema, and even
    // with no rows (the check uses the statement's column list).
    for sql in [
        "SELECT 1 AS id, 2 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag",
        "SELECT 'x' AS id, 'y' AS id, 'a' AS name, 1.5 AS score, 'x' AS tag",
        "SELECT 1 AS id, 2 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag WHERE 0",
    ] {
        let error = typed_err(&db, sql);
        assert_eq!(error.code, ErrorCode::DataInvalid, "{sql}");
        assert_eq!(
            error.message,
            "Duplicate column names are not allowed in typed queries."
        );
        assert_eq!(error.detail("key"), Some("columns"));
    }
    // Vector 9: second-row failure reports row 1, no partial result.
    assert_typed_details(
        &typed_err(
            &db,
            "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag \
             UNION ALL SELECT 2, NULL, 2.5, 'y'",
        ),
        "1",
        "name",
        "validation.type",
        "1",
    );
    // Vector 11: query_one_typed validates the first row only.
    assert_eq!(
        db.query_one_typed(
            "SELECT 1 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag \
             UNION ALL SELECT 2, NULL, 2.5, 'y'",
            &[],
            &schema,
        )
        .expect("typed one"),
        Some(typed_object(1.0, "a", Value::Number(1.5), "x"))
    );
    let error = err(db.query_one_typed(
        "SELECT 2 AS id, NULL AS name, 2.5 AS score, 'y' AS tag \
         UNION ALL SELECT 1, 'a', 1.5, 'x'",
        &[],
        &schema,
    ));
    assert_eq!(error.detail("row"), Some("0"));
    assert_eq!(error.detail("firstPath"), Some("name"));
    // Vector 12: BLOB is never decoded into a string.
    assert_typed_details(
        &typed_err(
            &db,
            "SELECT 1 AS id, x'00ff' AS name, 1.5 AS score, 'x' AS tag",
        ),
        "1",
        "name",
        "validation.type",
        "0",
    );
    // Vector 13: 2^53 is a range failure, 2^53-1 is exact, REAL -0 is 0.
    assert_typed_details(
        &typed_err(
            &db,
            "SELECT 9007199254740992 AS id, 'a' AS name, 1.5 AS score, 'x' AS tag",
        ),
        "1",
        "id",
        "validation.range",
        "0",
    );
    let bounded = db
        .query_one_typed(
            "SELECT 9007199254740991 AS id, 'a' AS name, -0.0 AS score, 'x' AS tag",
            &[],
            &schema,
        )
        .expect("typed bounded")
        .expect("one row");
    assert_eq!(bounded.get("id"), Some(&Value::Number(9007199254740991.0)));
    match bounded.get("score") {
        Some(Value::Number(score)) => assert_eq!(score.to_bits(), 0.0f64.to_bits()),
        other => panic!("expected numeric score, got {other:?}"),
    }
    // Beyond-bound INTEGER into a number (not just integer) field is
    // also range, never a lossy float; into a string field it stays
    // type; a BLOB into a boolean field is type. Same in the TS edition.
    let mixed = Schema::object(vec![
        ("amount", Schema::number()),
        ("label", Schema::string()),
        ("flag", Schema::boolean()),
    ])
    .expect("mixed schema");
    let error = err(db.query_typed(
        "SELECT 9007199254740992 AS amount, 'a' AS label, 1 AS flag",
        &[],
        &mixed,
    ));
    assert_eq!(error.detail("firstCode"), Some("validation.range"));
    assert_eq!(error.detail("firstPath"), Some("amount"));
    let error = err(db.query_typed(
        "SELECT 1.5 AS amount, 9007199254740992 AS label, 1 AS flag",
        &[],
        &mixed,
    ));
    assert_eq!(error.detail("firstCode"), Some("validation.type"));
    assert_eq!(error.detail("firstPath"), Some("label"));
    let error = err(db.query_typed(
        "SELECT 1.5 AS amount, 'a' AS label, x'01' AS flag",
        &[],
        &mixed,
    ));
    assert_eq!(error.detail("firstCode"), Some("validation.type"));
    assert_eq!(error.detail("firstPath"), Some("flag"));
    // A dotted field name keeps its escaped path in the range error.
    let dotted = Schema::object(vec![("a.b", Schema::integer())]).expect("dotted schema");
    let error = err(db.query_typed("SELECT 9007199254740992 AS \"a.b\"", &[], &dotted));
    assert_eq!(error.detail("firstCode"), Some("validation.range"));
    assert_eq!(error.detail("firstPath"), Some("a\\.b"));
    db.close().expect("close");
}

#[test]
fn typed_capability_executor_errors_sql_precedence_closed() {
    let db = memory(2);
    let schema = typed_schema();
    // Vector 14: capability list, exact order.
    assert_eq!(
        DATA_CAPABILITIES,
        [
            "data.sql",
            "data.sqlite",
            "data.migrations",
            "data.typed_queries"
        ]
    );
    let mut registry = builtin_registry();
    register_data_capabilities(&mut registry).expect("register");
    assert!(registry.has("data.typed_queries"));
    // Vector 15: executor errors unchanged from raw query.
    let error = err(db.query_typed("SELECT :id AS id", &[SqlValue::Integer(1)], &schema));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.detail("expected"), Some("0"));
    assert_eq!(error.detail("actual"), Some("1"));
    assert_eq!(typed_err(&db, "BEGIN").code, ErrorCode::DataInvalid);
    assert_eq!(
        typed_err(&db, "SELECT 1 AS id; SELECT 2 AS id").code,
        ErrorCode::DataInvalid
    );
    // A SQL error outranks validation.
    assert_eq!(
        typed_err(&db, "SELECT 'x' AS id FROM no_such_table").code,
        ErrorCode::DataQueryFailed
    );
    db.close().expect("close");
    // Vector 16: closed database.
    let error = err(db.query_typed("SELECT 1 AS id, 'a' AS name, 1.5 AS score", &[], &schema));
    assert_eq!(error.code, ErrorCode::DataClosed);
    assert_eq!(error.message, "Database is closed.");
}

#[test]
fn typed_queries_inside_transactions() {
    let db = memory(2);
    let schema = typed_schema();
    db.execute(
        "CREATE TABLE t (id INTEGER, name TEXT, score REAL, tag TEXT)",
        &[],
    )
    .expect("create");
    // Vector 17: sees the uncommitted row; rollback removes it. (Facade
    // expiry is TS-only: in Rust the borrow checker makes a stored
    // facade unrepresentable.)
    let outcome: Result<(), KianError> = db.transaction(TransactionMode::Immediate, |tx| {
        tx.execute("INSERT INTO t VALUES (1, 'a', 1.5, 'x')", &[])?;
        assert_eq!(
            tx.query_typed("SELECT * FROM t", &[], &schema)?,
            vec![typed_object(1.0, "a", Value::Number(1.5), "x")]
        );
        assert_eq!(
            tx.query_one_typed("SELECT * FROM t", &[], &schema)?,
            Some(typed_object(1.0, "a", Value::Number(1.5), "x"))
        );
        Err(KianError::new(ErrorCode::HandlerError, "roll back"))
    });
    assert!(outcome.is_err());
    assert!(db
        .query_typed("SELECT * FROM t", &[], &schema)
        .expect("typed after rollback")
        .is_empty());
    // Nested savepoint facade gets the same methods.
    db.transaction(TransactionMode::Immediate, |tx| {
        tx.execute("INSERT INTO t VALUES (2, 'b', NULL, 'y')", &[])?;
        tx.transaction(|inner| {
            assert_eq!(inner.query_typed("SELECT * FROM t", &[], &schema)?.len(), 1);
            Ok(())
        })
    })
    .expect("nested typed");
    assert_eq!(
        db.query_typed("SELECT * FROM t", &[], &schema)
            .expect("typed after commit")
            .len(),
        1
    );
    db.close().expect("close");
}

// --- Slice 8 amendment vectors (Sam review): transaction control in a
// migration is rejected before any statement of that migration runs.
// The same vectors run in the TypeScript edition's test/data.test.ts.
#[test]
fn migrations_transaction_control_rejected_before_execution() {
    let create = "CREATE TABLE t1 (v INTEGER)";
    let cases: Vec<(Vec<&str>, &str)> = vec![
        // COMMIT mid-migration, before a failing statement (Sam's vector).
        (
            vec![create, "COMMIT", "INSERT INTO missing_t VALUES (1)"],
            "COMMIT",
        ),
        (vec![create, "ROLLBACK"], "ROLLBACK"),
        // Trailing COMMIT / END (SQLite's COMMIT synonym).
        (vec![create, "COMMIT"], "COMMIT"),
        (vec![create, "COMMIT TRANSACTION"], "COMMIT"),
        (vec![create, "END TRANSACTION"], "END"),
        (vec![create, "BEGIN IMMEDIATE"], "BEGIN"),
        (vec![create, "SAVEPOINT s", "RELEASE s"], "SAVEPOINT"),
        (vec![create, "RELEASE s"], "RELEASE"),
        (vec![create, "RELEASE SAVEPOINT s"], "RELEASE"),
        (vec![create, "ROLLBACK TO s"], "ROLLBACK"),
        // Detection: comments, BOM, whitespace and case before the keyword.
        (vec![create, "-- note\ncommit"], "COMMIT"),
        (vec![create, "/* note */ COMMIT"], "COMMIT"),
        (vec![create, "\u{FEFF}COMMIT"], "COMMIT"),
        (vec![create, "  CoMmIt"], "COMMIT"),
    ];
    for (statements, keyword) in cases {
        let db = memory(2);
        let error = err(db.migrate(&[migration("001_tx", &statements)]));
        assert_eq!(error.code, ErrorCode::DataInvalid, "{statements:?}");
        assert_eq!(
            error.message,
            format!("Transaction control ({keyword}) is not allowed in a migration statement."),
            "{statements:?}"
        );
        // Nothing of the migration ran: no t1, tracking untouched.
        let tables: Vec<Option<SqlValue>> = db
            .query(
                "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
                &[],
            )
            .expect("tables")
            .iter()
            .map(|row| row.get("name").cloned())
            .collect();
        assert_eq!(
            tables,
            vec![Some(text("_kian_migrations"))],
            "{statements:?}"
        );
        assert!(applied_rows(&db).is_empty(), "{statements:?}");
    }

    // A multi-statement string hiding COMMIT is the executor's
    // one-statement data.invalid, also with no partial state.
    let multi = memory(2);
    let error = err(multi.migrate(&[migration(
        "001_multi",
        &["CREATE TABLE t1 (v INTEGER); COMMIT"],
    )]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    assert_eq!(error.message, "Only one SQL statement is allowed.");
    assert_eq!(
        err(multi.query("SELECT v FROM t1", &[])).code,
        ErrorCode::DataQueryFailed
    );
    assert!(applied_rows(&multi).is_empty());

    // Earlier migrations stay applied; the rejected one leaves nothing.
    let db = memory(2);
    let error = err(db.migrate(&[
        migration("001_ok", &["CREATE TABLE ok_t (v INTEGER)"]),
        migration("002_tx", &[create, "COMMIT"]),
        migration("003_later", &["CREATE TABLE later_t (v INTEGER)"]),
    ]));
    assert_eq!(error.code, ErrorCode::DataInvalid);
    db.execute("INSERT INTO ok_t VALUES (1)", &[])
        .expect("first migration table exists");
    assert_eq!(
        err(db.query("SELECT v FROM t1", &[])).code,
        ErrorCode::DataQueryFailed
    );
    assert_eq!(
        err(db.query("SELECT v FROM later_t", &[])).code,
        ErrorCode::DataQueryFailed
    );
    assert_eq!(
        applied_rows(&db),
        vec![(Some(text("001_ok")), Some(SqlValue::Integer(1)))]
    );
    // Already-applied migrations are skipped without re-scanning their
    // (never executed) statements.
    let result = db
        .migrate(&[migration("001_ok", &["COMMIT"])])
        .expect("skipped without re-scan");
    assert!(result.applied.is_empty());
    assert_eq!(result.skipped, ["001_ok"]);

    // No false positives: columns/literals named like the keywords and a
    // trigger's BEGIN...END apply normally.
    let fine = memory(2);
    let result = fine
        .migrate(&[migration(
            "001_fine",
            &[
                "CREATE TABLE t (\"commit\" INTEGER, begin TEXT, release TEXT)",
                "INSERT INTO t VALUES (1, 'COMMIT', 'ROLLBACK')",
                "CREATE TABLE log (v TEXT)",
                "CREATE TRIGGER trg AFTER INSERT ON t BEGIN INSERT INTO log VALUES (NEW.begin); END",
            ],
        )])
        .expect("keyword-named columns apply");
    assert_eq!(result.applied, ["001_fine"]);
    let row = fine
        .query_one("SELECT \"commit\" AS c, begin AS b FROM t", &[])
        .expect("row")
        .expect("one row");
    assert_eq!(row.get("b"), Some(&text("COMMIT")));
}

#[test]
fn transaction_never_executes_after_successful_close() {
    // Kiwi review: checkout + registration must be atomic vs close().
    // A transaction completing fully before close() starts is fine;
    // executing after close() has succeeded is the defect.
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Barrier};
    for _ in 0..100 {
        let db = Arc::new(memory(1));
        db.execute("CREATE TABLE t (x INTEGER)", &[])
            .expect("create");
        let executed_after_close = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(Barrier::new(2));
        let tx_db = Arc::clone(&db);
        let tx_barrier = Arc::clone(&barrier);
        let flag = Arc::clone(&executed_after_close);
        let tx = std::thread::spawn(move || {
            tx_barrier.wait();
            let flag = Arc::clone(&flag);
            let db_ref = Arc::clone(&tx_db);
            tx_db.transaction(TransactionMode::Immediate, |tx| {
                if db_ref.is_closed() {
                    flag.store(true, Ordering::SeqCst);
                }
                tx.execute("INSERT INTO t VALUES (1)", &[])?;
                Ok(())
            })
        });
        barrier.wait();
        let close = db.close();
        let tx_result = tx.join().expect("tx thread");
        assert!(
            !executed_after_close.load(Ordering::SeqCst),
            "transaction executed after close succeeded"
        );
        if close.is_err() {
            // Transaction registered first: close rejected, pool open.
            assert_eq!(err(close).code, ErrorCode::DataInvalid);
            assert!(tx_result.is_ok());
            db.close().expect("close after transaction");
        } else if tx_result.is_err() {
            assert_eq!(err(tx_result).code, ErrorCode::DataClosed);
        }
    }
}

#[test]
fn concurrent_migrate_applies_once_and_skips() {
    // Kiwi review: concurrent migrate() calls serialize; the second
    // skips what the first applied instead of re-executing.
    use std::sync::{Arc, Barrier};
    let db = Arc::new(memory(4));
    let migrations = vec![migration(
        "001_once",
        &["CREATE TABLE t (x INTEGER)", "INSERT INTO t VALUES (1)"],
    )];
    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let db = Arc::clone(&db);
        let barrier = Arc::clone(&barrier);
        let migrations = migrations.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            db.migrate(&migrations)
        }));
    }
    let results: Vec<_> = handles
        .into_iter()
        .map(|h| h.join().expect("migrate thread").expect("migrate ok"))
        .collect();
    let applied: usize = results.iter().map(|r| r.applied.len()).sum();
    let skipped: usize = results.iter().map(|r| r.skipped.len()).sum();
    assert_eq!((applied, skipped), (1, 1));
    let row = db
        .query_one("SELECT COUNT(*) AS n FROM t", &[])
        .expect("count")
        .expect("one row");
    assert_eq!(row.get("n"), Some(&SqlValue::Integer(1)));
}
