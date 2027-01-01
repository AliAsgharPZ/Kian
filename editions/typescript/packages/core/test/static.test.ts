import assert from "node:assert/strict";
import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  contentTypeFor,
  errorStatus,
  KianError,
  serveStatic,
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

const MTIME = new Date(Date.UTC(2015, 9, 21, 7, 28, 0));
const LAST_MODIFIED = "Wed, 21 Oct 2015 07:28:00 GMT";
// FNV-1a 64 of "hello\n" (6 bytes).
const HELLO_ETAG = '"a9bc80cca21f28b3-6"';

interface Fixture {
  root: string;
  outside: string;
  cleanup: () => void;
}

function fixture(): Fixture {
  const base = mkdtempSync(join(tmpdir(), "kian-static-"));
  const root = join(base, "root");
  const outside = join(base, "outside");
  mkdirSync(join(root, "sub"), { recursive: true });
  mkdirSync(outside, { recursive: true });
  writeFileSync(join(root, "hello.txt"), "hello\n");
  writeFileSync(join(root, "index.html"), "<h1>home</h1>\n");
  writeFileSync(join(root, "sub", "index.html"), "<h1>sub</h1>\n");
  writeFileSync(join(root, "empty.bin"), "");
  writeFileSync(join(outside, "secret.txt"), "secret\n");
  utimesSync(join(root, "hello.txt"), MTIME, MTIME);
  return {
    root,
    outside,
    cleanup: () => rmSync(base, { recursive: true, force: true }),
  };
}

test("static contentTypeFor: table sample, case, unknown", () => {
  const cases: [string, string][] = [
    ["index.html", "text/html; charset=utf-8"],
    ["style.CSS", "text/css; charset=utf-8"],
    ["app.js", "text/javascript; charset=utf-8"],
    ["app.mjs", "text/javascript; charset=utf-8"],
    ["data.json", "application/json"],
    ["notes.txt", "text/plain; charset=utf-8"],
    ["readme.md", "text/markdown; charset=utf-8"],
    ["logo.svg", "image/svg+xml"],
    ["photo.JPG", "image/jpeg"],
    ["photo.jpeg", "image/jpeg"],
    ["image.png", "image/png"],
    ["anim.gif", "image/gif"],
    ["image.webp", "image/webp"],
    ["image.avif", "image/avif"],
    ["favicon.ico", "image/x-icon"],
    ["doc.pdf", "application/pdf"],
    ["mod.wasm", "application/wasm"],
    ["feed.xml", "application/xml"],
    ["rows.csv", "text/csv; charset=utf-8"],
    ["clip.mp4", "video/mp4"],
    ["song.mp3", "audio/mpeg"],
    ["font.woff", "font/woff"],
    ["font.woff2", "font/woff2"],
    ["font.ttf", "font/ttf"],
    ["font.otf", "font/otf"],
    ["/a/b/archive.tar.gz", "application/octet-stream"],
    ["no-extension", "application/octet-stream"],
    [".gitignore", "application/octet-stream"],
    ["trailing.", "application/octet-stream"],
  ];
  for (const [path, expected] of cases) {
    assert.equal(contentTypeFor(path), expected, path);
  }
});

test("static serve: exact bytes, headers, etag vector", () => {
  const { root, cleanup } = fixture();
  try {
    const response = serveStatic(root, "/hello.txt");
    assert.equal(response.status, 200);
    assert.equal(Buffer.from(response.body).toString("utf8"), "hello\n");
    assert.deepEqual(response.headers, {
      "content-type": "text/plain; charset=utf-8",
      "content-length": "6",
      etag: HELLO_ETAG,
      "last-modified": LAST_MODIFIED,
      "cache-control": "public, max-age=0",
      "accept-ranges": "bytes",
    });
    const cached = serveStatic(root, "/hello.txt?v=2", { maxAgeSec: 3600 });
    assert.equal(cached.headers["cache-control"], "public, max-age=3600");
    const empty = serveStatic(root, "/empty.bin");
    assert.equal(empty.headers["etag"], '"cbf29ce484222325-0"');
    assert.equal(empty.headers["content-length"], "0");
    assert.equal(empty.body.length, 0);
  } finally {
    cleanup();
  }
});

test("static serve: index for directories, index null, missing", () => {
  const { root, cleanup } = fixture();
  try {
    assert.equal(
      Buffer.from(serveStatic(root, "/").body).toString("utf8"),
      "<h1>home</h1>\n",
    );
    const sub = serveStatic(root, "/sub");
    assert.equal(Buffer.from(sub.body).toString("utf8"), "<h1>sub</h1>\n");
    assert.equal(sub.headers["content-type"], "text/html; charset=utf-8");
    assert.equal(
      Buffer.from(serveStatic(root, "/sub/").body).toString("utf8"),
      "<h1>sub</h1>\n",
    );
    const noIndex = errOf(() => serveStatic(root, "/", { index: null }));
    assert.equal(noIndex.code, "static.not_found");
    assert.equal(noIndex.message, "Static file not found.");
    assert.deepEqual(noIndex.details, { path: "/" });
    const missing = errOf(() => serveStatic(root, "/missing.txt"));
    assert.equal(missing.code, "static.not_found");
    assert.deepEqual(missing.details, { path: "/missing.txt" });
    const missingIndex = errOf(() =>
      serveStatic(root, "/sub", { index: "home.html" }),
    );
    assert.equal(missingIndex.code, "static.not_found");
  } finally {
    cleanup();
  }
});

test("static serve: traversal, encoded traversal, backslash, NUL forbidden", () => {
  const { root, cleanup } = fixture();
  try {
    for (const path of [
      "/../outside/secret.txt",
      "/sub/../../outside/secret.txt",
      "/%2e%2e/outside/secret.txt",
      "/%2E%2E%2Foutside%2Fsecret.txt",
      "/..\\outside\\secret.txt",
      "/%5c..%5coutside",
      "/hello.txt%00.png",
    ]) {
      const err = errOf(() => serveStatic(root, path));
      assert.equal(err.code, "static.forbidden", path);
      assert.equal(err.message, "Static path is forbidden.");
      assert.deepEqual(err.details, { path });
    }
    // Dot and empty segments collapse without escaping.
    assert.equal(serveStatic(root, "//./hello.txt").status, 200);
  } finally {
    cleanup();
  }
});

test("static serve: symlink escape forbidden", (t) => {
  const { root, outside, cleanup } = fixture();
  try {
    try {
      symlinkSync(join(outside, "secret.txt"), join(root, "escape.txt"));
      symlinkSync(outside, join(root, "escape-dir"));
    } catch {
      t.skip("symlink creation unavailable");
      return;
    }
    assert.equal(
      errOf(() => serveStatic(root, "/escape.txt")).code,
      "static.forbidden",
    );
    assert.equal(
      errOf(() => serveStatic(root, "/escape-dir/secret.txt")).code,
      "static.forbidden",
    );
  } finally {
    cleanup();
  }
});

test("static serve: validation errors, exact messages", () => {
  const { root, cleanup } = fixture();
  try {
    const cases: [() => unknown, string, string][] = [
      [
        () => serveStatic(root, "/hello.txt", { maxAgeSec: -1 }),
        "static.invalid",
        "Static maxAgeSec must be an integer between 0 and 31536000.",
      ],
      [
        () => serveStatic(root, "/hello.txt", { maxAgeSec: 31536001 }),
        "static.invalid",
        "Static maxAgeSec must be an integer between 0 and 31536000.",
      ],
      [
        () => serveStatic(root, "/hello.txt", { method: "POST" }),
        "static.invalid",
        "Static method must be GET or HEAD.",
      ],
      [
        () => serveStatic(join(root, "missing-dir"), "/hello.txt"),
        "static.invalid",
        "Static root must be an existing directory.",
      ],
      [
        () => serveStatic(join(root, "hello.txt"), "/hello.txt"),
        "static.invalid",
        "Static root must be an existing directory.",
      ],
      [
        () => serveStatic(root, "hello.txt"),
        "static.invalid",
        'Static path must start with "/".',
      ],
      [
        () => serveStatic(root, "/hello%zz.txt"),
        "static.invalid",
        "Static path is not valid percent-encoding.",
      ],
      [
        () => serveStatic(root, "/hello%2.txt"),
        "static.invalid",
        "Static path is not valid percent-encoding.",
      ],
      [
        () => serveStatic(root, "/%ff%fe.txt"),
        "static.invalid",
        "Static path is not valid percent-encoding.",
      ],
    ];
    for (const [fn, code, message] of cases) {
      const err = errOf(fn);
      assert.equal(err.code, code, message);
      assert.equal(err.message, message);
    }
  } finally {
    cleanup();
  }
});

test("static serve: HEAD has headers, empty body, range ignored", () => {
  const { root, cleanup } = fixture();
  try {
    const head = serveStatic(root, "/hello.txt", {
      method: "head",
      headers: { range: "bytes=0-1" },
    });
    assert.equal(head.status, 200);
    assert.equal(head.headers["content-length"], "6");
    assert.equal(head.headers["etag"], HELLO_ETAG);
    assert.equal(head.body.length, 0);
  } finally {
    cleanup();
  }
});

test("static conditional: If-None-Match exact, star, weak, list", () => {
  const { root, cleanup } = fixture();
  try {
    for (const value of [
      HELLO_ETAG,
      "*",
      `W/${HELLO_ETAG}`,
      `"other-1", ${HELLO_ETAG}`,
    ]) {
      const response = serveStatic(root, "/hello.txt", {
        headers: { "If-None-Match": value },
      });
      assert.equal(response.status, 304, value);
      assert.deepEqual(response.headers, {
        etag: HELLO_ETAG,
        "cache-control": "public, max-age=0",
        "last-modified": LAST_MODIFIED,
      });
      assert.equal(response.body.length, 0);
    }
    const miss = serveStatic(root, "/hello.txt", {
      headers: { "if-none-match": '"other-1"' },
    });
    assert.equal(miss.status, 200);
  } finally {
    cleanup();
  }
});

test("static conditional: If-Modified-Since, invalid date ignored", () => {
  const { root, cleanup } = fixture();
  try {
    const exact = serveStatic(root, "/hello.txt", {
      headers: { "if-modified-since": LAST_MODIFIED },
    });
    assert.equal(exact.status, 304);
    const later = serveStatic(root, "/hello.txt", {
      headers: { "if-modified-since": "Wed, 21 Oct 2015 07:29:00 GMT" },
    });
    assert.equal(later.status, 304);
    const earlier = serveStatic(root, "/hello.txt", {
      headers: { "if-modified-since": "Wed, 21 Oct 2015 07:27:00 GMT" },
    });
    assert.equal(earlier.status, 200);
    const invalid = serveStatic(root, "/hello.txt", {
      headers: { "if-modified-since": "yesterday-ish" },
    });
    assert.equal(invalid.status, 200);
  } finally {
    cleanup();
  }
});

test("static range: start-end, open, suffix, clamp", () => {
  const { root, cleanup } = fixture();
  try {
    const cases: [string, string, string][] = [
      ["bytes=0-4", "hello", "bytes 0-4/6"],
      ["bytes=2-", "llo\n", "bytes 2-5/6"],
      ["bytes=-3", "lo\n", "bytes 3-5/6"],
      ["bytes=-100", "hello\n", "bytes 0-5/6"],
      ["bytes=4-100", "o\n", "bytes 4-5/6"],
      ["bytes=5-5", "\n", "bytes 5-5/6"],
    ];
    for (const [range, body, contentRange] of cases) {
      const response = serveStatic(root, "/hello.txt", {
        headers: { range },
      });
      assert.equal(response.status, 206, range);
      assert.equal(Buffer.from(response.body).toString("utf8"), body, range);
      assert.equal(response.headers["content-range"], contentRange, range);
      assert.equal(
        response.headers["content-length"],
        String(Buffer.byteLength(body)),
        range,
      );
      assert.equal(response.headers["etag"], HELLO_ETAG, range);
      assert.equal(response.headers["accept-ranges"], "bytes", range);
    }
  } finally {
    cleanup();
  }
});

test("static range: unsatisfiable 416, malformed ignored, 304 wins", () => {
  const { root, cleanup } = fixture();
  try {
    for (const range of ["bytes=6-", "bytes=100-200", "bytes=-0", "bytes=4-2"]) {
      const response = serveStatic(root, "/hello.txt", {
        headers: { range },
      });
      assert.equal(response.status, 416, range);
      assert.deepEqual(response.headers, {
        "content-range": "bytes */6",
        "content-length": "0",
      });
      assert.equal(response.body.length, 0);
    }
    const emptyRange = serveStatic(root, "/empty.bin", {
      headers: { range: "bytes=0-" },
    });
    assert.equal(emptyRange.status, 416);
    assert.equal(emptyRange.headers["content-range"], "bytes */0");

    for (const range of [
      "bytes=0-1,3-4",
      "bytes=0 - 1",
      "bytes =0-1",
      "items=0-1",
      "bytes=-",
      "bytes=abc-def",
    ]) {
      const response = serveStatic(root, "/hello.txt", {
        headers: { range },
      });
      assert.equal(response.status, 200, range);
      assert.equal(Buffer.from(response.body).toString("utf8"), "hello\n");
    }

    const conditional = serveStatic(root, "/hello.txt", {
      headers: { "if-none-match": HELLO_ETAG, range: "bytes=0-1" },
    });
    assert.equal(conditional.status, 304);
  } finally {
    cleanup();
  }
});

test("slice 19 error statuses", () => {
  assert.equal(errorStatus("static.invalid"), 400);
  assert.equal(errorStatus("static.not_found"), 404);
  assert.equal(errorStatus("static.forbidden"), 403);
});
