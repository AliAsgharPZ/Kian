import { request as httpRequest } from "node:http";
import { request as httpsRequest } from "node:https";
import { KianError } from "./error.ts";

/**
 * Slice 18: HTTP client with retry. Observable behavior is identical in
 * the Rust edition; no code is shared. (Edition limit there: https is
 * unsupported; here node:http/node:https serve both.) Invalid input
 * fails with `client.invalid`, exhausted transport failures with
 * `client.failed` / `client.timeout`, exact contract messages.
 */

export interface ClientTransportRequest {
  method: string;
  /** Absolute URL, already resolved against any baseUrl. */
  url: string;
  headers: Record<string, string>;
  body?: string;
}

export interface ClientTransportResponse {
  status: number;
  headers: Record<string, string>;
  body: string;
}

export type ClientTransport = (
  request: ClientTransportRequest,
) => Promise<ClientTransportResponse> | ClientTransportResponse;

export interface HttpClientOptions {
  /** Absolute http/https URL that relative request targets resolve against. */
  baseUrl?: string;
  /** Per-attempt timeout, integer 1-2147483647; default 10000. */
  timeoutMs?: number;
  /** Retries after the first attempt, integer 0-10; default 2. */
  maxRetries?: number;
  /** First retry delay, integer 0-2147483647; default 100. */
  baseDelayMs?: number;
  /** Retry delay cap, integer 0-2147483647; default 5000. */
  maxDelayMs?: number;
  /** Default headers; request headers merge over them case-insensitively. */
  headers?: Record<string, string>;
  /** Default false: only idempotent methods retry. */
  retryNonIdempotent?: boolean;
  /** Injected transport; default is real node:http/node:https. */
  transport?: ClientTransport;
}

export interface ClientRequestInput {
  /** Default `"GET"`; uppercased, must be an HTTP token. */
  method?: string;
  /** Exactly one of `url` / `path`; relative values need a baseUrl. */
  url?: string;
  path?: string;
  headers?: Record<string, string>;
  body?: string;
}

export interface ClientResponse {
  status: number;
  /** Lowercase names; duplicates joined with `", "`. */
  headers: Record<string, string>;
  body: string;
  /** Attempts actually made (1 + retries used). */
  attempts: number;
}

const MAX_DELAY_MS = 2147483647;
const TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
const RETRYABLE_STATUSES: ReadonlySet<number> = new Set([
  408, 425, 429, 500, 502, 503, 504,
]);
const IDEMPOTENT_METHODS: ReadonlySet<string> = new Set([
  "GET",
  "HEAD",
  "PUT",
  "DELETE",
  "OPTIONS",
]);

function invalid(message: string): KianError {
  return new KianError("client.invalid", message);
}

function isIntIn(value: unknown, min: number, max: number): value is number {
  return (
    typeof value === "number" &&
    Number.isInteger(value) &&
    value >= min &&
    value <= max
  );
}

function validateDelays(baseDelayMs: unknown, maxDelayMs: unknown): void {
  if (!isIntIn(baseDelayMs, 0, MAX_DELAY_MS) || !isIntIn(maxDelayMs, 0, MAX_DELAY_MS)) {
    throw invalid("Retry delays must be integers between 0 and 2147483647.");
  }
}

/**
 * Exponential backoff for retry `attempt` (1-based):
 * `min(maxDelayMs, baseDelayMs * 2^(attempt-1))`, overflow-safe.
 */
export function retryDelayMs(
  attempt: number,
  baseDelayMs = 100,
  maxDelayMs = 5000,
): number {
  if (!Number.isInteger(attempt) || attempt < 1) {
    throw invalid("Retry attempt must be an integer greater than or equal to 1.");
  }
  validateDelays(baseDelayMs, maxDelayMs);
  let delay = baseDelayMs;
  for (let i = 1; i < attempt && delay > 0 && delay < maxDelayMs; i++) {
    delay = Math.min(maxDelayMs, delay * 2);
  }
  return Math.min(maxDelayMs, delay);
}

export function shouldRetryStatus(status: number): boolean {
  return RETRYABLE_STATUSES.has(status);
}

const MONTHS: Readonly<Record<string, number>> = {
  Jan: 0, Feb: 1, Mar: 2, Apr: 3, May: 4, Jun: 5,
  Jul: 6, Aug: 7, Sep: 8, Oct: 9, Nov: 10, Dec: 11,
};
const WEEKDAYS: Readonly<Record<string, number>> = {
  Sun: 0, Mon: 1, Tue: 2, Wed: 3, Thu: 4, Fri: 5, Sat: 6,
};
const IMF_FIXDATE =
  /^(Mon|Tue|Wed|Thu|Fri|Sat|Sun), ([0-9]{2}) (Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) ([0-9]{4}) ([0-9]{2}):([0-9]{2}):([0-9]{2}) GMT$/;

/** Strict IMF-fixdate to epoch ms, or null. Shared shape with static.ts. */
export function parseImfFixdate(value: string): number | null {
  const match = IMF_FIXDATE.exec(value);
  if (match === null) return null;
  const [, weekday, day, monthName, year, hour, minute, second] =
    match as unknown as [
      string, string, string, string, string, string, string, string,
    ];
  const month = MONTHS[monthName] as number;
  const ms = Date.UTC(
    Number(year), month, Number(day),
    Number(hour), Number(minute), Number(second),
  );
  const date = new Date(ms);
  // Reject overflowed components (e.g. 32 Oct, 24:00:00) and a weekday
  // that does not match the date (same strictness as the Rust edition).
  if (
    date.getUTCDay() !== WEEKDAYS[weekday] ||
    date.getUTCFullYear() !== Number(year) ||
    date.getUTCMonth() !== month ||
    date.getUTCDate() !== Number(day) ||
    date.getUTCHours() !== Number(hour) ||
    date.getUTCMinutes() !== Number(minute) ||
    date.getUTCSeconds() !== Number(second)
  ) {
    return null;
  }
  return ms;
}

/**
 * Parse a `Retry-After` value to milliseconds: digits are seconds
 * (result capped at 2147483647), an IMF-fixdate is relative to
 * `nowMs` (never negative), anything else is null.
 */
export function parseRetryAfter(
  value: string | null | undefined,
  nowMs: number,
): number | null {
  if (typeof value !== "string") return null;
  const trimmed = value.replace(/^[ \t]+|[ \t]+$/g, "");
  if (/^[0-9]+$/.test(trimmed)) {
    return Math.min(MAX_DELAY_MS, Number(trimmed) * 1000);
  }
  const dateMs = parseImfFixdate(trimmed);
  if (dateMs === null || !Number.isFinite(nowMs)) return null;
  return Math.max(0, dateMs - nowMs);
}

function validateHeaders(
  headers: Record<string, string> | undefined,
): Map<string, { name: string; value: string }> {
  const merged = new Map<string, { name: string; value: string }>();
  if (headers === undefined) return merged;
  if (typeof headers !== "object" || headers === null || Array.isArray(headers)) {
    throw invalid(
      "Client headers must have token names and values without line breaks or NUL.",
    );
  }
  for (const [name, value] of Object.entries(headers)) {
    if (
      !TOKEN.test(name) ||
      typeof value !== "string" ||
      value.includes("\r") ||
      value.includes("\n") ||
      value.includes("\0")
    ) {
      throw invalid(
        "Client headers must have token names and values without line breaks or NUL.",
      );
    }
    merged.set(name.toLowerCase(), { name, value });
  }
  return merged;
}

function normalizeResponseHeaders(
  headers: Record<string, string> | undefined,
): Record<string, string> {
  const normalized: Record<string, string> = {};
  if (headers === undefined || typeof headers !== "object" || headers === null) {
    return normalized;
  }
  for (const [name, raw] of Object.entries(headers)) {
    const value = Array.isArray(raw) ? raw.join(", ") : String(raw);
    const key = name.toLowerCase();
    normalized[key] =
      normalized[key] === undefined ? value : `${normalized[key]}, ${value}`;
  }
  return normalized;
}

function sleep(ms: number): Promise<void> {
  return ms > 0
    ? new Promise((resolve) => setTimeout(resolve, ms))
    : Promise.resolve();
}

/** Default transport: real HTTP(S); chunked decoded, body UTF-8 lossy. */
function defaultTransport(
  request: ClientTransportRequest,
  timeoutMs: number,
): Promise<ClientTransportResponse> {
  return new Promise((resolve, reject) => {
    const url = new URL(request.url);
    const send = url.protocol === "https:" ? httpsRequest : httpRequest;
    const headers: Record<string, string> = {};
    for (const [name, value] of Object.entries(request.headers)) {
      // Content-Length is set by the transport, never by the caller.
      if (name.toLowerCase() !== "content-length") headers[name] = value;
    }
    if (request.body !== undefined) {
      headers["content-length"] = String(Buffer.byteLength(request.body, "utf8"));
    } else if (["POST", "PUT", "PATCH"].includes(request.method)) {
      headers["content-length"] = "0";
    }
    const req = send(url, { method: request.method, headers }, (res) => {
      const chunks: Buffer[] = [];
      res.on("data", (chunk: Buffer) => chunks.push(chunk));
      res.on("end", () => {
        clearTimeout(timer);
        const responseHeaders: Record<string, string> = {};
        for (let i = 0; i + 1 < res.rawHeaders.length; i += 2) {
          const name = (res.rawHeaders[i] as string).toLowerCase();
          const value = res.rawHeaders[i + 1] as string;
          responseHeaders[name] =
            responseHeaders[name] === undefined
              ? value
              : `${responseHeaders[name]}, ${value}`;
        }
        resolve({
          status: res.statusCode ?? 0,
          headers: responseHeaders,
          body: Buffer.concat(chunks).toString("utf8"),
        });
      });
      res.on("error", (err) => {
        clearTimeout(timer);
        reject(err);
      });
    });
    const timer = setTimeout(() => {
      req.destroy(new KianError("client.timeout", "HTTP request timed out."));
    }, timeoutMs);
    req.on("error", (err) => {
      clearTimeout(timer);
      reject(err);
    });
    if (request.body !== undefined) req.write(request.body, "utf8");
    req.end();
  });
}

export class HttpClient {
  readonly #baseUrl: string | undefined;
  readonly #timeoutMs: number;
  readonly #maxRetries: number;
  readonly #baseDelayMs: number;
  readonly #maxDelayMs: number;
  readonly #headers: Map<string, { name: string; value: string }>;
  readonly #retryNonIdempotent: boolean;
  readonly #transport: ClientTransport | undefined;

  constructor(options: HttpClientOptions = {}) {
    const opts = options ?? ({} as HttpClientOptions);
    const timeoutMs = opts.timeoutMs ?? 10000;
    if (!isIntIn(timeoutMs, 1, MAX_DELAY_MS)) {
      throw invalid("Client timeoutMs must be an integer between 1 and 2147483647.");
    }
    const maxRetries = opts.maxRetries ?? 2;
    if (!isIntIn(maxRetries, 0, 10)) {
      throw invalid("Client maxRetries must be an integer between 0 and 10.");
    }
    const baseDelayMs = opts.baseDelayMs ?? 100;
    const maxDelayMs = opts.maxDelayMs ?? 5000;
    validateDelays(baseDelayMs, maxDelayMs);
    if (opts.baseUrl !== undefined) {
      let parsed: URL | null = null;
      try {
        parsed = new URL(opts.baseUrl);
      } catch {
        parsed = null;
      }
      if (
        parsed === null ||
        (parsed.protocol !== "http:" && parsed.protocol !== "https:")
      ) {
        throw invalid("Client baseUrl must be an absolute http or https URL.");
      }
    }
    if (opts.transport !== undefined && typeof opts.transport !== "function") {
      throw invalid("Client transport must be a function.");
    }
    this.#baseUrl = opts.baseUrl;
    this.#timeoutMs = timeoutMs;
    this.#maxRetries = maxRetries;
    this.#baseDelayMs = baseDelayMs;
    this.#maxDelayMs = maxDelayMs;
    this.#headers = validateHeaders(opts.headers);
    this.#retryNonIdempotent = opts.retryNonIdempotent === true;
    this.#transport = opts.transport;
  }

  async #callTransport(
    request: ClientTransportRequest,
  ): Promise<ClientTransportResponse> {
    const call =
      this.#transport !== undefined
        ? Promise.resolve().then(() => (this.#transport as ClientTransport)(request))
        : defaultTransport(request, this.#timeoutMs);
    let timer: ReturnType<typeof setTimeout> | undefined;
    const timeout = new Promise<never>((_resolve, reject) => {
      timer = setTimeout(() => {
        reject(new KianError("client.timeout", "HTTP request timed out."));
      }, this.#timeoutMs);
    });
    try {
      return await Promise.race([call, timeout]);
    } finally {
      clearTimeout(timer);
    }
  }

  #resolveUrl(target: string): string {
    let absolute: URL | null = null;
    try {
      absolute = new URL(target);
    } catch {
      absolute = null;
    }
    if (absolute !== null) {
      if (absolute.protocol !== "http:" && absolute.protocol !== "https:") {
        throw invalid("Client URL must use http or https.");
      }
      return absolute.toString();
    }
    if (this.#baseUrl === undefined) {
      throw invalid("Client request needs an absolute URL or a baseUrl.");
    }
    try {
      return new URL(target, this.#baseUrl).toString();
    } catch {
      throw invalid("Client URL must use http or https.");
    }
  }

  /**
   * One logical request: up to `1 + maxRetries` attempts. Retryable
   * statuses and transport failures retry for idempotent methods (or
   * any method with `retryNonIdempotent`); an exhausted retryable
   * status returns its response, an exhausted transport failure throws
   * `client.failed` / `client.timeout` with `details.attempts`.
   */
  async request(input: ClientRequestInput): Promise<ClientResponse> {
    const req = input ?? ({} as ClientRequestInput);
    const hasUrl = req.url !== undefined;
    const hasPath = req.path !== undefined;
    if (hasUrl === hasPath) {
      throw invalid("Client request needs exactly one of url or path.");
    }
    const target = (hasUrl ? req.url : req.path) as string;
    if (typeof target !== "string") {
      throw invalid("Client request needs exactly one of url or path.");
    }
    const method =
      typeof req.method === "string" ? req.method.toUpperCase() : "";
    if (req.method !== undefined && !TOKEN.test(method)) {
      throw invalid("Client method must be an HTTP token.");
    }
    const finalMethod = req.method === undefined ? "GET" : method;
    if (req.body !== undefined && typeof req.body !== "string") {
      throw invalid("Client body must be a string.");
    }
    if (
      (finalMethod === "GET" || finalMethod === "HEAD") &&
      req.body !== undefined
    ) {
      throw invalid("Client GET and HEAD requests must not have a body.");
    }
    const url = this.#resolveUrl(target);
    const merged = new Map(this.#headers);
    for (const [key, entry] of validateHeaders(req.headers)) {
      merged.set(key, entry);
    }
    const headers: Record<string, string> = {};
    for (const { name, value } of merged.values()) headers[name] = value;

    const canRetry =
      IDEMPOTENT_METHODS.has(finalMethod) || this.#retryNonIdempotent;
    const totalAttempts = 1 + this.#maxRetries;
    for (let attempt = 1; attempt <= totalAttempts; attempt++) {
      let response: ClientTransportResponse;
      try {
        response = await this.#callTransport({
          method: finalMethod,
          url,
          headers,
          ...(req.body !== undefined ? { body: req.body } : {}),
        });
        if (
          response === null ||
          typeof response !== "object" ||
          typeof response.status !== "number"
        ) {
          throw new Error("Transport returned an invalid response.");
        }
      } catch (err) {
        if (canRetry && attempt < totalAttempts) {
          await sleep(retryDelayMs(attempt, this.#baseDelayMs, this.#maxDelayMs));
          continue;
        }
        const timedOut = err instanceof KianError && err.code === "client.timeout";
        throw new KianError(
          timedOut ? "client.timeout" : "client.failed",
          timedOut
            ? `HTTP request timed out after ${attempt} attempt(s).`
            : `HTTP request failed after ${attempt} attempt(s).`,
          { cause: err, details: { attempts: String(attempt) } },
        );
      }
      const responseHeaders = normalizeResponseHeaders(response.headers);
      if (
        shouldRetryStatus(response.status) &&
        canRetry &&
        attempt < totalAttempts
      ) {
        const retryAfterMs =
          parseRetryAfter(responseHeaders["retry-after"], Date.now()) ?? 0;
        const delay = Math.min(
          this.#maxDelayMs,
          Math.max(
            retryDelayMs(attempt, this.#baseDelayMs, this.#maxDelayMs),
            retryAfterMs,
          ),
        );
        await sleep(delay);
        continue;
      }
      return {
        status: response.status,
        headers: responseHeaders,
        body:
          typeof response.body === "string"
            ? response.body
            : String(response.body ?? ""),
        attempts: attempt,
      };
    }
    // Unreachable: the loop always returns or throws.
    throw new KianError("client.failed", "HTTP request failed.", {
      details: { attempts: String(totalAttempts) },
    });
  }

  get(pathOrUrl: string, headers?: Record<string, string>): Promise<ClientResponse> {
    return this.request({
      method: "GET",
      url: pathOrUrl,
      ...(headers !== undefined ? { headers } : {}),
    });
  }

  post(
    pathOrUrl: string,
    body: string,
    headers?: Record<string, string>,
  ): Promise<ClientResponse> {
    return this.request({
      method: "POST",
      url: pathOrUrl,
      body,
      ...(headers !== undefined ? { headers } : {}),
    });
  }
}
