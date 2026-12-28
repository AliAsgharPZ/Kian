import { KianError } from "./error.ts";
import type { KianRequest } from "./router.ts";
import { parse, type Schema } from "./schema.ts";

/**
 * Extractors (slice 4): typed access to query, headers, params and JSON body.
 * Observable behavior is identical in both editions; see the slice contract.
 */

/** ASCII-only lowercase: header names fold A-Z only (lock, slice-4 packet 2). */
function asciiLower(value: string): string {
  return value.replace(/[A-Z]/g, (ch) => ch.toLowerCase());
}

function badQuery(): KianError {
  return new KianError("http.bad_request", "Invalid query string.", {
    remediation: "Percent-encode the query as UTF-8.",
    details: { reason: "invalid_query" },
  });
}

function percentDecodeStrict(value: string): string {
  // Strict percent-decoding (msg-354 lock): every `%` must be followed by
  // two hex digits and the decoded bytes must be valid UTF-8, otherwise
  // http.bad_request. Raw non-ASCII is preserved by code point (never
  // split into UTF-16 units); a raw lone surrogate is invalid.
  const bytes: number[] = [];
  const encoder = new TextEncoder();
  for (let i = 0; i < value.length; ) {
    const code = value.codePointAt(i) as number;
    const ch = String.fromCodePoint(code);
    if (ch === "%") {
      const hex = value.slice(i + 1, i + 3);
      if (!/^[0-9a-fA-F]{2}$/.test(hex)) throw badQuery();
      bytes.push(parseInt(hex, 16));
      i += 3;
      continue;
    }
    if (code >= 0xd800 && code <= 0xdfff) throw badQuery();
    for (const b of encoder.encode(ch)) bytes.push(b);
    i += ch.length;
  }
  try {
    // ignoreBOM: a leading U+FEFF (raw or %EF%BB%BF) is data, not a BOM
    // to strip — Rust String::from_utf8 preserves it (Cue, msg 364).
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(
      new Uint8Array(bytes),
    );
  } catch {
    throw badQuery();
  }
}

/**
 * Query map: `+` is space, duplicate keys last-wins, bare key → "".
 * Null-prototype map, so `__proto__`/`constructor` are ordinary keys.
 * Invalid percent-encoding or UTF-8 throws `http.bad_request`.
 */
export function query(req: KianRequest): Record<string, string> {
  const out: Record<string, string> = Object.create(null);
  const qIndex = req.path.indexOf("?");
  if (qIndex === -1) return out;
  for (const segment of req.path.slice(qIndex + 1).split("&")) {
    if (segment === "") continue;
    const eq = segment.indexOf("=");
    const rawKey = eq === -1 ? segment : segment.slice(0, eq);
    const rawValue = eq === -1 ? "" : segment.slice(eq + 1);
    const key = percentDecodeStrict(rawKey.replaceAll("+", " "));
    out[key] = percentDecodeStrict(rawValue.replaceAll("+", " "));
  }
  return out;
}

/**
 * Header lookup: ASCII case-insensitive; duplicate values join with ", "
 * (msg-354 lock, same as the HTTP adapter). Absent → undefined.
 */
export function header(req: KianRequest, name: string): string | undefined {
  const wanted = asciiLower(name);
  let joined: string | undefined;
  for (const [key, value] of Object.entries(req.headers ?? {})) {
    if (asciiLower(key) === wanted) {
      joined = joined === undefined ? value : `${joined}, ${value}`;
    }
  }
  return joined;
}

/**
 * Route params validated against a schema. A param name repeated in
 * the pattern (`/:id/:id` on `/first/second`) collapses last-wins in
 * the router's record assignment, so it extracts `second` — the Rust
 * edition collapses its param pairs identically before validation.
 */
export function extractParams<T>(req: KianRequest, schema: Schema<T>): T {
  return parse(schema, Object.assign(Object.create(null), req.params));
}

export function extractQuery<T>(req: KianRequest, schema: Schema<T>): T {
  return parse(schema, query(req));
}

/**
 * Header names ASCII-lowercased before validation; duplicates join ", ".
 * Null-prototype map, so `constructor`/`__proto__` headers survive.
 */
export function extractHeaders<T>(req: KianRequest, schema: Schema<T>): T {
  const map: Record<string, string> = Object.create(null);
  for (const [key, value] of Object.entries(req.headers ?? {})) {
    const lower = asciiLower(key);
    map[lower] =
      map[lower] === undefined ? value : `${map[lower]}, ${value}`;
  }
  return parse(schema, map);
}

function badBody(reason: "empty" | "invalid"): KianError {
  return new KianError("http.bad_request", "Request body must be valid JSON.", {
    remediation: "Send a JSON request body.",
    details: { reason },
  });
}

function stringHasLoneSurrogate(value: string): boolean {
  for (let i = 0; i < value.length; i++) {
    const unit = value.charCodeAt(i);
    if (unit >= 0xd800 && unit <= 0xdbff) {
      const next = value.charCodeAt(i + 1);
      if (!(next >= 0xdc00 && next <= 0xdfff)) return true;
      i++;
    } else if (unit >= 0xdc00 && unit <= 0xdfff) {
      return true;
    }
  }
  return false;
}

/**
 * Iterative depth + lone-surrogate scan (explicit stack, early exit past
 * depth 128): arbitrarily deep input is `http.bad_request`, never a
 * RangeError. Depth: scalar 0, `[]` 1, `[[]]` 2 — same as Rust.
 */
function jsonValueInvalid(root: unknown): boolean {
  const stack: Array<[unknown, number]> = [[root, 0]];
  while (stack.length > 0) {
    const [value, depth] = stack.pop() as [unknown, number];
    if (typeof value === "string") {
      if (stringHasLoneSurrogate(value)) return true;
    } else if (Array.isArray(value)) {
      if (depth + 1 > 128) return true;
      for (const item of value) stack.push([item, depth + 1]);
    } else if (value !== null && typeof value === "object") {
      if (depth + 1 > 128) return true;
      for (const [k, v] of Object.entries(value)) {
        if (stringHasLoneSurrogate(k)) return true;
        stack.push([v, depth + 1]);
      }
    }
  }
  return false;
}

/** Parse the JSON body; optionally validate it against a schema. */
export function extractJsonBody(req: KianRequest): unknown;
export function extractJsonBody<T>(req: KianRequest, schema: Schema<T>): T;
export function extractJsonBody<T>(
  req: KianRequest,
  schema?: Schema<T>,
): unknown {
  const body = req.body;
  if (body === undefined || /^[ \t\r\n]*$/.test(body)) throw badBody("empty");
  let value: unknown;
  try {
    value = JSON.parse(body);
  } catch {
    throw badBody("invalid");
  }
  // Parity with the Rust edition's strict parser: lone surrogates and
  // nesting deeper than 128 are invalid JSON for Kian. Content-Type is
  // not required and primitive JSON values are accepted (Cue, msg 355).
  if (jsonValueInvalid(value)) throw badBody("invalid");
  return schema === undefined ? value : parse(schema, value);
}
