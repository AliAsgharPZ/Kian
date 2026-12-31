import { KianError } from "./error.ts";
import { problemResponse } from "./problem.ts";
import type { KianRequest, KianResponse, Middleware } from "./router.ts";

/**
 * Slice 14: CORS + security headers middleware. Observable behavior is
 * identical in the Rust edition; no code is shared. Invalid options fail
 * at construction with `cors.invalid` / `security.invalid`, message
 * `Invalid <area>: "<key>" must be <expected>.`
 */

export interface CorsOptions {
  /** `"*"` or `scheme://host[:port]` entries; default `["*"]`. */
  origins?: string[];
  /** Default false; cannot combine with a `"*"` origin. */
  credentials?: boolean;
  /** Uppercase method tokens; default GET/POST/PUT/PATCH/DELETE/OPTIONS. */
  methods?: string[];
  /** Request headers allowed in preflight; default none. */
  allowedHeaders?: string[];
  /** Response headers exposed to scripts; default none. */
  exposedHeaders?: string[];
  /** Preflight cache seconds, integer 0-86400; default 600. */
  maxAgeSec?: number;
}

export type ReferrerPolicy =
  | "no-referrer"
  | "no-referrer-when-downgrade"
  | "origin"
  | "origin-when-cross-origin"
  | "same-origin"
  | "strict-origin"
  | "strict-origin-when-cross-origin"
  | "unsafe-url";

export interface HstsOptions {
  /** Integer 0-63072000. */
  maxAgeSec: number;
  includeSubDomains?: boolean;
  /** Requires includeSubDomains and maxAgeSec >= 31536000. */
  preload?: boolean;
}

/** Each option may be `false` to leave the handler value untouched. */
export interface SecurityHeadersOptions {
  contentSecurityPolicy?: string | false;
  frameOptions?: "DENY" | "SAMEORIGIN" | false;
  referrerPolicy?: ReferrerPolicy | false;
  permissionsPolicy?: string | false;
  crossOriginOpenerPolicy?:
    | "same-origin"
    | "same-origin-allow-popups"
    | "unsafe-none"
    | false;
  /** Default true: `x-content-type-options: nosniff`. */
  contentTypeOptions?: boolean;
  /** Disabled by default. */
  hsts?: HstsOptions | false;
}

const ORIGINS_EXPECTED =
  'a non-empty list of at most 100 origins ("*" or scheme://host[:port])';
const METHODS_EXPECTED =
  "a non-empty list of uppercase HTTP method tokens (max 32 chars each)";
const HEADERS_EXPECTED = "a list of at most 100 valid HTTP header names";
const STRING_EXPECTED =
  "a non-empty string of at most 2048 characters without control characters, or false";
const HSTS_EXPECTED =
  "false or an object {maxAgeSec, includeSubDomains?, preload?} with maxAgeSec an integer between 0 and 63072000";

const HEADER_TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
const METHOD_TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Z]+$/;
const ORIGIN_PATTERN =
  /^[a-z][a-z0-9+.-]*:\/\/(?:\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9.-]+)(?::([0-9]+))?$/;

const REFERRER_POLICIES: readonly string[] = [
  "no-referrer",
  "no-referrer-when-downgrade",
  "origin",
  "origin-when-cross-origin",
  "same-origin",
  "strict-origin",
  "strict-origin-when-cross-origin",
  "unsafe-url",
];

function invalidCors(key: string, expected: string): KianError {
  return new KianError("cors.invalid", `Invalid CORS: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key },
  });
}

function invalidSecurity(key: string, expected: string): KianError {
  return new KianError(
    "security.invalid",
    `Invalid security headers: "${key}" must be ${expected}.`,
    { remediation: `Set "${key}" to ${expected}.`, details: { key } },
  );
}

function isOptionsObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function dedupe(values: string[]): string[] {
  return [...new Set(values)];
}

function parseOrigins(value: unknown): string[] {
  if (value === undefined) return ["*"];
  if (!Array.isArray(value) || value.length === 0 || value.length > 100) {
    throw invalidCors("origins", ORIGINS_EXPECTED);
  }
  for (const origin of value) {
    if (typeof origin !== "string") throw invalidCors("origins", ORIGINS_EXPECTED);
    if (origin === "*") continue;
    const match = ORIGIN_PATTERN.exec(origin);
    if (match === null) throw invalidCors("origins", ORIGINS_EXPECTED);
    if (match[1] !== undefined) {
      const port = Number(match[1]);
      if (port < 1 || port > 65535) throw invalidCors("origins", ORIGINS_EXPECTED);
    }
  }
  return dedupe(value as string[]);
}

function parseMethods(value: unknown): string[] {
  if (value === undefined) {
    return ["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];
  }
  if (!Array.isArray(value) || value.length === 0) {
    throw invalidCors("methods", METHODS_EXPECTED);
  }
  for (const method of value) {
    if (
      typeof method !== "string" ||
      method.length > 32 ||
      !METHOD_TOKEN.test(method)
    ) {
      throw invalidCors("methods", METHODS_EXPECTED);
    }
  }
  return dedupe(value as string[]);
}

function parseHeaderList(
  value: unknown,
  key: "allowedHeaders" | "exposedHeaders",
): string[] {
  if (value === undefined) return [];
  if (!Array.isArray(value) || value.length > 100) {
    throw invalidCors(key, HEADERS_EXPECTED);
  }
  const lowered: string[] = [];
  for (const header of value) {
    if (typeof header !== "string" || !HEADER_TOKEN.test(header)) {
      throw invalidCors(key, HEADERS_EXPECTED);
    }
    lowered.push(header.toLowerCase());
  }
  return dedupe(lowered);
}

/** First header matching `name` case-insensitively, or undefined. */
function requestHeader(req: KianRequest, name: string): string | undefined {
  for (const [headerName, value] of Object.entries(req.headers ?? {})) {
    if (headerName.toLowerCase() === name && typeof value === "string") {
      return value;
    }
  }
  return undefined;
}

/** Set `name` (lowercase) overwriting any case variants the handler set. */
function setHeader(response: KianResponse, name: string, value: string): void {
  for (const existing of Object.keys(response.headers)) {
    if (existing.toLowerCase() === name) delete response.headers[existing];
  }
  response.headers[name] = value;
}

/**
 * Merge `Origin` into Vary: append to an existing vary header (keeping
 * its key) unless it already lists Origin or `*`; set `vary: Origin`
 * when absent.
 */
function mergeVaryOrigin(response: KianResponse): void {
  const existingKey = Object.keys(response.headers).find(
    (name) => name.toLowerCase() === "vary",
  );
  if (existingKey === undefined) {
    response.headers["vary"] = "Origin";
    return;
  }
  const current = response.headers[existingKey] as string;
  const tokens = current
    .split(",")
    .map((token) => token.trim().toLowerCase())
    .filter((token) => token !== "");
  if (tokens.includes("*") || tokens.includes("origin")) return;
  response.headers[existingKey] =
    current.trim() === "" ? "Origin" : `${current}, Origin`;
}

const PREFLIGHT_VARY =
  "Origin, Access-Control-Request-Method, Access-Control-Request-Headers";

export function corsMiddleware(options: CorsOptions = {}): Middleware {
  if (!isOptionsObject(options)) throw invalidCors("options", "an object");
  const origins = parseOrigins(options.origins);
  const credentials = options.credentials ?? false;
  if (typeof credentials !== "boolean") {
    throw invalidCors("credentials", "a boolean");
  }
  const wildcard = origins.includes("*");
  if (credentials && wildcard) {
    throw invalidCors("credentials", 'false when origins contains "*"');
  }
  const methods = parseMethods(options.methods);
  const allowedHeaders = parseHeaderList(options.allowedHeaders, "allowedHeaders");
  const exposedHeaders = parseHeaderList(options.exposedHeaders, "exposedHeaders");
  const maxAgeSec = options.maxAgeSec ?? 600;
  if (
    typeof maxAgeSec !== "number" ||
    !Number.isInteger(maxAgeSec) ||
    maxAgeSec < 0 ||
    maxAgeSec > 86400
  ) {
    throw invalidCors("maxAgeSec", "an integer between 0 and 86400");
  }

  return async (req, next) => {
    const rawOrigin = requestHeader(req, "origin");
    const origin = rawOrigin?.trim();
    if (origin === undefined || origin === "") return next();
    const allowed = wildcard || origins.includes(origin);
    const allowOrigin = wildcard ? "*" : origin;

    const requestedMethod = requestHeader(
      req,
      "access-control-request-method",
    )?.trim();
    const isPreflight =
      req.method === "OPTIONS" &&
      requestedMethod !== undefined &&
      requestedMethod !== "";
    if (isPreflight) {
      const requestedHeaders = (
        requestHeader(req, "access-control-request-headers") ?? ""
      )
        .split(",")
        .map((header) => header.trim().toLowerCase())
        .filter((header) => header !== "");
      const ok =
        allowed &&
        methods.includes(requestedMethod.toUpperCase()) &&
        requestedHeaders.every((header) => allowedHeaders.includes(header));
      if (!ok) {
        const response = problemResponse(
          new KianError("auth.forbidden", "CORS preflight rejected."),
          req.requestId,
        );
        response.headers["vary"] = PREFLIGHT_VARY;
        return response;
      }
      const headers: Record<string, string> = {
        "access-control-allow-origin": allowOrigin,
        "access-control-allow-methods": methods.join(", "),
      };
      if (allowedHeaders.length > 0) {
        headers["access-control-allow-headers"] = allowedHeaders.join(", ");
      }
      if (maxAgeSec > 0) {
        headers["access-control-max-age"] = String(maxAgeSec);
      }
      if (credentials) {
        headers["access-control-allow-credentials"] = "true";
      }
      headers["vary"] = PREFLIGHT_VARY;
      return { status: 204, headers, body: "" };
    }

    const response = await next();
    if (allowed) {
      setHeader(response, "access-control-allow-origin", allowOrigin);
      if (exposedHeaders.length > 0) {
        setHeader(
          response,
          "access-control-expose-headers",
          exposedHeaders.join(", "),
        );
      }
      if (credentials) {
        setHeader(response, "access-control-allow-credentials", "true");
      }
    }
    mergeVaryOrigin(response);
    return response;
  };
}

function hasControlChar(text: string): boolean {
  for (const char of text) {
    const cp = char.codePointAt(0) as number;
    if (cp <= 0x1f || cp === 0x7f) return true;
  }
  return false;
}

function parseStringOption(
  value: unknown,
  key: string,
  fallback: string,
): string | undefined {
  if (value === undefined) return fallback;
  if (value === false) return undefined;
  if (typeof value !== "string") throw invalidSecurity(key, STRING_EXPECTED);
  const trimmed = value.trim();
  if (
    trimmed === "" ||
    [...trimmed].length > 2048 ||
    hasControlChar(trimmed)
  ) {
    throw invalidSecurity(key, STRING_EXPECTED);
  }
  return trimmed;
}

function parseEnumOption(
  value: unknown,
  key: string,
  allowed: readonly string[],
  fallback: string,
  expected: string,
): string | undefined {
  if (value === undefined) return fallback;
  if (value === false) return undefined;
  if (typeof value !== "string" || !allowed.includes(value)) {
    throw invalidSecurity(key, expected);
  }
  return value;
}

function parseHsts(value: unknown): string | undefined {
  if (value === undefined || value === false) return undefined;
  if (!isOptionsObject(value)) throw invalidSecurity("hsts", HSTS_EXPECTED);
  const { maxAgeSec, includeSubDomains, preload } = value as Partial<HstsOptions>;
  if (
    typeof maxAgeSec !== "number" ||
    !Number.isInteger(maxAgeSec) ||
    maxAgeSec < 0 ||
    maxAgeSec > 63072000 ||
    (includeSubDomains !== undefined && typeof includeSubDomains !== "boolean") ||
    (preload !== undefined && typeof preload !== "boolean")
  ) {
    throw invalidSecurity("hsts", HSTS_EXPECTED);
  }
  if (preload === true && (includeSubDomains !== true || maxAgeSec < 31536000)) {
    throw invalidSecurity(
      "hsts",
      "preload only with includeSubDomains true and maxAgeSec at least 31536000",
    );
  }
  let header = `max-age=${maxAgeSec}`;
  if (includeSubDomains === true) header += "; includeSubDomains";
  if (preload === true) header += "; preload";
  return header;
}

export function securityHeadersMiddleware(
  options: SecurityHeadersOptions = {},
): Middleware {
  if (!isOptionsObject(options)) throw invalidSecurity("options", "an object");
  const configured: [string, string | undefined][] = [
    [
      "content-security-policy",
      parseStringOption(
        options.contentSecurityPolicy,
        "contentSecurityPolicy",
        "default-src 'self'",
      ),
    ],
    [
      "x-frame-options",
      parseEnumOption(
        options.frameOptions,
        "frameOptions",
        ["DENY", "SAMEORIGIN"],
        "DENY",
        '"DENY", "SAMEORIGIN" or false',
      ),
    ],
    [
      "referrer-policy",
      parseEnumOption(
        options.referrerPolicy,
        "referrerPolicy",
        REFERRER_POLICIES,
        "no-referrer",
        `one of ${REFERRER_POLICIES.join(", ")} or false`,
      ),
    ],
    [
      "permissions-policy",
      parseStringOption(
        options.permissionsPolicy,
        "permissionsPolicy",
        "camera=(), microphone=(), geolocation=()",
      ),
    ],
    [
      "cross-origin-opener-policy",
      parseEnumOption(
        options.crossOriginOpenerPolicy,
        "crossOriginOpenerPolicy",
        ["same-origin", "same-origin-allow-popups", "unsafe-none"],
        "same-origin",
        '"same-origin", "same-origin-allow-popups", "unsafe-none" or false',
      ),
    ],
  ];
  const contentTypeOptions = options.contentTypeOptions ?? true;
  if (typeof contentTypeOptions !== "boolean") {
    throw invalidSecurity("contentTypeOptions", "a boolean");
  }
  if (contentTypeOptions) {
    configured.push(["x-content-type-options", "nosniff"]);
  }
  const hsts = parseHsts(options.hsts);
  if (hsts !== undefined) {
    configured.push(["strict-transport-security", hsts]);
  }
  const headers = configured.filter(
    (entry): entry is [string, string] => entry[1] !== undefined,
  );

  return async (_req, next) => {
    const response = await next();
    for (const [name, value] of headers) setHeader(response, name, value);
    return response;
  };
}
