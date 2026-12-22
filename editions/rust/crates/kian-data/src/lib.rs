//! Kian data layer (Rust edition), slice 7: a synchronous SQL executor on
//! SQLite. Zero external crates: FFI goes directly to the system
//! `libsqlite3` (a documented host facility; see `build.rs` for how it is
//! located). `unsafe` is confined to this crate; `kian-core` keeps
//! `#![forbid(unsafe_code)]` and is the only dependency (errors and the
//! capability registry).
//!
//! Observable behavior matches the TypeScript edition's `@kian/data`:
//! one statement per call, bare positional `?` parameters only (named
//! `@name`/`:name`/`$name` and numbered `?NNN` parameters are rejected),
//! raw SQL verbatim (no rewriting, no ORM), pooled connections opened
//! eagerly, `transaction()` checks out one connection for the whole
//! closure and nested `tx.transaction()` is a savepoint.

mod ffi;

use ffi::*;
use kian_core::{CapabilityRegistry, ErrorCode, KianError, Result};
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
pub const DATA_CAPABILITIES: [&str; 2] = ["data.sql", "data.sqlite"];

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
    /// Rows inserted/updated/deleted by the statement (0 for a SELECT).
    pub changes: i64,
    /// Rowid of the most recent successful INSERT on that connection.
    pub last_insert_rowid: i64,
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
            } else {
                let error = sqlite_error(db, true);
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
                    )),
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
                ))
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
        self.prepare_and_step(sql, &[], false).map(|_| ())
    }

    /// User statement: shape checks, then prepare/bind/step.
    fn run(&self, sql: &str, params: &[SqlValue]) -> Result<Vec<Row>> {
        check_statement_shape(sql)?;
        self.prepare_and_step(sql, params, true)
            .map(|outcome| outcome.rows)
    }

    fn run_execute(&self, sql: &str, params: &[SqlValue]) -> Result<ExecuteResult> {
        check_statement_shape(sql)?;
        let outcome = self.prepare_and_step(sql, params, false)?;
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
    ) -> Result<Outcome> {
        let mut raw_stmt: *mut sqlite3_stmt = ptr::null_mut();
        let mut tail: *const c_char = ptr::null();
        // SAFETY: sql bytes + explicit length; stmt/tail are valid
        // out-pointers. SQLite does not retain the SQL text.
        let rc = unsafe {
            sqlite3_prepare_v2(
                self.db,
                sql.as_ptr() as *const c_char,
                sql.len() as c_int,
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
            // Empty or comment/semicolon-only SQL.
            return Err(invalid("SQL statement is empty."));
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
            return Err(invalid("Only one SQL statement is allowed at a time."));
        }

        self.bind_params(&stmt, params)?;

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
        // finalized by Drop. sqlite3_changes keeps the previous writing
        // statement's count, so a read-only statement (SELECT) reports 0.
        let (changes, last_insert_rowid) = unsafe {
            let changes = if sqlite3_stmt_readonly(stmt.stmt) != 0 {
                0
            } else {
                i64::from(sqlite3_changes(self.db))
            };
            (changes, sqlite3_last_insert_rowid(self.db))
        };
        Ok(Outcome {
            rows,
            changes,
            last_insert_rowid,
        })
    }

    fn bind_params(&self, stmt: &Stmt, params: &[SqlValue]) -> Result<()> {
        // SAFETY: stmt is a live prepared statement.
        let count = unsafe { sqlite3_bind_parameter_count(stmt.stmt) };
        // Only bare positional `?` is supported. SQLite reports a name for
        // named (@name/:name/$name) and numbered (?NNN) parameters and
        // null for bare `?`; its parser already ignores anything inside
        // strings, comments and quoted identifiers.
        let mut positional = 0usize;
        let mut has_named_or_numbered = false;
        for index in 1..=count {
            // SAFETY: index is within the parameter count.
            let name = unsafe { sqlite3_bind_parameter_name(stmt.stmt, index) };
            if name.is_null() {
                positional += 1;
            } else {
                has_named_or_numbered = true;
            }
        }
        if has_named_or_numbered {
            return Err(invalid(
                "Named and numbered parameters are not supported; use positional ? parameters.",
            )
            .with_detail("expected", positional.to_string())
            .with_detail("actual", params.len().to_string()));
        }
        if positional != params.len() {
            return Err(invalid(format!(
                "Parameter count mismatch: expected {positional}, got {}.",
                params.len()
            ))
            .with_detail("expected", positional.to_string())
            .with_detail("actual", params.len().to_string()));
        }
        for (i, param) in params.iter().enumerate() {
            let index = (i + 1) as c_int;
            // SAFETY: stmt is live, index is within the parameter count,
            // and SQLITE_TRANSIENT makes SQLite copy text/blob bytes, so
            // the borrowed buffers only need to live for this call.
            let rc = unsafe {
                match param {
                    SqlValue::Null => sqlite3_bind_null(stmt.stmt, index),
                    SqlValue::Integer(value) => sqlite3_bind_int64(stmt.stmt, index, *value),
                    SqlValue::Real(value) => {
                        if !value.is_finite() {
                            return Err(invalid("Real parameters must be finite."));
                        }
                        sqlite3_bind_double(stmt.stmt, index, *value)
                    }
                    SqlValue::Text(value) => sqlite3_bind_text(
                        stmt.stmt,
                        index,
                        value.as_ptr() as *const c_char,
                        value.len() as c_int,
                        sqlite_transient(),
                    ),
                    SqlValue::Blob(value) => sqlite3_bind_blob(
                        stmt.stmt,
                        index,
                        value.as_ptr() as *const c_void,
                        value.len() as c_int,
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
// SQL shape checks (before prepare): NUL, transaction control as the first
// keyword. Emptiness and multi-statement are decided by prepare + tail.
// ---------------------------------------------------------------------------

fn check_statement_shape(sql: &str) -> Result<()> {
    if sql.contains('\0') {
        return Err(invalid("SQL must not contain NUL characters."));
    }
    if let Some(keyword) = first_keyword(sql.as_bytes()) {
        if matches!(
            keyword.as_str(),
            "BEGIN" | "COMMIT" | "END" | "ROLLBACK" | "SAVEPOINT" | "RELEASE"
        ) {
            return Err(invalid(
                "Transaction-control statements are not allowed; use transaction() instead.",
            ));
        }
    }
    Ok(())
}

/// Skip whitespace and `--` / `/* */` comments starting at `pos`.
/// An unterminated block comment consumes the rest of the input.
fn skip_trivia(bytes: &[u8], mut pos: usize, semicolons: bool) -> usize {
    loop {
        match bytes.get(pos) {
            Some(b) if b.is_ascii_whitespace() => pos += 1,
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

/// First alphabetic keyword, uppercased, skipping leading whitespace and
/// comments. `None` if the statement starts with anything else (or is
/// empty/comment-only, which prepare then rejects as empty).
fn first_keyword(bytes: &[u8]) -> Option<String> {
    let start = skip_trivia(bytes, 0, false);
    let mut end = start;
    while bytes.get(end).is_some_and(|b| b.is_ascii_alphabetic()) {
        end += 1;
    }
    if end == start {
        return None;
    }
    Some(
        bytes[start..end]
            .iter()
            .map(|b| b.to_ascii_uppercase() as char)
            .collect(),
    )
}

/// A prepare tail is acceptable only if it is whitespace, comments and
/// semicolons — anything else is a second statement.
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
                Ok(connection) => {
                    return Ok(Checkout {
                        pool: Arc::clone(self),
                        connection: Some(connection),
                    })
                }
                Err(error) => {
                    state.total -= 1;
                    return Err(error);
                }
            }
        }
        Err(KianError::new(
            ErrorCode::DataPoolExhausted,
            "All database pool connections are in use.",
        ))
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
    /// Validation, in order: path (non-empty, no NUL), pool size
    /// (1..=64), busy timeout (0..=2^31-1) — else `data.invalid`.
    pub fn open(path: &str, config: PoolConfig) -> Result<Database> {
        if path.is_empty() || path.contains('\0') {
            return Err(invalid(
                "Invalid database path: path must be a non-empty string without NUL characters.",
            )
            .with_detail("key", "path"));
        }
        if !(1..=64).contains(&config.pool_size) {
            return Err(
                invalid("Invalid pool size: pool_size must be between 1 and 64.")
                    .with_detail("key", "poolSize"),
            );
        }
        if !(0..=2_147_483_647).contains(&config.busy_timeout_ms) {
            return Err(invalid(
                "Invalid busy timeout: busy_timeout_ms must be between 0 and 2147483647.",
            )
            .with_detail("key", "busyTimeoutMs"));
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
        let checkout = self.pool.checkout()?;
        let connection = checkout.connection();
        connection.exec_internal(mode.begin_sql())?;

        let thread = std::thread::current().id();
        lock(&self.pool.state).transaction_threads.push(thread);
        let savepoints = AtomicU64::new(0);
        let tx = Transaction {
            connection,
            savepoints: &savepoints,
        };
        let outcome = catch_unwind(AssertUnwindSafe(|| f(&tx)));
        {
            // Remove one registration (the same thread may hold nested
            // transactions on different pooled connections).
            let mut state = lock(&self.pool.state);
            if let Some(position) = state
                .transaction_threads
                .iter()
                .rposition(|id| *id == thread)
            {
                state.transaction_threads.remove(position);
            }
        }

        match outcome {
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
                resume_unwind(panic)
            }
        }
    }

    /// Close the pool. Idempotent; afterwards query/execute/transaction
    /// are `data.closed`. Called re-entrantly from inside a transaction
    /// on the same thread it is `data.invalid` ("Cannot close database
    /// inside a transaction.") and the pool stays open. From another
    /// thread while work is in flight, idle connections close now and
    /// checked-out ones close as they return.
    pub fn close(&self) -> Result<()> {
        let mut state = lock(&self.pool.state);
        if state
            .transaction_threads
            .contains(&std::thread::current().id())
        {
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
