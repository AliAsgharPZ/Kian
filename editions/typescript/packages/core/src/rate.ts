import { KianError } from "./error.ts";
import { problemResponse } from "./problem.ts";
import type { Middleware } from "./router.ts";

/**
 * Slice 12: fixed-window rate limiting + middleware. Observable
 * behavior is identical in the Rust edition; no code is shared.
 */

export interface RateLimiterOptions {
  limit: number;
  windowMs: number;
  /** Millisecond clock (tests inject a fake); default Date.now. */
  now?: () => number;
}

export interface RateLimitDecision {
  allowed: boolean;
  limit: number;
  remaining: number;
  retryAfterMs: number;
  resetAtMs: number;
}

export interface RateLimitMiddlewareOptions {
  /** Bucket by this header's value instead of auth.subject. */
  header?: string;
}

const KEY_EXPECTED =
  "a string of 1 to 512 characters without control characters";
const HEADER_TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;

function invalid(key: string, expected: string): KianError {
  return new KianError(
    "rate.invalid",
    `Invalid rate limit: "${key}" must be ${expected}.`,
    { remediation: `Set "${key}" to ${expected}.`, details: { key } },
  );
}

function isValidKey(key: unknown): key is string {
  if (typeof key !== "string") return false;
  const chars = [...key];
  return (
    chars.length >= 1 &&
    chars.length <= 512 &&
    !chars.some((c) => {
      const cp = c.codePointAt(0) as number;
      return cp <= 0x1f || cp === 0x7f;
    })
  );
}

interface Window {
  startMs: number;
  used: number;
}

export class RateLimiter {
  readonly #limit: number;
  readonly #windowMs: number;
  readonly #now: () => number;
  readonly #windows = new Map<string, Window>();

  constructor(options: RateLimiterOptions) {
    if (typeof options !== "object" || options === null || Array.isArray(options)) {
      throw invalid("options", "an object");
    }
    const { limit, windowMs } = options;
    if (
      typeof limit !== "number" ||
      !Number.isInteger(limit) ||
      limit < 1 ||
      limit > 1_000_000
    ) {
      throw invalid("limit", "an integer between 1 and 1000000");
    }
    if (
      typeof windowMs !== "number" ||
      !Number.isInteger(windowMs) ||
      windowMs < 1 ||
      windowMs > 86_400_000
    ) {
      throw invalid("windowMs", "an integer between 1 and 86400000");
    }
    if (options.now !== undefined && typeof options.now !== "function") {
      throw invalid("now", "a function returning a finite number");
    }
    this.#limit = limit;
    this.#windowMs = windowMs;
    this.#now = options.now ?? Date.now;
  }

  get limit(): number {
    return this.#limit;
  }

  get windowMs(): number {
    return this.#windowMs;
  }

  #nowMs(): number {
    const value = this.#now();
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw invalid("now", "a function returning a finite number");
    }
    return Math.floor(value);
  }

  #validateKey(key: string): void {
    if (!isValidKey(key)) throw invalid("key", KEY_EXPECTED);
  }

  /** Live window for key at now, dropping an expired one. */
  #live(key: string, now: number): Window | undefined {
    const win = this.#windows.get(key);
    if (win === undefined) return undefined;
    if (now >= win.startMs + this.#windowMs) {
      this.#windows.delete(key);
      return undefined;
    }
    return win;
  }

  #decision(win: Window, now: number, consumed: boolean): RateLimitDecision {
    const resetAtMs = win.startMs + this.#windowMs;
    const remaining = Math.max(0, this.#limit - win.used);
    const allowed = consumed || remaining > 0;
    return {
      allowed,
      limit: this.#limit,
      remaining,
      retryAfterMs: allowed ? 0 : Math.max(0, resetAtMs - now),
      resetAtMs,
    };
  }

  /** Consume one unit if allowed. */
  check(key: string): RateLimitDecision {
    this.#validateKey(key);
    const now = this.#nowMs();
    let win = this.#live(key, now);
    if (win === undefined) {
      win = { startMs: now, used: 0 };
      this.#windows.set(key, win);
    }
    const consumed = win.used < this.#limit;
    if (consumed) win.used++;
    return this.#decision(win, now, consumed);
  }

  /** Decision without consuming. */
  peek(key: string): RateLimitDecision {
    this.#validateKey(key);
    const now = this.#nowMs();
    const win = this.#live(key, now);
    if (win === undefined) {
      return {
        allowed: true,
        limit: this.#limit,
        remaining: this.#limit,
        retryAfterMs: 0,
        resetAtMs: now + this.#windowMs,
      };
    }
    return this.#decision(win, now, false);
  }

  reset(key: string): boolean {
    this.#validateKey(key);
    const now = this.#nowMs();
    if (this.#live(key, now) === undefined) return false;
    this.#windows.delete(key);
    return true;
  }

  prune(): number {
    const now = this.#nowMs();
    let removed = 0;
    for (const [key, win] of this.#windows) {
      if (now >= win.startMs + this.#windowMs) {
        this.#windows.delete(key);
        removed++;
      }
    }
    return removed;
  }

  size(): number {
    this.prune();
    return this.#windows.size;
  }
}

export function rateLimitMiddleware(
  limiter: RateLimiter,
  options: RateLimitMiddlewareOptions = {},
): Middleware {
  const header = options.header;
  if (header !== undefined && (typeof header !== "string" || !HEADER_TOKEN.test(header))) {
    throw invalid("header", "a valid HTTP header name");
  }
  return async (req, next) => {
    let bucket: string | undefined;
    if (header !== undefined) {
      const entry = Object.entries(req.headers ?? {}).find(
        ([name]) => name.toLowerCase() === header.toLowerCase(),
      );
      bucket = entry?.[1]?.trim();
    } else {
      bucket = req.context?.["auth.subject"];
    }
    if (bucket === undefined || bucket === "" || !isValidKey(bucket)) {
      bucket = "anonymous";
    }
    const decision = limiter.check(bucket);
    const rateHeaders: Record<string, string> = {
      "x-ratelimit-limit": String(decision.limit),
      "x-ratelimit-remaining": String(decision.remaining),
      "x-ratelimit-reset": String(Math.ceil(decision.resetAtMs / 1000)),
    };
    if (!decision.allowed) {
      const response = problemResponse(
        new KianError("rate.limited", "Rate limit exceeded.", {
          details: {
            limit: String(decision.limit),
            remaining: "0",
            retryAfterMs: String(decision.retryAfterMs),
          },
        }),
        req.requestId,
      );
      response.headers["retry-after"] = String(
        Math.max(1, Math.ceil(decision.retryAfterMs / 1000)),
      );
      Object.assign(response.headers, rateHeaders);
      return response;
    }
    const response = await next();
    Object.assign(response.headers, rateHeaders);
    return response;
  };
}
