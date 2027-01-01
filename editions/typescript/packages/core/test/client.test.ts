import assert from "node:assert/strict";
import { createServer, type RequestListener, type Server } from "node:http";
import test from "node:test";
import {
  errorStatus,
  HttpClient,
  KianError,
  parseRetryAfter,
  retryDelayMs,
  shouldRetryStatus,
  type ClientTransport,
  type ClientTransportRequest,
  type ClientTransportResponse,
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

async function errOfAsync(fn: () => Promise<unknown>): Promise<KianError> {
  try {
    await fn();
  } catch (err) {
    assert.ok(err instanceof KianError, `expected KianError, got ${String(err)}`);
    return err;
  }
  assert.fail("expected throw");
}

test("client retryDelayMs: table, cap, invalids", () => {
  assert.equal(retryDelayMs(1), 100);
  assert.equal(retryDelayMs(2), 200);
  assert.equal(retryDelayMs(3), 400);
  assert.equal(retryDelayMs(6), 3200);
  assert.equal(retryDelayMs(7), 5000);
  assert.equal(retryDelayMs(100), 5000);
  assert.equal(retryDelayMs(1, 0, 5000), 0);
  assert.equal(retryDelayMs(5, 0, 5000), 0);
  assert.equal(retryDelayMs(1, 9000, 5000), 5000);
  assert.equal(retryDelayMs(31, 1, 2147483647), 1073741824);
  assert.equal(retryDelayMs(32, 1, 2147483647), 2147483647);
  for (const attempt of [0, -1, 1.5]) {
    const err = errOf(() => retryDelayMs(attempt));
    assert.equal(err.code, "client.invalid");
    assert.equal(
      err.message,
      "Retry attempt must be an integer greater than or equal to 1.",
    );
  }
  for (const [base, max] of [[-1, 5000], [100, 2147483648], [0.5, 5]] as const) {
    const err = errOf(() => retryDelayMs(1, base, max));
    assert.equal(err.code, "client.invalid");
    assert.equal(
      err.message,
      "Retry delays must be integers between 0 and 2147483647.",
    );
  }
});

test("client shouldRetryStatus: exact table", () => {
  for (const status of [408, 425, 429, 500, 502, 503, 504]) {
    assert.equal(shouldRetryStatus(status), true, String(status));
  }
  for (const status of [200, 301, 400, 401, 403, 404, 409, 422, 501, 505]) {
    assert.equal(shouldRetryStatus(status), false, String(status));
  }
});

test("client parseRetryAfter: seconds, date, invalid, cap, trim", () => {
  const now = Date.UTC(2015, 9, 21, 7, 27, 55);
  assert.equal(parseRetryAfter("0", now), 0);
  assert.equal(parseRetryAfter("3", now), 3000);
  assert.equal(parseRetryAfter("  2\t", now), 2000);
  assert.equal(parseRetryAfter("99999999999", now), 2147483647);
  assert.equal(parseRetryAfter("Wed, 21 Oct 2015 07:28:00 GMT", now), 5000);
  assert.equal(
    parseRetryAfter("Wed, 21 Oct 2015 07:28:00 GMT", now + 60000),
    0,
  );
  for (const value of [
    "",
    "-1",
    "1.5",
    "soon",
    "Wed, 32 Oct 2015 07:28:00 GMT",
    "Thu, 21 Oct 2015 07:28:00 GMT",
    "Wed, 21 Oct 2015 07:28:00 PST",
    "21 Oct 2015 07:28:00 GMT",
  ]) {
    assert.equal(parseRetryAfter(value, now), null, value);
  }
  assert.equal(parseRetryAfter(undefined, now), null);
  assert.equal(parseRetryAfter(null, now), null);
});

test("client: injected transport retries 503 then succeeds", async () => {
  let calls = 0;
  const transport: ClientTransport = (): ClientTransportResponse => {
    calls++;
    return calls < 3
      ? { status: 503, headers: {}, body: "busy" }
      : { status: 200, headers: { "X-Result": "ok" }, body: "done" };
  };
  const client = new HttpClient({ transport, baseDelayMs: 1, maxDelayMs: 2 });
  const response = await client.get("http://example.test/things");
  assert.equal(response.status, 200);
  assert.equal(response.body, "done");
  assert.equal(response.attempts, 3);
  assert.deepEqual(response.headers, { "x-result": "ok" });
});

test("client: non-retryable status returns immediately", async () => {
  let calls = 0;
  const client = new HttpClient({
    transport: () => {
      calls++;
      return { status: 404, headers: {}, body: "nope" };
    },
  });
  const response = await client.get("http://example.test/missing");
  assert.equal(response.status, 404);
  assert.equal(response.attempts, 1);
  assert.equal(calls, 1);
});

test("client: POST not retried unless retryNonIdempotent", async () => {
  let calls = 0;
  const transport: ClientTransport = () => {
    calls++;
    return { status: 503, headers: {}, body: "busy" };
  };
  const strict = new HttpClient({ transport, baseDelayMs: 1 });
  const response = await strict.post("http://example.test/jobs", "payload");
  assert.equal(response.status, 503);
  assert.equal(response.attempts, 1);
  assert.equal(calls, 1);

  const lax = new HttpClient({
    transport,
    baseDelayMs: 1,
    maxDelayMs: 2,
    retryNonIdempotent: true,
  });
  const retried = await lax.post("http://example.test/jobs", "payload");
  assert.equal(retried.status, 503);
  assert.equal(retried.attempts, 3);
  assert.equal(calls, 4);
});

test("client: exhausted retryable status returns last response", async () => {
  const client = new HttpClient({
    transport: () => ({ status: 429, headers: {}, body: "slow down" }),
    maxRetries: 2,
    baseDelayMs: 1,
    maxDelayMs: 2,
  });
  const response = await client.get("http://example.test/limited");
  assert.equal(response.status, 429);
  assert.equal(response.body, "slow down");
  assert.equal(response.attempts, 3);
});

test("client: exhausted network failure throws client.failed with attempts", async () => {
  const client = new HttpClient({
    transport: () => {
      throw new Error("connection refused");
    },
    maxRetries: 2,
    baseDelayMs: 1,
    maxDelayMs: 2,
  });
  const err = await errOfAsync(() => client.get("http://example.test/down"));
  assert.equal(err.code, "client.failed");
  assert.equal(err.message, "HTTP request failed after 3 attempt(s).");
  assert.deepEqual(err.details, { attempts: "3" });
});

test("client: timeouts throw client.timeout (injected and elapsed)", async () => {
  const thrown = new HttpClient({
    transport: () => {
      throw new KianError("client.timeout", "transport timeout");
    },
    maxRetries: 1,
    baseDelayMs: 1,
  });
  const err1 = await errOfAsync(() => thrown.get("http://example.test/slow"));
  assert.equal(err1.code, "client.timeout");
  assert.equal(err1.message, "HTTP request timed out after 2 attempt(s).");
  assert.deepEqual(err1.details, { attempts: "2" });

  const hanging = new HttpClient({
    transport: () => new Promise<never>(() => {}),
    timeoutMs: 30,
    maxRetries: 0,
  });
  const err2 = await errOfAsync(() => hanging.get("http://example.test/hang"));
  assert.equal(err2.code, "client.timeout");
  assert.equal(err2.message, "HTTP request timed out after 1 attempt(s).");
});

test("client: Retry-After honored, capped by maxDelayMs", async () => {
  let calls = 0;
  const client = new HttpClient({
    transport: (): ClientTransportResponse => {
      calls++;
      return calls === 1
        ? { status: 503, headers: { "retry-after": "1" }, body: "busy" }
        : { status: 200, headers: {}, body: "ok" };
    },
    baseDelayMs: 1,
    maxDelayMs: 1000,
  });
  const started = Date.now();
  const response = await client.get("http://example.test/retry-after");
  const elapsed = Date.now() - started;
  assert.equal(response.status, 200);
  assert.equal(response.attempts, 2);
  assert.ok(elapsed >= 900, `elapsed ${elapsed}ms < 900ms`);
});

test("client: header merge is case-insensitive, request wins", async () => {
  const seen: ClientTransportRequest[] = [];
  const client = new HttpClient({
    baseUrl: "http://example.test/api/",
    headers: { "X-Api-Key": "default", Accept: "application/json" },
    transport: (request) => {
      seen.push(request);
      return { status: 200, headers: {}, body: "" };
    },
  });
  await client.get("users", { "x-api-key": "override" });
  assert.equal(seen.length, 1);
  assert.equal(seen[0]?.url, "http://example.test/api/users");
  assert.deepEqual(seen[0]?.headers, {
    Accept: "application/json",
    "x-api-key": "override",
  });
  await client.request({ path: "/rooted" });
  assert.equal(seen[1]?.url, "http://example.test/rooted");
  await client.post("http://other.test/submit", "body");
  assert.equal(seen[2]?.method, "POST");
  assert.equal(seen[2]?.body, "body");
});

test("client: validation errors, exact messages", async () => {
  const options: [() => unknown, string][] = [
    [
      () => new HttpClient({ timeoutMs: 0 }),
      "Client timeoutMs must be an integer between 1 and 2147483647.",
    ],
    [
      () => new HttpClient({ maxRetries: 11 }),
      "Client maxRetries must be an integer between 0 and 10.",
    ],
    [
      () => new HttpClient({ maxRetries: -1 }),
      "Client maxRetries must be an integer between 0 and 10.",
    ],
    [
      () => new HttpClient({ baseDelayMs: -1 }),
      "Retry delays must be integers between 0 and 2147483647.",
    ],
    [
      () => new HttpClient({ baseUrl: "/relative" }),
      "Client baseUrl must be an absolute http or https URL.",
    ],
    [
      () => new HttpClient({ baseUrl: "ftp://example.test" }),
      "Client baseUrl must be an absolute http or https URL.",
    ],
    [
      () => new HttpClient({ headers: { "bad header": "x" } }),
      "Client headers must have token names and values without line breaks or NUL.",
    ],
    [
      () => new HttpClient({ headers: { "x-ok": "a\nb" } }),
      "Client headers must have token names and values without line breaks or NUL.",
    ],
  ];
  for (const [fn, message] of options) {
    const err = errOf(fn);
    assert.equal(err.code, "client.invalid");
    assert.equal(err.message, message);
  }

  const client = new HttpClient({
    transport: () => ({ status: 200, headers: {}, body: "" }),
  });
  const requests: [() => Promise<unknown>, string][] = [
    [
      () => client.request({ url: "http://example.test", path: "/x" }),
      "Client request needs exactly one of url or path.",
    ],
    [() => client.request({}), "Client request needs exactly one of url or path."],
    [
      () => client.request({ path: "/relative" }),
      "Client request needs an absolute URL or a baseUrl.",
    ],
    [
      () => client.request({ url: "ftp://example.test/file" }),
      "Client URL must use http or https.",
    ],
    [
      () => client.request({ method: "bad method", url: "http://example.test" }),
      "Client method must be an HTTP token.",
    ],
    [
      () => client.request({ method: "GET", url: "http://example.test", body: "x" }),
      "Client GET and HEAD requests must not have a body.",
    ],
    [
      () => client.request({ method: "head", url: "http://example.test", body: "x" }),
      "Client GET and HEAD requests must not have a body.",
    ],
  ];
  for (const [fn, message] of requests) {
    const err = await errOfAsync(fn);
    assert.equal(err.code, "client.invalid");
    assert.equal(err.message, message);
  }
});

async function withServer(
  handler: RequestListener,
  run: (baseUrl: string) => Promise<void>,
): Promise<void> {
  const server: Server = createServer(handler);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address !== null && typeof address === "object");
  try {
    await run(`http://127.0.0.1:${address.port}`);
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
}

test("client: real local HTTP server round-trip, GET and POST echo", async () => {
  await withServer(
    (req, res) => {
      const chunks: Buffer[] = [];
      req.on("data", (chunk: Buffer) => chunks.push(chunk));
      req.on("end", () => {
        res.writeHead(200, { "content-type": "text/plain", "x-echo": "1" });
        res.end(`${req.method} ${req.url} ${Buffer.concat(chunks).toString("utf8")}`);
      });
    },
    async (baseUrl) => {
      const client = new HttpClient({ baseUrl, maxRetries: 0 });
      const got = await client.get("/hello");
      assert.equal(got.status, 200);
      assert.equal(got.body, "GET /hello ");
      assert.equal(got.headers["x-echo"], "1");
      assert.equal(got.attempts, 1);
      const posted = await client.post("/submit", "payload-123");
      assert.equal(posted.body, "POST /submit payload-123");
    },
  );
});

test("client: chunked response decoded by default transport", async () => {
  await withServer(
    (_req, res) => {
      res.writeHead(200, { "content-type": "text/plain" });
      res.write("chunk-one-");
      res.write("chunk-two-");
      res.end("chunk-three");
    },
    async (baseUrl) => {
      const client = new HttpClient({ maxRetries: 0 });
      const response = await client.get(`${baseUrl}/stream`);
      assert.equal(response.status, 200);
      assert.equal(response.body, "chunk-one-chunk-two-chunk-three");
      assert.equal(response.headers["transfer-encoding"], "chunked");
    },
  );
});

test("slice 18 error statuses", () => {
  assert.equal(errorStatus("client.invalid"), 400);
  assert.equal(errorStatus("client.failed"), 502);
  assert.equal(errorStatus("client.timeout"), 504);
});
