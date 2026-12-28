import { DatabaseSync, type StatementSync } from "node:sqlite";
import { randomBytes } from "node:crypto";
import {
  CapabilityRegistry,
  KianError,
  Schema,
  validate,
  type FieldError,
  type Infer,
} from "@kian/core";

/**
 * Slice 7: data layer I — raw SQL executor over SQLite (node:sqlite, zero
 * npm dependencies), connection pool, transactions with savepoint nesting.
 * SQL stays visible and verbatim; no ORM. Observable behavior matches the
 * Rust edition (kian-data over system libsqlite3): validation (scan,
 * parameter count, parameter types) happens before prepare in both
 * editions, pool checkout is LIFO in both (so TEMP tables and PRAGMA
 * settings, which are connection-scoped, behave identically), and
 * `changes` is reported only for INSERT/UPDATE/DELETE.
 * Slice 8 adds migrations (see Database.migrate). Slice 9 adds typed
 * queries (see Database.queryTyped): rows mapped by column name into
 * the slice-2 schema, no coercion, duplicate columns rejected.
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

export interface Migration {
  id: string;
  statements: readonly string[];
}

export interface MigrationResult {
  applied: string[];
  skipped: string[];
}

export const DATA_CAPABILITIES: readonly string[] = [
  "data.sql",
  "data.sqlite",
  "data.migrations",
  "data.typed_queries",
];

export function registerDataCapabilities(registry: CapabilityRegistry): void {
  for (const name of DATA_CAPABILITIES) registry.register(name, true);
}

const MAX_SAFE = 9007199254740991n;
const I64_MIN = -(2n ** 63n);
const I64_MAX = 2n ** 63n - 1n;
const TX_CONTROL = new Set(["begin", "commit", "end", "rollback", "savepoint", "release"]);
const CHANGES_VERBS = new Set(["insert", "update", "delete"]);

function invalid(message: string, details?: Record<string, string>): KianError {
  return new KianError("data.invalid", message, details ? { details } : {});
}

const MIGRATION_ID = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

/**
 * Slice 8 list validation: runs before any database write and before
 * the closed check, so an invalid list creates no tracking table.
 * First defect in list order wins; within one migration the order is
 * id, then duplicate, then statements. Same rules in the Rust edition
 * (the non-array guards are TS-only runtime defense).
 */
function validateMigrations(migrations: readonly Migration[]): readonly Migration[] {
  if (!Array.isArray(migrations)) {
    throw invalid("Migrations must be a list.", { key: "migrations" });
  }
  const seen = new Set<string>();
  for (const migration of migrations) {
    const id: unknown = migration?.id;
    if (typeof id !== "string" || !MIGRATION_ID.test(id)) {
      throw invalid("Migration id is invalid.", { key: "id" });
    }
    if (seen.has(id)) {
      throw invalid("Migration ids must be unique.", { key: "id" });
    }
    seen.add(id);
    const statements: unknown = migration.statements;
    let statementsValid = Array.isArray(statements) && statements.length > 0;
    if (statementsValid) {
      // Index loop, not some(): holes in a sparse array must not pass.
      for (let i = 0; i < (statements as unknown[]).length; i++) {
        if (typeof (statements as unknown[])[i] !== "string") {
          statementsValid = false;
          break;
        }
      }
    }
    if (!statementsValid) {
      throw invalid("Migration statements must be a non-empty list.", {
        key: "statements",
      });
    }
  }
  return migrations;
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
//
// The same scanner algorithm runs in the Rust edition, so validation
// faults (empty/multi-statement, transaction control, named/numbered
// parameters, parameter count, parameter types) are decided identically
// and always before prepare — a validation fault on a missing table is
// data.invalid in both editions, never data.query_failed.

type TokenKind = "word" | "literal" | "symbol" | "param";
interface Token {
  kind: TokenKind;
  /** Lowercased word, or the symbol character. */
  text: string;
}

type ScanFault =
  | { kind: "named" }
  | { kind: "numbered" }
  | { kind: "message"; message: string };

interface Scan {
  paramCount: number;
  /** Main statement verb (after any WITH ... CTE list), lowercased. */
  verb: string | undefined;
  fault: ScanFault | undefined;
}

/** SQLite whitespace exactly: space, tab, LF, FF, CR. NBSP and VT are
 * not whitespace (NBSP is an identifier character, VT a syntax error).
 * A BOM is skipped at the start of any token, wherever SQLite skips
 * it (" \uFEFFBEGIN", "\uFEFF\uFEFFBEGIN", after a comment); inside an
 * identifier it is an identifier character (a\uFEFFb is one word).
 * Same rules in the Rust edition. */
function isSqliteWhitespace(c: string): boolean {
  return c === " " || c === "\t" || c === "\n" || c === "\f" || c === "\r";
}

/** SQLite identifier characters (idChar): alphanumerics, `_`, `$`, and
 * any character >= 0x80, so non-ASCII identifiers (é, aé) tokenize as
 * one word in both editions. */
function isIdStart(c: string): boolean {
  return /[A-Za-z_]/.test(c) || c.charCodeAt(0) >= 0x80;
}
function isIdChar(c: string): boolean {
  return /[A-Za-z0-9_$]/.test(c) || c.charCodeAt(0) >= 0x80;
}
function asciiLower(text: string): string {
  return text.replace(/[A-Z]/g, (c) => c.toLowerCase());
}

function tokenize(sql: string): {
  tokens: Token[];
  paramCount: number;
  fault: ScanFault | undefined;
  faultIndex: number;
} {
  const tokens: Token[] = [];
  let paramCount = 0;
  let fault: ScanFault | undefined;
  let faultIndex = Number.POSITIVE_INFINITY;
  const noteFault = (f: ScanFault): void => {
    if (fault === undefined) {
      fault = f;
      faultIndex = tokens.length;
    }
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
      tokens.push({ kind: "literal", text: "" });
      continue;
    }
    if (c === "[") {
      const end = sql.indexOf("]", i + 1);
      i = end === -1 ? n : end + 1;
      tokens.push({ kind: "literal", text: "" });
      continue;
    }
    if (isSqliteWhitespace(c) || c === "\uFEFF") {
      i++;
      continue;
    }
    if (c === "?") {
      if (/[0-9]/.test(sql[i + 1] ?? "")) {
        noteFault({ kind: "numbered" });
        i++;
        while (i < n && /[0-9]/.test(sql[i] as string)) i++;
      } else {
        paramCount++;
        i++;
      }
      tokens.push({ kind: "param", text: "?" });
      continue;
    }
    // Named parameters: SQLite accepts digit-start, non-ASCII and
    // $-start names (@1, :123, $1, @é, $$, @$, :$) and would silently
    // bind NULL, so any @/:/$ followed by an identifier character
    // ($ included) is the named fault.
    if (
      (c === "@" || c === ":" || c === "$") &&
      sql[i + 1] !== undefined &&
      isIdChar(sql[i + 1] as string)
    ) {
      noteFault({ kind: "named" });
      i++;
      while (i < n && isIdChar(sql[i] as string)) i++;
      tokens.push({ kind: "param", text: c });
      continue;
    }
    if (isIdStart(c)) {
      let j = i;
      while (j < n && isIdChar(sql[j] as string)) j++;
      tokens.push({ kind: "word", text: asciiLower(sql.slice(i, j)) });
      i = j;
      continue;
    }
    if (/[0-9]/.test(c)) {
      let j = i;
      while (j < n && /[0-9.]/.test(sql[j] as string)) j++;
      tokens.push({ kind: "literal", text: "" });
      i = j;
      continue;
    }
    tokens.push({ kind: "symbol", text: c });
    i++;
  }
  return { tokens, paramCount, fault, faultIndex };
}

function wordAt(tokens: Token[], index: number): string | undefined {
  const token = tokens[index];
  return token?.kind === "word" ? token.text : undefined;
}

function symbolAt(tokens: Token[], index: number): string | undefined {
  const token = tokens[index];
  return token?.kind === "symbol" ? token.text : undefined;
}

/** Index just past the balanced (...) starting at `index`, or -1. */
function skipParens(tokens: Token[], index: number): number {
  if (symbolAt(tokens, index) !== "(") return -1;
  let depth = 0;
  for (let i = index; i < tokens.length; i++) {
    const symbol = symbolAt(tokens, i);
    if (symbol === "(") depth++;
    else if (symbol === ")") {
      depth--;
      if (depth === 0) return i + 1;
    }
  }
  return -1;
}

/** Main verb: first word, or the word after a WITH ... CTE list. */
function mainVerb(tokens: Token[]): string | undefined {
  const first = wordAt(tokens, 0);
  if (first !== "with") return first;
  let i = 1;
  if (wordAt(tokens, i) === "recursive") i++;
  for (;;) {
    // CTE name (word or quoted identifier), optional column list.
    if (tokens[i] === undefined) return undefined;
    i++;
    if (symbolAt(tokens, i) === "(") {
      i = skipParens(tokens, i);
      if (i === -1) return undefined;
    }
    if (wordAt(tokens, i) !== "as") return undefined;
    i++;
    if (wordAt(tokens, i) === "materialized") i++;
    else if (wordAt(tokens, i) === "not" && wordAt(tokens, i + 1) === "materialized") i += 2;
    i = skipParens(tokens, i);
    if (i === -1) return undefined;
    if (symbolAt(tokens, i) === ",") {
      i++;
      continue;
    }
    return wordAt(tokens, i);
  }
}

/**
 * Validate the statement shape before prepare: no NUL, non-empty,
 * exactly one statement (CREATE TRIGGER ... BEGIN ... END counts as
 * one; columns named begin/end inside the body are identifiers, not
 * keywords), no transaction-control statement, only bare positional ?
 * parameters. Strings, quoted identifiers and comments are skipped.
 * The first fault in scan order wins.
 */
const MAX_FFI_BYTES = 2147483647; // i32::MAX, same limit as Rust

function scanSql(sql: unknown): Scan {
  if (typeof sql !== "string") throw invalid("SQL must be a string.");
  // Explicit data.invalid over the FFI length limit, never a wrap
  // (Kiwi review; identical limit/message in the Rust edition).
  if (sql.length > MAX_FFI_BYTES / 3 && Buffer.byteLength(sql, "utf8") > MAX_FFI_BYTES) {
    throw invalid("SQL is too large.");
  }
  if (sql.includes("\0")) throw invalid("SQL must not contain NUL characters.");
  const { tokens, paramCount, fault: tokenFault, faultIndex } = tokenize(sql);
  let fault = tokenFault;
  let faultAt = faultIndex;
  const noteFault = (f: ScanFault, index: number): void => {
    if (index < faultAt) {
      fault = f;
      faultAt = index;
    }
  };

  const first = wordAt(tokens, 0);
  if (first !== undefined && TX_CONTROL.has(first)) {
    // Transaction control is the first token, so it precedes any
    // parameter fault later in the statement.
    noteFault(
      {
        kind: "message",
        message: `Transaction control (${first.toUpperCase()}) is not allowed as a statement; use transaction().`,
      },
      0,
    );
  }

  const isTrigger =
    first === "create" &&
    (wordAt(tokens, 1) === "trigger" ||
      ((wordAt(tokens, 1) === "temp" || wordAt(tokens, 1) === "temporary") &&
        wordAt(tokens, 2) === "trigger"));

  let sawToken = false;
  let statementEnded = false;
  let inTriggerBody = false;
  let triggerDone = false;
  let caseDepth = 0;
  let parenDepth = 0;
  for (let i = 0; i < tokens.length; i++) {
    const token = tokens[i] as Token;
    const prev = tokens[i - 1];
    const next = tokens[i + 1];
    if (token.kind === "symbol" && token.text === ";") {
      if (!(inTriggerBody && caseDepth === 0)) statementEnded = true;
      continue;
    }
    sawToken = true;
    if (statementEnded) {
      noteFault({ kind: "message", message: "Only one SQL statement is allowed." }, i);
      break;
    }
    if (token.kind === "symbol" && token.text === "(") parenDepth++;
    else if (token.kind === "symbol" && token.text === ")") parenDepth--;
    if (token.kind !== "word") continue;

    if (isTrigger && !inTriggerBody && !triggerDone && token.text === "begin") {
      // The trigger body's BEGIN: bare (not NEW.begin) at paren depth 0.
      if (parenDepth === 0 && prev?.text !== ".") inTriggerBody = true;
      continue;
    }
    if (!inTriggerBody) continue;
    if (token.text === "case") {
      // A CASE expression has a WHEN at the same paren depth before the
      // next comma/semicolon/FROM; a column or alias named `case` does
      // not. `t.case` is an identifier.
      if (prev?.text === ".") continue;
      let depth = 0;
      for (let j = i + 1; j < tokens.length; j++) {
        const ahead = tokens[j] as Token;
        if (ahead.kind === "symbol" && ahead.text === "(") depth++;
        else if (ahead.kind === "symbol" && ahead.text === ")") {
          if (depth === 0) break;
          depth--;
        } else if (depth === 0) {
          if (ahead.kind === "word" && ahead.text === "when") {
            caseDepth++;
            break;
          }
          if (
            (ahead.kind === "symbol" && (ahead.text === "," || ahead.text === ";")) ||
            (ahead.kind === "word" &&
              (ahead.text === "from" ||
                ahead.text === "end" ||
                ahead.text === "else" ||
                ahead.text === "then"))
          ) {
            break;
          }
        }
      }
    } else if (token.text === "end") {
      // Identifiers: NEW.end, SET end = ..., a column named end in a
      // list (followed by , or ) or an operator). The trigger's closing
      // END is followed only by ; or end of input, and a CASE's END
      // closes the innermost CASE.
      if (prev?.text === "." || next?.text === "=") continue;
      // Operand position: THEN end ELSE ..., ELSE end END, WHEN end,
      // SELECT end, x > end, FROM end / INTO end (table named end) —
      // a bare identifier named end, not a closer. A CASE/trigger
      // closing END follows a complete expression.
      // by/like/glob/regexp/match are themselves valid column names
      // (THEN by END closes the CASE), so they put end in operand
      // position only in their operator form, decided by the token
      // before them: ORDER/GROUP/PARTITION/INDEXED BY end, <operand>
      // [NOT] LIKE/GLOB/REGEXP/MATCH end, <pattern> ESCAPE end,
      // <operand> COLLATE end. THEN NOT like END still closes (NOT's
      // operand is like). When the token before is itself one of
      // like/glob/regexp/match/escape/collate, decide by the token
      // before that: by LIKE like END / '1%' ESCAPE like END /
      // 'a' COLLATE like END have like as pattern/escape-char/
      // collation name, so END closes; like LIKE end / escape LIKE
      // end have the first word as the operand column, so end is
      // the pattern. JOIN end / UPDATE end name a table.
      const prevPrev = tokens[i - 2];
      const operandEnd = (token: Token | undefined): boolean =>
        token !== undefined &&
        (token.kind === "literal" ||
          token.kind === "param" ||
          (token.kind === "symbol" && token.text === ")") ||
          (token.kind === "word" &&
            ![
              "then", "else", "when", "case", "select", "where", "and",
              "or", "not", "on", "having", "distinct", "as", "is", "in",
              "between", "limit", "from", "into", "join", "update",
            ].includes(token.text)));
      const operatorWords = [
        "like", "glob", "regexp", "match", "escape", "collate",
      ];
      const operatorForm =
        prev?.kind === "word" &&
        ((prev.text === "by" &&
          prevPrev?.kind === "word" &&
          ["order", "group", "partition", "indexed"].includes(prevPrev.text)) ||
          (operatorWords.includes(prev.text) &&
            (prevPrev?.kind === "word" && operatorWords.includes(prevPrev.text)
              ? !(
                  operandEnd(tokens[i - 3]) ||
                  (tokens[i - 3]?.kind === "word" &&
                    tokens[i - 3]?.text === "not" &&
                    operandEnd(tokens[i - 4]))
                )
              : operandEnd(prevPrev) ||
                (prevPrev?.kind === "word" &&
                  prevPrev.text === "not" &&
                  operandEnd(tokens[i - 3])))));
      if (
        operatorForm ||
        (prev !== undefined &&
          ((prev.kind === "word" &&
            [
              "then", "else", "when", "case", "select", "where", "and",
              "or", "not", "on", "having", "distinct", "as", "is", "in",
              "between", "limit", "from", "into", "join", "update",
            ].includes(prev.text)) ||
            (prev.kind === "symbol" && "(,=<>+-*/%&|!~".includes(prev.text))))
      ) {
        continue;
      }
      if (caseDepth > 0) {
        caseDepth--;
      } else if (next === undefined || (next.kind === "symbol" && next.text === ";")) {
        inTriggerBody = false;
        triggerDone = true;
        statementEnded = true;
      }
    }
    // `begin` inside the body is an identifier (column name), never a
    // nested block: SQLite trigger bodies do not nest BEGIN...END.
  }
  if (!sawToken) {
    noteFault({ kind: "message", message: "SQL contains no statement." }, tokens.length);
  }
  return { paramCount, verb: mainVerb(tokens), fault };
}

/**
 * Slice 8 amendment (Sam review): the transaction-control keyword a
 * migration statement starts with, if any. Detection is the first
 * token of the statement under the slice-7 tokenizer — SQLite
 * whitespace, a BOM at a token start and -- / block comments before
 * it are skipped, ASCII case is folded, and strings/quoted
 * identifiers are literal tokens, never keywords — so BEGIN /
 * COMMIT / END / ROLLBACK / SAVEPOINT / RELEASE (including forms
 * like COMMIT TRANSACTION, ROLLBACK TO x, RELEASE SAVEPOINT x) are
 * caught, while a column named `commit` or the literal 'COMMIT'
 * inside a statement is not. Same rule in the Rust edition.
 */
function migrationTxControl(sql: string): string | undefined {
  const first = wordAt(tokenize(sql).tokens, 0);
  return first !== undefined && TX_CONTROL.has(first) ? first : undefined;
}

function validateParams(
  params: readonly SqlValue[] | undefined,
  scan: Scan,
): SqlValue[] {
  const list = params ?? [];
  if (!Array.isArray(list)) throw invalid("Parameters must be an array.");
  if (scan.fault !== undefined) {
    if (scan.fault.kind === "named" || scan.fault.kind === "numbered") {
      throw invalid(
        scan.fault.kind === "named"
          ? "Named parameters are not supported; use bare ?."
          : "Numbered parameters (?NNN) are not supported; use bare ?.",
        { expected: String(scan.paramCount), actual: String(list.length) },
      );
    }
    throw invalid(scan.fault.message);
  }
  if (list.length !== scan.paramCount) {
    throw invalid(`Expected ${scan.paramCount} parameters, got ${list.length}.`, {
      expected: String(scan.paramCount),
      actual: String(list.length),
    });
  }
  for (const value of list) {
    if (typeof value === "string") {
      if (
        value.length > MAX_FFI_BYTES / 3 &&
        Buffer.byteLength(value, "utf8") > MAX_FFI_BYTES
      ) {
        throw invalid("Text parameter is too large.");
      }
      continue;
    }
    if (value instanceof Uint8Array) {
      if (value.byteLength > MAX_FFI_BYTES) {
        throw invalid("Blob parameter is too large.");
      }
      continue;
    }
    if (value === null) continue;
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

/** Integer-valued numbers within i64 bind as INTEGER (via BigInt), so
 * typeof(?) is 'integer' exactly like the Rust edition; -0 binds as 0.
 * Other finite numbers bind as REAL. */
function bindValue(value: SqlValue): SqlValue {
  if (
    typeof value === "number" &&
    Number.isInteger(value) &&
    value >= -9223372036854775808 &&
    value < 9223372036854775808
  ) {
    return BigInt(value);
  }
  return value;
}

function readValue(value: unknown): SqlValue {
  if (typeof value === "bigint") {
    return value >= -MAX_SAFE && value <= MAX_SAFE ? Number(value) : value;
  }
  return value as SqlValue;
}

// --- Slice 9: typed queries ----------------------------------------------
//
// Each result row is mapped column-name -> value and validated with the
// slice-2 schema, no coercion: TEXT "1" is not an integer, INTEGER 7 is
// not a string, NULL only where nullable, unknown columns are
// unknown_field, a missing required column is required, defaults and
// optional behave exactly as slice 2. Duplicate column names are
// rejected before schema validation (data.invalid, {key: "columns"}) —
// never the raw layer's silent last-wins; the check uses the statement's
// column list, so it fires even on an empty result. The first failing
// row wins: the error is slice 2's validation.failed shape (same
// message/remediation/details) plus details.row, the 0-based row index
// as a decimal string, and no partial result is returned. An INTEGER
// beyond ±(2^53-1) into a number/integer field is a validation.range
// failure (never a lossy float); into any other field it is the usual
// validation.type. A BLOB fails every schema type (no implicit decode).
// Executor/closed/pool/constraint failures propagate unchanged from
// slice 7, and a SQL error outranks validation (rows are fetched first).
// Same rules in the Rust edition.

/** Escape a field name the way slice-2 error paths do. */
function escapeFieldPath(name: string): string {
  return name
    .replace(/\\/g, "\\\\")
    .replace(/\./g, "\\.")
    .replace(/\[/g, "\\[")
    .replace(/\]/g, "\\]");
}

function assertNoDuplicateColumns(columns: readonly string[]): void {
  if (new Set(columns).size !== columns.length) {
    throw invalid("Duplicate column names are not allowed in typed queries.", {
      key: "columns",
    });
  }
}

function typedValidationError(errors: readonly FieldError[], row: number): KianError {
  const first = errors[0];
  return new KianError(
    "validation.failed",
    `Validation failed with ${errors.length} error(s)` +
      (first ? `; first at "${first.path}": expected ${first.expected}.` : "."),
    {
      remediation: "Fix the listed fields and retry.",
      details: {
        errorCount: String(errors.length),
        firstPath: first?.path ?? "",
        firstCode: first?.code ?? "",
        row: String(row),
      },
    },
  );
}

function typedRow<S extends Schema<unknown>>(
  columns: readonly string[],
  values: readonly SqlValue[],
  schema: S,
  row: number,
): Infer<S> {
  const input: Record<string, unknown> = Object.create(null) as Record<string, unknown>;
  // Fields whose INTEGER value is beyond the safe bound and whose schema
  // kind is numeric: their validation.type becomes validation.range.
  const rangeFields = new Map<string, string>();
  columns.forEach((name, index) => {
    const value = values[index] as SqlValue;
    if (typeof value === "bigint" && (value > MAX_SAFE || value < -MAX_SAFE)) {
      const kind = schema.objectFieldKind(name);
      if (kind === "integer" || kind === "number") rangeFields.set(name, kind);
    }
    input[name] = value;
  });
  const result = validate(schema, input);
  if (result.ok) return result.value as Infer<S>;
  const errors = result.errors.map((error) => {
    for (const [name, kind] of rangeFields) {
      if (error.code === "validation.type" && error.path === escapeFieldPath(name)) {
        return {
          ...error,
          code: "validation.range" as const,
          expected: `${kind} between -9007199254740991 and 9007199254740991`,
        };
      }
    }
    return error;
  });
  throw typedValidationError(errors, row);
}

// --- Connection / pool ----------------------------------------------------

interface PoolSpec {
  /** What DatabaseSync opens (a plain path, or the internal memory URI). */
  target: string;
  /** The user-facing path, for error details. */
  path: string;
  isMemory: boolean;
  poolSize: number;
  busyTimeoutMs: number;
}

interface PooledConnection {
  db: DatabaseSync;
}

/** Format a pragma readback value the way the Rust edition formats it. */
function formatReadback(value: unknown): string {
  if (value === undefined || value === null) return "None";
  if (typeof value === "string") return `Some(Text(${JSON.stringify(value)}))`;
  if (typeof value === "bigint") return `Some(Integer(${value}))`;
  if (typeof value === "number") {
    return Number.isInteger(value) ? `Some(Integer(${value}))` : `Some(Real(${value}))`;
  }
  return `Some(${String(value)})`;
}

function openConnection(spec: PoolSpec): PooledConnection {
  let db: DatabaseSync;
  try {
    db = new DatabaseSync(spec.target);
  } catch (err) {
    const mapped = mapSqliteError(err);
    throw new KianError("data.open_failed", mapped.message, {
      cause: err,
      details: { sqliteCode: mapped.details.sqliteCode ?? "1", path: spec.path },
    });
  }
  try {
    // Per-connection pragmas, verified by reading them back (the Rust
    // edition does the same); any failure is data.open_failed and the
    // half-open connection is closed, never leaked into the pool.
    const setAndExpect = (setSql: string, readSql: string, wanted: unknown, what: string): void => {
      db.exec(setSql);
      const row = db.prepare(readSql).get() as Record<string, unknown> | undefined;
      const got = row === undefined ? undefined : Object.values(row)[0];
      if (got !== wanted) {
        throw new KianError(
          "data.open_failed",
          `Could not enable ${what} (got ${formatReadback(got)}).`,
          { details: { sqliteCode: "0", path: spec.path } },
        );
      }
    };
    setAndExpect("PRAGMA foreign_keys = ON", "PRAGMA foreign_keys", 1, "foreign_keys");
    setAndExpect(
      `PRAGMA busy_timeout = ${spec.busyTimeoutMs}`,
      "PRAGMA busy_timeout",
      spec.busyTimeoutMs,
      "busy_timeout",
    );
    if (!spec.isMemory) {
      setAndExpect("PRAGMA journal_mode = WAL", "PRAGMA journal_mode", "wal", "journal_mode=WAL");
      setAndExpect("PRAGMA synchronous = NORMAL", "PRAGMA synchronous", 1, "synchronous=NORMAL");
    }
  } catch (err) {
    try {
      db.close();
    } catch {
      // best effort; the open failure below is the real error
    }
    if (err instanceof KianError) throw err;
    const mapped = mapSqliteError(err);
    throw new KianError("data.open_failed", mapped.message, {
      cause: err,
      details: { sqliteCode: mapped.details.sqliteCode ?? "1", path: spec.path },
    });
  }
  return { db };
}

class Connection {
  readonly #pooled: PooledConnection;
  constructor(pooled: PooledConnection) {
    this.#pooled = pooled;
  }

  private prepare(sql: string, params: readonly SqlValue[] | undefined): {
    stmt: StatementSync;
    bound: SqlValue[];
    verb: string | undefined;
  } {
    const scan = scanSql(sql);
    const bound = validateParams(params, scan).map(bindValue);
    let stmt: StatementSync;
    try {
      stmt = this.#pooled.db.prepare(sql);
    } catch (err) {
      throw mapSqliteError(err);
    }
    stmt.setReadBigInts(true);
    return { stmt, bound, verb: scan.verb };
  }

  /** Rows as column list + value arrays, so duplicate column names
   * survive (the object form would collapse them last-wins). */
  private queryArrays(
    sql: string,
    params?: readonly SqlValue[],
  ): { columns: string[]; rows: SqlValue[][] } {
    const { stmt, bound } = this.prepare(sql, params);
    stmt.setReturnArrays(true);
    let columns: string[];
    let raw: unknown[][];
    try {
      columns = stmt.columns().map((column) => column.name);
      raw = stmt.all(...(bound as never[])) as unknown as unknown[][];
    } catch (err) {
      throw mapSqliteError(err);
    }
    return {
      columns,
      rows: raw.map((row) => row.map((value) => readValue(value))),
    };
  }

  query(sql: string, params?: readonly SqlValue[]): Row[] {
    const { columns, rows } = this.queryArrays(sql, params);
    return rows.map((values) => {
      const out: Row = Object.create(null) as Row;
      // Duplicate names: last wins, exactly like the Rust Row::get.
      columns.forEach((name, index) => {
        out[name] = values[index] as SqlValue;
      });
      return out;
    });
  }

  queryOne(sql: string, params?: readonly SqlValue[]): Row | null {
    const rows = this.query(sql, params);
    return rows[0] ?? null;
  }

  queryTyped<S extends Schema<unknown>>(
    sql: string,
    params: readonly SqlValue[],
    schema: S,
  ): Infer<S>[] {
    if (!(schema instanceof Schema)) {
      throw invalid("Schema must be a Kian schema.", { key: "schema" });
    }
    const { columns, rows } = this.queryArrays(sql, params);
    assertNoDuplicateColumns(columns);
    return rows.map((values, index) => typedRow(columns, values, schema, index));
  }

  queryOneTyped<S extends Schema<unknown>>(
    sql: string,
    params: readonly SqlValue[],
    schema: S,
  ): Infer<S> | null {
    if (!(schema instanceof Schema)) {
      throw invalid("Schema must be a Kian schema.", { key: "schema" });
    }
    const { columns, rows } = this.queryArrays(sql, params);
    assertNoDuplicateColumns(columns);
    const first = rows[0];
    // Like queryOne: many rows is not an error; only the first row is
    // validated, later rows never enter the typed layer.
    return first === undefined ? null : typedRow(columns, first, schema, 0);
  }

  execute(sql: string, params?: readonly SqlValue[]): ExecuteResult {
    const { stmt, bound, verb } = this.prepare(sql, params);
    try {
      const result = stmt.run(...(bound as never[]));
      // `changes` is defined only for INSERT/UPDATE/DELETE (including
      // WITH ... INSERT/UPDATE/DELETE ... RETURNING); every other
      // statement (SELECT, PRAGMA, DDL, EXPLAIN, REPLACE, ...) reports
      // 0, never the connection's stale count. Same in the Rust edition.
      const changes = verb !== undefined && CHANGES_VERBS.has(verb) ? Number(result.changes) : 0;
      return {
        changes,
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
  queryTyped<S extends Schema<unknown>>(
    sql: string,
    params: readonly SqlValue[],
    schema: S,
  ): Infer<S>[];
  queryOneTyped<S extends Schema<unknown>>(
    sql: string,
    params: readonly SqlValue[],
    schema: S,
  ): Infer<S> | null;
  execute(sql: string, params?: readonly SqlValue[]): ExecuteResult;
  transaction<T>(fn: (tx: Transaction) => T): T;
}

/** Validity of one transaction facade; children die with their parent. */
interface FacadeState {
  valid: boolean;
  parent: FacadeState | undefined;
}

function facadeAlive(state: FacadeState): boolean {
  return state.valid && (state.parent === undefined || facadeAlive(state.parent));
}

export class Database {
  readonly #spec: PoolSpec;
  /** Idle connections as a stack: checkout pops, checkin pushes (LIFO,
   * like the Rust edition), so consecutive calls reuse one connection
   * and connection-scoped state (TEMP tables, PRAGMAs) is identical. */
  readonly #idle: PooledConnection[];
  #total: number;
  #closed = false;
  #inTransaction = 0;
  #savepointSeq = 0;

  constructor(spec: PoolSpec, idle: PooledConnection[]) {
    this.#spec = spec;
    this.#idle = idle;
    this.#total = idle.length;
  }

  get closed(): boolean {
    return this.#closed;
  }

  #assertOpen(): void {
    if (this.#closed) throw new KianError("data.closed", "Database is closed.");
  }

  #checkout(): PooledConnection {
    this.#assertOpen();
    const idle = this.#idle.pop();
    if (idle !== undefined) return idle;
    if (this.#total < this.#spec.poolSize) {
      // A previously discarded connection is replaced on demand.
      const fresh = openConnection(this.#spec);
      this.#total++;
      return fresh;
    }
    throw new KianError("data.pool_exhausted", "All pooled connections are busy.", {
      remediation: "Increase the pool size or finish the open transaction first.",
    });
  }

  #checkin(pooled: PooledConnection): void {
    if (this.#closed || pooled.db.isTransaction) {
      // Closed pool, or a connection left mid-transaction (failed
      // COMMIT/ROLLBACK): discard it; checkout replaces it on demand.
      // A dirty connection never returns to the pool.
      this.#total--;
      try {
        pooled.db.close();
      } catch {
        // best effort
      }
    } else {
      this.#idle.push(pooled);
    }
  }

  #withConnection<T>(fn: (conn: Connection) => T): T {
    const pooled = this.#checkout();
    try {
      return fn(new Connection(pooled));
    } finally {
      this.#checkin(pooled);
    }
  }

  query(sql: string, params?: readonly SqlValue[]): Row[] {
    return this.#withConnection((conn) => conn.query(sql, params));
  }

  queryOne(sql: string, params?: readonly SqlValue[]): Row | null {
    return this.#withConnection((conn) => conn.queryOne(sql, params));
  }

  /**
   * Slice 9: run one statement and validate each row against `schema`
   * (column name -> field, no coercion). Duplicate column names are
   * `data.invalid` ({key: "columns"}) before validation; the first
   * failing row throws `validation.failed` with details.row (0-based)
   * and no partial result is returned.
   */
  queryTyped<S extends Schema<unknown>>(
    sql: string,
    params: readonly SqlValue[],
    schema: S,
  ): Infer<S>[] {
    return this.#withConnection((conn) => conn.queryTyped(sql, params, schema));
  }

  /** Like queryTyped, first row or null; later rows are not validated. */
  queryOneTyped<S extends Schema<unknown>>(
    sql: string,
    params: readonly SqlValue[],
    schema: S,
  ): Infer<S> | null {
    return this.#withConnection((conn) => conn.queryOneTyped(sql, params, schema));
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
    const state: FacadeState = { valid: true, parent: undefined };
    try {
      conn.execRaw(`BEGIN ${mode.toUpperCase()}`);
      let result: T;
      try {
        result = fn(this.#txFacade(conn, state));
        // The facade dies with the fn, before commit/rollback, so a
        // stored handle (or an async continuation) cannot write later.
        state.valid = false;
        if (isThenable(result)) {
          throw invalid("Transaction function must be synchronous; it returned a promise.");
        }
      } catch (err) {
        state.valid = false;
        this.#rollbackQuiet(conn);
        throw err;
      }
      try {
        conn.execRaw("COMMIT");
      } catch (err) {
        // e.g. a deferred foreign-key constraint: the transaction may
        // still be open; roll back, then surface the commit error. If
        // rollback also fails, #checkin discards the dirty connection.
        this.#rollbackQuiet(conn);
        throw err;
      }
      return result;
    } finally {
      state.valid = false;
      this.#inTransaction--;
      this.#checkin(pooled);
    }
  }

  /**
   * Slice 8: apply migrations in supplied order, skipping ones already
   * recorded in `_kian_migrations`. Each new migration runs in its own
   * immediate transaction (statements via the slice-7 executor with no
   * parameters, then the tracking insert), so a failing migration rolls
   * back fully, earlier ones stay applied, later ones are not attempted,
   * and the original error propagates unchanged. `seq` is the 1-based
   * position in the supplied list at apply time.
   *
   * Transaction-control statements (BEGIN/COMMIT/END/ROLLBACK/
   * SAVEPOINT/RELEASE as a statement's first token) are rejected with
   * `data.invalid` before any statement of that migration executes:
   * the whole migration is pre-scanned before its transaction starts,
   * so a COMMIT/ROLLBACK can never commit or roll back the migration
   * transaction out from under the tracking insert. Earlier migrations
   * in the list stay applied; already-applied (skipped) migrations are
   * not re-scanned, since their statements never run.
   */
  migrate(migrations: readonly Migration[]): MigrationResult {
    const list = validateMigrations(migrations);
    this.#assertOpen();
    this.execute(
      "CREATE TABLE IF NOT EXISTS _kian_migrations " +
        "(id TEXT PRIMARY KEY, seq INTEGER NOT NULL)",
    );
    const appliedIds = this.query(
      "SELECT id FROM _kian_migrations ORDER BY seq, rowid",
    )
      .map((row) => row.id)
      // Non-text tracking rows (only possible via manual writes) are
      // ignored, matching the Rust edition.
      .filter((id): id is string => typeof id === "string");
    const known = new Set(list.map((migration) => migration.id));
    for (const id of appliedIds) {
      if (!known.has(id)) {
        throw invalid("Applied migration is not in the migration list.", {
          key: "id",
          migration: id,
        });
      }
    }
    const alreadyApplied = new Set(appliedIds);
    const applied: string[] = [];
    const skipped: string[] = [];
    list.forEach((migration, index) => {
      if (alreadyApplied.has(migration.id)) {
        skipped.push(migration.id);
        return;
      }
      for (const statement of migration.statements) {
        const keyword = migrationTxControl(statement);
        if (keyword !== undefined) {
          throw invalid(
            `Transaction control (${keyword.toUpperCase()}) is not allowed in a migration statement.`,
          );
        }
      }
      this.transaction(
        (tx) => {
          for (const statement of migration.statements) tx.execute(statement);
          tx.execute("INSERT INTO _kian_migrations (id, seq) VALUES (?, ?)", [
            migration.id,
            index + 1,
          ]);
        },
        { mode: "immediate" },
      );
      applied.push(migration.id);
    });
    return { applied, skipped };
  }

  #rollbackQuiet(conn: Connection): void {
    try {
      conn.execRaw("ROLLBACK");
    } catch {
      // Rollback failure never masks the original error.
    }
  }

  #assertFacade(state: FacadeState): void {
    if (this.#closed) throw new KianError("data.closed", "Database is closed.");
    if (!facadeAlive(state)) {
      throw invalid("Transaction handle is no longer valid.");
    }
  }

  #txFacade(conn: Connection, state: FacadeState): Transaction {
    const db = this;
    return {
      query: (sql, params) => {
        db.#assertFacade(state);
        return conn.query(sql, params);
      },
      queryOne: (sql, params) => {
        db.#assertFacade(state);
        return conn.queryOne(sql, params);
      },
      queryTyped: (sql, params, schema) => {
        db.#assertFacade(state);
        return conn.queryTyped(sql, params, schema);
      },
      queryOneTyped: (sql, params, schema) => {
        db.#assertFacade(state);
        return conn.queryOneTyped(sql, params, schema);
      },
      execute: (sql, params) => {
        db.#assertFacade(state);
        return conn.execute(sql, params);
      },
      transaction<T>(fn: (tx: Transaction) => T): T {
        db.#assertFacade(state);
        const name = `kian_sp_${++db.#savepointSeq}`;
        conn.execRaw(`SAVEPOINT ${name}`);
        const innerState: FacadeState = { valid: true, parent: state };
        let result: T;
        try {
          result = fn(db.#txFacade(conn, innerState));
          innerState.valid = false;
          if (isThenable(result)) {
            throw invalid("Transaction function must be synchronous; it returned a promise.");
          }
        } catch (err) {
          innerState.valid = false;
          try {
            conn.execRaw(`ROLLBACK TO ${name}`);
            conn.execRaw(`RELEASE ${name}`);
          } catch {
            // Never mask the original error.
          }
          throw err;
        }
        try {
          conn.execRaw(`RELEASE ${name}`);
        } catch (err) {
          try {
            conn.execRaw(`ROLLBACK TO ${name}`);
            conn.execRaw(`RELEASE ${name}`);
          } catch {
            // Never mask the release error.
          }
          throw err;
        }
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
    const idle = this.#idle.splice(0);
    this.#total -= idle.length;
    for (const pooled of idle) {
      try {
        pooled.db.close();
      } catch {
        // Closing is best-effort per connection; close() itself is idempotent.
      }
    }
  }
}

/** Thenable check; a throwing `then` getter propagates (the caller rolls
 * back and rethrows it, like any other throw from the fn). */
function isThenable(result: unknown): boolean {
  return (
    result !== null &&
    (typeof result === "object" || typeof result === "function") &&
    typeof (result as { then?: unknown }).then === "function"
  );
}

export function openDatabase(options: OpenDatabaseOptions): Database {
  const { path } = options ?? ({} as OpenDatabaseOptions);
  const poolSize = options?.poolSize ?? 4;
  const busyTimeoutMs = options?.busyTimeoutMs ?? 5000;
  if (typeof path !== "string" || path.length === 0 || path.includes("\0")) {
    throw invalid("Database path must be non-empty and without NUL characters.", {
      key: "path",
    });
  }
  if (/^file:/i.test(path)) {
    // URI paths are not part of the contract (plain file path or
    // :memory: only); the Rust edition rejects them identically.
    throw invalid("Database path must not be a file: URI; use a plain file path or :memory:.", {
      key: "path",
    });
  }
  if (!Number.isInteger(poolSize) || poolSize < 1 || poolSize > 64) {
    throw invalid("poolSize must be an integer between 1 and 64.", { key: "poolSize" });
  }
  if (!Number.isInteger(busyTimeoutMs) || busyTimeoutMs < 0 || busyTimeoutMs > 2147483647) {
    throw invalid("busyTimeoutMs must be an integer between 0 and 2147483647.", {
      key: "busyTimeoutMs",
    });
  }
  const isMemory = path === ":memory:";
  const spec: PoolSpec = {
    target: isMemory
      ? `file:kian-${randomBytes(8).toString("hex")}?mode=memory&cache=shared`
      : path,
    path,
    isMemory,
    poolSize,
    busyTimeoutMs,
  };
  const idle: PooledConnection[] = [];
  try {
    for (let k = 0; k < poolSize; k++) idle.push(openConnection(spec));
  } catch (err) {
    for (const pooled of idle) {
      try {
        pooled.db.close();
      } catch {
        // best effort
      }
    }
    throw err;
  }
  return new Database(spec, idle);
}
