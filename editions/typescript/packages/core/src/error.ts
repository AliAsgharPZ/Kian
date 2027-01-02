export type ErrorCode =
  | "config.invalid"
  | "route.not_found"
  | "route.method_not_allowed"
  | "route.duplicate"
  | "app.invalid_state"
  | "handler.error"
  | "validation.failed"
  | "schema.invalid"
  | "http.bad_request"
  | "http.method_not_supported"
  | "http.payload_too_large"
  | "http.headers_too_large"
  | "http.request_timeout"
  | "http.bind_failed"
  | "capability.unsupported"
  | "capability.duplicate"
  | "capability.invalid"
  | "data.invalid"
  | "data.open_failed"
  | "data.query_failed"
  | "data.constraint"
  | "data.closed"
  | "data.pool_exhausted"
  | "job.invalid"
  | "job.not_found"
  | "job.duplicate"
  | "job.cancelled"
  | "job.failed"
  | "job.closed"
  | "auth.invalid"
  | "auth.unauthenticated"
  | "auth.forbidden"
  | "auth.expired"
  | "cache.invalid"
  | "rate.invalid"
  | "rate.limited"
  | "event.invalid"
  | "metric.invalid"
  | "cors.invalid"
  | "security.invalid"
  | "openapi.invalid"
  | "upload.invalid"
  | "upload.too_large"
  | "sse.invalid"
  | "client.invalid"
  | "client.failed"
  | "client.timeout"
  | "static.invalid"
  | "static.not_found"
  | "static.forbidden"
  | "i18n.invalid"
  | "i18n.missing"
  | "config.file_invalid"
  | "cli.invalid";

export interface KianErrorOptions {
  cause?: unknown;
  remediation?: string;
  details?: Readonly<Record<string, string>>;
}

/** Structured error: stable code, message, optional cause/remediation/details. */
export class KianError extends Error {
  readonly code: ErrorCode;
  readonly remediation: string | undefined;
  readonly details: Readonly<Record<string, string>>;

  constructor(code: ErrorCode, message: string, options: KianErrorOptions = {}) {
    super(message, options.cause !== undefined ? { cause: options.cause } : undefined);
    this.name = "KianError";
    this.code = code;
    this.remediation = options.remediation;
    this.details = options.details ?? {};
  }
}
