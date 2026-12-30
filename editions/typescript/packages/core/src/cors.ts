import { KianError } from "./error.ts";
import type { KianRequest, KianResponse, Middleware } from "./router.ts";

/**
 * Slice 15: CORS policy + middleware. Observable behavior is identical
 * in the Rust edition; no code is shared.
 *
 * Contract (both editions):
 * - `origins` is a non-empty allowlist: `"*"`, `"null"`, or
 *   `http(s)://host[:port]` with no path. `"*"` with credentials is
 *   invalid. Duplicates (after normalization) are invalid everywhere.
 * - `methods` defaults to DELETE, GET, HEAD, PATCH, POST, PUT
 *   (stored sorted); `allowedHeaders`/`exposedHeaders` default to []
 *   (stored lowercase, sorted); `maxAgeSeconds` defaults to 600
 *   (integer 0..86400); `credentials` defaults to false.
 * - Bad config throws `cors.invalid` (400) with details.key naming
 *   the option. Validation order: options, origins, credentials,
 *   methods, allowedHeaders, exposedHeaders, maxAgeSeconds.
 * - No Origin header: no CORS headers, never a preflight.
 * - Disallowed origin: no `access-control-allow-origin`; actual
 *   requests pass through untouched (the browser blocks), preflights
 *   answer 204 with only the `vary` header.
 * - Preflight = OPTIONS + Origin + Access-Control-Request-Method.
 *   Allowed only when the origin matches, the requested method is in
 *   `methods`, and every requested header is in `allowedHeaders`.
 *   Allowed preflight: 204, empty body, deterministic sorted headers.
 * - Response header names are lowercase; keys are inserted sorted.
 */

export interface CorsOptions {
  origins: string[];
  credentials?: boolean;
  methods?: string[];
  allowedHeaders?: string[];
  exposedHeaders?: string[];
  maxAgeSeconds?: number;
}

export interface CorsRequest {
  method: string;
  headers?: Readonly<Record<string, string>>;
}

const VARY_ACTUAL = "Origin";
const VARY_PREFLIGHT =
  "Origin, Access-Control-Request-Method, Access-Control-Request-Headers";
const HEADER_TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
const METHOD_TOKEN = /^[A-Z][A-Z0-9_-]*$/;
const HOST_LABEL = /^[a-z0-9]([a-z0-9-]*[a-z0-9])?$/;
const DEFAULT_METHODS = ["DELETE", "GET", "HEAD", "PATCH", "POST", "PUT"];

function invalid(key: string, expected: string): KianError {
  return new KianError("cors.invalid", `Invalid CORS: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key },
  });
}

/** Normalized origin ("*", "null", lowercase scheme://host[:port]) or null. */
function normalizeOrigin(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const origin = value.trim();
  if (origin === "*" || origin === "null") return origin;
  const match = /^(https?):\/\/([^/:?#@\s]+)(?::([0-9]+))?$/.exec(origin.toLowerCase());
  if (match === null) return null;
  const [, scheme, host, port] = match as unknown as [string, string, string, string?];
  const labels = host.split(".");
  if (labels.some((label) => !HOST_LABEL.test(label))) return null;
  if (port !== undefined) {
    const n = Number(port);
    if (n < 1 || n > 65535 || String(n) !== port) return null;
    return `${scheme}://${host}:${port}`;
  }
  return `${scheme}://${host}`;
}

function normalizeList(
  key: string,
  value: unknown,
  normalize: (item: unknown) => string | null,
  expected: string,
  allowEmpty: boolean,
): string[] {
  if (!Array.isArray(value) || (!allowEmpty && value.length === 0)) {
    throw invalid(key, expected);
  }
  const out: string[] = [];
  for (const item of value) {
    const normalized = normalize(item);
    if (normalized === null) throw invalid(key, expected);
    if (out.includes(normalized)) throw invalid(key, `${expected} without duplicates`);
    out.push(normalized);
  }
  return out.sort();
}

function headerValue(
  headers: Readonly<Record<string, string>> | undefined,
  name: string,
): string | undefined {
  for (const [key, value] of Object.entries(headers ?? {})) {
    if (key.toLowerCase() === name) return value.trim();
  }
  return undefined;
}

function sortedRecord(entries: [string, string][]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of [...entries].sort((a, b) => (a[0] < b[0] ? -1 : 1))) {
    out[key] = value;
  }
  return out;
}

export class CorsPolicy {
  readonly origins: readonly string[];
  readonly credentials: boolean;
  readonly methods: readonly string[];
  readonly allowedHeaders: readonly string[];
  readonly exposedHeaders: readonly string[];
  readonly maxAgeSeconds: number;

  constructor(options: CorsOptions) {
    if (typeof options !== "object" || options === null || Array.isArray(options)) {
      throw invalid("options", "an object");
    }
    this.origins = normalizeList(
      "origins",
      options.origins,
      normalizeOrigin,
      'a non-empty array of "*", "null", or http(s)://host[:port] origins',
      false,
    );
    if (options.credentials !== undefined && typeof options.credentials !== "boolean") {
      throw invalid("credentials", "a boolean");
    }
    this.credentials = options.credentials ?? false;
    if (this.credentials && this.origins.includes("*")) {
      throw invalid("origins", 'an allowlist without "*" when credentials are enabled');
    }
    this.methods =
      options.methods === undefined
        ? [...DEFAULT_METHODS]
        : normalizeList(
            "methods",
            options.methods,
            (item) =>
              typeof item === "string" && METHOD_TOKEN.test(item.trim().toUpperCase())
                ? item.trim().toUpperCase()
                : null,
            "a non-empty array of HTTP method names",
            false,
          );
    const headerList = (key: "allowedHeaders" | "exposedHeaders"): string[] =>
      options[key] === undefined
        ? []
        : normalizeList(
            key,
            options[key],
            (item) =>
              typeof item === "string" && HEADER_TOKEN.test(item.trim())
                ? item.trim().toLowerCase()
                : null,
            "an array of HTTP header names",
            true,
          );
    this.allowedHeaders = headerList("allowedHeaders");
    this.exposedHeaders = headerList("exposedHeaders");
    const maxAge = options.maxAgeSeconds ?? 600;
    if (!Number.isInteger(maxAge) || maxAge < 0 || maxAge > 86400) {
      throw invalid("maxAgeSeconds", "an integer between 0 and 86400");
    }
    this.maxAgeSeconds = maxAge;
  }

  /** ACAO value for this Origin header, or null when not allowed. */
  #allowOrigin(origin: string): string | null {
    if (this.origins.includes("*")) return "*";
    const normalized = normalizeOrigin(origin);
    if (normalized === null) return null;
    return this.origins.includes(normalized) ? origin : null;
  }

  isPreflight(req: CorsRequest): boolean {
    return (
      req.method.toUpperCase() === "OPTIONS" &&
      headerValue(req.headers, "origin") !== undefined &&
      headerValue(req.headers, "access-control-request-method") !== undefined
    );
  }

  /** Headers for an actual (non-preflight) request; {} without Origin. */
  actualHeaders(req: CorsRequest): Record<string, string> {
    const origin = headerValue(req.headers, "origin");
    if (origin === undefined) return {};
    const allow = this.#allowOrigin(origin);
    if (allow === null) return { vary: VARY_ACTUAL };
    const entries: [string, string][] = [
      ["access-control-allow-origin", allow],
      ["vary", VARY_ACTUAL],
    ];
    if (this.credentials) entries.push(["access-control-allow-credentials", "true"]);
    if (this.exposedHeaders.length > 0) {
      entries.push(["access-control-expose-headers", this.exposedHeaders.join(", ")]);
    }
    return sortedRecord(entries);
  }

  /** 204 preflight response, or null when req is not a preflight. */
  preflightResponse(req: CorsRequest): KianResponse | null {
    if (!this.isPreflight(req)) return null;
    const denied: KianResponse = {
      status: 204,
      headers: { vary: VARY_PREFLIGHT },
      body: "",
    };
    const origin = headerValue(req.headers, "origin") as string;
    const allow = this.#allowOrigin(origin);
    if (allow === null) return denied;
    const requestedMethod = (
      headerValue(req.headers, "access-control-request-method") as string
    ).toUpperCase();
    if (!this.methods.includes(requestedMethod)) return denied;
    const requestedHeaders = headerValue(req.headers, "access-control-request-headers");
    if (requestedHeaders !== undefined && requestedHeaders !== "") {
      for (const name of requestedHeaders.split(",")) {
        const normalized = name.trim().toLowerCase();
        if (!HEADER_TOKEN.test(normalized) || !this.allowedHeaders.includes(normalized)) {
          return denied;
        }
      }
    }
    const entries: [string, string][] = [
      ["access-control-allow-methods", this.methods.join(", ")],
      ["access-control-allow-origin", allow],
      ["access-control-max-age", String(this.maxAgeSeconds)],
      ["vary", VARY_PREFLIGHT],
    ];
    if (this.allowedHeaders.length > 0) {
      entries.push(["access-control-allow-headers", this.allowedHeaders.join(", ")]);
    }
    if (this.credentials) entries.push(["access-control-allow-credentials", "true"]);
    return { status: 204, headers: sortedRecord(entries), body: "" };
  }

  /** Merge actual-request CORS headers into a response (ours win). */
  apply(req: CorsRequest, response: KianResponse): KianResponse {
    const cors = this.actualHeaders(req);
    const names = new Set(Object.keys(cors));
    const headers: Record<string, string> = {};
    for (const [key, value] of Object.entries(response.headers)) {
      if (!names.has(key.toLowerCase())) headers[key] = value;
    }
    Object.assign(headers, cors);
    return { ...response, headers };
  }
}

export function createCors(options: CorsOptions): CorsPolicy {
  return new CorsPolicy(options);
}

/**
 * Middleware: preflights short-circuit with 204 (next not called);
 * actual requests continue and get CORS headers merged in. Note the
 * router only runs middleware around a matched route, so register an
 * OPTIONS route for preflights, or call preflightResponse() earlier.
 */
export function corsMiddleware(options: CorsOptions): Middleware {
  const policy = new CorsPolicy(options);
  return async (req: KianRequest, next) => {
    const preflight = policy.preflightResponse(req);
    if (preflight !== null) return preflight;
    return policy.apply(req, await next());
  };
}
