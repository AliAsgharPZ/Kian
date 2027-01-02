import { KianError } from "./error.ts";

/**
 * Slice 21: config files. Dotenv parsing, JSON config, deep merge,
 * dotted-path lookup and flattening. Observable behavior matches the
 * Rust edition.
 */

const KEY_PATTERN = /^[A-Za-z_][A-Za-z0-9_.-]*/;

function invalidLine(line: number): KianError {
  return new KianError("config.file_invalid", `Invalid dotenv line ${line}.`, {
    details: { line: String(line) },
  });
}

export function parseDotEnv(text: string): Record<string, string> {
  const source = text.startsWith("﻿") ? text.slice(1) : text;
  const result: Record<string, string> = {};
  const lines = source.split("\n");
  for (let index = 0; index < lines.length; index++) {
    const lineNumber = index + 1;
    let line = lines[index]!;
    if (line.endsWith("\r")) line = line.slice(0, -1);
    const trimmed = line.trim();
    if (trimmed === "" || trimmed.startsWith("#")) continue;
    let rest = line.replace(/^[ \t]+/, "");
    if (rest.startsWith("export ") || rest.startsWith("export\t")) {
      rest = rest.slice("export".length).replace(/^[ \t]+/, "");
    }
    const keyMatch = KEY_PATTERN.exec(rest);
    if (keyMatch === null) throw invalidLine(lineNumber);
    const key = keyMatch[0];
    rest = rest.slice(key.length).replace(/^[ \t]+/, "");
    if (!rest.startsWith("=")) throw invalidLine(lineNumber);
    rest = rest.slice(1).replace(/^[ \t]+/, "");
    let value: string;
    if (rest.startsWith("'") || rest.startsWith('"')) {
      const quote = rest[0]!;
      let i = 1;
      let parsed = "";
      let closed = false;
      while (i < rest.length) {
        const char = rest[i]!;
        if (quote === '"' && char === "\\" && i + 1 < rest.length) {
          const next = rest[i + 1]!;
          const escapes: Record<string, string> = {
            n: "\n",
            r: "\r",
            t: "\t",
            "\\": "\\",
            '"': '"',
            $: "$",
          };
          parsed += escapes[next] ?? `\\${next}`;
          i += 2;
        } else if (char === quote) {
          closed = true;
          i += 1;
          break;
        } else {
          parsed += char;
          i += 1;
        }
      }
      if (!closed) throw invalidLine(lineNumber);
      const tail = rest.slice(i).trim();
      if (tail !== "" && !tail.startsWith("#")) throw invalidLine(lineNumber);
      value = parsed;
    } else {
      let raw = rest;
      const commentAt = raw.indexOf(" #");
      if (commentAt !== -1) raw = raw.slice(0, commentAt);
      value = raw.trim();
    }
    result[key] = value;
  }
  return result;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function parseJsonConfig(text: string): Record<string, unknown> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    throw new KianError("config.file_invalid", "Invalid JSON config.");
  }
  if (!isPlainObject(parsed)) {
    throw new KianError("config.file_invalid", "JSON config must be an object.");
  }
  return parsed;
}

export function mergeConfig(base: unknown, override: unknown): unknown {
  if (isPlainObject(base) && isPlainObject(override)) {
    const result: Record<string, unknown> = {};
    for (const key of Object.keys(base)) {
      result[key] =
        key in override ? mergeConfig(base[key], override[key]) : cloneValue(base[key]);
    }
    for (const key of Object.keys(override)) {
      if (!(key in base)) result[key] = cloneValue(override[key]);
    }
    return result;
  }
  return cloneValue(override);
}

function cloneValue(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(cloneValue);
  if (isPlainObject(value)) {
    const result: Record<string, unknown> = {};
    for (const key of Object.keys(value)) result[key] = cloneValue(value[key]);
    return result;
  }
  return value;
}

export function configGet(config: unknown, path: string, fallback?: unknown): unknown {
  if (path === "") {
    throw new KianError("config.file_invalid", "Config path must not be empty.");
  }
  const segments = path.split(".");
  if (segments.some((segment) => segment === "")) {
    throw new KianError(
      "config.file_invalid",
      "Config path must not contain empty segments.",
    );
  }
  let current: unknown = config;
  for (const segment of segments) {
    if (Array.isArray(current)) {
      if (!/^(0|[1-9][0-9]*)$/.test(segment)) return fallback;
      const index = Number(segment);
      if (index >= current.length) return fallback;
      current = current[index];
    } else if (isPlainObject(current)) {
      if (!(segment in current)) return fallback;
      current = current[segment];
    } else {
      return fallback;
    }
  }
  return current;
}

export function flattenConfig(config: unknown): Array<[string, unknown]> {
  if (!isPlainObject(config)) {
    throw new KianError("config.file_invalid", "JSON config must be an object.");
  }
  const pairs: Array<[string, unknown]> = [];
  const walk = (value: Record<string, unknown>, prefix: string): void => {
    for (const key of Object.keys(value)) {
      const path = prefix === "" ? key : `${prefix}.${key}`;
      const child = value[key];
      if (isPlainObject(child) && Object.keys(child).length > 0) {
        walk(child, path);
      } else {
        pairs.push([path, child]);
      }
    }
  };
  walk(config, "");
  return pairs;
}
