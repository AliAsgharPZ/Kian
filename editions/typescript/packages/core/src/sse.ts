import { KianError } from "./error.ts";

/**
 * Slice 17: realtime Server-Sent Events. Encode/comment/parse plus an
 * in-memory hub with replay. Observable behavior is identical in the
 * Rust edition; no code is shared. Invalid input fails with
 * `sse.invalid` and the exact contract messages.
 */

export interface SseEventInput {
  data: string;
  event?: string;
  /** Empty id is allowed; line breaks and NUL are not. */
  id?: string;
  /** Integer 0-2147483647. */
  retryMs?: number;
}

export interface SseEvent {
  data: string;
  /** Defaults to `"message"` when no event field was present. */
  event: string;
  /** Last-event-id at dispatch time; `null` until an id field is seen. */
  id: string | null;
  /** Retry hint from this event block only; never persists. */
  retryMs: number | null;
}

export interface SseHubOptions {
  /** Buffered events kept for replay, integer 0-100000; default 100. */
  replayLimit?: number;
}

export interface SsePublishInput {
  data: string;
  event?: string;
  retryMs?: number;
  /** Ignored: the hub-assigned sequence id always wins. */
  id?: string;
}

export interface SseSubscribeOptions {
  /** Replay buffered events with a sequence greater than this id. */
  lastEventId?: number;
}

export type SseListener = (encoded: string) => void;

const MAX_RETRY_MS = 2147483647;

function invalid(message: string): KianError {
  return new KianError("sse.invalid", message);
}

function splitLines(text: string): string[] {
  return text.split(/\r\n|\r|\n/);
}

function hasLineBreakOrNul(value: string): boolean {
  return value.includes("\r") || value.includes("\n") || value.includes("\0");
}

/**
 * Encode one event: `event:`, `id:`, `retry:` (each when present), then
 * one `data: ` line per data line, then a blank line. Lines end `\n`.
 */
export function encodeSseEvent(input: SseEventInput): string {
  const { data, event, id, retryMs } = input ?? ({} as SseEventInput);
  if (typeof data !== "string") {
    throw invalid("SSE data must be a string.");
  }
  let out = "";
  if (event !== undefined) {
    if (typeof event !== "string" || event === "" || hasLineBreakOrNul(event)) {
      throw invalid("SSE event name must not be empty or contain line breaks or NUL.");
    }
    out += `event: ${event}\n`;
  }
  if (id !== undefined) {
    if (typeof id !== "string" || hasLineBreakOrNul(id)) {
      throw invalid("SSE id must not contain line breaks or NUL.");
    }
    out += `id: ${id}\n`;
  }
  if (retryMs !== undefined) {
    if (!Number.isInteger(retryMs) || retryMs < 0 || retryMs > MAX_RETRY_MS) {
      throw invalid("SSE retry must be an integer between 0 and 2147483647.");
    }
    out += `retry: ${retryMs}\n`;
  }
  for (const line of splitLines(data)) {
    out += `data: ${line}\n`;
  }
  return out + "\n";
}

/** Encode a comment block: one `: <line>` per line, then a blank line. */
export function encodeSseComment(text: string): string {
  if (typeof text !== "string") {
    throw invalid("SSE comment must be a string.");
  }
  let out = "";
  for (const line of splitLines(text)) {
    out += `: ${line}\n`;
  }
  return out + "\n";
}

/**
 * Parse an SSE stream. A leading U+FEFF is stripped, blank lines
 * dispatch, `:` lines are comments, unknown fields are ignored, and a
 * trailing block without its blank line is discarded. The id is the
 * persistent last-event-id; retry applies to its own block only.
 */
export function parseSse(input: string): SseEvent[] {
  if (typeof input !== "string") {
    throw invalid("SSE input must be a string.");
  }
  const text = input.startsWith("\uFEFF") ? input.slice(1) : input;
  const events: SseEvent[] = [];
  let dataLines: string[] = [];
  let eventType: string | undefined;
  let retryMs: number | null = null;
  let lastId: string | null = null;

  const dispatch = (): void => {
    if (dataLines.length > 0) {
      events.push({
        data: dataLines.join("\n"),
        event: eventType ? eventType : "message",
        id: lastId,
        retryMs,
      });
    }
    dataLines = [];
    eventType = undefined;
    retryMs = null;
  };

  // Only terminated lines are processed; an unterminated tail is an
  // incomplete block and is discarded.
  let start = 0;
  while (start < text.length) {
    let end = start;
    while (end < text.length && text[end] !== "\n" && text[end] !== "\r") end++;
    if (end >= text.length) break;
    const line = text.slice(start, end);
    start = text[end] === "\r" && text[end + 1] === "\n" ? end + 2 : end + 1;

    if (line === "") {
      dispatch();
      continue;
    }
    if (line.startsWith(":")) continue;
    const colon = line.indexOf(":");
    const field = colon === -1 ? line : line.slice(0, colon);
    let value = colon === -1 ? "" : line.slice(colon + 1);
    if (value.startsWith(" ")) value = value.slice(1);
    switch (field) {
      case "data":
        dataLines.push(value);
        break;
      case "event":
        eventType = value;
        break;
      case "id":
        if (!value.includes("\0")) lastId = value;
        break;
      case "retry":
        if (/^[0-9]+$/.test(value)) {
          retryMs = Math.min(MAX_RETRY_MS, Number(value));
        }
        break;
      default:
        break;
    }
  }
  return events;
}

/**
 * In-memory SSE hub: publish assigns sequence ids from 1, buffers the
 * encoded events for replay (oldest evicted beyond `replayLimit`), and
 * delivers synchronously to every subscriber. Listener exceptions are
 * isolated so one bad subscriber never starves the others.
 */
export class SseHub {
  readonly #replayLimit: number;
  #seq = 0;
  #buffer: { seq: number; encoded: string }[] = [];
  readonly #listeners = new Set<SseListener>();
  #closed = false;

  constructor(options: SseHubOptions = {}) {
    const replayLimit = options?.replayLimit ?? 100;
    if (!Number.isInteger(replayLimit) || replayLimit < 0 || replayLimit > 100000) {
      throw invalid("SSE replayLimit must be an integer between 0 and 100000.");
    }
    this.#replayLimit = replayLimit;
  }

  get subscriberCount(): number {
    return this.#listeners.size;
  }

  get bufferedCount(): number {
    return this.#buffer.length;
  }

  /** Publish one event; returns its sequence id. */
  publish(input: SsePublishInput): number {
    if (this.#closed) throw invalid("SSE hub is closed.");
    const { data, event, retryMs } = input ?? ({} as SsePublishInput);
    // Validate before assigning a sequence: a failed publish consumes none.
    encodeSseEvent({ data, event, retryMs });
    const seq = ++this.#seq;
    const encoded = encodeSseEvent({ data, event, retryMs, id: String(seq) });
    if (this.#replayLimit > 0) {
      this.#buffer.push({ seq, encoded });
      while (this.#buffer.length > this.#replayLimit) this.#buffer.shift();
    }
    for (const listener of [...this.#listeners]) {
      try {
        listener(encoded);
      } catch {
        // Isolated: other subscribers still receive the event.
      }
    }
    return seq;
  }

  /**
   * Subscribe a listener; returns an idempotent unsubscribe function.
   * Buffered events newer than `lastEventId` replay synchronously, in
   * order, before this call returns.
   */
  subscribe(listener: SseListener, options: SseSubscribeOptions = {}): () => void {
    if (this.#closed) throw invalid("SSE hub is closed.");
    if (typeof listener !== "function") {
      throw invalid("SSE listener must be a function.");
    }
    const lastEventId = options?.lastEventId;
    if (
      lastEventId !== undefined &&
      (!Number.isInteger(lastEventId) || lastEventId < 0)
    ) {
      throw invalid("SSE lastEventId must be an integer greater than or equal to 0.");
    }
    this.#listeners.add(listener);
    if (lastEventId !== undefined) {
      for (const entry of this.#buffer) {
        if (entry.seq <= lastEventId) continue;
        try {
          listener(entry.encoded);
        } catch {
          // Isolated, same as publish delivery.
        }
      }
    }
    return () => {
      this.#listeners.delete(listener);
    };
  }

  /** Idempotent: clears subscribers and buffer. */
  close(): void {
    this.#closed = true;
    this.#listeners.clear();
    this.#buffer = [];
  }
}
