import assert from "node:assert/strict";
import test from "node:test";
import {
  KianError,
  parseMultipart,
  safeFilename,
} from "../src/index.ts";

function errOf(fn: () => unknown): KianError {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError, `expected KianError, got ${String(err)}`);
    return err;
  }
  assert.fail("expected throw");
}

const enc = new TextEncoder();
const CT = "multipart/form-data; boundary=abc123";

function bodyOf(text: string): Uint8Array {
  return enc.encode(text);
}

test("multipart: fields and files exact, order preserved per kind", () => {
  const body = bodyOf(
    "--abc123\r\n" +
      'Content-Disposition: form-data; name="title"\r\n' +
      "\r\n" +
      "hello world\r\n" +
      "--abc123\r\n" +
      'Content-Disposition: form-data; name="upload"; filename="a.txt"\r\n' +
      "Content-Type: Text/Plain; charset=utf-8\r\n" +
      "\r\n" +
      "file-bytes\r\n" +
      "--abc123\r\n" +
      'Content-Disposition: form-data; name="empty"\r\n' +
      "\r\n" +
      "\r\n" +
      "--abc123\r\n" +
      'Content-Disposition: form-data; name="raw"; filename=""\r\n' +
      "\r\n" +
      "\x00\x01\x02\r\n" +
      "--abc123--\r\n",
  );
  const result = parseMultipart(body, CT);
  assert.deepEqual(result.fields, [
    { name: "title", value: "hello world" },
    { name: "empty", value: "" },
  ]);
  assert.equal(result.files.length, 2);
  assert.deepEqual(result.files[0], {
    name: "upload",
    filename: "a.txt",
    contentType: "text/plain",
    size: 10,
    data: enc.encode("file-bytes"),
  });
  assert.deepEqual(result.files[1], {
    name: "raw",
    filename: "",
    contentType: "application/octet-stream",
    size: 3,
    data: new Uint8Array([0, 1, 2]),
  });
});

test("multipart: preamble/epilogue ignored, padding, zero parts valid", () => {
  const withJunk = bodyOf(
    "preamble junk\r\nmore junk\r\n" +
      "--abc123 \t\r\n" +
      'Content-Disposition: form-data; name="x"\r\n\r\n' +
      "v\r\n" +
      "--abc123-- \t\r\n" +
      "epilogue --abc123\r\nignored",
  );
  assert.deepEqual(parseMultipart(withJunk, CT).fields, [
    { name: "x", value: "v" },
  ]);
  assert.deepEqual(parseMultipart(bodyOf("--abc123--"), CT), {
    fields: [],
    files: [],
  });
  assert.deepEqual(parseMultipart(bodyOf("--abc123--\r\nepilogue"), CT), {
    fields: [],
    files: [],
  });
});

test("multipart: boundary-like bytes inside content are content", () => {
  const value =
    "line1\r\n--abc123X\r\n--abc123 junk\r\nmid--abc123\r\n--abc12\r\nend";
  const body = bodyOf(
    "--abc123\r\n" +
      'Content-Disposition: form-data; name="x"\r\n\r\n' +
      value +
      "\r\n--abc123--\r\n",
  );
  assert.deepEqual(parseMultipart(body, CT).fields, [{ name: "x", value }]);
});

test("multipart: quoted boundary, case-insensitive media type and params", () => {
  const body = bodyOf(
    "--a b=c\r\n" +
      'content-disposition: FORM-DATA; NAME="x"\r\n\r\n' +
      "v\r\n--a b=c--",
  );
  const result = parseMultipart(
    body,
    'Multipart/Form-Data; charset=utf-8; BOUNDARY="a b=c"',
  );
  assert.deepEqual(result.fields, [{ name: "x", value: "v" }]);
  // Escaped quote inside a quoted filename.
  const escaped = bodyOf(
    "--abc123\r\n" +
      'Content-Disposition: form-data; name="f"; filename="a\\"b.txt"\r\n\r\n' +
      "x\r\n--abc123--",
  );
  assert.equal(parseMultipart(escaped, CT).files[0]?.filename, 'a"b.txt');
});

test("multipart: field UTF-8 value, token name, unknown headers/params ignored", () => {
  const body = bodyOf(
    "--abc123\r\n" +
      "Content-Disposition: form-data; name=plain; size=3\r\n" +
      "X-Custom: whatever\r\n" +
      "Content-Transfer-Encoding: 8BIT\r\n" +
      "\r\n" +
      "héllo\r\n--abc123--",
  );
  assert.deepEqual(parseMultipart(body, CT).fields, [
    { name: "plain", value: "héllo" },
  ]);
});

test("multipart limits: each limit is upload.too_large with its key", () => {
  const twoFields = bodyOf(
    "--abc123\r\n" +
      'Content-Disposition: form-data; name="a"\r\n\r\n1\r\n' +
      "--abc123\r\n" +
      'Content-Disposition: form-data; name="b"\r\n\r\n2\r\n' +
      "--abc123--",
  );
  const cases: [() => unknown, string][] = [
    [() => parseMultipart(twoFields, CT, { maxParts: 1 }), "maxParts"],
    [
      () =>
        parseMultipart(
          bodyOf(
            '--abc123\r\nContent-Disposition: form-data; name="a"\r\n\r\n12345\r\n--abc123--',
          ),
          CT,
          { maxFieldBytes: 4 },
        ),
      "maxFieldBytes",
    ],
    [
      () =>
        parseMultipart(
          bodyOf(
            '--abc123\r\nContent-Disposition: form-data; name="f"; filename="a"\r\n\r\n12345\r\n--abc123--',
          ),
          CT,
          { maxFileBytes: 4 },
        ),
      "maxFileBytes",
    ],
    [
      () => parseMultipart(twoFields, CT, { maxTotalBytes: 10 }),
      "maxTotalBytes",
    ],
  ];
  for (const [fn, key] of cases) {
    const err = errOf(fn);
    assert.equal(err.code, "upload.too_large");
    assert.deepEqual(err.details, { key });
    assert.ok(err.message.startsWith(`Invalid upload: "${key}" must be at most `));
  }
  // Exactly at the limit is allowed.
  assert.equal(parseMultipart(twoFields, CT, { maxParts: 2 }).fields.length, 2);
});

test("multipart invalid options: upload.invalid with option key", () => {
  const cases: [() => unknown, string][] = [
    [() => parseMultipart(bodyOf(""), CT, { maxParts: 0 }), "maxParts"],
    [() => parseMultipart(bodyOf(""), CT, { maxParts: 1001 }), "maxParts"],
    [() => parseMultipart(bodyOf(""), CT, { maxFieldBytes: -1 }), "maxFieldBytes"],
    [
      () => parseMultipart(bodyOf(""), CT, { maxFileBytes: 268435457 }),
      "maxFileBytes",
    ],
    [
      () => parseMultipart(bodyOf(""), CT, { maxTotalBytes: 1.5 }),
      "maxTotalBytes",
    ],
  ];
  for (const [fn, key] of cases) {
    const err = errOf(fn);
    assert.equal(err.code, "upload.invalid");
    assert.deepEqual(err.details, { key });
  }
});

test("multipart malformed: contentType defects", () => {
  const body = bodyOf("--abc123--");
  const badContentTypes = [
    "text/plain; boundary=abc123",
    "multipart/form-data",
    "multipart/form-data; boundary=",
    "multipart/form-data; boundary=abc; boundary=def",
    'multipart/form-data; boundary="abc "',
    `multipart/form-data; boundary=${"a".repeat(71)}`,
    "multipart/form-data; boundary=ab*c",
    'multipart/form-data; boundary="unterminated',
  ];
  for (const contentType of badContentTypes) {
    const err = errOf(() => parseMultipart(body, contentType));
    assert.equal(err.code, "upload.invalid", contentType);
    assert.deepEqual(err.details, { key: "contentType" }, contentType);
  }
});

test("multipart malformed: body defects", () => {
  const cases: [Uint8Array, string][] = [
    [bodyOf("no boundary here"), "body"],
    // No final delimiter.
    [
      bodyOf(
        '--abc123\r\nContent-Disposition: form-data; name="a"\r\n\r\n1\r\n',
      ),
      "body",
    ],
    // Non-final delimiter at end of body is not a delimiter line.
    [bodyOf("--abc123"), "body"],
    // Field content not valid UTF-8.
    [
      new Uint8Array([
        ...enc.encode(
          '--abc123\r\nContent-Disposition: form-data; name="a"\r\n\r\n',
        ),
        0xff,
        0xfe,
        ...enc.encode("\r\n--abc123--"),
      ]),
      "body",
    ],
  ];
  for (const [body, key] of cases) {
    const err = errOf(() => parseMultipart(body, CT));
    assert.equal(err.code, "upload.invalid");
    assert.deepEqual(err.details, { key });
  }
});

test("multipart malformed: header defects", () => {
  const wrap = (headers: string): Uint8Array =>
    bodyOf(`--abc123\r\n${headers}\r\n\r\nv\r\n--abc123--`);
  const cases: Uint8Array[] = [
    wrap("NotAHeader"),
    wrap(": value"),
    wrap('Content-Disposition: form-data; name="a"\r\nContent-Disposition: form-data; name="b"'),
    wrap('Content-Type: text/plain'),
    wrap('Content-Disposition: attachment; name="a"'),
    wrap("Content-Disposition: form-data"),
    wrap('Content-Disposition: form-data; name=""'),
    wrap(`Content-Disposition: form-data; name="${"n".repeat(257)}"`),
    wrap('Content-Disposition: form-data; name="a"; name="b"'),
    wrap("Content-Disposition: form-data; name=\"a\"; filename*=UTF-8''a.txt"),
    wrap('Content-Disposition: form-data; name="a"\r\nContent-Type: not-a-media-type'),
    wrap(
      'Content-Disposition: form-data; name="a"\r\nContent-Transfer-Encoding: base64',
    ),
    // Header block over 16384 bytes.
    wrap(
      `Content-Disposition: form-data; name="a"\r\nX-Pad: ${"p".repeat(16400)}`,
    ),
  ];
  for (const body of cases) {
    const err = errOf(() => parseMultipart(body, CT));
    assert.equal(err.code, "upload.invalid");
    assert.deepEqual(err.details, { key: "headers" });
  }
  // filename* alongside filename is ignored, not an error.
  const both = wrap(
    "Content-Disposition: form-data; name=\"a\"; filename=\"a.txt\"; filename*=UTF-8''a.txt",
  );
  assert.equal(parseMultipart(both, CT).files[0]?.filename, "a.txt");
});

test("safeFilename vectors", () => {
  const cases: [string, string][] = [
    ["report.pdf", "report.pdf"],
    ["../../etc/passwd", "passwd"],
    ["a/b\\c.txt", "c.txt"],
    ["C:\\Users\\x\\file.txt", "file.txt"],
    ["...", "file"],
    ["", "file"],
    ["/", "file"],
    ["  my  file .txt ", "my file .txt"],
    [".hidden", "hidden"],
    ["name.", "name"],
    ["a\u0001b.txt", "ab.txt"],
    ["a".repeat(300), "a".repeat(255)],
    [`${"a".repeat(254)}...`, "a".repeat(254)],
    [`${"a".repeat(253)}  b`, `${"a".repeat(253)} b`],
  ];
  for (const [input, expected] of cases) {
    assert.equal(safeFilename(input), expected, JSON.stringify(input));
  }
});

test("exact invalid/too-large messages mirror the Rust edition", () => {
  const contentType = errOf(() =>
    parseMultipart(bodyOf("--abc123--"), "text/plain; boundary=abc123"),
  );
  assert.equal(
    contentType.message,
    'Invalid upload: "contentType" must be multipart/form-data with exactly one boundary parameter (1-70 boundary characters).',
  );
  assert.equal(
    contentType.remediation,
    'Set "contentType" to multipart/form-data with exactly one boundary parameter (1-70 boundary characters).',
  );
  assert.deepEqual(contentType.details, { key: "contentType" });

  const wrap = (headers: string): Uint8Array =>
    bodyOf(`--abc123\r\n${headers}\r\n\r\nv\r\n--abc123--`);
  const headers = errOf(() => parseMultipart(wrap("NotAHeader"), CT));
  assert.equal(
    headers.message,
    'Invalid upload: "headers" must be part header lines "Name: value" (block at most 16384 bytes, no duplicates).',
  );
  assert.equal(
    headers.remediation,
    'Set "headers" to part header lines "Name: value" (block at most 16384 bytes, no duplicates).',
  );
  assert.deepEqual(headers.details, { key: "headers" });
  assert.equal(
    errOf(() => parseMultipart(wrap("Content-Type: text/plain"), CT)).message,
    'Invalid upload: "headers" must be a Content-Disposition: form-data header with a name parameter (max 256 characters, no control characters).',
  );
  assert.equal(
    errOf(() =>
      parseMultipart(
        wrap(
          'Content-Disposition: form-data; name="a"\r\nContent-Type: not-a-media-type',
        ),
        CT,
      ),
    ).message,
    'Invalid upload: "headers" must be a valid token/token Content-Type.',
  );
  assert.equal(
    errOf(() =>
      parseMultipart(
        wrap(
          'Content-Disposition: form-data; name="a"\r\nContent-Transfer-Encoding: base64',
        ),
        CT,
      ),
    ).message,
    'Invalid upload: "headers" must be binary, 7bit or 8bit Content-Transfer-Encoding.',
  );
  assert.equal(
    errOf(() => parseMultipart(bodyOf("no boundary here"), CT)).message,
    'Invalid upload: "body" must be a multipart body with a final boundary delimiter.',
  );

  const tooLarge = errOf(() =>
    parseMultipart(
      bodyOf(
        '--abc123\r\nContent-Disposition: form-data; name="f"; filename="a"\r\n\r\n12345\r\n--abc123--',
      ),
      CT,
      { maxFileBytes: 4 },
    ),
  );
  assert.equal(tooLarge.code, "upload.too_large");
  assert.equal(
    tooLarge.message,
    'Invalid upload: "maxFileBytes" must be at most 4 bytes.',
  );
  assert.equal(tooLarge.remediation, 'Set "maxFileBytes" to at most 4 bytes.');
  assert.deepEqual(tooLarge.details, { key: "maxFileBytes" });
});

test("multipart parity: size before UTF-8, strict header block, parameter tokens", () => {
  // Field over the size limit AND not valid UTF-8: too_large wins.
  const oversizedBadUtf8 = new Uint8Array([
    ...enc.encode('--abc123\r\nContent-Disposition: form-data; name="a"\r\n\r\n'),
    0xff, 0xfe, 0xff, 0xfe, 0xff,
    ...enc.encode("\r\n--abc123--"),
  ]);
  const err = errOf(() =>
    parseMultipart(oversizedBadUtf8, CT, { maxFieldBytes: 4 }),
  );
  assert.equal(err.code, "upload.too_large");
  assert.deepEqual(err.details, { key: "maxFieldBytes" });
  // Within the limit, invalid UTF-8 is the body defect.
  const badUtf8 = errOf(() => parseMultipart(oversizedBadUtf8, CT));
  assert.equal(badUtf8.code, "upload.invalid");
  assert.equal(
    badUtf8.message,
    'Invalid upload: "body" must be valid UTF-8 in field parts.',
  );

  // Header block must be valid UTF-8 (no lossy replacement).
  const badHeaderUtf8 = new Uint8Array([
    ...enc.encode(
      '--abc123\r\nContent-Disposition: form-data; name="a"\r\nX-Custom: ',
    ),
    0xff,
    ...enc.encode("\r\n\r\nv\r\n--abc123--"),
  ]);
  const headerErr = errOf(() => parseMultipart(badHeaderUtf8, CT));
  assert.equal(headerErr.code, "upload.invalid");
  assert.deepEqual(headerErr.details, { key: "headers" });
  // Control characters in a header line (except tab) are rejected.
  const control = errOf(() =>
    parseMultipart(
      bodyOf(
        '--abc123\r\nContent-Disposition: form-data; name="a"\r\nX-Custom: a\u0001b\r\n\r\nv\r\n--abc123--',
      ),
      CT,
    ),
  );
  assert.deepEqual(control.details, { key: "headers" });
  // Tab in a header value is fine.
  assert.deepEqual(
    parseMultipart(
      bodyOf(
        '--abc123\r\nContent-Disposition: form-data; name="a"\r\nX-Custom: a\tb\r\n\r\nv\r\n--abc123--',
      ),
      CT,
    ).fields,
    [{ name: "a", value: "v" }],
  );

  // Unquoted boundary is loose (spaces and '=' allowed, trimmed);
  // a trailing ';' ends the parameter list.
  const loose = bodyOf(
    '--a b=c\r\nContent-Disposition: form-data; name="x"\r\n\r\nv\r\n--a b=c--',
  );
  assert.deepEqual(
    parseMultipart(loose, "multipart/form-data; boundary= a b=c ;").fields,
    [{ name: "x", value: "v" }],
  );
  // Every other unquoted parameter value must be an RFC token.
  const badUnknown = errOf(() =>
    parseMultipart(
      bodyOf("--abc123--"),
      "multipart/form-data; boundary=abc123; charset=utf/8",
    ),
  );
  assert.deepEqual(badUnknown.details, { key: "contentType" });
  const badDispositionParam = errOf(() =>
    parseMultipart(
      bodyOf(
        '--abc123\r\nContent-Disposition: form-data; name="a"; size=1/2\r\n\r\nv\r\n--abc123--',
      ),
      CT,
    ),
  );
  assert.deepEqual(badDispositionParam.details, { key: "headers" });
});
