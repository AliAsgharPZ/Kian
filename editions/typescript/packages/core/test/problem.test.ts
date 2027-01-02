import { test } from "node:test";
import assert from "node:assert/strict";
import { connect } from "node:net";
import {
  KianError,
  Router,
  createApp,
  errorStatus,
  generateRequestId,
  isValidRequestId,
  jsonResponse,
  problemResponse,
  resolveRequestId,
  serve,
  type ErrorCode,
} from "../src/index.ts";

const GENERATED = /^req_[0-9a-f]{32}$/;

test("problem 1. status mapping is complete for every code", () => {
  const expected: Record<ErrorCode, number> = {
    "config.invalid": 500,
    "route.not_found": 404,
    "route.method_not_allowed": 405,
    "route.duplicate": 500,
    "app.invalid_state": 503,
    "handler.error": 500,
    "validation.failed": 422,
    "schema.invalid": 500,
    "http.bad_request": 400,
    "http.method_not_supported": 501,
    "http.payload_too_large": 413,
    "http.headers_too_large": 431,
    "http.request_timeout": 408,
    "http.bind_failed": 500,
    "capability.unsupported": 501,
    "capability.duplicate": 500,
    "capability.invalid": 500,
    "data.invalid": 500,
    "data.open_failed": 500,
    "data.query_failed": 500,
    "data.constraint": 409,
    "data.closed": 503,
    "data.pool_exhausted": 503,
    "job.invalid": 400,
    "job.not_found": 404,
    "job.duplicate": 409,
    "job.cancelled": 409,
    "job.failed": 500,
    "job.closed": 503,
    "auth.invalid": 400,
    "auth.unauthenticated": 401,
    "auth.forbidden": 403,
    "auth.expired": 401,
    "cache.invalid": 400,
    "rate.invalid": 400,
    "rate.limited": 429,
    "event.invalid": 400,
    "metric.invalid": 400,
    "cors.invalid": 400,
    "security.invalid": 400,
    "openapi.invalid": 400,
    "upload.invalid": 400,
    "upload.too_large": 413,
    "sse.invalid": 400,
    "client.invalid": 400,
    "client.failed": 502,
    "client.timeout": 504,
    "static.invalid": 400,
    "static.not_found": 404,
    "static.forbidden": 403,
    "i18n.invalid": 400,
    "i18n.missing": 404,
    "config.file_invalid": 400,
    "cli.invalid": 400,
  };
  for (const [code, status] of Object.entries(expected)) {
    assert.equal(errorStatus(code as ErrorCode), status, code);
  }
});

test("problem 2. problemResponse exact shape, details/remediation never", () => {
  const err = new KianError("validation.failed", "Bad input.", {
    remediation: "Fix it.",
    details: { field: "name", reason: "secret" },
    cause: new Error("secret internals"),
  });
  const res = problemResponse(err, "abc-123");
  assert.equal(res.status, 422);
  assert.deepEqual(Object.keys(res.headers), ["content-type", "x-request-id"]);
  assert.equal(res.headers["content-type"], "application/problem+json");
  assert.equal(res.headers["x-request-id"], "abc-123");
  assert.equal(
    res.body,
    '{"type":"about:blank","title":"Unprocessable Entity","status":422,' +
      '"detail":"Bad input.","code":"validation.failed","requestId":"abc-123"}',
  );
  const unknown = problemResponse(new Error("secret internals"), "abc-123");
  assert.equal(unknown.status, 500);
  assert.equal(
    unknown.body,
    '{"type":"about:blank","title":"Internal Server Error","status":500,' +
      '"detail":"Handler failed.","code":"handler.error","requestId":"abc-123"}',
  );
  const notAllowed = problemResponse(
    new KianError("route.method_not_allowed", "Nope.", {
      details: { allowedMethods: "GET,DELETE" },
    }),
    "abc-123",
  );
  assert.deepEqual(Object.keys(notAllowed.headers), [
    "content-type",
    "allow",
    "x-request-id",
  ]);
  assert.equal(notAllowed.headers["allow"], "GET, DELETE");
});

test("problem 3. request-id validity, generation, resolution", () => {
  assert.ok(isValidRequestId("a"));
  assert.ok(isValidRequestId("A-z_0.9~x"));
  assert.ok(isValidRequestId("a".repeat(128)));
  assert.ok(!isValidRequestId(""));
  assert.ok(!isValidRequestId("a".repeat(129)));
  assert.ok(!isValidRequestId("has space"));
  assert.ok(!isValidRequestId("slash/id"));
  assert.ok(!isValidRequestId("colon:id"));
  assert.ok(!isValidRequestId(42));
  assert.match(generateRequestId(), GENERATED);
  assert.notEqual(generateRequestId(), generateRequestId());
  assert.equal(resolveRequestId("keep-me"), "keep-me");
  assert.match(resolveRequestId("bad id"), GENERATED);
  assert.match(resolveRequestId(), GENERATED);
  assert.match(resolveRequestId(null), GENERATED);
});

test("problem 4. in-memory dispatch resolution: explicit > header > generated", async () => {
  const seen: string[] = [];
  const router = new Router();
  router.use(async (req, next) => {
    seen.push(`mw:${req.requestId}`);
    return next();
  });
  router.get("/x", (req) => jsonResponse(200, { id: req.requestId }));
  const explicit = await router.dispatch({
    method: "GET",
    path: "/x",
    headers: { "x-request-id": "header-id" },
    requestId: "explicit-id",
  });
  assert.equal(explicit.body, '{"id":"explicit-id"}');
  const fromHeader = await router.dispatch({
    method: "GET",
    path: "/x",
    headers: { "X-Request-Id": "header-id" },
  });
  assert.equal(fromHeader.body, '{"id":"header-id"}');
  const generated = await router.dispatch({ method: "GET", path: "/x" });
  assert.match(JSON.parse(generated.body).id, GENERATED);
  assert.deepEqual(seen.slice(0, 2), ["mw:explicit-id", "mw:header-id"]);
});

function rawExchange(port: number, bytes: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const socket = connect(port, "127.0.0.1", () => socket.write(bytes));
    const chunks: Buffer[] = [];
    socket.on("data", (chunk: Buffer) => chunks.push(chunk));
    socket.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    socket.on("error", reject);
    setTimeout(() => socket.destroy(), 3000).unref();
  });
}

test("problem 5. wire: supplied id echoed, handler id stripped, error problem exact", async () => {
  const app = createApp({ name: "problem-wire" }, { logSink: () => {} });
  app.router.get("/x", (req) => ({
    status: 200,
    headers: { "content-type": "application/json", "X-Request-Id": "handler-set" },
    body: JSON.stringify({ id: req.requestId }),
  }));
  app.router.get("/ctrl", () => {
    throw new KianError("validation.failed", 'a\bb\fc\u0001d"e');
  });
  app.start();
  const server = await serve(app, {});
  try {
    const base = `http://127.0.0.1:${server.port}`;
    const ok = await fetch(`${base}/x`, { headers: { "x-request-id": "trace-1" } });
    assert.equal(ok.headers.get("x-request-id"), "trace-1");
    assert.equal(await ok.text(), '{"id":"trace-1"}');

    const generated = await fetch(`${base}/x`);
    assert.match(generated.headers.get("x-request-id") ?? "", GENERATED);
    await generated.text();
    const generated2 = await fetch(`${base}/x`);
    assert.notEqual(
      generated.headers.get("x-request-id"),
      generated2.headers.get("x-request-id"),
    );
    await generated2.text();

    const invalid = await fetch(`${base}/x`, {
      headers: { "x-request-id": "bad id!" },
    });
    assert.match(invalid.headers.get("x-request-id") ?? "", GENERATED);
    await invalid.text();

    const missing = await fetch(`${base}/nope`, {
      headers: { "x-request-id": "trace-2" },
    });
    assert.equal(missing.status, 404);
    assert.equal(missing.headers.get("content-type"), "application/problem+json");
    assert.equal(missing.headers.get("x-request-id"), "trace-2");
    assert.equal(
      await missing.text(),
      '{"type":"about:blank","title":"Not Found","status":404,' +
        '"detail":"No route for GET /nope.","code":"route.not_found","requestId":"trace-2"}',
    );

    const ctrl = await fetch(`${base}/ctrl`, {
      headers: { "x-request-id": "trace-3" },
    });
    assert.equal(
      await ctrl.text(),
      '{"type":"about:blank","title":"Unprocessable Entity","status":422,' +
        '"detail":"a\\bb\\fc\\u0001d\\"e","code":"validation.failed","requestId":"trace-3"}',
    );

    // Duplicate x-request-id: first wins; first invalid -> generated.
    const dup = await rawExchange(
      server.port,
      "GET /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: first-id\r\nX-Request-Id: second-id\r\n\r\n",
    );
    assert.ok(dup.includes("\r\nx-request-id: first-id\r\n"), dup);
    assert.ok(!dup.includes("second-id"), dup);
    const dupInvalid = await rawExchange(
      server.port,
      "GET /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: bad id\r\nX-Request-Id: second-id\r\n\r\n",
    );
    assert.match(dupInvalid, /\r\nx-request-id: req_[0-9a-f]{32}\r\n/);
    assert.ok(!dupInvalid.includes("second-id"), dupInvalid);

    // 405 header order: content-type, allow, x-request-id, content-length.
    const notAllowed = await rawExchange(
      server.port,
      "POST /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: trace-4\r\nContent-Length: 0\r\n\r\n",
    );
    const head = notAllowed.split("\r\n\r\n")[0] as string;
    assert.deepEqual(
      head.split("\r\n").slice(1).map((line) => line.split(":")[0]),
      ["content-type", "allow", "x-request-id", "content-length", "connection"],
    );

    // Pre-header error after a complete id line: id propagates.
    const malformed = await rawExchange(
      server.port,
      "GET /x HTTP/1.0\r\nX-Request-Id: trace-5\r\n",
    );
    assert.ok(malformed.startsWith("HTTP/1.1 400"), malformed);
    assert.ok(malformed.includes("\r\nx-request-id: trace-5\r\n"), malformed);
    assert.ok(malformed.includes('"requestId":"trace-5"'), malformed);

    // 431 overflow: id line before the cap propagates, after it does not.
    const pad = "a".repeat(17000);
    const idFirst = await rawExchange(
      server.port,
      `GET /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: trace-7\r\nX-Pad: ${pad}\r\n\r\n`,
    );
    assert.ok(idFirst.startsWith("HTTP/1.1 431"), idFirst.slice(0, 80));
    assert.ok(idFirst.includes("\r\nx-request-id: trace-7\r\n"), idFirst.slice(0, 300));
    const idLate = await rawExchange(
      server.port,
      `GET /x HTTP/1.1\r\nHost: a\r\nX-Pad: ${pad}\r\nX-Request-Id: trace-8\r\n\r\n`,
    );
    assert.ok(idLate.startsWith("HTTP/1.1 431"), idLate.slice(0, 80));
    assert.match(idLate, /\r\nx-request-id: req_[0-9a-f]{32}\r\n/);
    assert.ok(!idLate.includes("trace-8"), idLate.slice(0, 300));
  } finally {
    await server.stop();
  }
});

test("problem 6. idle timeout after complete id line propagates it", async () => {
  const app = createApp({ name: "problem-timeout" }, { logSink: () => {} });
  app.router.get("/x", () => jsonResponse(200, {}));
  app.start();
  const server = await serve(app, { requestTimeoutMs: 200 });
  try {
    const raw = await rawExchange(
      server.port,
      "GET /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: trace-6\r\n",
    );
    assert.ok(raw.startsWith("HTTP/1.1 408"), raw);
    assert.ok(raw.includes("\r\nx-request-id: trace-6\r\n"), raw);
    assert.ok(raw.includes('"requestId":"trace-6"'), raw);
  } finally {
    await server.stop();
  }
});

test("problem 7. request-id in body is not a header; allow cannot inject", async () => {
  const app = createApp({ name: "problem-body-id" }, { logSink: () => {} });
  app.router.get("/x", (req) => jsonResponse(200, { id: req.requestId }));
  app.start();
  const server = await serve(app, {});
  try {
    const body = "x-request-id: body-id\r\n";
    const raw = await rawExchange(
      server.port,
      `POST /x HTTP/1.1\r\nHost: a\r\nContent-Length: ${body.length}\r\n\r\n${body}`,
    );
    assert.ok(!raw.includes("body-id"), raw);
    assert.match(raw, /\r\nx-request-id: req_[0-9a-f]{32}\r\n/);
    const rawHead = await rawExchange(
      server.port,
      `POST /x HTTP/1.1\r\nHost: a\r\nX-Request-Id: head-id\r\nContent-Length: ${body.length}\r\n\r\n${body}`,
    );
    assert.ok(rawHead.includes("\r\nx-request-id: head-id\r\n"), rawHead);
  } finally {
    await server.stop();
  }
  const err = new KianError("route.method_not_allowed", "no", {
    details: { allowedMethods: "GET\r\nx-evil: 1, POST, BAD METHOD" },
  });
  assert.equal(problemResponse(err, "abc-123").headers["allow"], "POST");
});
