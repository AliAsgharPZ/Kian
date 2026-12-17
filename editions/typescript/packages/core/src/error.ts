export type ErrorCode =
  | "config.invalid"
  | "route.not_found"
  | "route.method_not_allowed"
  | "route.duplicate"
  | "app.invalid_state"
  | "handler.error"
  | "validation.failed"
  | "schema.invalid";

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
