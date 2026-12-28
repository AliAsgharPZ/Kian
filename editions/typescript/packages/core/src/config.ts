import { KianError } from "./error.ts";

export type LogLevel = "debug" | "info" | "warn" | "error";
export type Profile = "development" | "test" | "production";

export interface AppConfigInput {
  name: string;
  profile?: Profile;
  logLevel?: LogLevel;
  shutdownTimeoutMs?: number;
}

export interface AppConfig {
  readonly name: string;
  readonly profile: Profile;
  readonly logLevel: LogLevel;
  readonly shutdownTimeoutMs: number;
}

const LOG_LEVELS: readonly string[] = ["debug", "info", "warn", "error"];
const PROFILES: readonly string[] = ["development", "test", "production"];
const KNOWN_KEYS: readonly string[] = ["name", "profile", "logLevel", "shutdownTimeoutMs"];

/** Slice 6: profile defaults; explicit config values always win over them. */
const PROFILE_DEFAULTS: Record<Profile, { logLevel: LogLevel; shutdownTimeoutMs: number }> = {
  development: { logLevel: "info", shutdownTimeoutMs: 5000 },
  test: { logLevel: "warn", shutdownTimeoutMs: 1000 },
  production: { logLevel: "info", shutdownTimeoutMs: 10000 },
};

export const MAX_SHUTDOWN_TIMEOUT_MS = 2147483647;

function invalid(key: string, expected: string): KianError {
  return new KianError("config.invalid", `Invalid config: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key, expected },
  });
}

function checkName(value: unknown): string {
  if (typeof value !== "string" || value.trim() === "") {
    throw invalid("name", "a non-empty string");
  }
  return value;
}

function checkProfile(value: unknown): Profile {
  if (typeof value !== "string" || !PROFILES.includes(value)) {
    throw invalid("profile", "one of development|test|production");
  }
  return value as Profile;
}

function checkLogLevel(value: unknown): LogLevel {
  if (typeof value !== "string" || !LOG_LEVELS.includes(value)) {
    throw invalid("logLevel", "one of debug|info|warn|error");
  }
  return value as LogLevel;
}

function checkShutdownTimeoutMs(value: unknown): number {
  if (
    typeof value !== "number" ||
    !Number.isInteger(value) ||
    value <= 0 ||
    value > MAX_SHUTDOWN_TIMEOUT_MS
  ) {
    throw invalid("shutdownTimeoutMs", "a positive integer");
  }
  return value;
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
  const profile = raw.profile === undefined ? "development" : checkProfile(raw.profile);
  const defaults = PROFILE_DEFAULTS[profile];
  return {
    name: checkName(raw.name),
    profile,
    logLevel: raw.logLevel === undefined ? defaults.logLevel : checkLogLevel(raw.logLevel),
    shutdownTimeoutMs:
      raw.shutdownTimeoutMs === undefined
        ? defaults.shutdownTimeoutMs
        : checkShutdownTimeoutMs(raw.shutdownTimeoutMs),
  };
}

export function isProduction(config: AppConfig): boolean {
  return config.profile === "production";
}

const ENV_KEYS: readonly string[] = [
  "KIAN_NAME",
  "KIAN_PROFILE",
  "KIAN_LOG_LEVEL",
  "KIAN_SHUTDOWN_TIMEOUT_MS",
];

/**
 * Slice 6: environment overrides on top of explicit config
 * (profile defaults < explicit config < environment). Pure: the env map
 * is passed in. Unknown `KIAN_*` keys fail fast instead of being silently
 * ignored; other keys are ignored. Changing the profile via env re-applies
 * that profile's defaults only to fields neither config nor env set.
 */
export function loadConfig(
  input: AppConfigInput,
  env: Readonly<Record<string, string | undefined>>,
): AppConfig {
  const unknown = Object.keys(env)
    .filter((key) => key.startsWith("KIAN_") && !ENV_KEYS.includes(key))
    .sort();
  if (unknown.length > 0) throw invalid(unknown[0]!, "a known KIAN_* environment variable");

  const envProfile =
    env.KIAN_PROFILE !== undefined ? checkProfile(env.KIAN_PROFILE) : undefined;
  if (typeof input !== "object" || input === null || Array.isArray(input)) {
    throw invalid("config", "an object");
  }
  const raw = input as unknown as Record<string, unknown>;
  for (const key of Object.keys(raw)) {
    if (!KNOWN_KEYS.includes(key)) throw invalid(key, "a known config key");
  }
  // Merge every layer first, then validate only the effective values:
  // an env override replaces (and therefore rescues) an invalid explicit
  // value instead of the base config failing before env is applied.
  const profile =
    envProfile ?? (raw.profile === undefined ? "development" : checkProfile(raw.profile));
  const defaults = PROFILE_DEFAULTS[profile];
  return {
    name: env.KIAN_NAME !== undefined ? checkName(env.KIAN_NAME) : checkName(raw.name),
    profile,
    logLevel:
      env.KIAN_LOG_LEVEL !== undefined
        ? checkLogLevel(env.KIAN_LOG_LEVEL)
        : raw.logLevel === undefined
          ? defaults.logLevel
          : checkLogLevel(raw.logLevel),
    shutdownTimeoutMs:
      env.KIAN_SHUTDOWN_TIMEOUT_MS !== undefined
        ? checkShutdownTimeoutMs(parseEnvTimeout(env.KIAN_SHUTDOWN_TIMEOUT_MS))
        : raw.shutdownTimeoutMs === undefined
          ? defaults.shutdownTimeoutMs
          : checkShutdownTimeoutMs(raw.shutdownTimeoutMs),
  };
}

function parseEnvTimeout(value: string): number {
  if (!/^[0-9]+$/.test(value)) throw invalid("shutdownTimeoutMs", "a positive integer");
  return Number(value);
}

/**
 * Thin wrapper over `loadConfig` reading the real process environment.
 * `process.env` values are always strings, so the Rust edition's
 * non-UTF8 case (a `KIAN_*` key with a non-UTF8 value fails fast with
 * `config.invalid`; unrelated non-UTF8 pairs are skipped) cannot arise
 * here; the observable contract is the same.
 */
export function loadConfigFromEnv(input: AppConfigInput): AppConfig {
  return loadConfig(input, process.env);
}
