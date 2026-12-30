import { KianError } from "./error.ts";
import type { KianResponse, Middleware } from "./router.ts";

/**
 * Slice 16: ETag / conditional requests. Strong ETags are FNV-1a 64
 * over the UTF-8 body bytes: `"<16 hex>-<byte length>"`, deterministic
 * and identical in the Rust edition. No dependencies.
 */

export interface EtagOptions {
  /** Cache-Control value to set when the response has none. */
  cacheControl?: string;
}

const FNV_OFFSET = 14695981039346656037n;
const FNV_PRIME = 1099511628211n;
const MASK64 = (1n << 64n) - 1n;

export function etagFor(body: string): string {
  const bytes = new TextEncoder().encode(body);
  let hash = FNV_OFFSET;
  for (const byte of bytes) {
    hash = ((hash ^ BigInt(byte)) * FNV_PRIME) & MASK64;
  }
  return `"${hash.toString(16).padStart(16, "0")}-${bytes.length}"`;
}

function opaque(tag: string): string {
  const trimmed = tag.trim();
  return trimmed.startsWith("W/") ? trimmed.slice(2).trim() : trimmed;
}

/**
 * Weak comparison (RFC 9110): `W/` prefixes are ignored, `*` matches
 * any current representation, comma-separated lists match any entry.
 * Malformed entries simply do not match; never throws.
 */
export function etagMatches(ifNoneMatch: string | undefined, etag: string): boolean {
  if (!ifNoneMatch) return false;
  const target = opaque(etag);
  for (const entry of ifNoneMatch.split(",")) {
    const candidate = entry.trim();
    if (candidate === "*") return true;
    if (candidate !== "" && opaque(candidate) === target) return true;
  }
  return false;
}

function validateCacheControl(value: string | undefined): string | undefined {
  if (value === undefined) return undefined;
  if (
    typeof value !== "string" ||
    value.trim() === "" ||
    value.length > 256 ||
    /[\r\n]/.test(value)
  ) {
    throw new KianError("etag.invalid", "Invalid cacheControl option.", {
      remediation: "Use a non-empty Cache-Control value without CR/LF, max 256 chars.",
      details: { key: "cacheControl" },
    });
  }
  return value.trim();
}

function headerValue(
  headers: Readonly<Record<string, string>> | undefined,
  name: string,
): string | undefined {
  if (!headers) return undefined;
  for (const [key, value] of Object.entries(headers)) {
    if (key.toLowerCase() === name) return value;
  }
  return undefined;
}

/**
 * Conditional-request middleware. For GET/HEAD 200 responses it sets
 * a strong `etag` (unless the handler set one, which is respected)
 * and the configured `cache-control` (unless already present). When
 * the request `if-none-match` matches, it answers 304 with an empty
 * body, keeping only etag/cache-control (plus handler headers other
 * than content-type/content-length). Other methods and statuses
 * pass through untouched.
 */
export function etagMiddleware(options: EtagOptions = {}): Middleware {
  const cacheControl = validateCacheControl(options.cacheControl);
  return async (req, next) => {
    const response: KianResponse = await next();
    const method = req.method.toUpperCase();
    if ((method !== "GET" && method !== "HEAD") || response.status !== 200) {
      return response;
    }
    const headers: Record<string, string> = { ...response.headers };
    let etag = headerValue(headers, "etag");
    if (etag === undefined) {
      etag = etagFor(response.body);
      headers["etag"] = etag;
    }
    if (cacheControl !== undefined && headerValue(headers, "cache-control") === undefined) {
      headers["cache-control"] = cacheControl;
    }
    if (etagMatches(headerValue(req.headers, "if-none-match"), etag)) {
      for (const key of Object.keys(headers)) {
        const lower = key.toLowerCase();
        if (lower === "content-type" || lower === "content-length") delete headers[key];
      }
      return { status: 304, headers, body: "" };
    }
    return { status: response.status, headers, body: response.body };
  };
}
