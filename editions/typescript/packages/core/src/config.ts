import { KianError } from "./error.ts";

export type LogLevel = "debug" | "info" | "warn" | "error";

export interface AppConfigInput {
  name: string;
  logLevel?: LogLevel;
  shutdownTimeoutMs?: number;
}

export interface AppConfig {
  readonly name: string;
  readonly logLevel: LogLevel;
  readonly shutdownTimeoutMs: number;
}

const LOG_LEVELS: readonly string[] = ["debug", "info", "warn", "error"];
const KNOWN_KEYS: readonly string[] = ["name", "logLevel", "shutdownTimeoutMs"];

function invalid(key: string, expected: string): KianError {
  return new KianError("config.invalid", `Invalid config: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key, expected },
  });
}

/** Validate raw config at boot; unknown keys and invalid values fail fast. */
export function validateConfig(input: unknown): AppConfig {
  if (typeof input !== "object" || input === null || Array.isArray(input)) {
    throw invalid("config", "an object");
  }
  const raw = input as Record<string, unknown>;
  for (const key of Object.keys(raw)) {
    if (!KNOWN_KEYS.includes(key)) throw invalid(key, "a known config key");
  }
  if (typeof raw.name !== "string" || raw.name.trim() === "") {
    throw invalid("name", "a non-empty string");
  }
  const logLevel = raw.logLevel ?? "info";
  if (typeof logLevel !== "string" || !LOG_LEVELS.includes(logLevel)) {
    throw invalid("logLevel", "one of debug|info|warn|error");
  }
  const shutdownTimeoutMs = raw.shutdownTimeoutMs ?? 5000;
  if (
    typeof shutdownTimeoutMs !== "number" ||
    !Number.isInteger(shutdownTimeoutMs) ||
    shutdownTimeoutMs <= 0
  ) {
    throw invalid("shutdownTimeoutMs", "a positive integer");
  }
  return { name: raw.name, logLevel: logLevel as LogLevel, shutdownTimeoutMs };
}
