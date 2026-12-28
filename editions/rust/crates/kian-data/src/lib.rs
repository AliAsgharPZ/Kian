//! Kian data layer (Rust edition), slices 7-9: a synchronous SQL executor
//! on SQLite, plus migrations and typed queries. Zero external crates: FFI goes directly to
//! the system `libsqlite3` (a documented host facility; see `build.rs`
//! for how it is located). `unsafe` is confined to this crate;
//! `kian-core` keeps `#![forbid(unsafe_code)]` and is the only dependency
//! (errors and the capability registry).
//!
//! Observable behavior matches the TypeScript edition's `@kian/data`:
//! one statement per call, bare positional `?` parameters only (named
//! `@name`/`:name`/`$name` and numbered `?NNN` parameters are rejected),
//! raw SQL verbatim (no rewriting, no ORM), pooled connections opened
//! eagerly, `transaction()` checks out one connection for the whole
//! closure and nested `tx.transaction()` is a savepoint. Validation
//! (scan, parameter count, parameter types) happens before prepare in
//! both editions, pool checkout is LIFO in both (so TEMP tables and
//! PRAGMA settings, which are connection-scoped, behave identically),
//! and `changes` is reported only for INSERT/UPDATE/DELETE.

mod ffi;

use ffi::*;
use kian_core::{
    validate, CapabilityRegistry, ErrorCode, FieldError, FieldErrorCode, KianError, Result, Schema,
    Value,
};
use std::cell::Cell;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::marker::PhantomData;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::ThreadId;
use std::time::{SystemTime, UNIX_EPOCH};

/// Capabilities this crate provides; register with
/// [`register_data_capabilities`].
pub const DATA_CAPABILITIES: [&str; 4] = [
    "data.sql",
    "data.sqlite",
    "data.migrations",
    "data.typed_queries",
];

/// Register [`DATA_CAPABILITIES`] as supported. A duplicate registration
/// is the core registry's `capability.duplicate`, unchanged.
pub fn register_data_capabilities(registry: &mut CapabilityRegistry) -> Result<()> {
    for name in DATA_CAPABILITIES {
        registry.register(name, true)?;
    }
    Ok(())
}

/// Pool sizing for [`Database::open`]. Defaults: 4 connections, 5000 ms
/// busy timeout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolConfig {
    /// Connections in the pool, 1..=64.
    pub pool_size: usize,
    /// SQLite busy timeout per connection, 0..=2^31-1 milliseconds.
    pub busy_timeout_ms: i64,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            pool_size: 4,
            busy_timeout_ms: 5000,
        }
    }
}

/// A SQLite value: `NULL`, integer, real, text or blob.
#[derive(Debug, Clone, PartialEq)]
pub enum SqlValue {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

/// One result row: ordered `(column name, value)` pairs. Duplicate column
/// names are kept in order; [`Row::get`] returns the last one.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    columns: Vec<(String, SqlValue)>,
}

impl Row {
    /// Value of column `name` (the last one if the name repeats).
    pub fn get(&self, name: &str) -> Option<&SqlValue> {
        self.columns
            .iter()
            .rev()
            .find(|(column, _)| column == name)
            .map(|(_, value)| value)
    }

    /// All `(name, value)` pairs in column order.
    pub fn columns(&self) -> &[(String, SqlValue)] {
        &self.columns
    }

    pub fn len(&self) -> usize {
        self.columns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.columns.is_empty()
    }
}

/// Result of [`Database::execute`] / [`Transaction::execute`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecuteResult {
    /// Rows inserted/updated/deleted by an INSERT/UPDATE/DELETE
    /// statement; 0 for every other statement, never stale.
    pub changes: i64,
    /// Rowid of the most recent successful INSERT on that connection.
    pub last_insert_rowid: i64,
}

/// One migration for [`Database::migrate`]: a stable `id` and the SQL
/// statements to run, in order, in its own immediate transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    pub id: String,
    pub statements: Vec<String>,
}

/// Result of [`Database::migrate`]: ids applied by this call and ids
/// already applied before it, each in supplied-list order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MigrationResult {
    pub applied: Vec<String>,
    pub skipped: Vec<String>,
}

/// Transaction locking mode for [`Database::transaction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransactionMode {
    Deferred,
    #[default]
    Immediate,
    Exclusive,
}

impl TransactionMode {
    fn begin_sql(self) -> &'static str {
        match self {
            TransactionMode::Deferred => "BEGIN DEFERRED",
            TransactionMode::Immediate => "BEGIN IMMEDIATE",
            TransactionMode::Exclusive => "BEGIN EXCLUSIVE",
        }
    }
}

fn invalid(message: impl Into<String>) -> KianError {
    KianError::new(ErrorCode::DataInvalid, message)
}

/// SQLite FFI lengths are c_int: anything over i32::MAX bytes is an
/// explicit data.invalid, never a wrapping `as c_int` (Kiwi review).
/// Same limit and message in the TypeScript edition.
fn checked_len(len: usize, what: &str) -> Result<c_int> {
    c_int::try_from(len).map_err(|_| invalid(format!("{what} is too large.")))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Read a NUL-terminated C string as lossy UTF-8; null reads as "".
fn cstr_lossy(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: callers only pass NUL-terminated strings owned by SQLite
    // (errmsg/errstr/column names) that stay valid for this call.
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

// ---------------------------------------------------------------------------
// One SQLite connection. `Send` (a checked-out connection may move between
// threads) but not `Sync` (one statement at a time per connection; the
// pool hands each connection to exactly one caller).
// ---------------------------------------------------------------------------

struct Connection {
    db: *mut sqlite3,
    _not_sync: PhantomData<Cell<()>>,
}

// SAFETY: SQLite is opened with SQLITE_OPEN_FULLMUTEX and a connection is
// only ever used through `&Connection` by the single thread that checked
// it out (the type is !Sync), so moving it between threads is sound.
unsafe impl Send for Connection {}

struct Stmt {
    stmt: *mut sqlite3_stmt,
}

impl Drop for Stmt {
    fn drop(&mut self) {
        // SAFETY: stmt came from sqlite3_prepare_v2 and is finalized once.
        unsafe { sqlite3_finalize(self.stmt) };
    }
}

/// How to (re)open one pooled connection; kept so a discarded connection
/// can be replaced.
#[derive(Clone)]
struct OpenSpec {
    filename: CString,
    flags: c_int,
    busy_timeout_ms: i64,
    is_memory: bool,
    /// The user-facing path, for `data.open_failed` error details.
    display_path: String,
}

impl Connection {
    fn open(spec: &OpenSpec) -> Result<Connection> {
        let mut db: *mut sqlite3 = ptr::null_mut();
        // SAFETY: filename is a valid NUL-terminated string; db is a valid
        // out-pointer. On failure SQLite may still hand back a handle.
        let rc =
            unsafe { sqlite3_open_v2(spec.filename.as_ptr(), &mut db, spec.flags, ptr::null()) };
        if rc != SQLITE_OK {
            let error = if db.is_null() {
                // SAFETY: errstr returns a static NUL-terminated string.
                let message = cstr_lossy(unsafe { sqlite3_errstr(rc) });
                KianError::new(ErrorCode::DataOpenFailed, message)
                    .with_detail("sqliteCode", rc.to_string())
                    .with_detail("path", spec.display_path.clone())
            } else {
                let error = sqlite_error(db, true).with_detail("path", spec.display_path.clone());
                // SAFETY: db is the handle open_v2 just returned.
                unsafe { sqlite3_close(db) };
                error
            };
            return Err(error);
        }
        let connection = Connection {
            db,
            _not_sync: PhantomData,
        };
        // SAFETY: db is a live handle owned by `connection`.
        unsafe {
            sqlite3_extended_result_codes(db, 1);
            sqlite3_busy_timeout(db, spec.busy_timeout_ms as c_int);
        }
        connection.apply_pragmas(spec)?;
        Ok(connection)
    }

    /// Per-connection pragmas, verified by reading them back. Any failure
    /// here is an open failure (this also surfaces lazy open errors, e.g.
    /// a directory or a corrupt file, at `Database::open` time).
    fn apply_pragmas(&self, spec: &OpenSpec) -> Result<()> {
        let open_failed = |error: KianError| {
            let mut mapped = KianError::new(ErrorCode::DataOpenFailed, error.message);
            mapped.details = error.details;
            if mapped.detail("path").is_none() {
                mapped = mapped.with_detail("path", spec.display_path.clone());
            }
            mapped
        };
        let pragma = |sql: &str| -> Result<Option<SqlValue>> {
            let rows = self.run(sql, &[]).map_err(open_failed)?;
            Ok(rows
                .first()
                .and_then(|row| row.columns.first())
                .map(|(_, value)| value.clone()))
        };
        // Setting pragmas return no row, so set first, then read back.
        let set_and_expect =
            |set_sql: &str, read_sql: &str, wanted: &SqlValue, what: &str| -> Result<()> {
                pragma(set_sql)?;
                match pragma(read_sql)? {
                    Some(value) if &value == wanted => Ok(()),
                    other => Err(KianError::new(
                        ErrorCode::DataOpenFailed,
                        format!("Could not enable {what} (got {other:?})."),
                    )
                    .with_detail("sqliteCode", "0")
                    .with_detail("path", spec.display_path.clone())),
                }
            };
        set_and_expect(
            "PRAGMA foreign_keys = ON",
            "PRAGMA foreign_keys",
            &SqlValue::Integer(1),
            "foreign_keys",
        )?;
        match pragma("PRAGMA busy_timeout")? {
            Some(value) if value == SqlValue::Integer(spec.busy_timeout_ms) => {}
            other => {
                return Err(KianError::new(
                    ErrorCode::DataOpenFailed,
                    format!("Could not enable busy_timeout (got {other:?})."),
                )
                .with_detail("sqliteCode", "0")
                .with_detail("path", spec.display_path.clone()))
            }
        }
        if !spec.is_memory {
            set_and_expect(
                "PRAGMA journal_mode = WAL",
                "PRAGMA journal_mode",
                &SqlValue::Text("wal".to_string()),
                "journal_mode=WAL",
            )?;
            set_and_expect(
                "PRAGMA synchronous = NORMAL",
                "PRAGMA synchronous",
                &SqlValue::Integer(1),
                "synchronous=NORMAL",
            )?;
        }
        Ok(())
    }

    fn in_autocommit(&self) -> bool {
        // SAFETY: db is a live handle owned by self.
        unsafe { sqlite3_get_autocommit(self.db) != 0 }
    }

    /// Internal statement with no user-facing checks (BEGIN/COMMIT/... and
    /// savepoints). Rows, if any, are discarded.
    fn exec_internal(&self, sql: &str) -> Result<()> {
        self.prepare_and_step(sql, &[], false, None).map(|_| ())
    }

    /// User statement: scan + parameter validation first (identical to
    /// the TypeScript edition, always before prepare), then
    /// prepare/bind/step.
    fn run(&self, sql: &str, params: &[SqlValue]) -> Result<Vec<Row>> {
        Ok(self.run_with_columns(sql, params)?.1)
    }

    /// Like [`Connection::run`], plus the statement's column list (so
    /// slice-9 duplicate-column rejection fires even on empty results).
    fn run_with_columns(&self, sql: &str, params: &[SqlValue]) -> Result<(Vec<String>, Vec<Row>)> {
        let scan = scan_sql(sql)?;
        validate_params(params, &scan)?;
        let outcome = self.prepare_and_step(sql, params, true, scan.verb.as_deref())?;
        Ok((outcome.columns, outcome.rows))
    }

    fn run_typed(&self, sql: &str, params: &[SqlValue], schema: &Schema) -> Result<Vec<Value>> {
        let (columns, rows) = self.run_with_columns(sql, params)?;
        assert_no_duplicate_columns(&columns)?;
        rows.iter()
            .enumerate()
            .map(|(index, row)| typed_row(row, schema, index))
            .collect()
    }

    fn run_one_typed(
        &self,
        sql: &str,
        params: &[SqlValue],
        schema: &Schema,
    ) -> Result<Option<Value>> {
        let (columns, rows) = self.run_with_columns(sql, params)?;
        assert_no_duplicate_columns(&columns)?;
        // Like query_one: many rows is not an error; only the first row
        // is validated, later rows never enter the typed layer.
        match rows.first() {
            None => Ok(None),
            Some(row) => typed_row(row, schema, 0).map(Some),
        }
    }

    fn run_execute(&self, sql: &str, params: &[SqlValue]) -> Result<ExecuteResult> {
        let scan = scan_sql(sql)?;
        validate_params(params, &scan)?;
        let outcome = self.prepare_and_step(sql, params, false, scan.verb.as_deref())?;
        Ok(ExecuteResult {
            changes: outcome.changes,
            last_insert_rowid: outcome.last_insert_rowid,
        })
    }

    fn prepare_and_step(
        &self,
        sql: &str,
        params: &[SqlValue],
        collect_rows: bool,
        verb: Option<&str>,
    ) -> Result<Outcome> {
        let mut raw_stmt: *mut sqlite3_stmt = ptr::null_mut();
        let mut tail: *const c_char = ptr::null();
        // SAFETY: sql bytes + explicit length; stmt/tail are valid
        // out-pointers. SQLite does not retain the SQL text.
        let rc = unsafe {
            sqlite3_prepare_v2(
                self.db,
                sql.as_ptr() as *const c_char,
                checked_len(sql.len(), "SQL")?,
                &mut raw_stmt,
                &mut tail,
            )
        };
        if rc != SQLITE_OK {
            if !raw_stmt.is_null() {
                // SAFETY: finalize the partially prepared statement.
                unsafe { sqlite3_finalize(raw_stmt) };
            }
            return Err(sqlite_error(self.db, false));
        }
        if raw_stmt.is_null() {
            // Empty or comment/semicolon-only SQL (the scanner normally
            // rejects this before prepare; this is the backstop).
            return Err(invalid("SQL contains no statement."));
        }
        let stmt = Stmt { stmt: raw_stmt };

        // Exactly one statement: the tail may hold only whitespace,
        // comments and semicolons.
        let tail_offset = if tail.is_null() {
            sql.len()
        } else {
            // SAFETY: tail points into (or just past) the SQL buffer.
            unsafe { tail.offset_from(sql.as_ptr() as *const c_char) as usize }
        };
        if !tail_is_trivia(&sql.as_bytes()[tail_offset.min(sql.len())..]) {
            return Err(invalid("Only one SQL statement is allowed."));
        }

        self.bind_params(&stmt, params)?;

        // Column list from the prepared statement itself, available
        // before stepping (and on empty results).
        // SAFETY: stmt is a live prepared statement; indexes are within
        // column_count and names are copied out immediately.
        let columns = unsafe {
            let count = sqlite3_column_count(stmt.stmt);
            (0..count)
                .map(|index| cstr_lossy(sqlite3_column_name(stmt.stmt, index)))
                .collect::<Vec<String>>()
        };

        let mut rows = Vec::new();
        loop {
            // SAFETY: stmt is a live prepared statement on this connection.
            let rc = unsafe { sqlite3_step(stmt.stmt) };
            match rc {
                SQLITE_ROW => {
                    if collect_rows {
                        rows.push(self.read_row(&stmt));
                    }
                }
                SQLITE_DONE => break,
                _ => return Err(sqlite_error(self.db, false)),
            }
        }
        // SAFETY: db/stmt are live; read before the statement is
        // finalized by Drop. `changes` is defined only for
        // INSERT/UPDATE/DELETE (including WITH ... INSERT/UPDATE/DELETE
        // ... RETURNING); every other statement (SELECT, PRAGMA, DDL,
        // EXPLAIN, REPLACE, ...) reports 0, never the connection's
        // stale sqlite3_changes count. Same in the TypeScript edition.
        let (changes, last_insert_rowid) = unsafe {
            let changes = if matches!(verb, Some("insert" | "update" | "delete")) {
                i64::from(sqlite3_changes(self.db))
            } else {
                0
            };
            (changes, sqlite3_last_insert_rowid(self.db))
        };
        Ok(Outcome {
            columns,
            rows,
            changes,
            last_insert_rowid,
        })
    }

    fn bind_params(&self, stmt: &Stmt, params: &[SqlValue]) -> Result<()> {
        // Parameter shape/count/types were validated before prepare
        // (validate_params, identical to the TypeScript edition); the
        // scanner counted exactly the bare `?` parameters SQLite sees.
        for (i, param) in params.iter().enumerate() {
            let index = (i + 1) as c_int;
            // SAFETY: stmt is live, index is within the parameter count,
            // and SQLITE_TRANSIENT makes SQLite copy text/blob bytes, so
            // the borrowed buffers only need to live for this call.
            let rc = unsafe {
                match param {
                    SqlValue::Null => sqlite3_bind_null(stmt.stmt, index),
                    SqlValue::Integer(value) => sqlite3_bind_int64(stmt.stmt, index, *value),
                    SqlValue::Real(value) => sqlite3_bind_double(stmt.stmt, index, *value),
                    SqlValue::Text(value) => sqlite3_bind_text(
                        stmt.stmt,
                        index,
                        value.as_ptr() as *const c_char,
                        // validate_params already rejected over-long
                        // values; checked_len is the FFI backstop.
                        checked_len(value.len(), "Text parameter")?,
                        sqlite_transient(),
                    ),
                    SqlValue::Blob(value) => sqlite3_bind_blob(
                        stmt.stmt,
                        index,
                        value.as_ptr() as *const c_void,
                        checked_len(value.len(), "Blob parameter")?,
                        sqlite_transient(),
                    ),
                }
            };
            if rc != SQLITE_OK {
                return Err(sqlite_error(self.db, false));
            }
        }
        Ok(())
    }

    fn read_row(&self, stmt: &Stmt) -> Row {
        // SAFETY: stmt is live and positioned on a row; every column index
        // is within column_count. Text/blob pointers are copied out before
        // the next step.
        unsafe {
            let count = sqlite3_column_count(stmt.stmt);
            let mut columns = Vec::with_capacity(count.max(0) as usize);
            for index in 0..count {
                let name = cstr_lossy(sqlite3_column_name(stmt.stmt, index));
                let value = match sqlite3_column_type(stmt.stmt, index) {
                    SQLITE_INTEGER => SqlValue::Integer(sqlite3_column_int64(stmt.stmt, index)),
                    SQLITE_FLOAT => SqlValue::Real(sqlite3_column_double(stmt.stmt, index)),
                    SQLITE_TEXT => {
                        let text = sqlite3_column_text(stmt.stmt, index);
                        let bytes = sqlite3_column_bytes(stmt.stmt, index);
                        if text.is_null() || bytes <= 0 {
                            SqlValue::Text(String::new())
                        } else {
                            let slice = std::slice::from_raw_parts(text, bytes as usize);
                            SqlValue::Text(String::from_utf8_lossy(slice).into_owned())
                        }
                    }
                    SQLITE_BLOB => {
                        let blob = sqlite3_column_blob(stmt.stmt, index);
                        let bytes = sqlite3_column_bytes(stmt.stmt, index);
                        if blob.is_null() || bytes <= 0 {
                            SqlValue::Blob(Vec::new())
                        } else {
                            let slice =
                                std::slice::from_raw_parts(blob as *const u8, bytes as usize);
                            SqlValue::Blob(slice.to_vec())
                        }
                    }
                    SQLITE_NULL => SqlValue::Null,
                    _ => SqlValue::Null,
                };
                columns.push((name, value));
            }
            Row { columns }
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: db is owned by self and every statement was finalized
        // before the connection could be dropped.
        unsafe { sqlite3_close(self.db) };
    }
}

struct Outcome {
    columns: Vec<String>,
    rows: Vec<Row>,
    changes: i64,
    last_insert_rowid: i64,
}

/// Map a SQLite failure on `db` to a structured error: constraint (primary
/// code 19) is `data.constraint`, anything else `data.query_failed` (or
/// `data.open_failed` while opening). The message is SQLite's own,
/// verbatim, and `details.sqliteCode` is the extended result code.
fn sqlite_error(db: *mut sqlite3, opening: bool) -> KianError {
    // SAFETY: db is a live handle; errmsg/extended_errcode describe its
    // most recent failure and are read before anything else runs on it.
    let (extended, message) =
        unsafe { (sqlite3_extended_errcode(db), cstr_lossy(sqlite3_errmsg(db))) };
    let code = if opening {
        ErrorCode::DataOpenFailed
    } else if extended & 0xFF == SQLITE_CONSTRAINT {
        ErrorCode::DataConstraint
    } else {
        ErrorCode::DataQueryFailed
    };
    KianError::new(code, message).with_detail("sqliteCode", extended.to_string())
}

// ---------------------------------------------------------------------------
// Slice 9: typed queries. Each result row is mapped column-name -> value
// and validated with the slice-2 schema, no coercion: TEXT "1" is not an
// integer, INTEGER 7 is not a string, NULL only where nullable, unknown
// columns are unknown_field, a missing required column is required,
// defaults and optional behave exactly as slice 2. Duplicate column
// names are rejected before schema validation (data.invalid,
// {key: "columns"}) — never the raw layer's silent last-wins; the check
// uses the statement's column list, so it fires even on an empty result.
// The first failing row wins: the error is slice 2's validation.failed
// shape (same message/remediation/details) plus details.row, the 0-based
// row index as a decimal string, and no partial result is returned. An
// INTEGER beyond ±(2^53-1) into a number/integer field is a
// validation.range failure (never a lossy float); into any other field
// it is the usual validation.type. A BLOB fails every schema type (no
// implicit decode). Executor/closed/pool/constraint failures propagate
// unchanged from slice 7, and a SQL error outranks validation (rows are
// fetched first). Same rules in the TypeScript edition.
// ---------------------------------------------------------------------------

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// Escape a field name the way slice-2 error paths do.
fn escape_field_path(name: &str) -> String {
    name.replace('\\', "\\\\")
        .replace('.', "\\.")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

fn assert_no_duplicate_columns(columns: &[String]) -> Result<()> {
    let mut seen: Vec<&String> = Vec::with_capacity(columns.len());
    for column in columns {
        if seen.contains(&column) {
            return Err(
                invalid("Duplicate column names are not allowed in typed queries.")
                    .with_detail("key", "columns"),
            );
        }
        seen.push(column);
    }
    Ok(())
}

fn typed_validation_error(errors: &[FieldError], row: usize) -> KianError {
    let first = errors.first();
    let message = match first {
        Some(first) => format!(
            "Validation failed with {} error(s); first at \"{}\": expected {}.",
            errors.len(),
            first.path,
            first.expected
        ),
        None => "Validation failed with 0 error(s).".to_string(),
    };
    KianError::new(ErrorCode::ValidationFailed, message)
        .with_remediation("Fix the listed fields and retry.")
        .with_detail("errorCount", errors.len().to_string())
        .with_detail(
            "firstPath",
            first.map(|error| error.path.clone()).unwrap_or_default(),
        )
        .with_detail(
            "firstCode",
            first
                .map(|error| error.code.as_str().to_string())
                .unwrap_or_default(),
        )
        .with_detail("row", row.to_string())
}

fn typed_row(row: &Row, schema: &Schema, index: usize) -> Result<Value> {
    // Fields whose INTEGER value is beyond the safe bound and whose
    // schema kind is numeric: their validation.type becomes
    // validation.range. The kernel Value has no BLOB / big-integer
    // variant, so those host values enter validation as a sentinel that
    // fails exactly the field's kind (Bool fails everything except
    // boolean, where Number(0) is the sentinel; a beyond-bound integer
    // into a non-numeric field enters as its lossy Number, which fails
    // every non-numeric kind and is unknown_field when undeclared).
    let mut range_fields: Vec<(String, &'static str)> = Vec::new();
    let mut input: Vec<(String, Value)> = Vec::with_capacity(row.len());
    for (name, value) in row.columns() {
        let kind = schema.object_field_kind(name);
        let converted = match value {
            SqlValue::Null => Value::Null,
            SqlValue::Integer(value) if *value > MAX_SAFE_INTEGER || *value < -MAX_SAFE_INTEGER => {
                match kind {
                    Some(kind @ ("integer" | "number")) => {
                        range_fields.push((name.clone(), kind));
                        Value::Bool(true)
                    }
                    _ => Value::Number(*value as f64),
                }
            }
            SqlValue::Integer(value) => Value::Number(*value as f64),
            SqlValue::Real(value) => Value::Number(*value),
            SqlValue::Text(value) => Value::String(value.clone()),
            SqlValue::Blob(_) if kind == Some("boolean") => Value::Number(0.0),
            SqlValue::Blob(_) => Value::Bool(true),
        };
        input.push((name.clone(), converted));
    }
    match validate(schema, &Value::Object(input)) {
        Ok(value) => Ok(value),
        Err(errors) => {
            let errors: Vec<FieldError> = errors
                .into_iter()
                .map(|mut error| {
                    for (name, kind) in &range_fields {
                        if error.code == FieldErrorCode::Type
                            && error.path == escape_field_path(name)
                        {
                            error.code = FieldErrorCode::Range;
                            error.expected =
                                format!("{kind} between -9007199254740991 and 9007199254740991");
                        }
                    }
                    error
                })
                .collect();
            Err(typed_validation_error(&errors, index))
        }
    }
}

// ---------------------------------------------------------------------------
// SQL scanning: one statement, bare ? params only. The same scanner
// algorithm runs in the TypeScript edition, so validation faults
// (empty/multi-statement, transaction control, named/numbered
// parameters, parameter count, parameter types) are decided identically
// and always before prepare — a validation fault on a missing table is
// data.invalid in both editions, never data.query_failed.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Word,
    Literal,
    Symbol,
    Param,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    /// Lowercased word, or the symbol character.
    text: String,
}

#[derive(Debug, Clone)]
enum ScanFault {
    Named,
    Numbered,
    Message(String),
}

#[derive(Debug)]
struct Scan {
    param_count: usize,
    /// Main statement verb (after any WITH ... CTE list), lowercased.
    verb: Option<String>,
    fault: Option<ScanFault>,
}

/// SQLite whitespace exactly: space, tab, LF, FF, CR. NBSP and VT are
/// not whitespace (NBSP is an identifier character, VT a syntax error).
/// A BOM is skipped at the start of any token, wherever SQLite skips
/// it (" \u{FEFF}BEGIN", "\u{FEFF}\u{FEFF}BEGIN", after a comment);
/// inside an identifier it is an identifier character (a\u{FEFF}b is
/// one word). Same rules in the TypeScript edition.
fn is_sqlite_whitespace(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0C | b'\r')
}

/// SQLite identifier characters (idChar): alphanumerics, `_`, `$`, and
/// any byte >= 0x80, so non-ASCII identifiers (é, aé) tokenize as one
/// word in both editions (multi-byte characters are all >= 0x80 bytes).
fn is_id_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}
fn is_id_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

fn tokenize(sql: &str) -> (Vec<Token>, usize, Option<ScanFault>, usize) {
    let bytes = sql.as_bytes();
    let n = bytes.len();
    let mut tokens: Vec<Token> = Vec::new();
    let mut param_count = 0usize;
    let mut fault: Option<ScanFault> = None;
    let mut fault_index = usize::MAX;
    let mut i = 0usize;
    while i < n {
        let c = bytes[i];
        if c == b'-' && bytes.get(i + 1) == Some(&b'-') {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i < n {
                if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if c == b'\'' || c == b'"' || c == b'`' {
            i += 1;
            while i < n {
                if bytes[i] == c {
                    if bytes.get(i + 1) == Some(&c) {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            tokens.push(Token {
                kind: TokenKind::Literal,
                text: String::new(),
            });
            continue;
        }
        if c == b'[' {
            i += 1;
            while i < n && bytes[i] != b']' {
                i += 1;
            }
            if i < n {
                i += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Literal,
                text: String::new(),
            });
            continue;
        }
        if is_sqlite_whitespace(c) {
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(&[0xEF, 0xBB, 0xBF]) {
            // BOM at a token start: SQLite skips it, so the scanner
            // must too (inside an identifier the word scan below
            // consumes it as an identifier character instead).
            i += 3;
            continue;
        }
        if c == b'?' {
            if bytes.get(i + 1).is_some_and(|b| b.is_ascii_digit()) {
                if fault.is_none() {
                    fault = Some(ScanFault::Numbered);
                    fault_index = tokens.len();
                }
                i += 1;
                while i < n && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            } else {
                param_count += 1;
                i += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Param,
                text: "?".to_string(),
            });
            continue;
        }
        // Named parameters: SQLite accepts digit-start, non-ASCII and
        // $-start names (@1, :123, $1, @é, $$, @$, :$) and would
        // silently bind NULL, so any @/:/$ followed by an identifier
        // character ($ included) is the named fault.
        if (c == b'@' || c == b':' || c == b'$') && bytes.get(i + 1).is_some_and(|b| is_id_char(*b))
        {
            if fault.is_none() {
                fault = Some(ScanFault::Named);
                fault_index = tokens.len();
            }
            i += 1;
            while i < n && is_id_char(bytes[i]) {
                i += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Param,
                text: (c as char).to_string(),
            });
            continue;
        }
        if is_id_start(c) {
            let start = i;
            while i < n && is_id_char(bytes[i]) {
                i += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Word,
                text: sql[start..i].to_ascii_lowercase(),
            });
            continue;
        }
        if c.is_ascii_digit() {
            while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Literal,
                text: String::new(),
            });
            continue;
        }
        tokens.push(Token {
            kind: TokenKind::Symbol,
            text: (c as char).to_string(),
        });
        i += 1;
    }
    (tokens, param_count, fault, fault_index)
}

fn word_at(tokens: &[Token], index: usize) -> Option<&str> {
    tokens
        .get(index)
        .filter(|token| token.kind == TokenKind::Word)
        .map(|token| token.text.as_str())
}

fn symbol_at(tokens: &[Token], index: usize) -> Option<&str> {
    tokens
        .get(index)
        .filter(|token| token.kind == TokenKind::Symbol)
        .map(|token| token.text.as_str())
}

/// Index just past the balanced (...) starting at `index`, or None.
fn skip_parens(tokens: &[Token], index: usize) -> Option<usize> {
    if symbol_at(tokens, index) != Some("(") {
        return None;
    }
    let mut depth = 0usize;
    for i in index..tokens.len() {
        match symbol_at(tokens, i) {
            Some("(") => depth += 1,
            Some(")") => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Main verb: first word, or the word after a WITH ... CTE list.
fn main_verb(tokens: &[Token]) -> Option<String> {
    let first = word_at(tokens, 0)?;
    if first != "with" {
        return Some(first.to_string());
    }
    let mut i = 1;
    if word_at(tokens, i) == Some("recursive") {
        i += 1;
    }
    loop {
        // CTE name (word or quoted identifier), optional column list.
        tokens.get(i)?;
        i += 1;
        if symbol_at(tokens, i) == Some("(") {
            i = skip_parens(tokens, i)?;
        }
        if word_at(tokens, i) != Some("as") {
            return None;
        }
        i += 1;
        if word_at(tokens, i) == Some("materialized") {
            i += 1;
        } else if word_at(tokens, i) == Some("not")
            && word_at(tokens, i + 1) == Some("materialized")
        {
            i += 2;
        }
        i = skip_parens(tokens, i)?;
        if symbol_at(tokens, i) == Some(",") {
            i += 1;
            continue;
        }
        return word_at(tokens, i).map(|word| word.to_string());
    }
}

/// Validate the statement shape before prepare: no NUL, non-empty,
/// exactly one statement (CREATE TRIGGER ... BEGIN ... END counts as
/// one; columns named begin/end inside the body are identifiers, not
/// keywords), no transaction-control statement, only bare positional ?
/// parameters. Strings, quoted identifiers and comments are skipped.
/// The first fault in scan order wins.
fn scan_sql(sql: &str) -> Result<Scan> {
    checked_len(sql.len(), "SQL")?;
    if sql.contains('\0') {
        return Err(invalid("SQL must not contain NUL characters."));
    }
    let (tokens, param_count, token_fault, fault_index) = tokenize(sql);
    let mut fault = token_fault;
    let mut fault_at = fault_index;
    let mut note_fault = |candidate: ScanFault, index: usize, fault: &mut Option<ScanFault>| {
        if index < fault_at {
            *fault = Some(candidate);
            fault_at = index;
        }
    };

    let first = word_at(&tokens, 0);
    if let Some(keyword) = first {
        if matches!(
            keyword,
            "begin" | "commit" | "end" | "rollback" | "savepoint" | "release"
        ) {
            // Transaction control is the first token, so it precedes any
            // parameter fault later in the statement.
            note_fault(
                ScanFault::Message(format!(
                    "Transaction control ({}) is not allowed as a statement; use transaction().",
                    keyword.to_ascii_uppercase()
                )),
                0,
                &mut fault,
            );
        }
    }

    let is_trigger = first == Some("create")
        && (word_at(&tokens, 1) == Some("trigger")
            || ((word_at(&tokens, 1) == Some("temp") || word_at(&tokens, 1) == Some("temporary"))
                && word_at(&tokens, 2) == Some("trigger")));

    let mut saw_token = false;
    let mut statement_ended = false;
    let mut in_trigger_body = false;
    let mut trigger_done = false;
    let mut case_depth = 0usize;
    let mut paren_depth = 0i64;
    for i in 0..tokens.len() {
        let token = &tokens[i];
        let prev = if i == 0 { None } else { Some(&tokens[i - 1]) };
        let next = tokens.get(i + 1);
        if token.kind == TokenKind::Symbol && token.text == ";" {
            if !(in_trigger_body && case_depth == 0) {
                statement_ended = true;
            }
            continue;
        }
        saw_token = true;
        if statement_ended {
            note_fault(
                ScanFault::Message("Only one SQL statement is allowed.".to_string()),
                i,
                &mut fault,
            );
            break;
        }
        if token.kind == TokenKind::Symbol && token.text == "(" {
            paren_depth += 1;
        } else if token.kind == TokenKind::Symbol && token.text == ")" {
            paren_depth -= 1;
        }
        if token.kind != TokenKind::Word {
            continue;
        }

        if is_trigger && !in_trigger_body && !trigger_done && token.text == "begin" {
            // The trigger body's BEGIN: bare (not NEW.begin) at paren
            // depth 0.
            if paren_depth == 0 && prev.map(|t| t.text.as_str()) != Some(".") {
                in_trigger_body = true;
            }
            continue;
        }
        if !in_trigger_body {
            continue;
        }
        if token.text == "case" {
            // A CASE expression has a WHEN at the same paren depth
            // before the next comma/semicolon/FROM; a column or alias
            // named `case` does not. `t.case` is an identifier.
            if prev.map(|t| t.text.as_str()) == Some(".") {
                continue;
            }
            let mut depth = 0i64;
            for ahead in &tokens[i + 1..] {
                if ahead.kind == TokenKind::Symbol && ahead.text == "(" {
                    depth += 1;
                } else if ahead.kind == TokenKind::Symbol && ahead.text == ")" {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                } else if depth == 0 {
                    if ahead.kind == TokenKind::Word && ahead.text == "when" {
                        case_depth += 1;
                        break;
                    }
                    if (ahead.kind == TokenKind::Symbol && (ahead.text == "," || ahead.text == ";"))
                        || (ahead.kind == TokenKind::Word
                            && matches!(ahead.text.as_str(), "from" | "end" | "else" | "then"))
                    {
                        break;
                    }
                }
            }
        } else if token.text == "end" {
            // Identifiers: NEW.end, SET end = ..., a column named end
            // in a list (followed by , or ) or an operator). The
            // trigger's closing END is followed only by ; or end of
            // input, and a CASE's END closes the innermost CASE.
            if prev.map(|t| t.text.as_str()) == Some(".")
                || next.map(|t| t.text.as_str()) == Some("=")
            {
                continue;
            }
            // Operand position: THEN end ELSE ..., ELSE end END, WHEN
            // end, SELECT end, x > end, FROM end / INTO end (table
            // named end) — a bare identifier named end, not a closer.
            // A CASE/trigger closing END follows a complete
            // expression.
            // by/like/glob/regexp/match are themselves valid column
            // names (THEN by END closes the CASE), so they put end
            // in operand position only in their operator form,
            // decided by the token before them:
            // ORDER/GROUP/PARTITION/INDEXED BY end, <operand> [NOT]
            // LIKE/GLOB/REGEXP/MATCH end, <pattern> ESCAPE end,
            // <operand> COLLATE end. THEN NOT like END still closes
            // (NOT's operand is like). When the token before is
            // itself one of like/glob/regexp/match/escape/collate,
            // decide by the token before that: by LIKE like END /
            // '1%' ESCAPE like END / 'a' COLLATE like END have like
            // as pattern/escape-char/collation name, so END closes;
            // like LIKE end / escape LIKE end have the first word
            // as the operand column, so end is the pattern.
            // JOIN end / UPDATE end name a table.
            let prev_prev = if i < 2 { None } else { Some(&tokens[i - 2]) };
            let operand_end = |token: Option<&Token>| match token {
                Some(token) => match token.kind {
                    TokenKind::Literal | TokenKind::Param => true,
                    TokenKind::Symbol => token.text == ")",
                    TokenKind::Word => !matches!(
                        token.text.as_str(),
                        "then"
                            | "else"
                            | "when"
                            | "case"
                            | "select"
                            | "where"
                            | "and"
                            | "or"
                            | "not"
                            | "on"
                            | "having"
                            | "distinct"
                            | "as"
                            | "is"
                            | "in"
                            | "between"
                            | "limit"
                            | "from"
                            | "into"
                            | "join"
                            | "update"
                    ),
                },
                None => false,
            };
            let operator_word = |token: Option<&Token>| {
                token.is_some_and(|t| {
                    t.kind == TokenKind::Word
                        && matches!(
                            t.text.as_str(),
                            "like" | "glob" | "regexp" | "match" | "escape" | "collate"
                        )
                })
            };
            let operator_form = match prev {
                Some(token) if token.kind == TokenKind::Word => match token.text.as_str() {
                    "by" => {
                        matches!(
                            prev_prev.map(|t| t.text.as_str()),
                            Some("order" | "group" | "partition" | "indexed")
                        ) && prev_prev.is_some_and(|t| t.kind == TokenKind::Word)
                    }
                    _ if operator_word(prev) => {
                        if operator_word(prev_prev) {
                            !(operand_end(if i < 3 { None } else { Some(&tokens[i - 3]) })
                                || (i >= 3
                                    && tokens[i - 3].kind == TokenKind::Word
                                    && tokens[i - 3].text == "not"
                                    && operand_end(if i < 4 {
                                        None
                                    } else {
                                        Some(&tokens[i - 4])
                                    })))
                        } else {
                            operand_end(prev_prev)
                                || (prev_prev
                                    .is_some_and(|t| t.kind == TokenKind::Word && t.text == "not")
                                    && operand_end(if i < 3 { None } else { Some(&tokens[i - 3]) }))
                        }
                    }
                    _ => false,
                },
                _ => false,
            };
            let operand_position = operator_form
                || match prev {
                    Some(token) if token.kind == TokenKind::Word => matches!(
                        token.text.as_str(),
                        "then"
                            | "else"
                            | "when"
                            | "case"
                            | "select"
                            | "where"
                            | "and"
                            | "or"
                            | "not"
                            | "on"
                            | "having"
                            | "distinct"
                            | "as"
                            | "is"
                            | "in"
                            | "between"
                            | "limit"
                            | "from"
                            | "into"
                            | "join"
                            | "update"
                    ),
                    Some(token) if token.kind == TokenKind::Symbol => {
                        matches!(
                            token.text.as_str(),
                            "(" | ","
                                | "="
                                | "<"
                                | ">"
                                | "+"
                                | "-"
                                | "*"
                                | "/"
                                | "%"
                                | "&"
                                | "|"
                                | "!"
                                | "~"
                        )
                    }
                    _ => false,
                };
            if operand_position {
                continue;
            }
            if case_depth > 0 {
                case_depth -= 1;
            } else if next.is_none()
                || next.is_some_and(|t| t.kind == TokenKind::Symbol && t.text == ";")
            {
                in_trigger_body = false;
                trigger_done = true;
                statement_ended = true;
            }
        }
        // `begin` inside the body is an identifier (column name), never
        // a nested block: SQLite trigger bodies do not nest BEGIN...END.
    }
    if !saw_token {
        note_fault(
            ScanFault::Message("SQL contains no statement.".to_string()),
            tokens.len(),
            &mut fault,
        );
    }
    Ok(Scan {
        param_count,
        verb: main_verb(&tokens),
        fault,
    })
}

/// Slice 8 amendment (Sam review): the transaction-control keyword a
/// migration statement starts with, if any. Detection is the first
/// token of the statement under the slice-7 tokenizer — SQLite
/// whitespace, a BOM at a token start and -- / block comments before
/// it are skipped, ASCII case is folded, and strings/quoted
/// identifiers are literal tokens, never keywords — so BEGIN /
/// COMMIT / END / ROLLBACK / SAVEPOINT / RELEASE (including forms
/// like COMMIT TRANSACTION, ROLLBACK TO x, RELEASE SAVEPOINT x) are
/// caught, while a column named `commit` or the literal 'COMMIT'
/// inside a statement is not. Same rule in the TypeScript edition.
fn migration_tx_control(sql: &str) -> Option<String> {
    let (tokens, _, _, _) = tokenize(sql);
    match word_at(&tokens, 0) {
        Some(keyword @ ("begin" | "commit" | "end" | "rollback" | "savepoint" | "release")) => {
            Some(keyword.to_string())
        }
        _ => None,
    }
}

/// Parameter validation, before prepare: scan fault first, then count,
/// then types. Identical to the TypeScript edition.
fn validate_params(params: &[SqlValue], scan: &Scan) -> Result<()> {
    if let Some(fault) = &scan.fault {
        return Err(match fault {
            ScanFault::Named => invalid("Named parameters are not supported; use bare ?.")
                .with_detail("expected", scan.param_count.to_string())
                .with_detail("actual", params.len().to_string()),
            ScanFault::Numbered => {
                invalid("Numbered parameters (?NNN) are not supported; use bare ?.")
                    .with_detail("expected", scan.param_count.to_string())
                    .with_detail("actual", params.len().to_string())
            }
            ScanFault::Message(message) => invalid(message.clone()),
        });
    }
    if params.len() != scan.param_count {
        return Err(invalid(format!(
            "Expected {} parameters, got {}.",
            scan.param_count,
            params.len()
        ))
        .with_detail("expected", scan.param_count.to_string())
        .with_detail("actual", params.len().to_string()));
    }
    for param in params {
        match param {
            SqlValue::Real(value) if !value.is_finite() => {
                return Err(invalid("Numeric parameter must be finite."));
            }
            SqlValue::Text(value) => {
                checked_len(value.len(), "Text parameter")?;
            }
            SqlValue::Blob(value) => {
                checked_len(value.len(), "Blob parameter")?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Skip whitespace, BOMs and `--` / `/* */` comments starting at
/// `pos`. An unterminated block comment consumes the rest of the
/// input.
fn skip_trivia(bytes: &[u8], mut pos: usize, semicolons: bool) -> usize {
    loop {
        if bytes[pos..].starts_with(&[0xEF, 0xBB, 0xBF]) {
            pos += 3;
            continue;
        }
        match bytes.get(pos) {
            Some(b) if is_sqlite_whitespace(*b) => pos += 1,
            Some(b';') if semicolons => pos += 1,
            Some(b'-') if bytes.get(pos + 1) == Some(&b'-') => {
                while let Some(b) = bytes.get(pos) {
                    pos += 1;
                    if *b == b'\n' {
                        break;
                    }
                }
            }
            Some(b'/') if bytes.get(pos + 1) == Some(&b'*') => {
                pos += 2;
                while pos < bytes.len() {
                    if bytes[pos] == b'*' && bytes.get(pos + 1) == Some(&b'/') {
                        pos += 2;
                        break;
                    }
                    pos += 1;
                }
            }
            _ => return pos,
        }
    }
}

/// A prepare tail is acceptable only if it is whitespace, comments and
/// semicolons — anything else is a second statement. (Backstop; the
/// scanner normally rejects multi-statement SQL before prepare.)
fn tail_is_trivia(bytes: &[u8]) -> bool {
    skip_trivia(bytes, 0, true) == bytes.len()
}

// ---------------------------------------------------------------------------
// Pool. No waiting: if every connection is checked out, callers get
// `data.pool_exhausted` immediately instead of deadlocking (this is what
// makes re-entrant use inside a transaction with pool_size 1 an error,
// not a hang).
// ---------------------------------------------------------------------------

struct Pool {
    spec: OpenSpec,
    pool_size: usize,
    state: Mutex<PoolState>,
}

struct PoolState {
    closed: bool,
    idle: Vec<Connection>,
    /// Live connections (idle + checked out).
    total: usize,
    /// Threads currently inside `Database::transaction`, for the
    /// re-entrant close() check.
    transaction_threads: Vec<ThreadId>,
}

/// A checked-out connection; returns to the pool on drop (or is closed if
/// the pool closed meanwhile, or discarded if left mid-transaction).
struct Checkout {
    pool: Arc<Pool>,
    connection: Option<Connection>,
}

impl Checkout {
    fn connection(&self) -> &Connection {
        self.connection
            .as_ref()
            .expect("checkout holds a connection")
    }
}

impl Drop for Checkout {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            self.pool.checkin(connection);
        }
    }
}

impl Pool {
    fn checkout(self: &Arc<Self>) -> Result<Checkout> {
        let mut state = lock(&self.state);
        self.checkout_locked(&mut state)
    }

    /// Checkout + transaction-thread registration under one lock
    /// acquisition (Kiwi review): close() can never slip between the
    /// closed check and registration, so a transaction either
    /// registers first (close is then data.invalid) or sees the pool
    /// closed (data.closed) — never executes after a successful close.
    fn checkout_transaction(self: &Arc<Self>) -> Result<Checkout> {
        let mut state = lock(&self.state);
        let checkout = self.checkout_locked(&mut state)?;
        state.transaction_threads.push(std::thread::current().id());
        Ok(checkout)
    }

    fn checkout_locked(self: &Arc<Self>, state: &mut PoolState) -> Result<Checkout> {
        if state.closed {
            return Err(KianError::new(ErrorCode::DataClosed, "Database is closed."));
        }
        if let Some(connection) = state.idle.pop() {
            return Ok(Checkout {
                pool: Arc::clone(self),
                connection: Some(connection),
            });
        }
        if state.total < self.pool_size {
            // A previously discarded connection is replaced on demand.
            state.total += 1;
            match Connection::open(&self.spec) {
                Ok(connection) => Ok(Checkout {
                    pool: Arc::clone(self),
                    connection: Some(connection),
                }),
                Err(error) => {
                    state.total -= 1;
                    Err(error)
                }
            }
        } else {
            Err(KianError::new(
                ErrorCode::DataPoolExhausted,
                "All pooled connections are busy.",
            )
            .with_remediation("Increase the pool size or finish the open transaction first."))
        }
    }

    fn checkin(&self, connection: Connection) {
        let mut state = lock(&self.state);
        if state.closed || !connection.in_autocommit() {
            // Closed pool, or a connection stuck mid-transaction (e.g. a
            // failed rollback): close it; checkout replaces it on demand.
            state.total -= 1;
            drop(state);
            drop(connection);
        } else {
            state.idle.push(connection);
        }
    }
}

// ---------------------------------------------------------------------------
// Database
// ---------------------------------------------------------------------------

/// A pooled SQLite database. All methods take `&self` (interior
/// mutability, like `HttpServer::stop`), so one `Database` can be shared
/// across threads; each call checks out its own pooled connection.
pub struct Database {
    pool: Arc<Pool>,
    /// Serializes migrate() calls (Kiwi review): concurrent migrates
    /// queue instead of both reading the tracking table and
    /// re-executing the same migration; the second then skips what
    /// the first applied. (The TypeScript edition's migrate is
    /// synchronous, so it is already atomic there.)
    migrate_lock: Mutex<()>,
}

impl std::fmt::Debug for Database {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = lock(&self.pool.state);
        f.debug_struct("Database")
            .field("pool_size", &self.pool.pool_size)
            .field("closed", &state.closed)
            .finish()
    }
}

static MEMORY_COUNTER: AtomicU64 = AtomicU64::new(0);

impl Database {
    /// Open `path` with a pool of `config.pool_size` connections, all
    /// opened eagerly; any failure closes the rest and is
    /// `data.open_failed`. `path = ":memory:"` is a private shared-cache
    /// in-memory database shared by the whole pool (unique per
    /// `Database`), gone when the pool closes.
    ///
    /// Validation, in order: path (non-empty, no NUL, no `file:` URI),
    /// pool size
    /// (1..=64), busy timeout (0..=2^31-1) — else `data.invalid`.
    pub fn open(path: &str, config: PoolConfig) -> Result<Database> {
        if path.is_empty() || path.contains('\0') {
            return Err(
                invalid("Database path must be non-empty and without NUL characters.")
                    .with_detail("key", "path"),
            );
        }
        if path
            .as_bytes()
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"file:"))
        {
            // URI paths are not part of the contract (plain file path
            // or :memory: only); the TypeScript edition rejects them
            // identically instead of interpreting the URI.
            return Err(invalid(
                "Database path must not be a file: URI; use a plain file path or :memory:.",
            )
            .with_detail("key", "path"));
        }
        if !(1..=64).contains(&config.pool_size) {
            return Err(invalid("poolSize must be an integer between 1 and 64.")
                .with_detail("key", "poolSize"));
        }
        if !(0..=2_147_483_647).contains(&config.busy_timeout_ms) {
            return Err(
                invalid("busyTimeoutMs must be an integer between 0 and 2147483647.")
                    .with_detail("key", "busyTimeoutMs"),
            );
        }

        let is_memory = path == ":memory:";
        let (filename, flags) = if is_memory {
            let unique = MEMORY_COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let uri = format!(
                "file:kian_mem_{}_{}_{}?mode=memory&cache=shared",
                std::process::id(),
                nanos,
                unique
            );
            (
                CString::new(uri).expect("generated URI has no NUL"),
                SQLITE_OPEN_READWRITE
                    | SQLITE_OPEN_CREATE
                    | SQLITE_OPEN_FULLMUTEX
                    | SQLITE_OPEN_URI,
            )
        } else {
            (
                CString::new(path).expect("path checked for NUL above"),
                SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_FULLMUTEX,
            )
        };
        let spec = OpenSpec {
            filename,
            flags,
            busy_timeout_ms: config.busy_timeout_ms,
            is_memory,
            display_path: path.to_string(),
        };

        // Eager pool: open every connection now; on failure the already
        // opened ones drop (closing) with `idle`.
        let mut idle = Vec::with_capacity(config.pool_size);
        for _ in 0..config.pool_size {
            idle.push(Connection::open(&spec)?);
        }
        Ok(Database {
            pool: Arc::new(Pool {
                spec,
                pool_size: config.pool_size,
                state: Mutex::new(PoolState {
                    closed: false,
                    total: config.pool_size,
                    idle,
                    transaction_threads: Vec::new(),
                }),
            }),
            migrate_lock: Mutex::new(()),
        })
    }

    /// Run one statement and return its rows (a writing statement runs
    /// and returns its rows, usually none). Exactly one statement;
    /// bare `?` parameters only, count must match exactly.
    pub fn query(&self, sql: &str, params: &[SqlValue]) -> Result<Vec<Row>> {
        let checkout = self.pool.checkout()?;
        checkout.connection().run(sql, params)
    }

    /// Like [`Database::query`], first row or `None`.
    pub fn query_one(&self, sql: &str, params: &[SqlValue]) -> Result<Option<Row>> {
        Ok(self.query(sql, params)?.into_iter().next())
    }

    /// Slice 9: run one statement and validate each row against
    /// `schema` (column name -> field, no coercion), returning kernel
    /// [`Value`] objects. Duplicate column names are `data.invalid`
    /// ({key: "columns"}) before validation; the first failing row is
    /// `validation.failed` with `details.row` (0-based) and no partial
    /// result is returned.
    pub fn query_typed(
        &self,
        sql: &str,
        params: &[SqlValue],
        schema: &Schema,
    ) -> Result<Vec<Value>> {
        let checkout = self.pool.checkout()?;
        checkout.connection().run_typed(sql, params, schema)
    }

    /// Like [`Database::query_typed`], first row or `None`; later rows
    /// are not validated.
    pub fn query_one_typed(
        &self,
        sql: &str,
        params: &[SqlValue],
        schema: &Schema,
    ) -> Result<Option<Value>> {
        let checkout = self.pool.checkout()?;
        checkout.connection().run_one_typed(sql, params, schema)
    }

    /// Run one statement, discarding any rows; reports `changes` and
    /// `last_insert_rowid` (a SELECT runs with `changes = 0`).
    pub fn execute(&self, sql: &str, params: &[SqlValue]) -> Result<ExecuteResult> {
        let checkout = self.pool.checkout()?;
        checkout.connection().run_execute(sql, params)
    }

    /// Run `f` inside a transaction on one checked-out connection:
    /// commit (returning `f`'s value) on `Ok`, rollback and rethrow on
    /// `Err` (a rollback failure never masks the original error; a panic
    /// also rolls back, then resumes). If every pooled connection is in
    /// use — e.g. re-entrant inside a transaction with `pool_size = 1` —
    /// this is `data.pool_exhausted`, never a deadlock.
    ///
    /// Inside `f`, use `tx.*`: `db.query`/`db.execute` would use a
    /// *different* pooled connection and not see uncommitted work.
    pub fn transaction<T, F>(&self, mode: TransactionMode, f: F) -> Result<T>
    where
        F: FnOnce(&Transaction) -> Result<T>,
    {
        // Checkout and thread registration are atomic under the pool
        // lock (checkout_transaction), before BEGIN; unregister only
        // after COMMIT / ROLLBACK completes, so a close() from another
        // thread at any point of the transaction — BEGIN and COMMIT
        // included — is rejected (no carve-out, like the TypeScript
        // edition), and close can never succeed just before a
        // transaction starts executing.
        let checkout = self.pool.checkout_transaction()?;
        let connection = checkout.connection();
        let thread = std::thread::current().id();
        let unregister = |pool: &Pool| {
            // Remove one registration (the same thread may hold nested
            // transactions on different pooled connections).
            let mut state = lock(&pool.state);
            if let Some(position) = state
                .transaction_threads
                .iter()
                .rposition(|id| *id == thread)
            {
                state.transaction_threads.remove(position);
            }
        };
        if let Err(error) = connection.exec_internal(mode.begin_sql()) {
            unregister(&self.pool);
            return Err(error);
        }

        let savepoints = AtomicU64::new(0);
        let tx = Transaction {
            connection,
            savepoints: &savepoints,
        };
        let outcome = catch_unwind(AssertUnwindSafe(|| f(&tx)));

        let result = match outcome {
            Ok(Ok(value)) => match connection.exec_internal("COMMIT") {
                Ok(()) => Ok(value),
                Err(error) => {
                    // e.g. a deferred foreign-key constraint: the
                    // transaction may still be open; try to roll back,
                    // then surface the commit error.
                    let _ = connection.exec_internal("ROLLBACK");
                    Err(error)
                }
            },
            Ok(Err(error)) => {
                let _ = connection.exec_internal("ROLLBACK");
                Err(error)
            }
            Err(panic) => {
                let _ = connection.exec_internal("ROLLBACK");
                unregister(&self.pool);
                resume_unwind(panic)
            }
        };
        unregister(&self.pool);
        result
    }

    /// Apply `migrations` in supplied order, skipping ones already
    /// recorded in the `_kian_migrations` tracking table
    /// (`id TEXT PRIMARY KEY, seq INTEGER NOT NULL`; `seq` is the
    /// migration's 1-based position in the supplied list at apply time).
    ///
    /// The list is validated before any database write and before the
    /// closed check (an invalid list creates no tracking table); the
    /// first defect in list order wins, and within one migration the
    /// order is id grammar, duplicate id, then statements. After
    /// validation the tracking table is ensured and the applied ids are
    /// read: an applied id absent from the list is `data.invalid`
    /// before anything new is applied. Each new migration runs in its
    /// own immediate transaction — its statements in order through the
    /// slice-7 executor (no parameters), then the tracking insert, then
    /// commit — so a failing migration rolls back fully, its original
    /// error propagates unchanged, earlier migrations stay applied and
    /// later ones are not attempted. Transaction-control statements
    /// (BEGIN/COMMIT/END/ROLLBACK/SAVEPOINT/RELEASE as a statement's
    /// first token) are rejected with `data.invalid` before any
    /// statement of that migration executes: the whole migration is
    /// pre-scanned before its transaction starts, so a COMMIT/ROLLBACK
    /// can never commit or roll back the migration transaction out
    /// from under the tracking insert. Earlier migrations in the list
    /// stay applied; already-applied (skipped) migrations are not
    /// re-scanned, since their statements never run. An empty list is
    /// valid: it creates the tracking table and applies/skips nothing. A closed database
    /// with a valid list is `data.closed`.
    pub fn migrate(&self, migrations: &[Migration]) -> Result<MigrationResult> {
        // Serialize concurrent migrate() calls for the whole
        // read-tracking/apply sequence (see migrate_lock).
        let _migrate_guard = lock(&self.migrate_lock);
        validate_migrations(migrations)?;

        self.execute(
            "CREATE TABLE IF NOT EXISTS _kian_migrations(id TEXT PRIMARY KEY, seq INTEGER NOT NULL)",
            &[],
        )?;
        let rows = self.query("SELECT id FROM _kian_migrations ORDER BY seq, rowid", &[])?;
        let mut already_applied: Vec<String> = Vec::with_capacity(rows.len());
        for row in &rows {
            if let Some(SqlValue::Text(id)) = row.get("id") {
                already_applied.push(id.clone());
            }
        }
        for id in &already_applied {
            if !migrations.iter().any(|migration| &migration.id == id) {
                return Err(invalid("Applied migration is not in the migration list.")
                    .with_detail("key", "id")
                    .with_detail("migration", id.clone()));
            }
        }

        let mut result = MigrationResult::default();
        for (index, migration) in migrations.iter().enumerate() {
            if already_applied.contains(&migration.id) {
                result.skipped.push(migration.id.clone());
                continue;
            }
            for statement in &migration.statements {
                if let Some(keyword) = migration_tx_control(statement) {
                    return Err(invalid(format!(
                        "Transaction control ({}) is not allowed in a migration statement.",
                        keyword.to_ascii_uppercase()
                    )));
                }
            }
            let seq = (index + 1) as i64;
            self.transaction(TransactionMode::Immediate, |tx| {
                for statement in &migration.statements {
                    tx.execute(statement, &[])?;
                }
                tx.execute(
                    "INSERT INTO _kian_migrations (id, seq) VALUES (?, ?)",
                    &[SqlValue::Text(migration.id.clone()), SqlValue::Integer(seq)],
                )?;
                Ok(())
            })?;
            result.applied.push(migration.id.clone());
        }
        Ok(result)
    }

    /// Close the pool. Idempotent; afterwards query/execute/transaction/
    /// migrate are `data.closed`. While any transaction is in flight — on this
    /// thread or another — close is `data.invalid` ("Cannot close
    /// database inside a transaction.") and the pool stays open; there
    /// is no cross-thread carve-out. While plain (non-transaction)
    /// work is in flight on another thread, idle connections close now
    /// and checked-out ones close as they return.
    pub fn close(&self) -> Result<()> {
        let mut state = lock(&self.pool.state);
        if !state.transaction_threads.is_empty() {
            return Err(invalid("Cannot close database inside a transaction."));
        }
        if state.closed {
            return Ok(());
        }
        state.closed = true;
        let idle = std::mem::take(&mut state.idle);
        state.total -= idle.len();
        drop(state);
        drop(idle);
        Ok(())
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.pool.state).closed
    }
}

/// Migration list validation for [`Database::migrate`], identical to the
/// TypeScript edition: first defect in list order wins; within one
/// migration, id grammar, then duplicate, then statements.
fn validate_migrations(migrations: &[Migration]) -> Result<()> {
    let mut seen: Vec<&str> = Vec::with_capacity(migrations.len());
    for migration in migrations {
        if !is_valid_migration_id(&migration.id) {
            return Err(invalid("Migration id is invalid.").with_detail("key", "id"));
        }
        if seen.contains(&migration.id.as_str()) {
            return Err(invalid("Migration ids must be unique.").with_detail("key", "id"));
        }
        seen.push(&migration.id);
        if migration.statements.is_empty() {
            return Err(invalid("Migration statements must be a non-empty list.")
                .with_detail("key", "statements"));
        }
    }
    Ok(())
}

/// Id grammar `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$` (1..=128 chars).
fn is_valid_migration_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 128 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

// ---------------------------------------------------------------------------
// Transaction (one checked-out connection; nesting is savepoints)
// ---------------------------------------------------------------------------

/// A running transaction, handed to the [`Database::transaction`]
/// closure. Nested [`Transaction::transaction`] is a savepoint: an inner
/// `Err` rolls back to the savepoint only, so the outer closure may
/// catch it and continue.
pub struct Transaction<'a> {
    connection: &'a Connection,
    savepoints: &'a AtomicU64,
}

impl Transaction<'_> {
    pub fn query(&self, sql: &str, params: &[SqlValue]) -> Result<Vec<Row>> {
        self.connection.run(sql, params)
    }

    pub fn query_one(&self, sql: &str, params: &[SqlValue]) -> Result<Option<Row>> {
        Ok(self.query(sql, params)?.into_iter().next())
    }

    pub fn query_typed(
        &self,
        sql: &str,
        params: &[SqlValue],
        schema: &Schema,
    ) -> Result<Vec<Value>> {
        self.connection.run_typed(sql, params, schema)
    }

    pub fn query_one_typed(
        &self,
        sql: &str,
        params: &[SqlValue],
        schema: &Schema,
    ) -> Result<Option<Value>> {
        self.connection.run_one_typed(sql, params, schema)
    }

    pub fn execute(&self, sql: &str, params: &[SqlValue]) -> Result<ExecuteResult> {
        self.connection.run_execute(sql, params)
    }

    /// Nested transaction via a uniquely named savepoint.
    pub fn transaction<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Transaction) -> Result<T>,
    {
        let name = format!(
            "kian_sp_{}",
            self.savepoints.fetch_add(1, Ordering::Relaxed)
        );
        self.connection
            .exec_internal(&format!("SAVEPOINT \"{name}\""))?;
        let inner = Transaction {
            connection: self.connection,
            savepoints: self.savepoints,
        };
        let outcome = catch_unwind(AssertUnwindSafe(|| f(&inner)));
        let rollback_to_savepoint = |connection: &Connection| {
            let _ = connection.exec_internal(&format!("ROLLBACK TO SAVEPOINT \"{name}\""));
            let _ = connection.exec_internal(&format!("RELEASE SAVEPOINT \"{name}\""));
        };
        match outcome {
            Ok(Ok(value)) => match self
                .connection
                .exec_internal(&format!("RELEASE SAVEPOINT \"{name}\""))
            {
                Ok(()) => Ok(value),
                Err(error) => {
                    rollback_to_savepoint(self.connection);
                    Err(error)
                }
            },
            Ok(Err(error)) => {
                rollback_to_savepoint(self.connection);
                Err(error)
            }
            Err(panic) => {
                rollback_to_savepoint(self.connection);
                resume_unwind(panic)
            }
        }
    }
}
