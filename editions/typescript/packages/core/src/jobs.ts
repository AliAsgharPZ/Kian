import { KianError } from "./error.ts";

/**
 * Slice 10: in-process background jobs. A JobQueue runs registered
 * handlers FIFO within a concurrency limit, with per-job delay,
 * bounded retries, cooperative cancellation and graceful close.
 * Observable behavior is identical in the Rust edition; no code is
 * shared. Jobs and their ids are retained for the life of the queue,
 * so status/wait keep working after a job reaches a terminal state
 * and an id can never be reused.
 */

export type JobState = "queued" | "running" | "succeeded" | "failed" | "cancelled";

export interface JobContext {
  readonly id: string;
  readonly name: string;
  /** 1-based number of the current attempt. */
  readonly attempt: number;
  /** True once cancellation of this running job has been requested. */
  isCancelled(): boolean;
}

export type JobHandler<T = unknown> = (
  payload: T,
  context: JobContext,
) => unknown;

export interface JobQueueOptions {
  /** Max handlers executing at once. Default 1. */
  concurrency?: number;
}

export interface EnqueueOptions {
  /** Explicit job id; default auto "job-1", "job-2", ... */
  id?: string;
  /** Total attempts before the job fails. Default 1. */
  maxAttempts?: number;
  /** Wait between a failed attempt and the next. Default 0. */
  retryDelayMs?: number;
  /** Wait before the first attempt may start. Default 0. */
  delayMs?: number;
}

export interface JobErrorInfo {
  readonly code: string;
  readonly message: string;
}

export interface JobSnapshot {
  readonly id: string;
  readonly name: string;
  readonly state: JobState;
  /** Executions started so far. */
  readonly attempts: number;
  readonly maxAttempts: number;
  /** Last failure; present only when state is "failed". */
  readonly error?: JobErrorInfo;
}

interface TimerHandle {
  clear(): void;
}

/** setTimeout in chunks so delays above 2^31-1 ms never overflow. */
function schedule(ms: number, fn: () => void): TimerHandle {
  let remaining = ms;
  let cleared = false;
  let handle: ReturnType<typeof setTimeout>;
  const arm = (): void => {
    const started = Date.now();
    handle = setTimeout(
      () => {
        if (cleared) return;
        remaining -= Date.now() - started;
        if (remaining > 0) arm();
        else fn();
      },
      Math.min(remaining, 2147483647),
    );
  };
  arm();
  return {
    clear(): void {
      cleared = true;
      clearTimeout(handle);
    },
  };
}

function invalid(key: string, expected: string): KianError {
  return new KianError("job.invalid", `Invalid job: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key },
  });
}

function isPositiveInt(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value > 0;
}

function isNonNegativeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 0;
}

function failureInfo(err: unknown): JobErrorInfo {
  if (err instanceof KianError) return { code: err.code, message: err.message };
  const message = (err as { message?: unknown } | null | undefined)?.message;
  return { code: "job.failed", message: String(message ?? err) };
}

interface JobRecord {
  readonly id: string;
  readonly name: string;
  readonly payload: unknown;
  readonly handler: JobHandler;
  readonly maxAttempts: number;
  readonly retryDelayMs: number;
  state: JobState;
  attempts: number;
  error: JobErrorInfo | undefined;
  cancelRequested: boolean;
  timer: TimerHandle | undefined;
  waiters: Array<(snapshot: JobSnapshot) => void>;
}

const TERMINAL: ReadonlySet<JobState> = new Set(["succeeded", "failed", "cancelled"]);

export class JobQueue {
  readonly #concurrency: number;
  readonly #handlers = new Map<string, JobHandler>();
  readonly #jobs = new Map<string, JobRecord>();
  /** Ready (not delayed / retry-waiting) queued jobs, FIFO. */
  readonly #ready: JobRecord[] = [];
  #running = 0;
  #active = 0; // non-terminal jobs (queued incl. delayed + running)
  #nextAutoId = 1;
  #closed = false;
  #closePromise: Promise<void> | undefined;
  #closeResolve: (() => void) | undefined;
  #drainWaiters: Array<() => void> = [];

  constructor(options: JobQueueOptions = {}) {
    if (typeof options !== "object" || options === null) {
      throw invalid("options", "an object");
    }
    const concurrency = options.concurrency === undefined ? 1 : options.concurrency;
    if (!isPositiveInt(concurrency)) {
      throw invalid("concurrency", "a positive integer");
    }
    this.#concurrency = concurrency;
  }

  register<T = unknown>(name: string, handler: JobHandler<T>): void {
    this.#assertOpen();
    if (typeof name !== "string" || name === "") {
      throw invalid("name", "a non-empty string");
    }
    if (typeof handler !== "function") {
      throw invalid("handler", "a function");
    }
    if (this.#handlers.has(name)) {
      throw new KianError("job.duplicate", `Job "${name}" is already registered.`, {
        remediation: `Register "${name}" only once.`,
        details: { job: name },
      });
    }
    this.#handlers.set(name, handler as JobHandler);
  }

  enqueue(name: string, payload?: unknown, options: EnqueueOptions = {}): string {
    this.#assertOpen();
    const handler = typeof name === "string" ? this.#handlers.get(name) : undefined;
    if (handler === undefined) {
      throw new KianError("job.not_found", `Job "${String(name)}" is not registered.`, {
        remediation: `Register "${String(name)}" before enqueueing it.`,
        details: { job: String(name) },
      });
    }
    if (typeof options !== "object" || options === null) {
      throw invalid("options", "an object");
    }
    const opts = options;
    let id: string | undefined;
    if (opts.id !== undefined) {
      if (typeof opts.id !== "string" || opts.id === "") {
        throw invalid("id", "a non-empty string");
      }
      id = opts.id;
      if (this.#jobs.has(id)) {
        throw new KianError("job.duplicate", `Job id "${id}" is already in use.`, {
          remediation: "Use a job id that has not been used before.",
          details: { job: id },
        });
      }
    }
    const maxAttempts = opts.maxAttempts === undefined ? 1 : opts.maxAttempts;
    if (!isPositiveInt(maxAttempts)) {
      throw invalid("maxAttempts", "a positive integer");
    }
    const retryDelayMs = opts.retryDelayMs === undefined ? 0 : opts.retryDelayMs;
    if (!isNonNegativeInt(retryDelayMs)) {
      throw invalid("retryDelayMs", "a non-negative integer");
    }
    const delayMs = opts.delayMs === undefined ? 0 : opts.delayMs;
    if (!isNonNegativeInt(delayMs)) {
      throw invalid("delayMs", "a non-negative integer");
    }
    if (id === undefined) {
      // Allocated only after every validation passed, so a rejected
      // enqueue never burns an auto id; explicit ids are skipped over.
      do {
        id = `job-${this.#nextAutoId++}`;
      } while (this.#jobs.has(id));
    }
    const record: JobRecord = {
      id,
      name,
      payload,
      handler,
      maxAttempts,
      retryDelayMs,
      state: "queued",
      attempts: 0,
      error: undefined,
      cancelRequested: false,
      timer: undefined,
      waiters: [],
    };
    this.#jobs.set(id, record);
    this.#active++;
    if (delayMs > 0) {
      record.timer = schedule(delayMs, () => {
        record.timer = undefined;
        if (record.state !== "queued") return;
        this.#ready.push(record);
        this.#pump();
      });
    } else {
      this.#ready.push(record);
      this.#pump();
    }
    return id;
  }

  status(id: string): JobSnapshot {
    return this.#snapshot(this.#lookup(id));
  }

  /**
   * Queued/delayed/retry-waiting jobs cancel immediately and never
   * run (again). A running job is marked cancel-requested: its
   * handler can poll context.isCancelled(), and whatever it then
   * does — return or throw — the job ends "cancelled". Returns
   * false for a job already in a terminal state.
   */
  cancel(id: string): boolean {
    const record = this.#lookup(id);
    if (TERMINAL.has(record.state)) return false;
    if (record.state === "running") {
      record.cancelRequested = true;
      return true;
    }
    this.#cancelQueued(record);
    return true;
  }

  /** Resolves with the terminal snapshot; unknown ids reject. */
  async wait(id: string): Promise<JobSnapshot> {
    const record = this.#lookup(id);
    if (TERMINAL.has(record.state)) return this.#snapshot(record);
    return new Promise<JobSnapshot>((resolve) => {
      record.waiters.push(resolve);
    });
  }

  /** Resolves when no queued, delayed, retry-waiting or running jobs remain. */
  async drain(): Promise<void> {
    if (this.#active === 0) return;
    return new Promise<void>((resolve) => {
      this.#drainWaiters.push(resolve);
    });
  }

  /**
   * Stop accepting register/enqueue (job.closed), cancel queued,
   * delayed and retry-waiting jobs, and let running jobs finish
   * naturally (a running job that fails after close starts no new
   * attempt and ends "cancelled"). Idempotent; the returned promise
   * resolves when no running job remains.
   */
  close(): Promise<void> {
    if (this.#closePromise !== undefined) return this.#closePromise;
    this.#closed = true;
    for (const record of this.#jobs.values()) {
      if (record.state === "queued") this.#cancelQueued(record);
    }
    this.#closePromise = new Promise<void>((resolve) => {
      this.#closeResolve = resolve;
    });
    this.#checkClose();
    return this.#closePromise;
  }

  #assertOpen(): void {
    if (this.#closed) {
      throw new KianError("job.closed", "Job queue is closed.", {
        remediation: "Create a new JobQueue; a closed queue accepts no new work.",
      });
    }
  }

  #lookup(id: string): JobRecord {
    const record = typeof id === "string" ? this.#jobs.get(id) : undefined;
    if (record === undefined) {
      throw new KianError("job.not_found", `Job "${String(id)}" was not found.`, {
        details: { job: String(id) },
      });
    }
    return record;
  }

  #snapshot(record: JobRecord): JobSnapshot {
    const snapshot: JobSnapshot = {
      id: record.id,
      name: record.name,
      state: record.state,
      attempts: record.attempts,
      maxAttempts: record.maxAttempts,
    };
    if (record.state === "failed" && record.error !== undefined) {
      return { ...snapshot, error: { ...record.error } };
    }
    return snapshot;
  }

  #cancelQueued(record: JobRecord): void {
    record.timer?.clear();
    record.timer = undefined;
    const index = this.#ready.indexOf(record);
    if (index >= 0) this.#ready.splice(index, 1);
    this.#finish(record, "cancelled");
  }

  #pump(): void {
    while (this.#running < this.#concurrency && this.#ready.length > 0) {
      const record = this.#ready.shift()!;
      if (record.state !== "queued") continue;
      this.#start(record);
    }
  }

  #start(record: JobRecord): void {
    record.state = "running";
    record.attempts++;
    this.#running++;
    const context: JobContext = {
      id: record.id,
      name: record.name,
      attempt: record.attempts,
      isCancelled: () => record.cancelRequested,
    };
    let result: unknown;
    try {
      result = record.handler(record.payload, context);
    } catch (err) {
      result = Promise.reject(err);
    }
    // Settlement is always async, even for a synchronous handler, so
    // enqueue/cancel/close never observe a half-finished transition.
    Promise.resolve(result).then(
      () => this.#settle(record, undefined, true),
      (err: unknown) => this.#settle(record, err, false),
    );
  }

  #settle(record: JobRecord, err: unknown, succeeded: boolean): void {
    this.#running--;
    if (record.cancelRequested) {
      this.#finish(record, "cancelled");
    } else if (succeeded) {
      record.error = undefined;
      this.#finish(record, "succeeded");
    } else {
      record.error = failureInfo(err);
      if (record.attempts < record.maxAttempts && !this.#closed) {
        record.state = "queued";
        if (record.retryDelayMs > 0) {
          record.timer = schedule(record.retryDelayMs, () => {
            record.timer = undefined;
            if (record.state !== "queued") return;
            this.#ready.push(record);
            this.#pump();
          });
        } else {
          this.#ready.push(record);
        }
      } else if (record.attempts < record.maxAttempts) {
        // Closed while running: no new attempt starts after close.
        this.#finish(record, "cancelled");
      } else {
        this.#finish(record, "failed");
      }
    }
    this.#pump();
    this.#checkClose();
  }

  #finish(record: JobRecord, state: JobState): void {
    record.state = state;
    this.#active--;
    const snapshot = this.#snapshot(record);
    const waiters = record.waiters;
    record.waiters = [];
    for (const resolve of waiters) resolve(snapshot);
    if (this.#active === 0 && this.#drainWaiters.length > 0) {
      const drainWaiters = this.#drainWaiters;
      this.#drainWaiters = [];
      for (const resolve of drainWaiters) resolve();
    }
  }

  #checkClose(): void {
    if (this.#closed && this.#running === 0 && this.#closeResolve !== undefined) {
      const resolve = this.#closeResolve;
      this.#closeResolve = undefined;
      resolve();
    }
  }
}
