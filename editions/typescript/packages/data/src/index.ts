import { DatabaseSync, type StatementSync } from "node:sqlite";
import { randomBytes } from "node:crypto";
import { CapabilityRegistry, KianError } from "@kian/core";

/**
 * Slice 7: data layer I — raw SQL executor over SQLite (node:sqlite, zero
 * npm dependencies), connection pool, transactions with savepoint nesting.
 * SQL stays visible and verbatim; no ORM. Observable behavior matches the
 * Rust edition (kian-data over system libsqlite3).
 */

export type SqlValue = null | number | bigint | string | Uint8Array;
export type Row = Record<string, SqlValue>;

export interface ExecuteResult {
  changes: number;
  lastInsertRowid: number | bigint;
}

export interface OpenDatabaseOptions {
  path: string;
  poolSize?: number;
  busyTimeoutMs?: number;
}

export type TransactionMode = "deferred" | "immediate" | "exclusive";

export interface TransactionOptions {
  mode?: TransactionMode;
}

export const DATA_CAPABILITIES: readonly string[] = ["data.sql", "data.sqlite"];

export function registerDataCapabilities(registry: CapabilityRegistry): void {
  for (const name of DATA_CAPABILITIES) registry.register(name, true);
}

const MAX_SAFE = 9007199254740991n;
const I64_MIN = -(2n ** 63n);
const I64_MAX = 2n ** 63n - 1n;
const TX_CONTROL = new Set(["begin", "commit", "end", "rollback", "savepoint", "release"]);

function invalid(message: string, details?: Record<string, string>): KianError {
  return new KianError("data.invalid", message, details ? { details } : {});
}

/** Map a node:sqlite error to the structured data.* codes. */
function mapSqliteError(err: unknown): KianError {
  if (err instanceof KianError) return err;
  const e = err as { message?: string; errcode?: number };
  const message = typeof e?.message === "string" ? e.message : String(err);
  const extended = typeof e?.errcode === "number" ? e.errcode : 1;
  const primary = extended & 0xff;
  const code = primary === 19 ? "data.constraint" : "data.query_failed";
  return new KianError(code, message, {
    cause: err,
    details: { sqliteCode: String(extended) },
  });
}

// --- SQL scanning: one statement, bare ? params only ---------------------

interface Scan {
  paramCount: number;
  firstWord: string | undefined;
}

/**
 * Validate the statement shape before prepare: non-empty, exactly one
 * statement (CREATE TRIGGER ... BEGIN ... END counts as one), no
 * transaction-control statement, only bare positional ? parameters.
 * Strings, quoted identifiers and comments are skipped.
 */
function scanSql(sql: unknown): Scan {
  if (typeof sql !== "string") throw invalid("SQL must be a string.");
  const words: string[] = [];
  let paramCount = 0;
  let depth = 0; // BEGIN/CASE..END depth inside a trigger body
  let statementEnded = false;
  let sawToken = false;
  const isTrigger = (): boolean => {
    const w = words;
    return (
      w[0] === "create" &&
      (w[1] === "trigger" ||
        ((w[1] === "temp" || w[1] === "temporary") && w[2] === "trigger"))
    );
  };
  let i = 0;
  const n = sql.length;
  while (i < n) {
    const c = sql[i] as string;
    if (c === "-" && sql[i + 1] === "-") {
      while (i < n && sql[i] !== "\n") i++;
      continue;
    }
    if (c === "/" && sql[i + 1] === "*") {
      const end = sql.indexOf("*/", i + 2);
      i = end === -1 ? n : end + 2;
      continue;
    }
    if (c === "'" || c === '"' || c === "`") {
      i++;
      while (i < n) {
        if (sql[i] === c) {
          if (sql[i + 1] === c) i += 2;
          else {
            i++;
            break;
          }
        } else i++;
      }
      if (statementEnded) throw invalid("Only one SQL statement is allowed.");
      sawToken = true;
      continue;
    }
    if (c === "[") {
      const end = sql.indexOf("]", i + 1);
      i = end === -1 ? n : end + 1;
      if (statementEnded) throw invalid("Only one SQL statement is allowed.");
      sawToken = true;
      continue;
    }
    if (/\s/.test(c)) {
      i++;
      continue;
    }
    if (c === ";") {
      if (depth === 0) statementEnded = true;
      i++;
      continue;
    }
    if (statementEnded) throw invalid("Only one SQL statement is allowed.");
    sawToken = true;
    if (c === "?") {
      if (/[0-9]/.test(sql[i + 1] ?? "")) {
        throw invalid("Numbered parameters (?NNN) are not supported; use bare ?.");
      }
      paramCount++;
      i++;
      continue;
    }
    if ((c === "@" || c === ":" || c === "$") && /[A-Za-z_]/.test(sql[i + 1] ?? "")) {
      throw invalid("Named parameters are not supported; use bare ?.");
    }
    if (/[A-Za-z_]/.test(c)) {
      let j = i;
      while (j < n && /[A-Za-z0-9_$]/.test(sql[j] as string)) j++;
      const word = sql.slice(i, j).toLowerCase();
      words.push(word);
      if (isTrigger()) {
        if (word === "begin" || word === "case") depth++;
        else if (word === "end" && depth > 0) depth--;
      }
      i = j;
      continue;
    }
    i++;
  }
  if (!sawToken) throw invalid("SQL contains no statement.");
  const first = words[0];
  if (first !== undefined && TX_CONTROL.has(first)) {
    throw invalid(
      `Transaction control (${first.toUpperCase()}) is not allowed as a statement; use transaction().`,
    );
  }
  return { paramCount, firstWord: first };
}

function validateParams(params: readonly SqlValue[] | undefined, expected: number): SqlValue[] {
  const list = params ?? [];
  if (!Array.isArray(list)) throw invalid("Parameters must be an array.");
  if (list.length !== expected) {
    throw invalid(`Expected ${expected} parameters, got ${list.length}.`, {
      expected: String(expected),
      actual: String(list.length),
    });
  }
  for (const value of list) {
    if (value === null || typeof value === "string" || value instanceof Uint8Array) continue;
    if (typeof value === "bigint") {
      if (value < I64_MIN || value > I64_MAX) {
        throw invalid("Integer parameter is outside the signed 64-bit range.");
      }
      continue;
    }
    if (typeof value === "number") {
      if (!Number.isFinite(value)) throw invalid("Numeric parameter must be finite.");
      continue;
    }
    throw invalid(
      `Unsupported parameter type: ${value === undefined ? "undefined" : typeof value}.`,
    );
  }
  return list;
}

function readValue(value: unknown): SqlValue {
  if (typeof value === "bigint") {
    return value >= -MAX_SAFE && value <= MAX_SAFE ? Number(value) : value;
  }
  return value as SqlValue;
}

// --- Connection / pool ----------------------------------------------------

interface PooledConnection {
  db: DatabaseSync;
  busy: boolean;
}

class Connection {
  readonly #pooled: PooledConnection;
  constructor(pooled: PooledConnection) {
    this.#pooled = pooled;
  }

  private prepare(sql: string, params: readonly SqlValue[] | undefined): {
    stmt: StatementSync;
    bound: SqlValue[];
    firstWord: string | undefined;
  } {
    const { paramCount, firstWord } = scanSql(sql);
    const bound = validateParams(params, paramCount);
    let stmt: StatementSync;
    try {
      stmt = this.#pooled.db.prepare(sql);
    } catch (err) {
      throw mapSqliteError(err);
    }
    stmt.setReadBigInts(true);
    return { stmt, bound, firstWord };
  }

  query(sql: string, params?: readonly SqlValue[]): Row[] {
    const { stmt, bound } = this.prepare(sql, params);
    let raw: Record<string, unknown>[];
    try {
      raw = stmt.all(...(bound as never[])) as Record<string, unknown>[];
    } catch (err) {
      throw mapSqliteError(err);
    }
    return raw.map((row) => {
      const out: Row = Object.create(null) as Row;
      for (const [key, value] of Object.entries(row)) out[key] = readValue(value);
      return out;
    });
  }

  queryOne(sql: string, params?: readonly SqlValue[]): Row | null {
    const rows = this.query(sql, params);
    return rows[0] ?? null;
  }

  execute(sql: string, params?: readonly SqlValue[]): ExecuteResult {
    const { stmt, bound, firstWord } = this.prepare(sql, params);
    try {
      const result = stmt.run(...(bound as never[]));
      // node:sqlite reports the connection's stale change count for
      // read-only statements; the contract (and Rust's sqlite3_stmt_readonly
      // gate) says execute(SELECT) changes 0. A statement returning columns
      // whose verb is not a writing verb is read-only for this purpose.
      const writing = ["insert", "update", "delete", "replace"].includes(firstWord ?? "");
      const readOnly = !writing && stmt.columns().length > 0;
      return {
        changes: readOnly ? 0 : Number(result.changes),
        lastInsertRowid: readValue(
          typeof result.lastInsertRowid === "number"
            ? BigInt(result.lastInsertRowid)
            : result.lastInsertRowid,
        ) as number | bigint,
      };
    } catch (err) {
      throw mapSqliteError(err);
    }
  }

  execRaw(sql: string): void {
    try {
      this.#pooled.db.exec(sql);
    } catch (err) {
      throw mapSqliteError(err);
    }
  }
}

export interface Transaction {
  query(sql: string, params?: readonly SqlValue[]): Row[];
  queryOne(sql: string, params?: readonly SqlValue[]): Row | null;
  execute(sql: string, params?: readonly SqlValue[]): ExecuteResult;
  transaction<T>(fn: (tx: Transaction) => T): T;
}

export class Database {
  readonly #pool: PooledConnection[];
  #closed = false;
  #inTransaction = 0;
  #savepointSeq = 0;
  #roundRobin = 0;

  constructor(pool: PooledConnection[]) {
    this.#pool = pool;
  }

  get closed(): boolean {
    return this.#closed;
  }

  #assertOpen(): void {
    if (this.#closed) throw new KianError("data.closed", "Database is closed.");
  }

  #checkout(): PooledConnection {
    for (let k = 0; k < this.#pool.length; k++) {
      const conn = this.#pool[(this.#roundRobin + k) % this.#pool.length] as PooledConnection;
      if (!conn.busy) {
        conn.busy = true;
        this.#roundRobin = (this.#roundRobin + k + 1) % this.#pool.length;
        return conn;
      }
    }
    throw new KianError(
      "data.pool_exhausted",
      "All pooled connections are busy.",
      { remediation: "Increase poolSize or finish the open transaction first." },
    );
  }

  #withConnection<T>(fn: (conn: Connection) => T): T {
    this.#assertOpen();
    const pooled = this.#checkout();
    try {
      return fn(new Connection(pooled));
    } finally {
      pooled.busy = false;
    }
  }

  query(sql: string, params?: readonly SqlValue[]): Row[] {
    return this.#withConnection((conn) => conn.query(sql, params));
  }

  queryOne(sql: string, params?: readonly SqlValue[]): Row | null {
    return this.#withConnection((conn) => conn.queryOne(sql, params));
  }

  execute(sql: string, params?: readonly SqlValue[]): ExecuteResult {
    return this.#withConnection((conn) => conn.execute(sql, params));
  }

  transaction<T>(fn: (tx: Transaction) => T, options: TransactionOptions = {}): T {
    this.#assertOpen();
    const mode = options.mode ?? "immediate";
    if (mode !== "deferred" && mode !== "immediate" && mode !== "exclusive") {
      throw invalid(`Invalid transaction mode: ${String(mode)}.`);
    }
    const pooled = this.#checkout();
    const conn = new Connection(pooled);
    this.#inTransaction++;
    try {
      conn.execRaw(`BEGIN ${mode.toUpperCase()}`);
      let result: T;
      try {
        result = fn(this.#txFacade(conn));
      } catch (err) {
        this.#rollbackQuiet(conn);
        throw err;
      }
      if (
        result !== null &&
        (typeof result === "object" || typeof result === "function") &&
        typeof (result as { then?: unknown }).then === "function"
      ) {
        this.#rollbackQuiet(conn);
        throw invalid("Transaction function must be synchronous; it returned a promise.");
      }
      conn.execRaw("COMMIT");
      return result;
    } finally {
      this.#inTransaction--;
      pooled.busy = false;
    }
  }

  #rollbackQuiet(conn: Connection): void {
    try {
      conn.execRaw("ROLLBACK");
    } catch {
      // Rollback failure never masks the original error.
    }
  }

  #txFacade(conn: Connection): Transaction {
    const db = this;
    return {
      query: (sql, params) => conn.query(sql, params),
      queryOne: (sql, params) => conn.queryOne(sql, params),
      execute: (sql, params) => conn.execute(sql, params),
      transaction<T>(fn: (tx: Transaction) => T): T {
        const name = `kian_sp_${++db.#savepointSeq}`;
        conn.execRaw(`SAVEPOINT ${name}`);
        let result: T;
        try {
          result = fn(db.#txFacade(conn));
        } catch (err) {
          try {
            conn.execRaw(`ROLLBACK TO ${name}`);
            conn.execRaw(`RELEASE ${name}`);
          } catch {
            // Never mask the original error.
          }
          throw err;
        }
        if (
          result !== null &&
          (typeof result === "object" || typeof result === "function") &&
          typeof (result as { then?: unknown }).then === "function"
        ) {
          try {
            conn.execRaw(`ROLLBACK TO ${name}`);
            conn.execRaw(`RELEASE ${name}`);
          } catch {
            // Never mask.
          }
          throw invalid("Transaction function must be synchronous; it returned a promise.");
        }
        conn.execRaw(`RELEASE ${name}`);
        return result;
      },
    };
  }

  close(): void {
    if (this.#closed) return;
    if (this.#inTransaction > 0) {
      throw invalid("Cannot close database inside a transaction.");
    }
    this.#closed = true;
    for (const pooled of this.#pool) {
      try {
        pooled.db.close();
      } catch {
        // Closing is best-effort per connection; close() itself is idempotent.
      }
    }
  }
}

export function openDatabase(options: OpenDatabaseOptions): Database {
  const { path } = options ?? ({} as OpenDatabaseOptions);
  const poolSize = options?.poolSize ?? 4;
  const busyTimeoutMs = options?.busyTimeoutMs ?? 5000;
  if (typeof path !== "string" || path.length === 0 || path.includes("\0")) {
    throw invalid("Database path must be a non-empty string without NUL bytes.");
  }
  if (!Number.isInteger(poolSize) || poolSize < 1 || poolSize > 64) {
    throw invalid("poolSize must be an integer between 1 and 64.");
  }
  if (!Number.isInteger(busyTimeoutMs) || busyTimeoutMs < 0 || busyTimeoutMs > 2147483647) {
    throw invalid("busyTimeoutMs must be an integer between 0 and 2147483647.");
  }
  const isMemory = path === ":memory:";
  const target = isMemory
    ? `file:kian-${randomBytes(8).toString("hex")}?mode=memory&cache=shared`
    : path;
  const pool: PooledConnection[] = [];
  try {
    for (let k = 0; k < poolSize; k++) {
      const db = new DatabaseSync(target);
      db.exec(`PRAGMA foreign_keys = ON; PRAGMA busy_timeout = ${busyTimeoutMs};`);
      if (!isMemory) db.exec("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;");
      pool.push({ db, busy: false });
    }
  } catch (err) {
    for (const pooled of pool) {
      try {
        pooled.db.close();
      } catch {
        // best effort
      }
    }
    const mapped = mapSqliteError(err);
    throw new KianError("data.open_failed", mapped.message, {
      cause: err,
      details: { ...mapped.details, path },
    });
  }
  return new Database(pool);
}
