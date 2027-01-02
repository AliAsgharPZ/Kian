import { randomBytes } from "node:crypto";
import { KianError, type ErrorCode } from "./error.ts";
import type { KianResponse } from "./router.ts";

/**
 * Slice 5: error->HTTP mapping, RFC 9457 problem responses and
 * request-id propagation. Observable behavior is identical in the Rust
 * edition; no code is shared.
 */

/** Complete status mapping for every error code (no fallthrough). */
const STATUS_BY_CODE: Record<ErrorCode, number> = {
  "config.invalid": 500,
  "route.not_found": 404,
  "route.method_not_allowed": 405,
  "route.duplicate": 500,
  "app.invalid_state": 503,
  "handler.error": 500,
  "validation.failed": 422,
  "schema.invalid": 500,
  "http.bad_request": 400,
  "http.method_not_supported": 501,
  "http.payload_too_large": 413,
  "http.headers_too_large": 431,
  "http.request_timeout": 408,
  "http.bind_failed": 500,
  "capability.unsupported": 501,
  "capability.duplicate": 500,
  "capability.invalid": 500,
  "data.invalid": 500,
  "data.open_failed": 500,
  "data.query_failed": 500,
  "data.constraint": 409,
  "data.closed": 503,
  "data.pool_exhausted": 503,
  "job.invalid": 400,
  "job.not_found": 404,
  "job.duplicate": 409,
  "job.cancelled": 409,
  "job.failed": 500,
  "job.closed": 503,
  "auth.invalid": 400,
  "auth.unauthenticated": 401,
  "auth.forbidden": 403,
  "auth.expired": 401,
  "cache.invalid": 400,
  "rate.invalid": 400,
  "rate.limited": 429,
  "event.invalid": 400,
  "metric.invalid": 400,
  "cors.invalid": 400,
  "security.invalid": 400,
  "openapi.invalid": 400,
  "upload.invalid": 400,
  "upload.too_large": 413,
  "sse.invalid": 400,
  "client.invalid": 400,
  "client.failed": 502,
  "client.timeout": 504,
  "static.invalid": 400,
  "static.not_found": 404,
  "static.forbidden": 403,
  "i18n.invalid": 400,
  "i18n.missing": 404,
  "config.file_invalid": 400,
  "cli.invalid": 400,
};

export function errorStatus(code: ErrorCode): number {
  return STATUS_BY_CODE[code];
}

const REQUEST_ID_PATTERN = /^[A-Za-z0-9._~-]{1,128}$/;

export function isValidRequestId(value: unknown): value is string {
  return typeof value === "string" && REQUEST_ID_PATTERN.test(value);
}

/** Generated ids: `req_` + 32 lowercase hex chars (16 random bytes). */
export function generateRequestId(): string {
  return `req_${randomBytes(16).toString("hex")}`;
}

/** A valid supplied id is propagated unchanged; anything else generates. */
export function resolveRequestId(value?: string | null): string {
  return isValidRequestId(value) ? value : generateRequestId();
}

/**
 * First complete `x-request-id` header line in a raw (latin1) head,
 * complete or partial. Returns its trimmed value, or undefined when no
 * complete such line was received. First occurrence wins even if invalid.
 */
export function scanRequestId(rawHead: string): string | undefined {
  const lines = rawHead.split("\r\n");
  // The last element is an incomplete line (or the blank-line tail):
  // only lines terminated by CRLF count as received.
  for (const line of lines.slice(1, -1)) {
    // The blank line ends the header block: an x-request-id line in
    // the body is body content, never a header (Kiwi review).
    if (line === "") break;
    const colon = line.indexOf(":");
    if (colon <= 0) continue;
    if (line.slice(0, colon).toLowerCase() !== "x-request-id") continue;
    return line.slice(colon + 1).replace(/^[ \t]+|[ \t]+$/g, "");
  }
  return undefined;
}

const BAD_REQUEST_MESSAGES: ReadonlySet<string> = new Set([
  "Malformed HTTP request.",
  "Chunked transfer-encoding is not supported.",
  "Transfer-encoding is not supported.",
  "Invalid Content-Length.",
  "Request body is not valid UTF-8.",
  'Request target must start with "/".',
  // Extractor errors (slice 4): code + message on the wire, details never.
  "Invalid query string.",
  "Request body must be valid JSON.",
]);

/**
 * Wire messages are normative: handler.error never leaks its cause and
 * http.* messages are the exact contract strings; `details` never goes
 * on the wire. Other codes keep their own code and message.
 */
export function wireMessage(err: KianError): string {
  switch (err.code) {
    case "handler.error":
      return "Handler failed.";
    case "http.payload_too_large":
      return "Request body is too large.";
    case "http.headers_too_large":
      return "Request headers are too large.";
    case "http.request_timeout":
      return "Request timed out.";
    case "http.bad_request":
      return BAD_REQUEST_MESSAGES.has(err.message)
        ? err.message
        : "Malformed HTTP request.";
    default:
      return err.message;
  }
}

/** Standard reason-phrase table (identical in both editions); a status
 * outside the table reads "Unknown". */
const REASON_PHRASES: Readonly<Record<number, string>> = {
  200: "OK",
  201: "Created",
  202: "Accepted",
  203: "Non-Authoritative Information",
  204: "No Content",
  205: "Reset Content",
  206: "Partial Content",
  207: "Multi-Status",
  208: "Already Reported",
  226: "IM Used",
  300: "Multiple Choices",
  301: "Moved Permanently",
  302: "Found",
  303: "See Other",
  304: "Not Modified",
  305: "Use Proxy",
  307: "Temporary Redirect",
  308: "Permanent Redirect",
  400: "Bad Request",
  401: "Unauthorized",
  402: "Payment Required",
  403: "Forbidden",
  404: "Not Found",
  405: "Method Not Allowed",
  406: "Not Acceptable",
  407: "Proxy Authentication Required",
  408: "Request Timeout",
  409: "Conflict",
  410: "Gone",
  411: "Length Required",
  412: "Precondition Failed",
  413: "Payload Too Large",
  414: "URI Too Long",
  415: "Unsupported Media Type",
  416: "Range Not Satisfiable",
  417: "Expectation Failed",
  418: "I'm a Teapot",
  421: "Misdirected Request",
  422: "Unprocessable Entity",
  423: "Locked",
  424: "Failed Dependency",
  425: "Too Early",
  426: "Upgrade Required",
  428: "Precondition Required",
  429: "Too Many Requests",
  431: "Request Header Fields Too Large",
  451: "Unavailable For Legal Reasons",
  500: "Internal Server Error",
  501: "Not Implemented",
  502: "Bad Gateway",
  503: "Service Unavailable",
  504: "Gateway Timeout",
  505: "HTTP Version Not Supported",
  506: "Variant Also Negotiates",
  507: "Insufficient Storage",
  508: "Loop Detected",
  509: "Bandwidth Limit Exceeded",
  510: "Not Extended",
  511: "Network Authentication Required",
};

export function reasonPhrase(status: number): string {
  return REASON_PHRASES[status] ?? "Unknown";
}

/** Exact problem body, field order normative (slice 5 contract). */
export function problemBody(
  status: number,
  code: ErrorCode,
  detail: string,
  requestId: string,
): string {
  return JSON.stringify({
    type: "about:blank",
    title: reasonPhrase(status),
    status,
    detail,
    code,
    requestId,
  });
}

function allowHeader(err: KianError): string | undefined {
  if (err.code !== "route.method_not_allowed") return undefined;
  const allowed = err.details.allowedMethods;
  if (allowed === undefined || allowed === "") return undefined;
  // Only RFC 9110 token methods may reach the wire: a crafted detail
  // must not inject CRLF headers (Kiwi review).
  const joined = allowed
    .split(",")
    .map((m) => m.trim())
    .filter((m) => /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(m))
    .join(", ");
  return joined === "" ? undefined : joined;
}

/**
 * Problem response value for any thrown error: KianError keeps its code
 * and normative wire message; anything else is handler.error 500.
 * Headers: content-type, allow (405 only), x-request-id.
 */
export function problemResponse(err: unknown, requestId?: string | null): KianResponse {
  const id = resolveRequestId(requestId);
  const kian =
    err instanceof KianError
      ? err
      : new KianError("handler.error", "Handler failed.", { cause: err });
  const status = errorStatus(kian.code);
  const headers: Record<string, string> = {
    "content-type": "application/problem+json",
  };
  const allow = allowHeader(kian);
  if (allow !== undefined) headers["allow"] = allow;
  headers["x-request-id"] = id;
  return {
    status,
    headers,
    body: problemBody(status, kian.code, wireMessage(kian), id),
  };
}
