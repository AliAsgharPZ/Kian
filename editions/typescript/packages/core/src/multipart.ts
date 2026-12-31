import { KianError } from "./error.ts";

/**
 * Slice 16: multipart/form-data parsing. Observable behavior is
 * identical in the Rust edition; no code is shared. Malformed input
 * fails with `upload.invalid`, limit breaches with `upload.too_large`;
 * both use the invalid-option message shape
 * `Invalid upload: "<key>" must be <expected>.`
 */

export interface MultipartOptions {
  /** Integer 1-1000; default 100. */
  maxParts?: number;
  /** Integer 0-67108864; default 1048576. */
  maxFieldBytes?: number;
  /** Integer 0-268435456; default 10485760. */
  maxFileBytes?: number;
  /** Integer 0-536870912; default 33554432. */
  maxTotalBytes?: number;
}

export interface MultipartField {
  name: string;
  value: string;
}

export interface MultipartFile {
  name: string;
  filename: string;
  contentType: string;
  size: number;
  data: Uint8Array;
}

export interface MultipartResult {
  fields: MultipartField[];
  files: MultipartFile[];
}

const CONTENT_TYPE_EXPECTED =
  "multipart/form-data with exactly one boundary parameter (1-70 boundary characters)";
const BODY_EXPECTED = "a multipart body with a final boundary delimiter";
const HEADERS_EXPECTED =
  'part header lines "Name: value" (block at most 16384 bytes, no duplicates)';
const DISPOSITION_EXPECTED =
  "a Content-Disposition: form-data header with a name parameter (max 256 characters, no control characters)";

const TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
const BOUNDARY_CHARS = /^[A-Za-z0-9'()+_,\-.\/:=? ]+$/;
const MAX_HEADER_BLOCK_BYTES = 16384;

function invalid(key: string, expected: string): KianError {
  return new KianError("upload.invalid", `Invalid upload: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key },
  });
}

function tooLarge(key: string, expected: string): KianError {
  return new KianError(
    "upload.too_large",
    `Invalid upload: "${key}" must be ${expected}.`,
    { remediation: `Set "${key}" to ${expected}.`, details: { key } },
  );
}

interface Limits {
  maxParts: number;
  maxFieldBytes: number;
  maxFileBytes: number;
  maxTotalBytes: number;
}

function parseLimits(options: MultipartOptions): Limits {
  if (typeof options !== "object" || options === null || Array.isArray(options)) {
    throw invalid("options", "an object");
  }
  const parse = (
    value: number | undefined,
    key: keyof Limits,
    fallback: number,
    min: number,
    max: number,
  ): number => {
    const limit = value ?? fallback;
    if (
      typeof limit !== "number" ||
      !Number.isInteger(limit) ||
      limit < min ||
      limit > max
    ) {
      throw invalid(key, `an integer between ${min} and ${max}`);
    }
    return limit;
  };
  return {
    maxParts: parse(options.maxParts, "maxParts", 100, 1, 1000),
    maxFieldBytes: parse(options.maxFieldBytes, "maxFieldBytes", 1048576, 0, 67108864),
    maxFileBytes: parse(options.maxFileBytes, "maxFileBytes", 10485760, 0, 268435456),
    maxTotalBytes: parse(options.maxTotalBytes, "maxTotalBytes", 33554432, 0, 536870912),
  };
}

interface Parameter {
  name: string;
  value: string;
}

/**
 * Parse `main; name=value; name="quoted"` parameter lists. Values are
 * tokens (or, when `looseValue` names a parameter, any text up to the
 * next `;` — the boundary charset includes non-token characters) or
 * quoted-strings with backslash escapes. `fail` builds the error.
 */
function parseParameters(
  text: string,
  fail: () => KianError,
  looseValue?: string,
): { main: string; parameters: Parameter[] } {
  const firstSemicolon = text.indexOf(";");
  const main = (firstSemicolon === -1 ? text : text.slice(0, firstSemicolon)).trim();
  const parameters: Parameter[] = [];
  let pos = firstSemicolon === -1 ? text.length : firstSemicolon + 1;
  while (pos < text.length) {
    while (pos < text.length && (text[pos] === " " || text[pos] === "\t")) pos++;
    if (pos >= text.length) break;
    const equals = text.indexOf("=", pos);
    const semicolon = text.indexOf(";", pos);
    if (equals === -1 || (semicolon !== -1 && semicolon < equals)) throw fail();
    const name = text.slice(pos, equals).trim().toLowerCase();
    if (!TOKEN.test(name) && name !== "filename*") throw fail();
    pos = equals + 1;
    while (pos < text.length && (text[pos] === " " || text[pos] === "\t")) pos++;
    let value: string;
    if (text[pos] === '"') {
      pos++;
      let unescaped = "";
      let closed = false;
      while (pos < text.length) {
        const char = text[pos] as string;
        if (char === "\\" && pos + 1 < text.length) {
          unescaped += text[pos + 1];
          pos += 2;
        } else if (char === '"') {
          closed = true;
          pos++;
          break;
        } else {
          unescaped += char;
          pos++;
        }
      }
      if (!closed) throw fail();
      value = unescaped;
      while (pos < text.length && (text[pos] === " " || text[pos] === "\t")) pos++;
      if (pos < text.length && text[pos] !== ";") throw fail();
    } else {
      const end = text.indexOf(";", pos);
      const raw = text.slice(pos, end === -1 ? text.length : end).trim();
      if (raw === "") throw fail();
      if (name !== looseValue && !TOKEN.test(raw)) throw fail();
      value = raw;
      pos = end === -1 ? text.length : end;
    }
    parameters.push({ name, value });
    if (pos < text.length) pos++; // consume ";"
  }
  return { main, parameters };
}

function parseBoundary(contentType: string): string {
  if (typeof contentType !== "string") {
    throw invalid("contentType", CONTENT_TYPE_EXPECTED);
  }
  const fail = (): KianError => invalid("contentType", CONTENT_TYPE_EXPECTED);
  const { main, parameters } = parseParameters(contentType, fail, "boundary");
  if (main.toLowerCase() !== "multipart/form-data") throw fail();
  const boundaries = parameters.filter((p) => p.name === "boundary");
  if (boundaries.length !== 1) throw fail();
  const boundary = (boundaries[0] as Parameter).value;
  if (
    boundary.length < 1 ||
    boundary.length > 70 ||
    !BOUNDARY_CHARS.test(boundary) ||
    boundary.endsWith(" ")
  ) {
    throw fail();
  }
  return boundary;
}

interface Delimiter {
  /** Index of the `--` starting the delimiter line. */
  start: number;
  /** Index just past the terminating CRLF (or body end when final). */
  after: number;
  final: boolean;
}

/**
 * Find the next delimiter line at or after `from`. A delimiter line
 * starts at the body start, at `from` (which always follows a CRLF or
 * the body start), or right after a CRLF; boundary-like bytes anywhere
 * else are content. Returns undefined when no delimiter line remains.
 */
function findDelimiter(
  body: Uint8Array,
  marker: Uint8Array,
  from: number,
): Delimiter | undefined {
  // Candidate line starts in ascending order: `from` itself, then the
  // index after each CRLF.
  let start = from;
  for (;;) {
    if (start + marker.length <= body.length) {
      let matches = true;
      for (let i = 0; i < marker.length; i++) {
        if (body[start + i] !== marker[i]) {
          matches = false;
          break;
        }
      }
      if (matches) {
        let pos = start + marker.length;
        let final = false;
        if (body[pos] === 0x2d && body[pos + 1] === 0x2d) {
          final = true;
          pos += 2;
        }
        while (body[pos] === 0x20 || body[pos] === 0x09) pos++;
        if (pos >= body.length) {
          if (final) return { start, after: body.length, final };
        } else if (body[pos] === 0x0d && body[pos + 1] === 0x0a) {
          return { start, after: pos + 2, final };
        }
      }
    }
    let advanced = false;
    for (let i = start; i + 1 < body.length; i++) {
      if (body[i] === 0x0d && body[i + 1] === 0x0a) {
        start = i + 2;
        advanced = true;
        break;
      }
    }
    if (!advanced) return undefined;
  }
}

function hasControlChar(text: string): boolean {
  for (const char of text) {
    const cp = char.codePointAt(0) as number;
    if (cp <= 0x1f || cp === 0x7f) return true;
  }
  return false;
}

interface PartHead {
  name: string;
  filename: string | undefined;
  contentType: string | undefined;
}

/** Decode a part header block: strict UTF-8, as in the Rust edition. */
function decodeHeaderBlock(bytes: Uint8Array): string {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    throw invalid("headers", HEADERS_EXPECTED);
  }
}

/** Parse one part's header block (lines without the final empty line). */
function parsePartHead(lines: string[]): PartHead {
  const headers = new Map<string, string>();
  for (const line of lines) {
    // No control characters in a header line except tab (both editions).
    for (const char of line) {
      const cp = char.codePointAt(0) as number;
      if ((cp <= 0x1f && cp !== 0x09) || cp === 0x7f) {
        throw invalid("headers", HEADERS_EXPECTED);
      }
    }
    const colon = line.indexOf(":");
    if (colon <= 0) throw invalid("headers", HEADERS_EXPECTED);
    const name = line.slice(0, colon).toLowerCase();
    if (!TOKEN.test(name) || headers.has(name)) {
      throw invalid("headers", HEADERS_EXPECTED);
    }
    headers.set(name, line.slice(colon + 1).replace(/^[ \t]+|[ \t]+$/g, ""));
  }

  const disposition = headers.get("content-disposition");
  if (disposition === undefined) throw invalid("headers", DISPOSITION_EXPECTED);
  const fail = (): KianError => invalid("headers", DISPOSITION_EXPECTED);
  const { main, parameters } = parseParameters(disposition, fail);
  if (main.toLowerCase() !== "form-data") throw fail();
  const seen = new Set<string>();
  for (const parameter of parameters) {
    if (seen.has(parameter.name)) throw fail();
    seen.add(parameter.name);
  }
  const name = parameters.find((p) => p.name === "name")?.value;
  if (
    name === undefined ||
    name === "" ||
    [...name].length > 256 ||
    hasControlChar(name)
  ) {
    throw fail();
  }
  const filename = parameters.find((p) => p.name === "filename")?.value;
  if (filename === undefined && seen.has("filename*")) throw fail();

  let contentType: string | undefined;
  const rawContentType = headers.get("content-type");
  if (rawContentType !== undefined) {
    const mediaType = (rawContentType.split(";")[0] as string)
      .trim()
      .toLowerCase();
    const slash = mediaType.indexOf("/");
    const type = slash === -1 ? "" : mediaType.slice(0, slash);
    const subtype = slash === -1 ? "" : mediaType.slice(slash + 1);
    if (!TOKEN.test(type) || !TOKEN.test(subtype)) {
      throw invalid("headers", "a valid token/token Content-Type");
    }
    contentType = mediaType;
  }

  const encoding = headers.get("content-transfer-encoding");
  if (
    encoding !== undefined &&
    !["binary", "7bit", "8bit"].includes(encoding.toLowerCase())
  ) {
    throw invalid(
      "headers",
      "binary, 7bit or 8bit Content-Transfer-Encoding",
    );
  }

  return { name, filename, contentType };
}

export function parseMultipart(
  body: Uint8Array,
  contentType: string,
  options: MultipartOptions = {},
): MultipartResult {
  const limits = parseLimits(options);
  const boundary = parseBoundary(contentType);
  if (!(body instanceof Uint8Array)) throw invalid("body", BODY_EXPECTED);
  if (body.length > limits.maxTotalBytes) {
    throw tooLarge("maxTotalBytes", `at most ${limits.maxTotalBytes} bytes`);
  }
  const marker = new TextEncoder().encode(`--${boundary}`);

  const fields: MultipartField[] = [];
  const files: MultipartFile[] = [];
  let delimiter = findDelimiter(body, marker, 0);
  if (delimiter === undefined) throw invalid("body", BODY_EXPECTED);

  let partCount = 0;
  while (!delimiter.final) {
    partCount++;
    if (partCount > limits.maxParts) {
      throw tooLarge("maxParts", `at most ${limits.maxParts} parts`);
    }
    const partStart = delimiter.after;
    const next = findDelimiter(body, marker, partStart);
    if (next === undefined) throw invalid("body", BODY_EXPECTED);
    // Content ends at the CRLF preceding the next delimiter line; a
    // delimiter immediately at the part start means an empty part.
    const partEnd = next.start > partStart ? next.start - 2 : partStart;
    const region = body.subarray(partStart, Math.max(partStart, partEnd));

    // Header block: CRLF lines ended by an empty line.
    let headerEnd = -1;
    for (let i = 0; i + 3 < region.length; i++) {
      if (
        region[i] === 0x0d &&
        region[i + 1] === 0x0a &&
        region[i + 2] === 0x0d &&
        region[i + 3] === 0x0a
      ) {
        headerEnd = i;
        break;
      }
    }
    let headerLines: string[];
    let content: Uint8Array;
    if (headerEnd === -1) {
      // No empty line inside the region. Accept only the empty-content
      // form where the blank line's CRLF doubles as the delimiter CRLF
      // (region is header lines plus a trailing CRLF, or empty);
      // anything else has no header/content separator.
      const endsWithCrlf =
        region.length >= 2 &&
        region[region.length - 2] === 0x0d &&
        region[region.length - 1] === 0x0a;
      if (region.length !== 0 && !endsWithCrlf) {
        throw invalid("headers", HEADERS_EXPECTED);
      }
      if (region.length > MAX_HEADER_BLOCK_BYTES) {
        throw invalid("headers", HEADERS_EXPECTED);
      }
      const headerText = decodeHeaderBlock(
        endsWithCrlf ? region.subarray(0, region.length - 2) : region,
      );
      headerLines = headerText === "" ? [] : headerText.split("\r\n");
      content = region.subarray(region.length);
    } else {
      const blockBytes = headerEnd + 4;
      if (blockBytes > MAX_HEADER_BLOCK_BYTES) {
        throw invalid("headers", HEADERS_EXPECTED);
      }
      const headerText = decodeHeaderBlock(region.subarray(0, headerEnd));
      headerLines = headerText === "" ? [] : headerText.split("\r\n");
      content = region.subarray(blockBytes);
    }

    const head = parsePartHead(headerLines);
    if (head.filename === undefined) {
      if (content.length > limits.maxFieldBytes) {
        throw tooLarge("maxFieldBytes", `at most ${limits.maxFieldBytes} bytes`);
      }
      let value: string;
      try {
        value = new TextDecoder("utf-8", { fatal: true }).decode(content);
      } catch {
        throw invalid("body", "valid UTF-8 in field parts");
      }
      fields.push({ name: head.name, value });
    } else {
      if (content.length > limits.maxFileBytes) {
        throw tooLarge("maxFileBytes", `at most ${limits.maxFileBytes} bytes`);
      }
      files.push({
        name: head.name,
        filename: head.filename,
        contentType: head.contentType ?? "application/octet-stream",
        size: content.length,
        data: content.slice(),
      });
    }
    delimiter = next;
  }

  return { fields, files };
}

/**
 * Reduce a client-supplied filename to a safe base name: strip any
 * directory part and control characters, trim spaces/dots, collapse
 * space runs, cap at 255 characters; empty becomes `"file"`.
 */
export function safeFilename(name: string): string {
  if (typeof name !== "string") return "file";
  const base = name.slice(Math.max(name.lastIndexOf("/"), name.lastIndexOf("\\")) + 1);
  let cleaned = "";
  for (const char of base) {
    const cp = char.codePointAt(0) as number;
    if (cp > 0x1f && cp !== 0x7f) cleaned += char;
  }
  cleaned = cleaned.replace(/^[ .]+|[ .]+$/g, "").replace(/ +/g, " ");
  const chars = [...cleaned];
  if (chars.length > 255) {
    cleaned = chars.slice(0, 255).join("").replace(/[ .]+$/g, "");
  }
  return cleaned === "" ? "file" : cleaned;
}
