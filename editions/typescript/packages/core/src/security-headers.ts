import { KianError } from "./error.ts";
import type { KianResponse, Middleware } from "./router.ts";

/**
 * Slice 17: security-headers middleware. Deterministic defaults,
 * identical in the Rust edition. Handler-set headers (any case) are
 * never overwritten. No dependencies.
 *
 * Defaults:
 *   content-security-policy: frame-ancestors 'none'
 *   cross-origin-opener-policy: same-origin
 *   cross-origin-resource-policy: same-origin
 *   referrer-policy: no-referrer
 *   x-content-type-options: nosniff
 *   x-frame-options: DENY
 * strict-transport-security and permissions-policy are opt-in only
 * (HSTS belongs on HTTPS responses). Set any option to `false` to
 * omit that header.
 */

export interface SecurityHeadersOptions {
  contentSecurityPolicy?: string | false;
  crossOriginOpenerPolicy?: string | false;
  crossOriginResourcePolicy?: string | false;
  permissionsPolicy?: string | false;
  referrerPolicy?: string | false;
  strictTransportSecurity?: string | false;
  xContentTypeOptions?: string | false;
  xFrameOptions?: string | false;
  /** Extra headers, lowercase-normalized; must not collide with managed names. */
  extraHeaders?: Readonly<Record<string, string>>;
}

const DEFAULTS: ReadonlyArray<readonly [string, string, string]> = [
  // [option key, header name, default value]
  ["contentSecurityPolicy", "content-security-policy", "frame-ancestors 'none'"],
  ["crossOriginOpenerPolicy", "cross-origin-opener-policy", "same-origin"],
  ["crossOriginResourcePolicy", "cross-origin-resource-policy", "same-origin"],
  ["referrerPolicy", "referrer-policy", "no-referrer"],
  ["xContentTypeOptions", "x-content-type-options", "nosniff"],
  ["xFrameOptions", "x-frame-options", "DENY"],
];

const OPT_IN: ReadonlyArray<readonly [string, string]> = [
  ["permissionsPolicy", "permissions-policy"],
  ["strictTransportSecurity", "strict-transport-security"],
];

/** Allowed values for enum-like options (compared case-insensitively, stored as given trimmed). */
const ENUMS: Readonly<Record<string, readonly string[]>> = {
  crossOriginOpenerPolicy: ["same-origin", "same-origin-allow-popups", "unsafe-none"],
  crossOriginResourcePolicy: ["same-origin", "same-site", "cross-origin"],
  referrerPolicy: [
    "no-referrer",
    "no-referrer-when-downgrade",
    "origin",
    "origin-when-cross-origin",
    "same-origin",
    "strict-origin",
    "strict-origin-when-cross-origin",
    "unsafe-url",
  ],
  xContentTypeOptions: ["nosniff"],
  xFrameOptions: ["DENY", "SAMEORIGIN"],
};

const HEADER_NAME = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;

function invalid(key: string, message: string): KianError {
  return new KianError("security_headers.invalid", message, {
    remediation:
      "Use an allowed value without CR/LF (max 512 chars), or false to omit the header.",
    details: { key },
  });
}

function validateValue(key: string, value: unknown): string {
  if (
    typeof value !== "string" ||
    value.trim() === "" ||
    value.length > 512 ||
    /[\r\n]/.test(value)
  ) {
    throw invalid(key, `Invalid ${key} option.`);
  }
  const trimmed = value.trim();
  const allowed = ENUMS[key];
  if (
    allowed !== undefined &&
    !allowed.some((entry) => entry.toLowerCase() === trimmed.toLowerCase())
  ) {
    throw invalid(key, `Invalid ${key} option: "${trimmed}".`);
  }
  return trimmed;
}

/**
 * Resolved security headers for the options, as a record with keys
 * sorted ascending. Throws `security_headers.invalid` (details.key =
 * the offending option) on invalid config, at construction time.
 */
export function securityHeaders(
  options: SecurityHeadersOptions = {},
): Record<string, string> {
  const resolved = new Map<string, string>();
  const record = options as Record<string, unknown>;
  for (const [key, name, fallback] of DEFAULTS) {
    const value = record[key];
    if (value === false) continue;
    resolved.set(name, value === undefined ? fallback : validateValue(key, value));
  }
  for (const [key, name] of OPT_IN) {
    const value = record[key];
    if (value === undefined || value === false) continue;
    resolved.set(name, validateValue(key, value));
  }
  if (options.extraHeaders !== undefined) {
    const seen = new Set<string>();
    for (const [rawName, rawValue] of Object.entries(options.extraHeaders)) {
      const name = rawName.toLowerCase();
      if (!HEADER_NAME.test(rawName) || seen.has(name) || resolved.has(name)) {
        throw invalid("extraHeaders", `Invalid extraHeaders name: "${rawName}".`);
      }
      seen.add(name);
      resolved.set(name, validateValue("extraHeaders", rawValue));
    }
  }
  return Object.fromEntries(
    [...resolved.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
  );
}

/**
 * Applies the resolved headers to every response (any method or
 * status), never overwriting a header the handler already set
 * (compared case-insensitively).
 */
export function securityHeadersMiddleware(
  options: SecurityHeadersOptions = {},
): Middleware {
  const resolved = securityHeaders(options);
  return async (_req, next) => {
    const response: KianResponse = await next();
    const headers: Record<string, string> = { ...response.headers };
    const present = new Set(Object.keys(headers).map((key) => key.toLowerCase()));
    for (const [name, value] of Object.entries(resolved)) {
      if (!present.has(name)) headers[name] = value;
    }
    return { status: response.status, headers, body: response.body };
  };
}
