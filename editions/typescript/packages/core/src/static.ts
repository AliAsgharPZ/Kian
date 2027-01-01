import { readFileSync, realpathSync, statSync, type Stats } from "node:fs";
import { join, sep } from "node:path";
import { parseImfFixdate } from "./client.ts";
import { KianError } from "./error.ts";

/**
 * Slice 19: static file serving as a pure function of (root, urlPath,
 * options) -> {status, headers, body bytes}. Observable behavior is
 * identical in the Rust edition; no code is shared. Traversal, symlink
 * escape, NUL and backslash are `static.forbidden`; a missing file is
 * `static.not_found`; bad options/paths are `static.invalid`.
 */

export interface StaticOptions {
  /** `"GET"` or `"HEAD"` (case-insensitive); default `"GET"`. */
  method?: string;
  /** Request headers (conditional / range), names case-insensitive. */
  headers?: Record<string, string>;
  /** Directory index file; default `"index.html"`, `null` disables. */
  index?: string | null;
  /** Cache-Control max-age seconds, integer 0-31536000; default 0. */
  maxAgeSec?: number;
}

export interface StaticResponse {
  status: number;
  /** Lowercase names. */
  headers: Record<string, string>;
  body: Uint8Array;
}

const CONTENT_TYPES: Readonly<Record<string, string>> = {
  html: "text/html; charset=utf-8",
  css: "text/css; charset=utf-8",
  js: "text/javascript; charset=utf-8",
  mjs: "text/javascript; charset=utf-8",
  json: "application/json",
  txt: "text/plain; charset=utf-8",
  md: "text/markdown; charset=utf-8",
  svg: "image/svg+xml",
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  avif: "image/avif",
  ico: "image/x-icon",
  pdf: "application/pdf",
  wasm: "application/wasm",
  xml: "application/xml",
  csv: "text/csv; charset=utf-8",
  mp4: "video/mp4",
  mp3: "audio/mpeg",
  woff: "font/woff",
  woff2: "font/woff2",
  ttf: "font/ttf",
  otf: "font/otf",
};

/** Content type by extension of the final path segment (case-insensitive). */
export function contentTypeFor(path: string): string {
  const segment = typeof path === "string" ? path.slice(path.lastIndexOf("/") + 1) : "";
  const dot = segment.lastIndexOf(".");
  if (dot === -1) return "application/octet-stream";
  const extension = segment.slice(dot + 1).toLowerCase();
  return CONTENT_TYPES[extension] ?? "application/octet-stream";
}

function invalid(message: string): KianError {
  return new KianError("static.invalid", message);
}

function forbidden(urlPath: string): KianError {
  return new KianError("static.forbidden", "Static path is forbidden.", {
    details: { path: urlPath },
  });
}

function notFound(urlPath: string): KianError {
  return new KianError("static.not_found", "Static file not found.", {
    details: { path: urlPath },
  });
}

/** Strict percent-decoding to a UTF-8 string; `+` stays a literal plus. */
function percentDecode(path: string): string {
  const bytes: number[] = [];
  const encoder = new TextEncoder();
  for (let i = 0; i < path.length; i++) {
    const char = path[i] as string;
    if (char === "%") {
      const hex = path.slice(i + 1, i + 3);
      if (!/^[0-9A-Fa-f]{2}$/.test(hex)) {
        throw invalid("Static path is not valid percent-encoding.");
      }
      bytes.push(Number.parseInt(hex, 16));
      i += 2;
    } else {
      const codePoint = path.codePointAt(i) as number;
      const text = String.fromCodePoint(codePoint);
      for (const byte of encoder.encode(text)) bytes.push(byte);
      i += text.length - 1;
    }
  }
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array(bytes));
  } catch {
    throw invalid("Static path is not valid percent-encoding.");
  }
}

function statOrNull(path: string): Stats | null {
  try {
    return statSync(path);
  } catch {
    return null;
  }
}

function isUnderRoot(rootReal: string, real: string): boolean {
  if (real === rootReal) return true;
  const prefix = rootReal.endsWith(sep) ? rootReal : rootReal + sep;
  return real.startsWith(prefix);
}

/** Strong ETag: `"<fnv1a64-hex-16-lowercase>-<size>"` over the file bytes. */
function etagFor(bytes: Uint8Array): string {
  let hash = 14695981039346656037n;
  const prime = 1099511628211n;
  const mask = (1n << 64n) - 1n;
  for (const byte of bytes) {
    hash ^= BigInt(byte);
    hash = (hash * prime) & mask;
  }
  return `"${hash.toString(16).padStart(16, "0")}-${bytes.length}"`;
}

function imfFixdate(ms: number): string {
  return new Date(Math.floor(ms / 1000) * 1000).toUTCString();
}

const RANGE_PATTERN = /^bytes=([0-9]*)-([0-9]*)$/;

/**
 * Serve one static file. Directories resolve to their index file;
 * conditional requests (If-None-Match, else If-Modified-Since) answer
 * 304 and win over Range; a single satisfiable byte range answers 206,
 * an unsatisfiable one 416, a malformed one is ignored (200).
 */
export function serveStatic(
  root: string,
  urlPath: string,
  options: StaticOptions = {},
): StaticResponse {
  const opts = options ?? ({} as StaticOptions);
  const maxAgeSec = opts.maxAgeSec ?? 0;
  if (
    typeof maxAgeSec !== "number" ||
    !Number.isInteger(maxAgeSec) ||
    maxAgeSec < 0 ||
    maxAgeSec > 31536000
  ) {
    throw invalid("Static maxAgeSec must be an integer between 0 and 31536000.");
  }
  const method = typeof opts.method === "string" ? opts.method.toUpperCase() : "";
  if (opts.method !== undefined && method !== "GET" && method !== "HEAD") {
    throw invalid("Static method must be GET or HEAD.");
  }
  const finalMethod = opts.method === undefined ? "GET" : method;
  const index = opts.index === undefined ? "index.html" : opts.index;
  if (index !== null && typeof index !== "string") {
    throw invalid("Static index must be a string or null.");
  }
  const rootStat = typeof root === "string" ? statOrNull(root) : null;
  if (rootStat === null || !rootStat.isDirectory()) {
    throw invalid("Static root must be an existing directory.");
  }
  let rootReal: string;
  try {
    rootReal = realpathSync(root);
  } catch {
    throw invalid("Static root must be an existing directory.");
  }
  if (typeof urlPath !== "string") {
    throw invalid('Static path must start with "/".');
  }
  const queryAt = urlPath.indexOf("?");
  const rawPath = queryAt === -1 ? urlPath : urlPath.slice(0, queryAt);
  if (!rawPath.startsWith("/")) {
    throw invalid('Static path must start with "/".');
  }
  const decoded = percentDecode(rawPath);
  if (decoded.includes("\0") || decoded.includes("\\")) {
    throw forbidden(urlPath);
  }
  const segments: string[] = [];
  for (const segment of decoded.split("/")) {
    if (segment === "..") throw forbidden(urlPath);
    if (segment !== "" && segment !== ".") segments.push(segment);
  }

  let candidate = segments.length === 0 ? rootReal : join(rootReal, ...segments);
  let candidateStat = statOrNull(candidate);
  if (candidateStat === null) throw notFound(urlPath);
  let real: string;
  try {
    real = realpathSync(candidate);
  } catch {
    throw notFound(urlPath);
  }
  if (!isUnderRoot(rootReal, real)) throw forbidden(urlPath);

  if (candidateStat.isDirectory()) {
    if (index === null) throw notFound(urlPath);
    candidate = join(real, index);
    candidateStat = statOrNull(candidate);
    if (candidateStat === null || !candidateStat.isFile()) throw notFound(urlPath);
    try {
      real = realpathSync(candidate);
    } catch {
      throw notFound(urlPath);
    }
    if (!isUnderRoot(rootReal, real)) throw forbidden(urlPath);
  } else if (!candidateStat.isFile()) {
    throw notFound(urlPath);
  }

  let bytes: Buffer;
  try {
    bytes = readFileSync(real);
  } catch (err) {
    const code = (err as NodeJS.ErrnoException).code;
    if (code === "EACCES" || code === "EPERM") throw forbidden(urlPath);
    throw notFound(urlPath);
  }
  const size = bytes.length;
  const etag = etagFor(bytes);
  const mtimeMs = candidateStat.mtimeMs;
  const lastModified = imfFixdate(mtimeMs);
  const cacheControl = `public, max-age=${maxAgeSec}`;

  const requestHeaders = new Map<string, string>();
  if (opts.headers !== undefined && typeof opts.headers === "object" && opts.headers !== null) {
    for (const [name, value] of Object.entries(opts.headers)) {
      if (typeof value === "string") requestHeaders.set(name.toLowerCase(), value);
    }
  }

  const notModified = (): StaticResponse => ({
    status: 304,
    headers: {
      etag,
      "cache-control": cacheControl,
      "last-modified": lastModified,
    },
    body: new Uint8Array(0),
  });

  const ifNoneMatch = requestHeaders.get("if-none-match");
  if (ifNoneMatch !== undefined) {
    const candidates = ifNoneMatch.split(",").map((part) => part.trim());
    if (
      candidates.some(
        (candidateTag) =>
          candidateTag === "*" || candidateTag === etag || candidateTag === `W/${etag}`,
      )
    ) {
      return notModified();
    }
  } else {
    const ifModifiedSince = requestHeaders.get("if-modified-since");
    if (ifModifiedSince !== undefined) {
      const sinceMs = parseImfFixdate(ifModifiedSince.trim());
      if (sinceMs !== null && sinceMs >= Math.floor(mtimeMs / 1000) * 1000) {
        return notModified();
      }
    }
  }

  const successHeaders = (contentLength: number): Record<string, string> => ({
    "content-type": contentTypeFor(real),
    "content-length": String(contentLength),
    etag,
    "last-modified": lastModified,
    "cache-control": cacheControl,
    "accept-ranges": "bytes",
  });

  if (finalMethod === "HEAD") {
    return { status: 200, headers: successHeaders(size), body: new Uint8Array(0) };
  }

  const range = requestHeaders.get("range");
  if (range !== undefined) {
    const match = RANGE_PATTERN.exec(range);
    if (match !== null && !(match[1] === "" && match[2] === "")) {
      const unsatisfiable = (): StaticResponse => ({
        status: 416,
        headers: {
          "content-range": `bytes */${size}`,
          "content-length": "0",
        },
        body: new Uint8Array(0),
      });
      let start: bigint;
      let end: bigint;
      if (match[1] === "") {
        const suffix = BigInt(match[2] as string);
        if (suffix === 0n || size === 0) return unsatisfiable();
        start = suffix >= BigInt(size) ? 0n : BigInt(size) - suffix;
        end = BigInt(size - 1);
      } else {
        start = BigInt(match[1] as string);
        if (start >= BigInt(size)) return unsatisfiable();
        if (match[2] === "") {
          end = BigInt(size - 1);
        } else {
          end = BigInt(match[2] as string);
          if (start > end) return unsatisfiable();
          if (end > BigInt(size - 1)) end = BigInt(size - 1);
        }
      }
      const startNum = Number(start);
      const endNum = Number(end);
      const slice = bytes.subarray(startNum, endNum + 1);
      const headers = successHeaders(slice.length);
      headers["content-range"] = `bytes ${startNum}-${endNum}/${size}`;
      return { status: 206, headers, body: new Uint8Array(slice) };
    }
  }

  return { status: 200, headers: successHeaders(size), body: new Uint8Array(bytes) };
}
