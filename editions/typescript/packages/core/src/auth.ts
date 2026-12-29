import {
  createHash,
  createHmac,
  pbkdf2Sync,
  randomBytes,
  timingSafeEqual,
} from "node:crypto";
import { KianError } from "./error.ts";
import type { KianRequest, Middleware } from "./router.ts";

/**
 * Slice 11: authentication core — PBKDF2-HMAC-SHA256 password
 * hashing, HMAC-SHA256 signed tokens, an in-memory session store,
 * Bearer middleware and a role guard. Observable behavior is
 * identical in the Rust edition; no code is shared and there are no
 * external dependencies.
 */

export type AuthSecret = string | Uint8Array;

export interface HashPasswordOptions {
  /** PBKDF2 iterations, 1..2_000_000. Default 600_000. */
  iterations?: number;
  /** Explicit salt, 8..64 bytes. Default 16 random bytes. */
  salt?: Uint8Array;
}

export interface SignTokenOptions {
  subject: string;
  roles?: string[];
  /** Custom string claims; keys match ^[a-z][a-z0-9_]{0,63}$. */
  claims?: Record<string, string>;
  issuer?: string;
  audience?: string;
  /** Lifetime in seconds, 1..31_536_000. Default 3600. */
  expiresInSec?: number;
  /** Issued-at, seconds since epoch. Default system time. */
  nowSec?: number;
  /** Optional not-before, seconds since epoch. */
  notBeforeSec?: number;
}

export interface VerifyTokenOptions {
  /** Verification time, seconds since epoch. Default system time. */
  nowSec?: number;
  /** Expected issuer; mismatch or absence is rejected. */
  issuer?: string;
  /** Expected audience; mismatch or absence is rejected. */
  audience?: string;
  /** Allowed clock skew in seconds, 0..3600. Default 0. */
  clockSkewSec?: number;
}

export interface TokenClaims {
  readonly subject: string;
  readonly roles: string[];
  readonly issuer?: string;
  readonly audience?: string;
  readonly issuedAt: number;
  readonly notBefore?: number;
  readonly expiresAt: number;
  readonly claims: Record<string, string>;
}

export interface SessionStoreOptions {
  /** Sliding lifetime in seconds, 1..31_536_000. Default 86_400. */
  ttlSec?: number;
  /** Absolute lifetime cap in seconds. Default 604_800. */
  absoluteTtlSec?: number;
}

export interface SessionSnapshot {
  readonly id: string;
  readonly subject: string;
  readonly roles: string[];
  readonly createdAt: number;
  readonly expiresAt: number;
  readonly lastSeenAt: number;
}

export interface SessionCreateOptions {
  nowSec?: number;
}

export interface SessionGetOptions {
  nowSec?: number;
  /** Slide expiresAt/lastSeenAt on a live session. Default false. */
  touch?: boolean;
}

export interface AuthMiddlewareOptions {
  secret: AuthSecret;
  issuer?: string;
  audience?: string;
  clockSkewSec?: number;
  /** Fixed verification time (mainly for tests); default system time. */
  nowSec?: number;
}

const DEFAULT_ITERATIONS = 600_000;
const MAX_ITERATIONS = 2_000_000;
const MAX_TTL_SEC = 31_536_000;
const MAX_TOKEN_LENGTH = 8192;
const HEADER_JSON = '{"alg":"HS256","typ":"KIAN"}';
const ROLE_PATTERN = /^[a-z][a-z0-9_-]{0,63}$/;
const CLAIM_PATTERN = /^[a-z][a-z0-9_]{0,63}$/;
const BASE64URL_PATTERN = /^[A-Za-z0-9_-]+$/;
const SESSION_ID_PATTERN = /^ses_[0-9a-f]{64}$/;
const RESERVED_CLAIMS: ReadonlySet<string> = new Set([
  "sub",
  "roles",
  "iss",
  "aud",
  "iat",
  "nbf",
  "exp",
]);

function invalid(key: string, expected: string): KianError {
  return new KianError("auth.invalid", `Invalid auth: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key },
  });
}

function unauthenticated(message: string): KianError {
  return new KianError("auth.unauthenticated", message, { details: {} });
}

function assertOptions(value: unknown): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw invalid("options", "an object");
  }
  return value as Record<string, unknown>;
}

function isIntIn(value: unknown, min: number, max: number): value is number {
  return (
    typeof value === "number" &&
    Number.isInteger(value) &&
    value >= min &&
    value <= max
  );
}

/** True for control chars (U+0000–U+001F, U+007F) or lone surrogates. */
function hasForbiddenChars(value: string): boolean {
  for (let i = 0; i < value.length; i++) {
    const unit = value.charCodeAt(i);
    if (unit <= 0x1f || unit === 0x7f) return true;
    if (unit >= 0xd800 && unit <= 0xdbff) {
      const next = i + 1 < value.length ? value.charCodeAt(i + 1) : 0;
      if (next < 0xdc00 || next > 0xdfff) return true;
      i++;
    } else if (unit >= 0xdc00 && unit <= 0xdfff) {
      return true;
    }
  }
  return false;
}

function codePointLength(value: string): number {
  let count = 0;
  for (const _char of value) count++;
  return count;
}

const TEXT_EXPECTED =
  "a non-empty string of at most 256 characters without control characters";

function validateText(value: unknown, key: string): string {
  if (
    typeof value !== "string" ||
    value === "" ||
    codePointLength(value) > 256 ||
    hasForbiddenChars(value)
  ) {
    throw invalid(key, TEXT_EXPECTED);
  }
  return value;
}

function isValidText(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value !== "" &&
    codePointLength(value) <= 256 &&
    !hasForbiddenChars(value)
  );
}

const ROLES_EXPECTED =
  "unique roles matching ^[a-z][a-z0-9_-]{0,63}$";

function validateRoles(value: unknown): string[] {
  if (!Array.isArray(value)) throw invalid("roles", ROLES_EXPECTED);
  const seen = new Set<string>();
  for (const role of value) {
    if (typeof role !== "string" || !ROLE_PATTERN.test(role) || seen.has(role)) {
      throw invalid("roles", ROLES_EXPECTED);
    }
    seen.add(role);
  }
  return [...value] as string[];
}

function validateSecret(value: unknown): Buffer {
  const expected = "32 to 1024 bytes";
  let bytes: Buffer;
  if (typeof value === "string") {
    // Lone surrogates have no UTF-8 encoding; control chars are fine
    // in a secret, so only reject unencodable strings.
    if (/[\uD800-\uDFFF]/.test(value.replace(/[\uD800-\uDBFF][\uDC00-\uDFFF]/g, ""))) {
      throw invalid("secret", expected);
    }
    bytes = Buffer.from(value, "utf8");
  } else if (value instanceof Uint8Array) {
    bytes = Buffer.from(value);
  } else {
    throw invalid("secret", expected);
  }
  if (bytes.length < 32 || bytes.length > 1024) {
    throw invalid("secret", expected);
  }
  return bytes;
}

function validateNowSec(value: unknown, key: string): number {
  if (!isIntIn(value, 0, Number.MAX_SAFE_INTEGER)) {
    throw invalid(key, "a non-negative integer");
  }
  return value;
}

function resolveNowSec(value: unknown, key: string): number {
  return value === undefined
    ? Math.floor(Date.now() / 1000)
    : validateNowSec(value, key);
}

function validateClockSkew(value: unknown): number {
  if (value === undefined) return 0;
  if (!isIntIn(value, 0, 3600)) {
    throw invalid("clockSkewSec", "an integer between 0 and 3600");
  }
  return value;
}

function validateOptionalText(value: unknown, key: string): string | undefined {
  return value === undefined ? undefined : validateText(value, key);
}

function encodeBase64Url(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("base64url");
}

/** Decode a canonical unpadded base64url segment, or null. */
function decodeBase64Url(segment: string): Buffer | null {
  if (!BASE64URL_PATTERN.test(segment)) return null;
  const bytes = Buffer.from(segment, "base64url");
  if (bytes.toString("base64url") !== segment) return null;
  return bytes;
}

/* ------------------------------------------------------------------ */
/* Password hashing                                                    */
/* ------------------------------------------------------------------ */

function validateIterations(value: unknown): number {
  if (!isIntIn(value, 1, MAX_ITERATIONS)) {
    throw invalid("iterations", `an integer between 1 and ${MAX_ITERATIONS}`);
  }
  return value;
}

function isValidPassword(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value !== "" &&
    !/[\uD800-\uDFFF]/.test(value.replace(/[\uD800-\uDBFF][\uDC00-\uDFFF]/g, "")) &&
    Buffer.byteLength(value, "utf8") <= 1024
  );
}

export function hashPassword(
  password: string,
  options: HashPasswordOptions = {},
): string {
  if (!isValidPassword(password)) {
    throw invalid(
      "password",
      "a non-empty string of at most 1024 UTF-8 bytes",
    );
  }
  const opts = assertOptions(options);
  const iterations =
    opts.iterations === undefined
      ? DEFAULT_ITERATIONS
      : validateIterations(opts.iterations);
  let salt: Buffer;
  if (opts.salt === undefined) {
    salt = randomBytes(16);
  } else if (
    opts.salt instanceof Uint8Array &&
    opts.salt.length >= 8 &&
    opts.salt.length <= 64
  ) {
    salt = Buffer.from(opts.salt);
  } else {
    throw invalid("salt", "8 to 64 bytes");
  }
  const hash = pbkdf2Sync(password, salt, iterations, 32, "sha256");
  return [
    "kian-pbkdf2-sha256",
    "v1",
    String(iterations),
    encodeBase64Url(salt),
    encodeBase64Url(hash),
  ].join("$");
}

interface ParsedPasswordHash {
  iterations: number;
  salt: Buffer;
  hash: Buffer;
}

function parsePasswordHash(encoded: unknown): ParsedPasswordHash | null {
  if (typeof encoded !== "string") return null;
  const parts = encoded.split("$");
  if (parts.length !== 5) return null;
  const [prefix, version, iterationsText, saltText, hashText] = parts as [
    string,
    string,
    string,
    string,
    string,
  ];
  if (prefix !== "kian-pbkdf2-sha256" || version !== "v1") return null;
  if (!/^[0-9]+$/.test(iterationsText)) return null;
  if (iterationsText.length > 1 && iterationsText.startsWith("0")) return null;
  if (iterationsText.length > 7) return null;
  const iterations = Number(iterationsText);
  if (iterations < 1 || iterations > MAX_ITERATIONS) return null;
  const salt = decodeBase64Url(saltText);
  if (salt === null || salt.length < 8 || salt.length > 64) return null;
  const hash = decodeBase64Url(hashText);
  if (hash === null || hash.length !== 32) return null;
  return { iterations, salt, hash };
}

/** Constant-time verification; any malformed input returns false. */
export function verifyPassword(password: string, encoded: string): boolean {
  if (!isValidPassword(password)) return false;
  const parsed = parsePasswordHash(encoded);
  if (parsed === null) return false;
  const derived = pbkdf2Sync(
    password,
    parsed.salt,
    parsed.iterations,
    32,
    "sha256",
  );
  return timingSafeEqual(derived, parsed.hash);
}

export function passwordNeedsRehash(
  encoded: string,
  iterations: number = DEFAULT_ITERATIONS,
): boolean {
  const target = validateIterations(iterations);
  const parsed = parsePasswordHash(encoded);
  return parsed === null || parsed.iterations < target;
}

/* ------------------------------------------------------------------ */
/* Signed tokens                                                       */
/* ------------------------------------------------------------------ */

const CLAIMS_EXPECTED =
  "string claims with keys matching ^[a-z][a-z0-9_]{0,63}$, no reserved or duplicate keys, and values of at most 1024 characters without control characters";

function validateClaims(value: unknown): Array<[string, string]> {
  if (value === undefined) return [];
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw invalid("claims", CLAIMS_EXPECTED);
  }
  const entries: Array<[string, string]> = [];
  for (const [key, claimValue] of Object.entries(value)) {
    if (
      !CLAIM_PATTERN.test(key) ||
      RESERVED_CLAIMS.has(key) ||
      typeof claimValue !== "string" ||
      codePointLength(claimValue) > 1024 ||
      hasForbiddenChars(claimValue)
    ) {
      throw invalid("claims", CLAIMS_EXPECTED);
    }
    entries.push([key, claimValue]);
  }
  entries.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
  return entries;
}

export function signToken(secret: AuthSecret, options: SignTokenOptions): string {
  const secretBytes = validateSecret(secret);
  const opts = assertOptions(options);
  const subject = validateText(opts.subject, "subject");
  const roles = opts.roles === undefined ? [] : validateRoles(opts.roles);
  const claims = validateClaims(opts.claims);
  const issuer = validateOptionalText(opts.issuer, "issuer");
  const audience = validateOptionalText(opts.audience, "audience");
  const expiresInSec =
    opts.expiresInSec === undefined ? 3600 : opts.expiresInSec;
  if (!isIntIn(expiresInSec, 1, MAX_TTL_SEC)) {
    throw invalid("expiresInSec", `an integer between 1 and ${MAX_TTL_SEC}`);
  }
  const nowSec = resolveNowSec(opts.nowSec, "nowSec");
  if (nowSec > Number.MAX_SAFE_INTEGER - expiresInSec) {
    throw invalid("nowSec", "a non-negative integer");
  }
  const notBeforeSec =
    opts.notBeforeSec === undefined
      ? undefined
      : validateNowSec(opts.notBeforeSec, "notBeforeSec");

  const fields: string[] = [
    `"sub":${JSON.stringify(subject)}`,
    `"roles":${JSON.stringify(roles)}`,
  ];
  if (issuer !== undefined) fields.push(`"iss":${JSON.stringify(issuer)}`);
  if (audience !== undefined) fields.push(`"aud":${JSON.stringify(audience)}`);
  fields.push(`"iat":${nowSec}`);
  if (notBeforeSec !== undefined) fields.push(`"nbf":${notBeforeSec}`);
  fields.push(`"exp":${nowSec + expiresInSec}`);
  for (const [key, value] of claims) {
    fields.push(`${JSON.stringify(key)}:${JSON.stringify(value)}`);
  }
  const payloadJson = `{${fields.join(",")}}`;
  const signingInput = `${encodeBase64Url(Buffer.from(HEADER_JSON, "utf8"))}.${encodeBase64Url(Buffer.from(payloadJson, "utf8"))}`;
  const signature = createHmac("sha256", secretBytes)
    .update(signingInput, "ascii")
    .digest();
  const token = `${signingInput}.${encodeBase64Url(signature)}`;
  if (token.length > MAX_TOKEN_LENGTH) {
    throw invalid("token", `at most ${MAX_TOKEN_LENGTH} characters`);
  }
  return token;
}

/** A JSON number kept as its raw token text for exact shape checks. */
class JsonNumber {
  readonly raw: string;
  constructor(raw: string) {
    this.raw = raw;
  }
}

class JsonParseError extends Error {}

/**
 * Strict JSON parser for token payloads: duplicate keys, lone
 * surrogates, unescaped control characters and trailing data are
 * rejected (JSON.parse would accept or hide all of those).
 */
function parseJsonStrict(text: string): unknown {
  let pos = 0;
  const fail = (): never => {
    throw new JsonParseError("invalid JSON");
  };
  const skipWhitespace = (): void => {
    while (
      pos < text.length &&
      (text[pos] === " " || text[pos] === "\t" || text[pos] === "\n" || text[pos] === "\r")
    ) {
      pos++;
    }
  };
  const parseString = (): string => {
    // text[pos] is the opening quote.
    pos++;
    let result = "";
    while (pos < text.length) {
      const char = text[pos] as string;
      if (char === '"') {
        pos++;
        return result;
      }
      if (char === "\\") {
        const escape = text[pos + 1];
        switch (escape) {
          case '"': result += '"'; pos += 2; break;
          case "\\": result += "\\"; pos += 2; break;
          case "/": result += "/"; pos += 2; break;
          case "b": result += "\b"; pos += 2; break;
          case "f": result += "\f"; pos += 2; break;
          case "n": result += "\n"; pos += 2; break;
          case "r": result += "\r"; pos += 2; break;
          case "t": result += "\t"; pos += 2; break;
          case "u": {
            const hex = text.slice(pos + 2, pos + 6);
            if (!/^[0-9a-fA-F]{4}$/.test(hex)) fail();
            const unit = parseInt(hex, 16);
            pos += 6;
            if (unit >= 0xd800 && unit <= 0xdbff) {
              if (text[pos] !== "\\" || text[pos + 1] !== "u") fail();
              const lowHex = text.slice(pos + 2, pos + 6);
              if (!/^[0-9a-fA-F]{4}$/.test(lowHex)) fail();
              const low = parseInt(lowHex, 16);
              if (low < 0xdc00 || low > 0xdfff) fail();
              result += String.fromCharCode(unit, low);
              pos += 6;
            } else if (unit >= 0xdc00 && unit <= 0xdfff) {
              fail();
            } else {
              result += String.fromCharCode(unit);
            }
            break;
          }
          default:
            fail();
        }
        continue;
      }
      if (char.charCodeAt(0) < 0x20) fail();
      // Literal surrogate halves in the decoded text: a well-formed
      // pair is fine, a lone half is not.
      const unit = char.charCodeAt(0);
      if (unit >= 0xd800 && unit <= 0xdbff) {
        const next = pos + 1 < text.length ? text.charCodeAt(pos + 1) : 0;
        if (next < 0xdc00 || next > 0xdfff) fail();
        result += text.slice(pos, pos + 2);
        pos += 2;
        continue;
      }
      if (unit >= 0xdc00 && unit <= 0xdfff) fail();
      result += char;
      pos++;
    }
    return fail();
  };
  const parseNumber = (): JsonNumber => {
    const match = /^-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?/.exec(
      text.slice(pos),
    );
    if (match === null) return fail();
    pos += match[0].length;
    return new JsonNumber(match[0]);
  };
  const parseValue = (depth: number): unknown => {
    if (depth > 64) fail();
    skipWhitespace();
    const char = text[pos];
    if (char === "{") {
      pos++;
      const object = new Map<string, unknown>();
      skipWhitespace();
      if (text[pos] === "}") {
        pos++;
        return object;
      }
      for (;;) {
        skipWhitespace();
        if (text[pos] !== '"') fail();
        const key = parseString();
        if (object.has(key)) fail();
        skipWhitespace();
        if (text[pos] !== ":") fail();
        pos++;
        object.set(key, parseValue(depth + 1));
        skipWhitespace();
        if (text[pos] === ",") {
          pos++;
          continue;
        }
        if (text[pos] === "}") {
          pos++;
          return object;
        }
        fail();
      }
    }
    if (char === "[") {
      pos++;
      const array: unknown[] = [];
      skipWhitespace();
      if (text[pos] === "]") {
        pos++;
        return array;
      }
      for (;;) {
        array.push(parseValue(depth + 1));
        skipWhitespace();
        if (text[pos] === ",") {
          pos++;
          continue;
        }
        if (text[pos] === "]") {
          pos++;
          return array;
        }
        fail();
      }
    }
    if (char === '"') return parseString();
    if (char === "-" || (char !== undefined && char >= "0" && char <= "9")) {
      return parseNumber();
    }
    if (text.startsWith("true", pos)) { pos += 4; return true; }
    if (text.startsWith("false", pos)) { pos += 5; return false; }
    if (text.startsWith("null", pos)) { pos += 4; return null; }
    return fail();
  };
  const value = parseValue(0);
  skipWhitespace();
  if (pos !== text.length) fail();
  return value;
}

function parseTimestamp(value: unknown): number | null {
  if (!(value instanceof JsonNumber)) return null;
  if (!/^(0|[1-9][0-9]*)$/.test(value.raw)) return null;
  if (BigInt(value.raw) > BigInt(Number.MAX_SAFE_INTEGER)) return null;
  return Number(value.raw);
}

function parseTokenPayload(bytes: Buffer): TokenClaims | null {
  let text: string;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
  let parsed: unknown;
  try {
    parsed = parseJsonStrict(text);
  } catch {
    return null;
  }
  if (!(parsed instanceof Map)) return null;
  const subject = parsed.get("sub");
  if (!isValidText(subject)) return null;
  const rawRoles = parsed.get("roles");
  if (!Array.isArray(rawRoles)) return null;
  const roles: string[] = [];
  const seenRoles = new Set<string>();
  for (const role of rawRoles) {
    if (typeof role !== "string" || !ROLE_PATTERN.test(role) || seenRoles.has(role)) {
      return null;
    }
    seenRoles.add(role);
    roles.push(role);
  }
  const issuedAt = parseTimestamp(parsed.get("iat"));
  const expiresAt = parseTimestamp(parsed.get("exp"));
  if (issuedAt === null || expiresAt === null || expiresAt <= issuedAt) {
    return null;
  }
  let issuer: string | undefined;
  if (parsed.has("iss")) {
    const value = parsed.get("iss");
    if (!isValidText(value)) return null;
    issuer = value;
  }
  let audience: string | undefined;
  if (parsed.has("aud")) {
    const value = parsed.get("aud");
    if (!isValidText(value)) return null;
    audience = value;
  }
  let notBefore: number | undefined;
  if (parsed.has("nbf")) {
    const value = parseTimestamp(parsed.get("nbf"));
    if (value === null) return null;
    notBefore = value;
  }
  const claims: Record<string, string> = {};
  const claimKeys: string[] = [];
  for (const [key, value] of parsed) {
    if (RESERVED_CLAIMS.has(key)) continue;
    if (
      !CLAIM_PATTERN.test(key) ||
      typeof value !== "string" ||
      codePointLength(value) > 1024 ||
      hasForbiddenChars(value)
    ) {
      return null;
    }
    claimKeys.push(key);
    claims[key] = value;
  }
  claimKeys.sort();
  const sortedClaims: Record<string, string> = {};
  for (const key of claimKeys) sortedClaims[key] = claims[key] as string;
  const result: TokenClaims = {
    subject,
    roles,
    issuedAt,
    expiresAt,
    claims: sortedClaims,
    ...(issuer !== undefined ? { issuer } : {}),
    ...(audience !== undefined ? { audience } : {}),
    ...(notBefore !== undefined ? { notBefore } : {}),
  };
  return result;
}

export function verifyToken(
  token: string,
  secret: AuthSecret,
  options: VerifyTokenOptions = {},
): TokenClaims {
  const secretBytes = validateSecret(secret);
  const opts = assertOptions(options);
  const nowSec = resolveNowSec(opts.nowSec, "nowSec");
  const expectedIssuer = validateOptionalText(opts.issuer, "issuer");
  const expectedAudience = validateOptionalText(opts.audience, "audience");
  const clockSkewSec = validateClockSkew(opts.clockSkewSec);

  const invalidToken = (): KianError => unauthenticated("Invalid token.");
  if (typeof token !== "string" || token.length === 0 || token.length > MAX_TOKEN_LENGTH) {
    throw invalidToken();
  }
  const segments = token.split(".");
  if (segments.length !== 3) throw invalidToken();
  const [headerSegment, payloadSegment, signatureSegment] = segments as [
    string,
    string,
    string,
  ];
  const headerBytes = decodeBase64Url(headerSegment);
  const payloadBytes = decodeBase64Url(payloadSegment);
  const signatureBytes = decodeBase64Url(signatureSegment);
  if (headerBytes === null || payloadBytes === null || signatureBytes === null) {
    throw invalidToken();
  }
  if (!headerBytes.equals(Buffer.from(HEADER_JSON, "utf8"))) {
    throw invalidToken();
  }
  if (signatureBytes.length !== 32) throw invalidToken();
  const expectedSignature = createHmac("sha256", secretBytes)
    .update(`${headerSegment}.${payloadSegment}`, "ascii")
    .digest();
  if (!timingSafeEqual(signatureBytes, expectedSignature)) {
    throw invalidToken();
  }
  const claims = parseTokenPayload(payloadBytes);
  if (claims === null) throw invalidToken();

  const now = BigInt(nowSec);
  const skew = BigInt(clockSkewSec);
  if (now >= BigInt(claims.expiresAt) + skew) {
    throw new KianError("auth.expired", "Token expired.", { details: {} });
  }
  if (claims.notBefore !== undefined && now + skew < BigInt(claims.notBefore)) {
    throw unauthenticated("Token not yet valid.");
  }
  if (BigInt(claims.issuedAt) > now + skew) {
    throw unauthenticated("Token issued in the future.");
  }
  if (expectedIssuer !== undefined && claims.issuer !== expectedIssuer) {
    throw unauthenticated("Invalid token issuer.");
  }
  if (expectedAudience !== undefined && claims.audience !== expectedAudience) {
    throw unauthenticated("Invalid token audience.");
  }
  return claims;
}

/* ------------------------------------------------------------------ */
/* Sessions                                                            */
/* ------------------------------------------------------------------ */

interface SessionRecord {
  readonly subject: string;
  readonly roles: string[];
  readonly createdAt: number;
  expiresAt: number;
  lastSeenAt: number;
}

export class SessionStore {
  readonly #ttlSec: number;
  readonly #absoluteTtlSec: number;
  /** Keyed by SHA-256 hex of the session id; raw ids are never stored. */
  readonly #sessions = new Map<string, SessionRecord>();

  constructor(options: SessionStoreOptions = {}) {
    const opts = assertOptions(options);
    const ttlSec = opts.ttlSec === undefined ? 86_400 : opts.ttlSec;
    if (!isIntIn(ttlSec, 1, MAX_TTL_SEC)) {
      throw invalid("ttlSec", `an integer between 1 and ${MAX_TTL_SEC}`);
    }
    const absoluteTtlSec =
      opts.absoluteTtlSec === undefined ? 604_800 : opts.absoluteTtlSec;
    if (!isIntIn(absoluteTtlSec, 1, MAX_TTL_SEC)) {
      throw invalid(
        "absoluteTtlSec",
        `an integer between 1 and ${MAX_TTL_SEC}`,
      );
    }
    if (absoluteTtlSec < ttlSec) {
      throw invalid(
        "absoluteTtlSec",
        "at least ttlSec",
      );
    }
    this.#ttlSec = ttlSec;
    this.#absoluteTtlSec = absoluteTtlSec;
  }

  create(
    subject: string,
    roles: string[] = [],
    options: SessionCreateOptions = {},
  ): SessionSnapshot {
    const validSubject = validateText(subject, "subject");
    const validRoles = validateRoles(roles);
    const opts = assertOptions(options);
    const nowSec = resolveNowSec(opts.nowSec, "nowSec");
    let id: string;
    let key: string;
    do {
      id = `ses_${randomBytes(32).toString("hex")}`;
      key = SessionStore.#keyOf(id);
    } while (this.#sessions.has(key));
    const record: SessionRecord = {
      subject: validSubject,
      roles: validRoles,
      createdAt: nowSec,
      expiresAt: nowSec + this.#ttlSec,
      lastSeenAt: nowSec,
    };
    this.#sessions.set(key, record);
    return SessionStore.#snapshot(id, record);
  }

  get(id: string, options: SessionGetOptions = {}): SessionSnapshot | null {
    const opts = assertOptions(options);
    const nowSec = resolveNowSec(opts.nowSec, "nowSec");
    const touch = opts.touch === undefined ? false : opts.touch;
    if (typeof touch !== "boolean") throw invalid("touch", "a boolean");
    if (typeof id !== "string" || !SESSION_ID_PATTERN.test(id)) return null;
    const key = SessionStore.#keyOf(id);
    const record = this.#sessions.get(key);
    if (record === undefined) return null;
    if (this.#isExpired(record, nowSec)) {
      this.#sessions.delete(key);
      return null;
    }
    if (touch) {
      record.lastSeenAt = nowSec;
      record.expiresAt = Math.min(
        nowSec + this.#ttlSec,
        record.createdAt + this.#absoluteTtlSec,
      );
    }
    return SessionStore.#snapshot(id, record);
  }

  /** True when an entry (live or expired) existed and was removed. */
  revoke(id: string): boolean {
    if (typeof id !== "string" || !SESSION_ID_PATTERN.test(id)) return false;
    return this.#sessions.delete(SessionStore.#keyOf(id));
  }

  /** Remove every session of a subject; expired-but-stored ones count. */
  revokeAll(subject: string): number {
    const validSubject = validateText(subject, "subject");
    let removed = 0;
    for (const [key, record] of this.#sessions) {
      if (record.subject === validSubject) {
        this.#sessions.delete(key);
        removed++;
      }
    }
    return removed;
  }

  /** Remove expired sessions; returns how many were removed. */
  prune(nowSec?: number): number {
    const now = resolveNowSec(nowSec, "nowSec");
    let removed = 0;
    for (const [key, record] of this.#sessions) {
      if (this.#isExpired(record, now)) {
        this.#sessions.delete(key);
        removed++;
      }
    }
    return removed;
  }

  /** Prune expired sessions, then return how many remain. */
  count(nowSec?: number): number {
    this.prune(nowSec);
    return this.#sessions.size;
  }

  #isExpired(record: SessionRecord, nowSec: number): boolean {
    return (
      nowSec >= record.expiresAt ||
      nowSec >= record.createdAt + this.#absoluteTtlSec
    );
  }

  static #keyOf(id: string): string {
    return createHash("sha256").update(id, "utf8").digest("hex");
  }

  static #snapshot(id: string, record: SessionRecord): SessionSnapshot {
    return {
      id,
      subject: record.subject,
      roles: [...record.roles],
      createdAt: record.createdAt,
      expiresAt: record.expiresAt,
      lastSeenAt: record.lastSeenAt,
    };
  }
}

/* ------------------------------------------------------------------ */
/* Bearer middleware + role guard                                      */
/* ------------------------------------------------------------------ */

function authenticationRequired(): KianError {
  return new KianError("auth.unauthenticated", "Authentication required.", {
    details: { scheme: "Bearer" },
  });
}

export function authMiddleware(options: AuthMiddlewareOptions): Middleware {
  const opts = assertOptions(options);
  const secret = validateSecret(opts.secret);
  const issuer = validateOptionalText(opts.issuer, "issuer");
  const audience = validateOptionalText(opts.audience, "audience");
  const clockSkewSec = validateClockSkew(opts.clockSkewSec);
  const fixedNowSec =
    opts.nowSec === undefined
      ? undefined
      : validateNowSec(opts.nowSec, "nowSec");
  return async (req, next) => {
    const headerEntry = Object.entries(req.headers ?? {}).find(
      ([name]) => name.toLowerCase() === "authorization",
    );
    const headerValue = headerEntry?.[1];
    const match =
      typeof headerValue === "string"
        ? /^Bearer ([^ ]+)$/i.exec(headerValue)
        : null;
    if (match === null) throw authenticationRequired();
    const claims = verifyToken(match[1] as string, secret, {
      nowSec: fixedNowSec,
      issuer,
      audience,
      clockSkewSec,
    });
    if (req.context === undefined || req.context === null) {
      req.context = Object.create(null) as Record<string, string>;
    }
    req.context["auth.subject"] = claims.subject;
    req.context["auth.roles"] = claims.roles.join(",");
    req.context["auth.expires_at"] = String(claims.expiresAt);
    return next();
  };
}

export function requireRoles(...roles: string[]): Middleware {
  const expected =
    "unique roles matching ^[a-z][a-z0-9_-]{0,63}$";
  if (roles.length === 0) throw invalid("roles", expected);
  let required: string[];
  try {
    required = validateRoles(roles);
  } catch {
    throw invalid("roles", expected);
  }
  return async (req, next) => {
    if (currentSubject(req) === undefined) throw authenticationRequired();
    const present = new Set(currentRoles(req));
    if (!required.some((role) => present.has(role))) {
      throw new KianError("auth.forbidden", "Insufficient role.", {
        details: { required: required.join(",") },
      });
    }
    return next();
  };
}

export function currentSubject(req: KianRequest): string | undefined {
  const subject = req.context?.["auth.subject"];
  return subject === undefined || subject === "" ? undefined : subject;
}

export function currentRoles(req: KianRequest): string[] {
  const roles = req.context?.["auth.roles"];
  if (roles === undefined || roles === "") return [];
  return roles.split(",").filter((role) => role !== "");
}
