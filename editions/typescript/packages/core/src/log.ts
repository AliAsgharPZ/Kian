import type { LogLevel } from "./config.ts";

export interface LogRecord {
  level: LogLevel;
  message: string;
  fields: Readonly<Record<string, unknown>>;
}

export type LogSink = (record: LogRecord) => void;

const RANK: Record<LogLevel, number> = { debug: 0, info: 1, warn: 2, error: 3 };

export const consoleSink: LogSink = (record) => {
  console.error(JSON.stringify(record));
};

/** Leveled structured logger writing through an injectable sink. */
export class Logger {
  readonly #minRank: number;
  readonly #sink: LogSink;

  constructor(level: LogLevel, sink: LogSink = consoleSink) {
    this.#minRank = RANK[level];
    this.#sink = sink;
  }

  log(level: LogLevel, message: string, fields: Record<string, unknown> = {}): void {
    if (RANK[level] < this.#minRank) return;
    try {
      this.#sink({ level, message, fields });
    } catch {
      // Sink failures are isolated: logging never breaks the app.
    }
  }

  debug(message: string, fields?: Record<string, unknown>): void {
    this.log("debug", message, fields);
  }
  info(message: string, fields?: Record<string, unknown>): void {
    this.log("info", message, fields);
  }
  warn(message: string, fields?: Record<string, unknown>): void {
    this.log("warn", message, fields);
  }
  error(message: string, fields?: Record<string, unknown>): void {
    this.log("error", message, fields);
  }
}
