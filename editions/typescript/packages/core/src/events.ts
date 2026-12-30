import { KianError } from "./error.ts";

/**
 * Slice 13: in-process event bus with wildcard patterns. Observable
 * behavior is identical in the Rust edition; no code is shared.
 */

export interface EventBusOptions {
  maxListeners?: number;
}

export type EventHandler = (payload: unknown) => void | Promise<void>;

export interface EventFailure {
  code: string;
  message: string;
}

export interface EmitResult {
  delivered: number;
  failures: EventFailure[];
}

const NAME_EXPECTED =
  'a dotted lowercase name like "user.created" (segments of [a-z0-9_-] starting with a letter, or "*", max 128 chars)';
const SEGMENT = /^[a-z][a-z0-9_-]*$/;

function invalid(key: string, expected: string): KianError {
  return new KianError("event.invalid", `Invalid event: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key },
  });
}

function validateName(name: unknown, allowWildcard: boolean): string {
  if (typeof name !== "string" || name.length < 1 || name.length > 128) {
    throw invalid("event", NAME_EXPECTED);
  }
  for (const segment of name.split(".")) {
    if (segment === "*") {
      if (!allowWildcard) throw invalid("event", NAME_EXPECTED);
    } else if (!SEGMENT.test(segment)) {
      throw invalid("event", NAME_EXPECTED);
    }
  }
  return name;
}

function matches(pattern: string, event: string): boolean {
  const p = pattern.split(".");
  const e = event.split(".");
  if (p.length !== e.length) return false;
  return p.every((segment, i) => segment === "*" || segment === e[i]);
}

interface Listener {
  id: number;
  pattern: string;
  handler: EventHandler;
  once: boolean;
}

export class EventBus {
  readonly #maxListeners: number;
  #listeners: Listener[] = [];
  #nextId = 1;

  constructor(options: EventBusOptions = {}) {
    if (typeof options !== "object" || options === null || Array.isArray(options)) {
      throw invalid("options", "an object");
    }
    const max = options.maxListeners ?? 100;
    if (typeof max !== "number" || !Number.isInteger(max) || max < 1 || max > 10_000) {
      throw invalid("maxListeners", "an integer between 1 and 10000");
    }
    this.#maxListeners = max;
  }

  #add(pattern: string, handler: EventHandler, once: boolean): number {
    validateName(pattern, true);
    if (typeof handler !== "function") {
      throw invalid("handler", "a function");
    }
    const count = this.#listeners.filter((l) => l.pattern === pattern).length;
    if (count >= this.#maxListeners) {
      throw invalid("maxListeners", `at most ${this.#maxListeners} listeners per event`);
    }
    const id = this.#nextId++;
    this.#listeners.push({ id, pattern, handler, once });
    return id;
  }

  on(pattern: string, handler: EventHandler): number {
    return this.#add(pattern, handler, false);
  }

  once(pattern: string, handler: EventHandler): number {
    return this.#add(pattern, handler, true);
  }

  off(id: number): boolean {
    const before = this.#listeners.length;
    this.#listeners = this.#listeners.filter((l) => l.id !== id);
    return this.#listeners.length !== before;
  }

  async emit(event: string, payload?: unknown): Promise<EmitResult> {
    validateName(event, false);
    const snapshot = this.#listeners.filter((l) => matches(l.pattern, event));
    let delivered = 0;
    const failures: EventFailure[] = [];
    for (const listener of snapshot) {
      if (listener.once) this.off(listener.id);
      try {
        await listener.handler(payload);
        delivered++;
      } catch (err) {
        if (err instanceof KianError) {
          failures.push({ code: err.code, message: err.message });
        } else {
          failures.push({ code: "handler.error", message: "Handler failed." });
        }
      }
    }
    return { delivered, failures };
  }

  listenerCount(pattern?: string): number {
    if (pattern === undefined) return this.#listeners.length;
    validateName(pattern, true);
    return this.#listeners.filter((l) => l.pattern === pattern).length;
  }

  eventNames(): string[] {
    return [...new Set(this.#listeners.map((l) => l.pattern))].sort();
  }

  clear(pattern?: string): number {
    if (pattern === undefined) {
      const removed = this.#listeners.length;
      this.#listeners = [];
      return removed;
    }
    validateName(pattern, true);
    const before = this.#listeners.length;
    this.#listeners = this.#listeners.filter((l) => l.pattern !== pattern);
    return before - this.#listeners.length;
  }
}
