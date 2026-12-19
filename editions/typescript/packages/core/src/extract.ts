import { KianError } from "./error.ts";
import type { KianRequest } from "./router.ts";
import { parse, type Schema } from "./schema.ts";

/**
 * Extractors (slice 4): typed access to query, headers, params and JSON body.
 * Observable behavior is identical in both editions; see the slice contract.
 */

function percentDecodeLossy(value: string): string {
  // Byte-wise percent-decoding, UTF-8 lossy replacement; malformed `%`
  // stays literal. Same algorithm as the Rust edition.
  const bytes: number[] = [];
  const encoder = new TextEncoder();
  for (let i = 0; i < value.length; i++) {
    const ch = value[i] as string;
    if (ch === "%" && i + 2 < value.length) {
      const hex = value.slice(i + 1, i + 3);
      if (/^[0-9a-fA-F]{2}$/.test(hex)) {
        bytes.push(parseInt(hex, 16));
        i += 2;
        continue;
      }
    }
    for (const b of encoder.encode(ch)) bytes.push(b);
  }
  return new TextDecoder("utf-8").decode(new Uint8Array(bytes));
}

/** Query map: `+` is space, duplicate keys last-wins, bare key → "". */
export function query(req: KianRequest): Record<string, string> {
  const out: Record<string, string> = {};
  const qIndex = req.path.indexOf("?");
  if (qIndex === -1) return out;
  for (const segment of req.path.slice(qIndex + 1).split("&")) {
    if (segment === "") continue;
    const eq = segment.indexOf("=");
    const rawKey = eq === -1 ? segment : segment.slice(0, eq);
    const rawValue = eq === -1 ? "" : segment.slice(eq + 1);
    const key = percentDecodeLossy(rawKey.replaceAll("+", " "));
    out[key] = percentDecodeLossy(rawValue.replaceAll("+", " "));
  }
  return out;
}

/** Case-insensitive header lookup; first match wins. */
export function header(req: KianRequest, name: string): string | undefined {
  const wanted = name.toLowerCase();
  for (const [key, value] of Object.entries(req.headers ?? {})) {
    if (key.toLowerCase() === wanted) return value;
  }
  return undefined;
}

export function extractParams<T>(req: KianRequest, schema: Schema<T>): T {
  return parse(schema, { ...req.params });
}

export function extractQuery<T>(req: KianRequest, schema: Schema<T>): T {
  return parse(schema, query(req));
}

/** Header names are lowercased before validation; first occurrence wins. */
export function extractHeaders<T>(req: KianRequest, schema: Schema<T>): T {
  const map: Record<string, string> = {};
  for (const [key, value] of Object.entries(req.headers ?? {})) {
    const lower = key.toLowerCase();
    if (!(lower in map)) map[lower] = value;
  }
  return parse(schema, map);
}

function badBody(reason: "empty" | "invalid"): KianError {
  return new KianError("http.bad_request", "Request body must be valid JSON.", {
    remediation: "Send a JSON request body.",
    details: { reason },
  });
}

function hasLoneSurrogate(value: unknown): boolean {
  if (typeof value === "string") {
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
  if (Array.isArray(value)) return value.some(hasLoneSurrogate);
  if (value !== null && typeof value === "object") {
    return Object.entries(value).some(
      ([k, v]) => hasLoneSurrogate(k) || hasLoneSurrogate(v),
    );
  }
  return false;
}

function depthOf(value: unknown): number {
  if (Array.isArray(value)) {
    return 1 + value.reduce((m, v) => Math.max(m, depthOf(v)), 0);
  }
  if (value !== null && typeof value === "object") {
    return (
      1 + Object.values(value).reduce((m, v) => Math.max(m, depthOf(v)), 0)
    );
  }
  return 0;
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
  // nesting deeper than 128 are invalid JSON for Kian.
  if (hasLoneSurrogate(value) || depthOf(value) > 128) throw badBody("invalid");
  return schema === undefined ? value : parse(schema, value);
}
