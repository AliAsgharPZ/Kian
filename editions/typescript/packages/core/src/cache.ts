import { KianError } from "./error.ts";

/**
 * Slice 12: in-memory LRU cache with TTL and stats. Observable
 * behavior is identical in the Rust edition; no code is shared.
 */

export interface MemoryCacheOptions {
  maxEntries?: number;
  /** 0 or omitted: entries never expire by default. */
  defaultTtlMs?: number;
  /** Millisecond clock (tests inject a fake); default Date.now. */
  now?: () => number;
}

export interface CacheSetOptions {
  /** Omitted: cache default. Explicit 0: never expires. */
  ttlMs?: number;
}

export interface CacheStats {
  hits: number;
  misses: number;
  sets: number;
  evictions: number;
  expirations: number;
  deletes: number;
}

const MAX_TTL_MS = 2_147_483_647;
const KEY_EXPECTED =
  "a string of 1 to 512 characters without control characters";

function invalid(key: string, expected: string): KianError {
  return new KianError("cache.invalid", `Invalid cache: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key },
  });
}

export function validateCacheKey(key: unknown): string {
  if (typeof key !== "string") throw invalid("key", KEY_EXPECTED);
  const chars = [...key];
  if (
    chars.length < 1 ||
    chars.length > 512 ||
    chars.some((c) => {
      const cp = c.codePointAt(0) as number;
      return cp <= 0x1f || cp === 0x7f;
    })
  ) {
    throw invalid("key", KEY_EXPECTED);
  }
  return key;
}

function validateTtl(value: unknown, key: string): number {
  if (
    typeof value !== "number" ||
    !Number.isInteger(value) ||
    value < 0 ||
    value > MAX_TTL_MS
  ) {
    throw invalid(key, `an integer between 0 and ${MAX_TTL_MS}`);
  }
  return value;
}

interface Entry<V> {
  value: V;
  /** Absolute expiry ms, or null for never. */
  expiresAt: number | null;
}

export class MemoryCache<V> {
  readonly #maxEntries: number;
  readonly #defaultTtlMs: number;
  readonly #now: () => number;
  /** Map insertion order doubles as LRU -> MRU order. */
  readonly #entries = new Map<string, Entry<V>>();
  readonly #stats: CacheStats = {
    hits: 0,
    misses: 0,
    sets: 0,
    evictions: 0,
    expirations: 0,
    deletes: 0,
  };

  constructor(options: MemoryCacheOptions = {}) {
    if (typeof options !== "object" || options === null || Array.isArray(options)) {
      throw invalid("options", "an object");
    }
    const maxEntries = options.maxEntries ?? 1000;
    if (
      typeof maxEntries !== "number" ||
      !Number.isInteger(maxEntries) ||
      maxEntries < 1 ||
      maxEntries > 1_000_000
    ) {
      throw invalid("maxEntries", "an integer between 1 and 1000000");
    }
    this.#maxEntries = maxEntries;
    this.#defaultTtlMs =
      options.defaultTtlMs === undefined
        ? 0
        : validateTtl(options.defaultTtlMs, "defaultTtlMs");
    if (options.now !== undefined && typeof options.now !== "function") {
      throw invalid("now", "a function returning a finite number");
    }
    this.#now = options.now ?? Date.now;
  }

  #nowMs(): number {
    const value = this.#now();
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw invalid("now", "a function returning a finite number");
    }
    return Math.floor(value);
  }

  /** Live entry or undefined; an expired entry is removed + counted. */
  #live(key: string, now: number): Entry<V> | undefined {
    const entry = this.#entries.get(key);
    if (entry === undefined) return undefined;
    if (entry.expiresAt !== null && now >= entry.expiresAt) {
      this.#entries.delete(key);
      this.#stats.expirations++;
      return undefined;
    }
    return entry;
  }

  #pruneExpired(now: number): number {
    let removed = 0;
    for (const [key, entry] of this.#entries) {
      if (entry.expiresAt !== null && now >= entry.expiresAt) {
        this.#entries.delete(key);
        this.#stats.expirations++;
        removed++;
      }
    }
    return removed;
  }

  set(key: string, value: V, options: CacheSetOptions = {}): void {
    validateCacheKey(key);
    const ttlMs =
      options.ttlMs === undefined
        ? this.#defaultTtlMs
        : validateTtl(options.ttlMs, "ttlMs");
    const now = this.#nowMs();
    this.#pruneExpired(now);
    this.#entries.delete(key);
    this.#entries.set(key, {
      value,
      expiresAt: ttlMs === 0 ? null : now + ttlMs,
    });
    this.#stats.sets++;
    while (this.#entries.size > this.#maxEntries) {
      const oldest = this.#entries.keys().next().value as string;
      this.#entries.delete(oldest);
      this.#stats.evictions++;
    }
  }

  get(key: string): V | undefined {
    validateCacheKey(key);
    const entry = this.#live(key, this.#nowMs());
    if (entry === undefined) {
      this.#stats.misses++;
      return undefined;
    }
    this.#stats.hits++;
    // Refresh recency: re-insert at the MRU end.
    this.#entries.delete(key);
    this.#entries.set(key, entry);
    return entry.value;
  }

  has(key: string): boolean {
    validateCacheKey(key);
    return this.#live(key, this.#nowMs()) !== undefined;
  }

  delete(key: string): boolean {
    validateCacheKey(key);
    if (this.#live(key, this.#nowMs()) === undefined) return false;
    this.#entries.delete(key);
    this.#stats.deletes++;
    return true;
  }

  clear(): void {
    this.#entries.clear();
  }

  size(): number {
    this.#pruneExpired(this.#nowMs());
    return this.#entries.size;
  }

  /** Live keys in LRU -> MRU order. */
  keys(): string[] {
    this.#pruneExpired(this.#nowMs());
    return [...this.#entries.keys()];
  }

  prune(): number {
    return this.#pruneExpired(this.#nowMs());
  }

  stats(): CacheStats {
    return { ...this.#stats };
  }

  async remember(
    key: string,
    loader: () => V | Promise<V>,
    options: CacheSetOptions = {},
  ): Promise<V> {
    validateCacheKey(key);
    if (options.ttlMs !== undefined) validateTtl(options.ttlMs, "ttlMs");
    const cached = this.get(key);
    if (cached !== undefined || this.has(key)) return cached as V;
    const value = await loader();
    this.set(key, value, options);
    return value;
  }
}
