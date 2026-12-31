import { test } from "node:test";
import assert from "node:assert/strict";
import net from "node:net";
import {
  corsMiddleware,
  createApp,
  jsonResponse,
  serve,
  KianError,
  type App,
  type HttpServer,
  type LogRecord,
  type ServeOptions,
} from "../src/index.ts";

function makeApp(
  setup: (app: App) => void,
  config: { shutdownTimeoutMs?: number } = {},
  records?: LogRecord[],
): App {
  const app = createApp(
    { name: "http-test", ...config },
    { logSink: records ? (r) => records.push(r) : () => {} },
  );
  setup(app);
  app.start();
  return app;
}

async function withServer(
  app: App,
  options: ServeOptions,
  fn: (server: HttpServer, base: string) => Promise<void>,
): Promise<void> {
  const server = await serve(app, options);
  try {
    await fn(server, `http://127.0.0.1:${server.port}`);
  } finally {
    await server.stop();
    if (app.state === "running") app.stop();
  }
}

interface RawResponse {
  status: number;
  headers: Map<string, string>;
  body: string;
  raw: string;
}

function parseRaw(raw: string): RawResponse {
  const splitAt = raw.indexOf("\r\n\r\n");
  assert.ok(splitAt >= 0, `no header terminator in: ${JSON.stringify(raw.slice(0, 200))}`);
  const head = raw.slice(0, splitAt);
  const body = raw.slice(splitAt + 4);
  const lines = head.split("\r\n");
  const status = Number((lines[0] as string).split(" ")[1]);
  const headers = new Map<string, string>();
  for (const line of lines.slice(1)) {
    const colon = line.indexOf(":");
    const name = line.slice(0, colon).trim().toLowerCase();
    const value = line.slice(colon + 1).trim();
    headers.set(name, headers.has(name) ? `${headers.get(name)}, ${value}` : value);
  }
  return { status, headers, body, raw };
}

/** Send raw bytes and collect everything until the server closes. */
function rawRequest(port: number, data: string | Buffer): Promise<RawResponse> {
  return new Promise((resolve, reject) => {
    const socket = net.connect(port, "127.0.0.1");
    const chunks: Buffer[] = [];
    const timer = setTimeout(() => {
      socket.destroy();
      reject(new Error("raw request timed out"));
    }, 3000);
    socket.on("connect", () => socket.write(data));
    socket.on("data", (chunk: Buffer) => chunks.push(chunk));
    socket.on("error", (err) => {
      clearTimeout(timer);
      reject(err);
    });
    socket.on("close", () => {
      clearTimeout(timer);
      try {
        resolve(parseRaw(Buffer.concat(chunks).toString("latin1")));
      } catch (err) {
        reject(err instanceof Error ? err : new Error(String(err)));
      }
    });
  });
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitFor(condition: () => boolean, what: string): Promise<void> {
  for (let i = 0; i < 200; i++) {
    if (condition()) return;
    await delay(5);
  }
  assert.fail(`timed out waiting for ${what}`);
}

const PROBLEM_STATUS: Record<string, [number, string]> = {
  "config.invalid": [500, "Internal Server Error"],
  "route.not_found": [404, "Not Found"],
  "route.method_not_allowed": [405, "Method Not Allowed"],
  "app.invalid_state": [503, "Service Unavailable"],
  "handler.error": [500, "Internal Server Error"],
  "validation.failed": [422, "Unprocessable Entity"],
  "http.bad_request": [400, "Bad Request"],
  "http.method_not_supported": [501, "Not Implemented"],
  "http.payload_too_large": [413, "Payload Too Large"],
  "http.headers_too_large": [431, "Request Header Fields Too Large"],
  "http.request_timeout": [408, "Request Timeout"],
};

/** Exact problem body with a placeholder request id (slice 5). */
function errorJson(code: string, message: string): string {
  const [status, title] = PROBLEM_STATUS[code] as [number, string];
  return JSON.stringify({
    type: "about:blank",
    title,
    status,
    detail: message,
    code,
    requestId: "req_test",
  });
}

function normalizeProblem(body: string): string {
  return body.replace(/"requestId":"[^"]*"/, '"requestId":"req_test"');
}

test("http 1. GET param route over socket -> 200, JSON, content-length, connection close", async () => {
  const app = makeApp((a) => {
    a.router.get("/users/:id", (req) => jsonResponse(200, { id: req.params.id }));
  });
  await withServer(app, {}, async (server, base) => {
    assert.equal(server.host, "127.0.0.1");
    assert.ok(server.port > 0);
    assert.equal(server.state, "listening");
    const res = await fetch(`${base}/users/42`);
    assert.equal(res.status, 200);
    assert.equal(res.headers.get("content-type"), "application/json");
    assert.equal(res.headers.get("connection"), "close");
    const body = await res.text();
    assert.equal(body, '{"id":"42"}');
    assert.equal(res.headers.get("content-length"), String(Buffer.byteLength(body)));
  });
});

test("http 2. POST body echo, lowercased header, query-string target matches", async () => {
  const app = makeApp((a) => {
    a.router.post("/echo", (req) =>
      jsonResponse(200, {
        body: req.body ?? null,
        header: req.headers?.["x-test"] ?? null,
        path: req.path,
      }),
    );
  });
  await withServer(app, {}, async (_server, base) => {
    const res = await fetch(`${base}/echo?x=1&y=2`, {
      method: "POST",
      headers: { "X-Test": "hello", "content-type": "text/plain" },
      body: "ping",
    });
    assert.equal(res.status, 200);
    assert.deepEqual(await res.json(), {
      body: "ping",
      header: "hello",
      path: "/echo?x=1&y=2",
    });
  });
});

test("http 3. unknown path -> 404 exact error JSON", async () => {
  const app = makeApp((a) => {
    a.router.get("/known", () => jsonResponse(200, {}));
  });
  await withServer(app, {}, async (_server, base) => {
    const res = await fetch(`${base}/nope`);
    assert.equal(res.status, 404);
    assert.equal(res.headers.get("content-type"), "application/problem+json");
    assert.equal(res.headers.get("connection"), "close");
    assert.equal(
      normalizeProblem(await res.text()),
      errorJson("route.not_found", "No route for GET /nope."),
    );
  });
});

test("http 4. wrong method -> 405 + allow header", async () => {
  const app = makeApp((a) => {
    a.router.get("/thing", () => jsonResponse(200, {}));
    a.router.delete("/thing", () => jsonResponse(200, {}));
  });
  await withServer(app, {}, async (_server, base) => {
    const res = await fetch(`${base}/thing`, { method: "POST", body: "x" });
    assert.equal(res.status, 405);
    assert.equal(res.headers.get("allow"), "DELETE, GET");
    const body = (await res.json()) as { code: string };
    assert.equal(body.code, "route.method_not_allowed");
  });
});

test("http 5. validation.failed -> 422; handler failure -> 500 handler.error", async () => {
  const app = makeApp((a) => {
    a.router.post("/validate", () => {
      throw new KianError("validation.failed", "Validation failed.");
    });
    a.router.get("/boom", () => {
      throw new Error("secret internals");
    });
    a.router.get("/kian-boom", () => {
      throw new KianError("handler.error", "Handler failed.");
    });
  });
  await withServer(app, {}, async (_server, base) => {
    const invalid = await fetch(`${base}/validate`, { method: "POST", body: "{}" });
    assert.equal(invalid.status, 422);
    assert.equal(
      normalizeProblem(await invalid.text()),
      errorJson("validation.failed", "Validation failed."),
    );
    const boom = await fetch(`${base}/boom`);
    assert.equal(boom.status, 500);
    assert.equal(normalizeProblem(await boom.text()), errorJson("handler.error", "Handler failed."));
    const kianBoom = await fetch(`${base}/kian-boom`);
    assert.equal(kianBoom.status, 500);
    assert.equal(normalizeProblem(await kianBoom.text()), errorJson("handler.error", "Handler failed."));
  });
});

test("http 6. TRACE and HEAD raw -> 501 http.method_not_supported", async () => {
  const app = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, {}));
  });
  await withServer(app, {}, async (server) => {
    for (const method of ["TRACE", "HEAD"]) {
      const res = await rawRequest(
        server.port,
        `${method} /x HTTP/1.1\r\nHost: a\r\nContent-Length: 0\r\n\r\n`,
      );
      assert.equal(res.status, 501, method);
      assert.equal(res.headers.get("connection"), "close", method);
      assert.equal(
        normalizeProblem(res.body),
        errorJson(
          "http.method_not_supported",
          `Method ${method} is not supported.`,
        ),
        method,
      );
    }
  });
});

test("http 7. malformed -> 400; chunked -> 400; invalid UTF-8 body -> 400", async () => {
  const app = makeApp((a) => {
    a.router.post("/echo", (req) => jsonResponse(200, { body: req.body ?? null }));
  });
  await withServer(app, {}, async (server) => {
    const malformed = await rawRequest(server.port, "GARBAGE\r\n\r\n");
    assert.equal(malformed.status, 400);
    assert.equal(
      normalizeProblem(malformed.body),
      errorJson("http.bad_request", "Malformed HTTP request."),
    );

    const chunked = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n" +
        "3\r\nabc\r\n0\r\n\r\n",
    );
    assert.equal(chunked.status, 400);
    assert.equal(
      normalizeProblem(chunked.body),
      errorJson(
        "http.bad_request",
        "Chunked transfer-encoding is not supported.",
      ),
    );

    const invalidUtf8 = await rawRequest(
      server.port,
      Buffer.concat([
        Buffer.from(
          "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\n\r\n",
          "latin1",
        ),
        Buffer.from([0xff, 0xfe]),
      ]),
    );
    assert.equal(invalidUtf8.status, 400);
    assert.equal(
      normalizeProblem(invalidUtf8.body),
      errorJson("http.bad_request", "Request body is not valid UTF-8."),
    );
  });
});

test("http 8. body over maxBodyBytes -> 413 before reading body", async () => {
  const app = makeApp((a) => {
    a.router.post("/echo", (req) => jsonResponse(200, { body: req.body ?? null }));
  });
  await withServer(app, { maxBodyBytes: 4 }, async (server, base) => {
    const res = await fetch(`${base}/echo`, { method: "POST", body: "12345" });
    assert.equal(res.status, 413);
    assert.equal(
      normalizeProblem(await res.text()),
      errorJson("http.payload_too_large", "Request body is too large."),
    );
    // Declared length alone triggers it: no body bytes are ever sent.
    const declared = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 100\r\n\r\n",
    );
    assert.equal(declared.status, 413);
    // Exactly at the limit is accepted.
    const ok = await fetch(`${base}/echo`, { method: "POST", body: "1234" });
    assert.equal(ok.status, 200);
    assert.deepEqual(await ok.json(), { body: "1234" });
  });
});

test("http 9. oversized headers -> 431; header block at exactly 16384 accepted", async () => {
  const app = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, { ok: true }));
  });
  await withServer(app, {}, async (server) => {
    const prefix = "GET /x HTTP/1.1\r\nHost: a\r\nX-Pad: ";
    const suffix = "\r\n\r\n";
    const atLimit =
      prefix + "a".repeat(16384 - prefix.length - suffix.length) + suffix;
    assert.equal(atLimit.length, 16384);
    const ok = await rawRequest(server.port, atLimit);
    assert.equal(ok.status, 200);

    const overLimit =
      prefix + "a".repeat(16385 - prefix.length - suffix.length) + suffix;
    const over = await rawRequest(server.port, overLimit);
    assert.equal(over.status, 431);
    assert.equal(
      normalizeProblem(over.body),
      errorJson("http.headers_too_large", "Request headers are too large."),
    );

    const huge = await rawRequest(
      server.port,
      `GET /x HTTP/1.1\r\nHost: a\r\nX-Pad: ${"a".repeat(40000)}\r\n\r\n`,
    );
    assert.equal(huge.status, 431);

    // Whitespace padding counts toward the header block too.
    const padded = await rawRequest(
      server.port,
      `GET /x HTTP/1.1\r\nHost: a\r\nX-Pad:${" ".repeat(20000)}v\r\n\r\n`,
    );
    assert.equal(padded.status, 431);
  });
});

test("http 10. bind failure, invalid options, non-running app", async () => {
  const app = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, {}));
  });
  const server = await serve(app, {});
  try {
    await assert.rejects(serve(app, { port: server.port }), (err: unknown) => {
      assert.ok(err instanceof KianError);
      assert.equal(err.code, "http.bind_failed");
      assert.equal(err.message, `Failed to bind 127.0.0.1:${server.port}.`);
      assert.equal(err.details.host, "127.0.0.1");
      assert.equal(err.details.port, String(server.port));
      return true;
    });

    const invalid: Array<[unknown, string]> = [
      [{ bogus: 1 }, "bogus"],
      [{ host: "" }, "host"],
      [{ host: 123 }, "host"],
      [{ port: -1 }, "port"],
      [{ port: 65536 }, "port"],
      [{ port: 1.5 }, "port"],
      [{ port: "80" }, "port"],
      [{ maxBodyBytes: 0 }, "maxBodyBytes"],
      [{ maxBodyBytes: -5 }, "maxBodyBytes"],
      [{ maxBodyBytes: 2.5 }, "maxBodyBytes"],
      [{ requestTimeoutMs: 0 }, "requestTimeoutMs"],
      [{ requestTimeoutMs: "fast" }, "requestTimeoutMs"],
      [null, "options"],
      [[], "options"],
    ];
    for (const [options, key] of invalid) {
      await assert.rejects(serve(app, options as ServeOptions), (err: unknown) => {
        assert.ok(err instanceof KianError);
        assert.equal(err.code, "config.invalid");
        assert.equal(err.details.key, key);
        assert.ok(err.details.expected);
        return true;
      });
    }
  } finally {
    await server.stop();
    app.stop();
  }

  const configured = createApp({ name: "not-running" }, { logSink: () => {} });
  await assert.rejects(serve(configured), (err: unknown) => {
    assert.ok(err instanceof KianError);
    assert.equal(err.code, "app.invalid_state");
    assert.equal(err.details.action, "serve");
    assert.equal(err.details.state, "configured");
    return true;
  });
});

test("http 11. graceful stop drains in-flight, idempotent, refused after stop", async () => {
  let entered = false;
  const app = makeApp(
    (a) => {
      a.router.get("/slow", async () => {
        entered = true;
        await delay(150);
        return jsonResponse(200, { done: true });
      });
    },
    { shutdownTimeoutMs: 2000 },
  );
  const server = await serve(app, {});
  const responsePromise = fetch(`http://127.0.0.1:${server.port}/slow`);
  await waitFor(() => entered, "handler entry");
  const stopPromise = server.stop();
  assert.equal(server.state, "stopping");
  const res = await responsePromise;
  assert.equal(res.status, 200);
  assert.deepEqual(await res.json(), { done: true });
  await stopPromise;
  assert.equal(server.state, "stopped");
  await server.stop();
  assert.equal(server.state, "stopped");
  // Stopping the server does not stop the app.
  assert.equal(app.state, "running");
  app.stop();

  await assert.rejects(
    new Promise((resolve, reject) => {
      const socket = net.connect(server.port, "127.0.0.1");
      socket.on("connect", () => {
        socket.destroy();
        resolve(undefined);
      });
      socket.on("error", reject);
    }),
    (err: unknown) => (err as NodeJS.ErrnoException).code === "ECONNREFUSED",
  );
});

test("http 12. shutdown timeout force-closes slower handler; stop returns promptly", async () => {
  let entered = false;
  let finished = false;
  const app = makeApp(
    (a) => {
      a.router.get("/slow", async () => {
        entered = true;
        await delay(400);
        finished = true;
        return jsonResponse(200, { done: true });
      });
    },
    { shutdownTimeoutMs: 80 },
  );
  const server = await serve(app, {});
  const responsePromise = fetch(`http://127.0.0.1:${server.port}/slow`).then(
    async (res) => ({ ok: true as const, body: await res.text() }),
    () => ({ ok: false as const, body: "" }),
  );
  await waitFor(() => entered, "handler entry");
  const started = Date.now();
  await server.stop();
  const elapsed = Date.now() - started;
  assert.ok(elapsed >= 50, `stop returned too early: ${elapsed}ms`);
  assert.ok(elapsed < 300, `stop took too long: ${elapsed}ms`);
  assert.equal(server.state, "stopped");
  const outcome = await responsePromise;
  assert.equal(outcome.ok, false, "client must not get a complete response");
  app.stop();
  // Let the orphaned handler finish so nothing dangles past the test.
  await waitFor(() => finished, "handler completion");
});

test("http 13. slow client (partial headers) -> 408 after requestTimeoutMs", async () => {
  const app = makeApp((a) => {
    a.router.post("/echo", (req) => jsonResponse(200, { body: req.body ?? null }));
  });
  await withServer(app, { requestTimeoutMs: 80 }, async (server) => {
    const started = Date.now();
    const partial = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\n",
    );
    assert.ok(Date.now() - started >= 50, "408 arrived before the timeout");
    assert.equal(partial.status, 408);
    assert.equal(
      normalizeProblem(partial.body),
      errorJson("http.request_timeout", "Request timed out."),
    );

    // Headers complete but body stalls: also 408.
    const stalledBody = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\n\r\nab",
    );
    assert.equal(stalledBody.status, 408);
    assert.equal(
      normalizeProblem(stalledBody.body),
      errorJson("http.request_timeout", "Request timed out."),
    );
  });
});

test("http 14. invalid handler status / CRLF header -> 500 handler.error", async () => {
  const app = makeApp((a) => {
    a.router.get("/status-low", () => ({ status: 99, headers: {}, body: "x" }));
    a.router.get("/status-high", () => ({ status: 600, headers: {}, body: "x" }));
    a.router.get("/status-float", () => ({ status: 200.5, headers: {}, body: "x" }));
    a.router.get("/crlf-value", () => ({
      status: 200,
      headers: { "x-a": "ok\r\nInjected: 1" },
      body: "x",
    }));
    a.router.get("/bad-name", () => ({
      status: 200,
      headers: { "Bad Name": "v" },
      body: "x",
    }));
  });
  await withServer(app, {}, async (_server, base) => {
    for (const path of [
      "/status-low",
      "/status-high",
      "/status-float",
      "/crlf-value",
      "/bad-name",
    ]) {
      const res = await fetch(`${base}${path}`);
      assert.equal(res.status, 500, path);
      assert.equal(
        normalizeProblem(await res.text()),
        errorJson("handler.error", "Handler failed."),
        path,
      );
    }
  });
});

test("http extra: handler headers preserved, content-length/connection overwritten, 204 empty", async () => {
  const app = makeApp((a) => {
    a.router.get("/custom", () => ({
      status: 201,
      headers: {
        "x-custom": "yes",
        "content-length": "9999",
        connection: "keep-alive",
        "transfer-encoding": "chunked",
      },
      body: "hi",
    }));
    a.router.get("/empty", () => ({
      status: 204,
      headers: { "x-custom": "yes" },
      body: "must not be sent",
    }));
    a.router.get("/not-modified", () => ({
      status: 304,
      headers: {},
      body: "must not be sent",
    }));
  });
  await withServer(app, {}, async (server, base) => {
    const res = await fetch(`${base}/custom`);
    assert.equal(res.status, 201);
    assert.equal(res.headers.get("x-custom"), "yes");
    assert.equal(res.headers.get("content-length"), "2");
    assert.equal(res.headers.get("connection"), "close");
    assert.equal(res.headers.get("transfer-encoding"), null);
    assert.equal(res.headers.get("date"), null);
    assert.equal(await res.text(), "hi");
    // Wire order: handler headers, then content-length, then connection.
    const rawCustom = await rawRequest(
      server.port,
      "GET /custom HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    const head = rawCustom.raw.split("\r\n\r\n")[0] as string;
    assert.ok(head.indexOf("x-custom:") < head.indexOf("content-length:"));
    assert.ok(head.indexOf("content-length:") < head.indexOf("connection: close"));

    const empty = await rawRequest(
      server.port,
      "GET /empty HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert.equal(empty.status, 204);
    assert.equal(empty.headers.get("content-length"), "0");
    assert.equal(empty.headers.get("x-custom"), "yes");
    assert.equal(empty.body, "");

    const notModified = await rawRequest(
      server.port,
      "GET /not-modified HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert.equal(notModified.status, 304);
    assert.equal(notModified.headers.get("content-length"), "0");
    assert.equal(notModified.body, "");
  });
});

test("http extra: duplicate request headers joined, body undefined without content-length", async () => {
  const app = makeApp((a) => {
    a.router.post("/echo", (req) =>
      jsonResponse(200, {
        body: req.body ?? null,
        dup: req.headers?.["x-dup"] ?? null,
        cookie: req.headers?.["cookie"] ?? null,
      }),
    );
  });
  await withServer(app, {}, async (server) => {
    const res = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nX-Dup: 1\r\nX-Dup: 2\r\n" +
        "Cookie: a=1\r\nCookie: b=2\r\nContent-Length: 0\r\n\r\n",
    );
    assert.equal(res.status, 200);
    assert.deepEqual(JSON.parse(res.body), {
      body: null,
      dup: "1, 2",
      cookie: "a=1, b=2",
    });
  });
});

test("http extra: Expect 100-continue honored after validation", async () => {
  const app = makeApp((a) => {
    a.router.post("/echo", (req) => jsonResponse(200, { body: req.body ?? null }));
  });
  await withServer(app, { maxBodyBytes: 4 }, async (server) => {
    const received = await new Promise<string>((resolve, reject) => {
      const socket = net.connect(server.port, "127.0.0.1");
      let buffer = "";
      let sentBody = false;
      const timer = setTimeout(() => {
        socket.destroy();
        reject(new Error("expect-continue session timed out"));
      }, 3000);
      socket.setEncoding("latin1");
      socket.on("connect", () => {
        socket.write(
          "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\n" +
            "Expect: 100-continue\r\n\r\n",
        );
      });
      socket.on("data", (chunk: string) => {
        buffer += chunk;
        if (!sentBody && buffer.includes("100 Continue")) {
          sentBody = true;
          socket.write("abc");
        }
      });
      socket.on("error", (err) => {
        clearTimeout(timer);
        reject(err);
      });
      socket.on("close", () => {
        clearTimeout(timer);
        resolve(buffer);
      });
    });
    assert.ok(received.startsWith("HTTP/1.1 100 Continue\r\n\r\n"));
    const final = parseRaw(received.slice(received.indexOf("\r\n\r\n") + 4));
    assert.equal(final.status, 200);
    assert.deepEqual(JSON.parse(final.body), { body: "abc" });

    // Oversized declared body: 413 instead of 100 Continue.
    const rejected = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 100\r\n" +
        "Expect: 100-continue\r\n\r\n",
    );
    assert.equal(rejected.status, 413);
  });
});

test("http extra: absolute target -> 400; unknown method and HEAD -> 501 with body", async () => {
  const app = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, {}));
  });
  await withServer(app, {}, async (server) => {
    const absolute = await rawRequest(
      server.port,
      "GET http://example.com/x HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert.equal(absolute.status, 400);
    assert.equal(
      normalizeProblem(absolute.body),
      errorJson("http.bad_request", 'Request target must start with "/".'),
    );

    const unknown = await rawRequest(
      server.port,
      "FOO /x HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert.equal(unknown.status, 501);
    assert.equal(
      normalizeProblem(unknown.body),
      errorJson("http.method_not_supported", "Method FOO is not supported."),
    );

    const head = await rawRequest(server.port, "HEAD /x HTTP/1.1\r\nHost: a\r\n\r\n");
    assert.equal(head.status, 501);
    assert.equal(
      normalizeProblem(head.body),
      errorJson("http.method_not_supported", "Method HEAD is not supported."),
    );
    assert.equal(head.headers.get("content-length"), String(head.body.length));
  });
});

test("http extra: duplicate/invalid Content-Length -> 400", async () => {
  const app = makeApp((a) => {
    a.router.post("/echo", (req) => jsonResponse(200, { body: req.body ?? null }));
  });
  await withServer(app, {}, async (server) => {
    const duplicate = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\n" +
        "Content-Length: 3\r\n\r\nabc",
    );
    assert.equal(duplicate.status, 400);
    assert.equal(
      normalizeProblem(duplicate.body),
      errorJson("http.bad_request", "Invalid Content-Length."),
    );

    const invalid = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: abc\r\n\r\n",
    );
    assert.equal(invalid.status, 400);
    assert.equal(
      normalizeProblem(invalid.body),
      errorJson("http.bad_request", "Invalid Content-Length."),
    );
  });
});

test("http extra: handler slower than requestTimeoutMs still completes; logs emitted", async () => {
  const records: LogRecord[] = [];
  const app = makeApp(
    (a) => {
      a.router.get("/slow", async () => {
        await delay(200);
        return jsonResponse(200, { done: true });
      });
    },
    {},
    records,
  );
  const server = await serve(app, { requestTimeoutMs: 60 });
  try {
    const res = await fetch(`http://127.0.0.1:${server.port}/slow`);
    assert.equal(res.status, 200);
    assert.deepEqual(await res.json(), { done: true });
  } finally {
    await server.stop();
    app.stop();
  }
  const listening = records.find((r) => r.message === "http listening");
  assert.ok(listening);
  assert.equal(listening.level, "info");
  assert.deepEqual(listening.fields, { host: "127.0.0.1", port: server.port });
  assert.ok(records.some((r) => r.message === "http stopped" && r.level === "info"));
});

test("http extra: app stopped after serve -> 503 app.invalid_state", async () => {
  const app = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, {}));
  });
  const server = await serve(app, {});
  try {
    app.stop();
    const res = await fetch(`http://127.0.0.1:${server.port}/x`);
    assert.equal(res.status, 503);
    const body = (await res.json()) as { code: string };
    assert.equal(body.code, "app.invalid_state");
  } finally {
    await server.stop();
  }
});

test("http locks: option caps, whitespace host, validation order config before app state", async () => {
  const app = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, {}));
  });
  try {
    for (const [options, key] of [
      [{ maxBodyBytes: 2147483648 }, "maxBodyBytes"],
      [{ requestTimeoutMs: 2147483648 }, "requestTimeoutMs"],
      [{ host: "   " }, "host"],
    ] as Array<[ServeOptions, string]>) {
      await assert.rejects(serve(app, options), (err: unknown) => {
        assert.ok(err instanceof KianError);
        assert.equal(err.code, "config.invalid");
        assert.equal(err.details.key, key);
        assert.equal(
          err.details.expected,
          key === "host"
            ? "a non-empty string"
            : "an integer between 1 and 2147483647",
        );
        return true;
      });
    }
    // The cap itself is accepted.
    const capped = await serve(app, {
      maxBodyBytes: 2147483647,
      requestTimeoutMs: 2147483647,
    });
    await capped.stop();
  } finally {
    app.stop();
  }
  // Invalid options beat a non-running app (config -> app state -> bind).
  const configured = createApp({ name: "not-running" }, { logSink: () => {} });
  await assert.rejects(
    serve(configured, { maxBodyBytes: 0 }),
    (err: unknown) => err instanceof KianError && err.code === "config.invalid",
  );
});

test("http locks: host() is the configured host verbatim (IPv6), getters readable after stop", async () => {
  const app = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, { ok: true }));
  });
  const server = await serve(app, { host: "::1" });
  assert.equal(server.host, "::1");
  assert.ok(server.port > 0);
  const res = await fetch(`http://[::1]:${server.port}/x`);
  assert.equal(res.status, 200);
  await res.text();
  const { host, port } = server;
  await server.stop();
  assert.equal(server.state, "stopped");
  assert.equal(server.host, host);
  assert.equal(server.port, port);
  app.stop();
});

test("http locks: strict parser (version, CRLF, colon space, Host, target, method case, header count, ASCII)", async () => {
  const app = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, { ok: true }));
    a.router.post("/echo", (req) => jsonResponse(200, { body: req.body ?? null }));
  });
  await withServer(app, {}, async (server) => {
    const malformed = errorJson("http.bad_request", "Malformed HTTP request.");
    const cases: Array<[string, string | Buffer, number, string]> = [
      ["HTTP/1.0", "GET /x HTTP/1.0\r\nHost: a\r\n\r\n", 400, malformed],
      ["LF only", "GET /x HTTP/1.1\nHost: a\n\n", 400, malformed],
      ["space before colon", "GET /x HTTP/1.1\r\nHost: a\r\nX-A : v\r\n\r\n", 400, malformed],
      ["missing Host", "GET /x HTTP/1.1\r\nX-A: v\r\n\r\n", 400, malformed],
      [
        "OPTIONS *",
        "OPTIONS * HTTP/1.1\r\nHost: a\r\n\r\n",
        400,
        errorJson("http.bad_request", 'Request target must start with "/".'),
      ],
      [
        "lowercase method",
        "get /x HTTP/1.1\r\nHost: a\r\n\r\n",
        501,
        errorJson("http.method_not_supported", "Method get is not supported."),
      ],
      [
        "non-ASCII header value",
        Buffer.from("GET /x HTTP/1.1\r\nHost: a\r\nX-A: caf\xe9\r\n\r\n", "latin1"),
        400,
        malformed,
      ],
      [
        "transfer-encoding with content-length",
        "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n" +
          "Content-Length: 3\r\n\r\nabc",
        400,
        errorJson(
          "http.bad_request",
          "Chunked transfer-encoding is not supported.",
        ),
      ],
    ];
    for (const [name, raw, status, body] of cases) {
      const res = await rawRequest(server.port, raw);
      assert.equal(res.status, status, name);
      assert.equal(normalizeProblem(res.body), body, name);
    }

    // Exactly 100 headers accepted, 101 -> 431.
    const headers = (n: number): string =>
      "GET /x HTTP/1.1\r\nHost: a\r\n" +
      Array.from({ length: n }, (_, i) => `X-H${i}: v\r\n`).join("") +
      "\r\n";
    assert.equal((await rawRequest(server.port, headers(99))).status, 200);
    const tooMany = await rawRequest(server.port, headers(100));
    assert.equal(tooMany.status, 431);
    assert.equal(
      normalizeProblem(tooMany.body),
      errorJson("http.headers_too_large", "Request headers are too large."),
    );

    // Content-Length with leading zeros is a single valid value.
    const leadingZeros = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 0003\r\n\r\nabc",
    );
    assert.equal(leadingZeros.status, 200);
    assert.deepEqual(JSON.parse(leadingZeros.body), { body: "abc" });

    // A bare LF inside the body is fine (CRLF rule is headers-only).
    const lfBody = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\n\r\na\nb",
    );
    assert.equal(lfBody.status, 200);
    assert.deepEqual(JSON.parse(lfBody.body), { body: "a\nb" });

    // Other Expect values are ignored (no 100, request proceeds).
    const expectOther = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 3\r\n" +
        "Expect: banana\r\n\r\nabc",
    );
    assert.equal(expectOther.status, 200);
    assert.ok(!expectOther.raw.includes("100 Continue"));

    // A pipelined second request is ignored: exactly one response.
    const pipelined = await rawRequest(
      server.port,
      "GET /x HTTP/1.1\r\nHost: a\r\n\r\nGET /x HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert.equal(pipelined.status, 200);
    assert.equal(pipelined.raw.split("HTTP/1.1").length - 1, 1);
  });
});

test("http locks: handler status 200..599, reason phrases, error message normalization", async () => {
  const app = makeApp((a) => {
    a.router.get("/s100", () => ({ status: 100, headers: {}, body: "x" }));
    a.router.get("/s199", () => ({ status: 199, headers: {}, body: "x" }));
    a.router.get("/teapot", () => ({ status: 418, headers: {}, body: "tea" }));
    a.router.get("/s599", () => ({ status: 599, headers: {}, body: "edge" }));
    a.router.get("/custom-handler-error", () => {
      throw new KianError("handler.error", "secret cause detail");
    });
    a.router.get("/config-error", () => {
      throw new KianError("config.invalid", "Invalid config: \"x\" must be y.");
    });
    a.router.post("/echo", (req) => ({
      status: 200,
      headers: { "content-type": "text/plain; charset=utf-8" },
      body: req.body ?? "",
    }));
  });
  await withServer(app, {}, async (server, base) => {
    for (const path of ["/s100", "/s199"]) {
      const res = await fetch(`${base}${path}`);
      assert.equal(res.status, 500, path);
      assert.equal(normalizeProblem(await res.text()), errorJson("handler.error", "Handler failed."));
    }
    const teapot = await rawRequest(
      server.port,
      "GET /teapot HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert.ok(teapot.raw.startsWith("HTTP/1.1 418 I'm a Teapot\r\n"));
    const edge = await rawRequest(
      server.port,
      "GET /s599 HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert.ok(edge.raw.startsWith("HTTP/1.1 599 Unknown\r\n"));

    const custom = await fetch(`${base}/custom-handler-error`);
    assert.equal(custom.status, 500);
    assert.equal(normalizeProblem(await custom.text()), errorJson("handler.error", "Handler failed."));

    const config = await fetch(`${base}/config-error`);
    assert.equal(config.status, 500);
    assert.equal(
      normalizeProblem(await config.text()),
      errorJson("config.invalid", "Invalid config: \"x\" must be y."),
    );

    // Non-ASCII body round-trips; content-length counts bytes.
    const echo = await fetch(`${base}/echo`, { method: "POST", body: "héllo 🍑" });
    assert.equal(echo.status, 200);
    const text = await echo.text();
    assert.equal(text, "héllo 🍑");
    assert.equal(echo.headers.get("content-length"), String(Buffer.byteLength(text)));
  });
});

test("http locks: slow handler does not block a second request; idle connection gets 408", async () => {
  const app = makeApp((a) => {
    a.router.get("/slow", async () => {
      await delay(250);
      return jsonResponse(200, { slow: true });
    });
    a.router.get("/fast", () => jsonResponse(200, { fast: true }));
  });
  await withServer(app, { requestTimeoutMs: 120 }, async (server, base) => {
    const order: string[] = [];
    const slow = fetch(`${base}/slow`).then(async (res) => {
      order.push("slow");
      return res.text();
    });
    await delay(30);
    const fast = await fetch(`${base}/fast`);
    order.push("fast");
    assert.equal(fast.status, 200);
    await fast.text();
    await slow;
    assert.deepEqual(order, ["fast", "slow"]);

    // Idle connection (no bytes at all): 408 attempt, then close.
    const idle = await new Promise<string>((resolve, reject) => {
      const socket = net.connect(server.port, "127.0.0.1");
      const chunks: Buffer[] = [];
      const timer = setTimeout(() => {
        socket.destroy();
        reject(new Error("idle connection not closed"));
      }, 3000);
      socket.on("data", (chunk: Buffer) => chunks.push(chunk));
      socket.on("error", () => {});
      socket.on("close", () => {
        clearTimeout(timer);
        resolve(Buffer.concat(chunks).toString("latin1"));
      });
    });
    assert.equal(parseRaw(idle).status, 408);
  });
});

test("http locks: stopped log fields, second stop logs nothing, failed bind logs nothing", async () => {
  const records: LogRecord[] = [];
  const app = makeApp(
    (a) => {
      a.router.get("/x", () => jsonResponse(200, {}));
    },
    {},
    records,
  );
  const server = await serve(app, {});
  await assert.rejects(serve(app, { port: server.port }));
  assert.equal(
    records.filter((r) => r.message === "http listening").length,
    1,
    "failed bind must not log listening",
  );
  await server.stop();
  await server.stop();
  const stopped = records.filter((r) => r.message === "http stopped");
  assert.equal(stopped.length, 1);
  assert.deepEqual(stopped[0]?.fields, { host: "127.0.0.1", port: server.port });
  app.stop();
});

test("http locks 9-10: pre-header-block mapping, non-ASCII target", async () => {
  const app = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, { ok: true }));
  });
  await withServer(app, {}, async (server) => {
    const malformed = errorJson("http.bad_request", "Malformed HTTP request.");
    const tooLarge = errorJson(
      "http.headers_too_large",
      "Request headers are too large.",
    );

    // Lock 9: header overflow before CRLFCRLF -> its own locked 431,
    // exact body, without waiting for the blank line or the timeout.
    const overflow = await rawRequest(
      server.port,
      `GET /x HTTP/1.1\r\nHost: a\r\nX-Pad: ${"a".repeat(20000)}`,
    );
    assert.equal(overflow.status, 431, "overflow before CRLFCRLF");
    assert.equal(normalizeProblem(overflow.body), tooLarge, "overflow before CRLFCRLF");

    // Lock 9: the 101st complete header line before CRLFCRLF -> 431.
    const manyHeaders =
      "GET /x HTTP/1.1\r\nHost: a\r\n" +
      Array.from({ length: 100 }, (_, i) => `X-H${i}: v\r\n`).join("");
    const tooMany = await rawRequest(server.port, manyHeaders);
    assert.equal(tooMany.status, 431, "101st header before CRLFCRLF");
    assert.equal(normalizeProblem(tooMany.body), tooLarge, "101st header before CRLFCRLF");

    // Lock 9: broken request line before CRLFCRLF -> generic malformed,
    // exact body, answered immediately (socket stays open on our side).
    const broken = await rawRequest(server.port, "GARBAGE\r\nHost: a\r\n");
    assert.equal(broken.status, 400, "broken request line before CRLFCRLF");
    assert.equal(normalizeProblem(broken.body), malformed, "broken request line before CRLFCRLF");

    // Lock 10: raw UTF-8 bytes in the target -> exact malformed, both
    // with a complete head and before CRLFCRLF; an unknown method does
    // not outrank it. Percent-encoded target is unaffected (404 here).
    const rawUtf8 = Buffer.from("GET /café HTTP/1.1\r\nHost: a\r\n\r\n", "utf8");
    const utf8 = await rawRequest(server.port, rawUtf8);
    assert.equal(utf8.status, 400, "raw UTF-8 target");
    assert.equal(normalizeProblem(utf8.body), malformed, "raw UTF-8 target");

    const rawUtf8Partial = Buffer.from("GET /café HTTP/1.1\r\nHost: a\r\n", "utf8");
    const utf8Partial = await rawRequest(server.port, rawUtf8Partial);
    assert.equal(utf8Partial.status, 400, "raw UTF-8 target before CRLFCRLF");
    assert.equal(normalizeProblem(utf8Partial.body), malformed, "raw UTF-8 target before CRLFCRLF");

    const rawLatin1 = Buffer.from("GET /caf\xe9 HTTP/1.1\r\nHost: a\r\n\r\n", "latin1");
    const latin1 = await rawRequest(server.port, rawLatin1);
    assert.equal(latin1.status, 400, "raw 0xe9 target byte");
    assert.equal(normalizeProblem(latin1.body), malformed, "raw 0xe9 target byte");

    const unknownMethod = await rawRequest(
      server.port,
      Buffer.from("BREW /café HTTP/1.1\r\nHost: a\r\n\r\n", "utf8"),
    );
    assert.equal(unknownMethod.status, 400, "unknown method + raw UTF-8 target");
    assert.equal(normalizeProblem(unknownMethod.body), malformed, "unknown method + raw UTF-8 target");

    const encoded = await rawRequest(
      server.port,
      "GET /caf%C3%A9 HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert.equal(encoded.status, 404, "percent-encoded target unaffected");
  });
});

test("http amendment 3: wire-order precedence, semantic stall, app stop, exact bodies", async () => {
  const app = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, { ok: true }));
    a.router.post("/echo", (req) =>
      jsonResponse(200, {
        body: req.body ?? null,
        cookie: req.headers?.["cookie"] ?? null,
      }),
    );
    a.router.get("/framing", () => ({
      status: 200,
      headers: {
        "Content-Length": "999",
        CONNECTION: "keep-alive",
        "Transfer-Encoding": "chunked",
        "x-kept": "yes",
      },
      body: "hi",
    }));
    a.router.get("/not-modified", () => ({
      status: 304,
      headers: {},
      body: "ignored",
    }));
  });
  await withServer(app, { maxBodyBytes: 8 }, async (server) => {
    const malformed = errorJson("http.bad_request", "Malformed HTTP request.");
    const tooLarge = errorJson(
      "http.headers_too_large",
      "Request headers are too large.",
    );
    const invalidCl = errorJson("http.bad_request", "Invalid Content-Length.");
    const payload = errorJson(
      "http.payload_too_large",
      "Request body is too large.",
    );
    const check = async (
      name: string,
      raw: string | Buffer,
      status: number,
      body: string,
    ): Promise<void> => {
      const res = await rawRequest(server.port, raw);
      assert.equal(res.status, status, name);
      assert.equal(normalizeProblem(res.body), body, name);
    };

    // 1) Count vs malformed: sequential in both complete and partial
    // heads. Malformed within the first 100 -> 400 even with 101 total;
    // the 101st line itself malformed -> 431 before its syntax.
    const valid = (n: number, from = 0): string =>
      Array.from({ length: n }, (_, i) => `X-H${from + i}: v\r\n`).join("");
    const malformedEarly =
      "GET /x HTTP/1.1\r\nHost: a\r\n" + valid(49) + "Bad Header: v\r\n" + valid(50, 49);
    await check("malformed in first 100, complete", malformedEarly + "\r\n", 400, malformed);
    await check("malformed in first 100, partial", malformedEarly, 400, malformed);
    const malformed101 =
      "GET /x HTTP/1.1\r\nHost: a\r\n" + valid(99) + "Bad Header: v\r\n";
    await check("101st malformed, complete", malformed101 + "\r\n", 431, tooLarge);
    await check("101st malformed, partial", malformed101, 431, tooLarge);

    // 2) Semantic defects judged when their line completes, no blank
    // line, no waiting for the timeout (rawRequest would time out).
    await check(
      "unknown method stall",
      "TRACE /x HTTP/1.1\r\n",
      501,
      errorJson("http.method_not_supported", "Method TRACE is not supported."),
    );
    await check(
      "bad CL stall",
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: abc\r\n",
      400,
      invalidCl,
    );
    await check(
      "duplicate CL stall",
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 1\r\nContent-Length: 1\r\n",
      400,
      invalidCl,
    );
    await check(
      "CL over limit stall, exact 413 body",
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 100\r\n",
      413,
      payload,
    );
    await check(
      "chunked TE stall",
      "POST /echo HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n",
      400,
      errorJson("http.bad_request", "Chunked transfer-encoding is not supported."),
    );

    // 3) Method/target outrank bad CL; first defect in wire order wins.
    await check(
      "TRACE + bad CL",
      "TRACE /x HTTP/1.1\r\nHost: a\r\nContent-Length: abc\r\n\r\n",
      501,
      errorJson("http.method_not_supported", "Method TRACE is not supported."),
    );
    await check(
      "OPTIONS * + bad CL",
      "OPTIONS * HTTP/1.1\r\nHost: a\r\nContent-Length: abc\r\n\r\n",
      400,
      errorJson("http.bad_request", 'Request target must start with "/".'),
    );
    await check(
      "bad CL before malformed header",
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: abc\r\nBad Header: v\r\n\r\n",
      400,
      invalidCl,
    );
    await check(
      "malformed header before bad CL",
      "POST /echo HTTP/1.1\r\nHost: a\r\nBad Header: v\r\nContent-Length: abc\r\n\r\n",
      400,
      malformed,
    );

    // 4) Bare LF + byte overflow in one chunk -> 431 (overflow first).
    await check(
      "bare LF + overflow same chunk",
      "GET /x HTTP/1.1\nHost: a\r\nX-Pad: " + "a".repeat(20000) + "\r\n\r\n",
      431,
      tooLarge,
    );

    // Smaller gaps: CL grammar edges.
    for (const value of ["+3", "3.0", "-1", "", "3 3", "0x3"]) {
      await check(
        `CL grammar ${JSON.stringify(value)}`,
        `POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: ${value}\r\n\r\n`,
        400,
        invalidCl,
      );
    }
    await check(
      "huge CL digits",
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: 999999999999999999999999\r\n\r\n",
      413,
      payload,
    );
    const ows = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nContent-Length: \t 3 \t\r\n\r\nabc",
    );
    assert.equal(ows.status, 200, "CL OWS-trimmed valid");

    // Duplicate Cookie joined ", ".
    const cookie = await rawRequest(
      server.port,
      "POST /echo HTTP/1.1\r\nHost: a\r\nCookie: a=1\r\nCookie: b=2\r\nContent-Length: 0\r\n\r\n",
    );
    assert.equal(cookie.status, 200);
    assert.equal(JSON.parse(cookie.body).cookie, "a=1, b=2");

    // Handler case-variant framing headers stripped; ours exactly once.
    const framing = await rawRequest(
      server.port,
      "GET /framing HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert.equal(framing.status, 200);
    assert.equal(framing.body, "hi");
    const framingHead = (framing.raw.split("\r\n\r\n")[0] as string).toLowerCase();
    assert.equal(framingHead.split("content-length:").length - 1, 1);
    assert.equal(framingHead.split("connection:").length - 1, 1);
    assert.ok(!framingHead.includes("transfer-encoding:"));
    assert.ok(framingHead.includes("x-kept: yes"));
    assert.equal(framing.headers.get("content-length"), "2");
    assert.equal(framing.headers.get("connection"), "close");

    // 304: empty body, content-length 0.
    const notModified = await rawRequest(
      server.port,
      "GET /not-modified HTTP/1.1\r\nHost: a\r\n\r\n",
    );
    assert.equal(notModified.status, 304);
    assert.equal(notModified.body, "");
    assert.equal(notModified.headers.get("content-length"), "0");
  });

  // Exact 408 body (valid partial head, no earlier defect).
  const slowApp = makeApp((a) => {
    a.router.get("/x", () => jsonResponse(200, { ok: true }));
  });
  await withServer(slowApp, { requestTimeoutMs: 60 }, async (server) => {
    const res = await rawRequest(server.port, "GET /x HTTP/1.1\r\nHost: a\r\n");
    assert.equal(res.status, 408);
    assert.equal(
      normalizeProblem(res.body),
      errorJson("http.request_timeout", "Request timed out."),
    );
  });

  // 5) Concurrent App stop: all succeed, one stopping->stopped.
  const stopApp = makeApp(() => {});
  await Promise.all([
    Promise.resolve().then(() => stopApp.stop()),
    Promise.resolve().then(() => stopApp.stop()),
  ]);
  stopApp.stop();
  assert.equal(stopApp.state, "stopped");
  assert.deepEqual(
    stopApp.stateHistory.filter((s) => s === "stopping" || s === "stopped"),
    ["stopping", "stopped"],
  );
});

test("http wire: OPTIONS preflight via corsMiddleware 204, PATCH dispatch", async () => {
  const app = makeApp((a) => {
    a.router.use(
      corsMiddleware({
        origins: ["https://app.example.com"],
        methods: ["GET", "PATCH", "OPTIONS"],
        allowedHeaders: ["x-api-key"],
      }),
    );
    a.router.options("/thing", () => jsonResponse(200, { handler: "options" }));
    a.router.patch("/thing", (req) =>
      jsonResponse(200, { method: req.method, body: req.body ?? null }),
    );
  });
  await withServer(app, {}, async (server) => {
    const preflight = await rawRequest(
      server.port,
      "OPTIONS /thing HTTP/1.1\r\nHost: a\r\n" +
        "Origin: https://app.example.com\r\n" +
        "Access-Control-Request-Method: PATCH\r\n" +
        "Access-Control-Request-Headers: x-api-key\r\n\r\n",
    );
    assert.equal(preflight.status, 204);
    assert.equal(preflight.body, "");
    assert.equal(
      preflight.headers.get("access-control-allow-origin"),
      "https://app.example.com",
    );
    assert.equal(
      preflight.headers.get("access-control-allow-methods"),
      "GET, PATCH, OPTIONS",
    );
    assert.equal(preflight.headers.get("access-control-allow-headers"), "x-api-key");
    assert.equal(
      preflight.headers.get("vary"),
      "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
    );

    const patched = await rawRequest(
      server.port,
      "PATCH /thing HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert.equal(patched.status, 200);
    assert.deepEqual(JSON.parse(patched.body), { method: "PATCH", body: "{}" });
  });
});
