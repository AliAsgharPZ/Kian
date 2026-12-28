import { test } from "node:test";
import assert from "node:assert/strict";
import {
  Router,
  createApp,
  serve,
  extractHeaders,
  extractJsonBody,
  extractParams,
  extractQuery,
  header,
  jsonResponse,
  query,
  s,
  KianError,
  type KianRequest,
} from "../src/index.ts";

function req(partial: Partial<KianRequest>): KianRequest {
  return {
    method: "GET",
    path: "/",
    headers: {},
    params: {},
    requestId: "req_test",
    context: {},
    ...partial,
  };
}

function codeOf(fn: () => unknown): string {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError);
    return err.code;
  }
  assert.fail("expected throw");
}

test("middleware onion order, context, response mutation", async () => {
  const order: string[] = [];
  const router = new Router();
  router.use(async (r, next) => {
    order.push("a-in");
    r.context.user = "soren";
    const res = await next();
    order.push("a-out");
    res.headers["x-a"] = "1";
    return res;
  });
  router.use(async (_r, next) => {
    order.push("b-in");
    const res = await next();
    order.push("b-out");
    return res;
  });
  router.get("/me", (r) => jsonResponse(200, { user: r.context.user }));
  const res = await router.dispatch({ method: "GET", path: "/me" });
  assert.deepEqual(order, ["a-in", "b-in", "b-out", "a-out"]);
  assert.equal(res.body, '{"user":"soren"}');
  assert.equal(res.headers["x-a"], "1");
});

test("middleware short-circuit skips handler and inner middleware", async () => {
  let handlerRan = false;
  let innerRan = false;
  const router = new Router();
  router.use(async () => jsonResponse(401, { error: "no" }));
  router.use(async (_r, next) => {
    innerRan = true;
    return next();
  });
  router.get("/x", () => {
    handlerRan = true;
    return jsonResponse(200, {});
  });
  const res = await router.dispatch({ method: "GET", path: "/x" });
  assert.equal(res.status, 401);
  assert.equal(handlerRan, false);
  assert.equal(innerRan, false);
});

test("middleware does not run on 404/405; next() twice is handler.error", async () => {
  let ran = false;
  const router = new Router();
  router.use(async (_r, next) => {
    ran = true;
    await next();
    return next();
  });
  router.get("/x", () => jsonResponse(200, {}));
  await assert.rejects(
    router.dispatch({ method: "GET", path: "/missing" }),
    (err: unknown) => err instanceof KianError && err.code === "route.not_found",
  );
  assert.equal(ran, false);
  await assert.rejects(
    router.dispatch({ method: "GET", path: "/x" }),
    (err: unknown) =>
      err instanceof KianError &&
      err.code === "handler.error" &&
      err.message === "next() called multiple times.",
  );
});

test("middleware errors: KianError preserved, other wrapped", async () => {
  const r1 = new Router();
  r1.use(async () => {
    throw new KianError("route.not_found", "gone");
  });
  r1.get("/x", () => jsonResponse(200, {}));
  await assert.rejects(
    r1.dispatch({ method: "GET", path: "/x" }),
    (err: unknown) => err instanceof KianError && err.code === "route.not_found",
  );
  const r2 = new Router();
  r2.use(async () => {
    throw new Error("boom");
  });
  r2.get("/x", () => jsonResponse(200, {}));
  await assert.rejects(
    r2.dispatch({ method: "GET", path: "/x" }),
    (err: unknown) =>
      err instanceof KianError &&
      err.code === "handler.error" &&
      err.message === "Handler failed.",
  );
});

test("query parsing: decoding, plus, duplicates, bare keys", () => {
  assert.deepEqual({ ...query(req({ path: "/x" })) }, {});
  assert.deepEqual(
    { ...query(req({ path: "/x?a=1&b=hello+world&c=%D8%B3%D9%84%D8%A7%D9%85&a=2&bare&&d=" })) },
    { a: "2", b: "hello world", c: "سلام", bare: "", d: "" },
  );
  // Invalid percent-encoding / UTF-8 is http.bad_request (msg-354 lock).
  for (const path of ["/x?a=%zz", "/x?a=%FF", "/x?a=%", "/x?a=%2", "/x?a=%C3%28", "/x?%zz=1"]) {
    try {
      query(req({ path }));
      assert.fail(`expected throw for ${path}`);
    } catch (err) {
      assert.ok(err instanceof KianError);
      assert.equal(err.code, "http.bad_request");
      assert.equal(err.message, "Invalid query string.");
    }
  }
});

test("header lookup ASCII case-insensitive, duplicates join", () => {
  const r = req({ headers: { "X-Token": "first", "x-token": "second" } });
  assert.equal(header(r, "x-TOKEN"), "first, second");
  assert.equal(header(r, "missing"), undefined);
  // ASCII-only folding: Kelvin sign does not fold to k (parity pin).
  const kelvin = req({ headers: { "\u212a": "kelvin" } });
  assert.equal(header(kelvin, "k"), undefined);
  assert.equal(header(kelvin, "\u212a"), "kelvin");
});

test("schema extractors: params/query/headers, no coercion", () => {
  const r = req({
    path: "/users/42?tab=posts",
    params: { id: "42" },
    headers: { "X-Token": "abc" },
  });
  assert.deepEqual(extractParams(r, s.object({ id: s.string() })), { id: "42" });
  assert.deepEqual(extractQuery(r, s.object({ tab: s.enum(["posts", "likes"]) })), {
    tab: "posts",
  });
  assert.deepEqual(
    extractHeaders(r, s.object({ "x-token": s.string() })),
    { "x-token": "abc" },
  );
  assert.equal(
    codeOf(() => extractParams(r, s.object({ id: s.integer() }))),
    "validation.failed",
  );
  assert.equal(
    codeOf(() => extractQuery(r, s.object({}))),
    "validation.failed",
  );
});

test("duplicate param name collapses last-wins", async () => {
  // Mirrored in the Rust suite: `/:id/:id` on `/first/second` extracts
  // `second`, never a duplicate-key validation failure.
  const router = new Router();
  router.get("/:id/:id", (r) =>
    jsonResponse(200, extractParams(r, s.object({ id: s.string() }))),
  );
  const res = await router.dispatch({ method: "GET", path: "/first/second" });
  assert.equal(res.status, 200);
  assert.deepEqual(JSON.parse(res.body), { id: "second" });
});

test("json body extractor: valid, empty, invalid, schema", () => {
  assert.deepEqual(extractJsonBody(req({ body: '{"a":1}' })), { a: 1 });
  assert.deepEqual(
    extractJsonBody(req({ body: '{"name":"x"}' }), s.object({ name: s.string() })),
    { name: "x" },
  );
  for (const body of [undefined, "", "  \n "]) {
    try {
      extractJsonBody(req({ body }));
      assert.fail("expected throw");
    } catch (err) {
      assert.ok(err instanceof KianError);
      assert.equal(err.code, "http.bad_request");
      assert.equal(err.details.reason, "empty");
    }
  }
  for (const body of ["{", '{"a":1} extra', '{"a":"\\ud800"}', "[".repeat(200) + "]".repeat(200)]) {
    try {
      extractJsonBody(req({ body }));
      assert.fail("expected throw");
    } catch (err) {
      assert.ok(err instanceof KianError);
      assert.equal(err.code, "http.bad_request");
      assert.equal(err.details.reason, "invalid");
    }
  }
  assert.equal(
    codeOf(() =>
      extractJsonBody(req({ body: '{"name":1}' }), s.object({ name: s.string() })),
    ),
    "validation.failed",
  );
});

test("prototype keys survive in query, headers, context, params", async () => {
  const q = query(req({ path: "/x?__proto__=x&constructor=y&toString=z" }));
  assert.equal(Object.getPrototypeOf(q), null);
  assert.equal(q["__proto__"], "x");
  assert.equal(q["constructor"], "y");
  assert.equal(q["toString"], "z");
  const extracted = extractQuery(
    req({ path: "/x?__proto__=x" }),
    s.object({ ["__proto__"]: s.string() }),
  ) as Record<string, string>;
  assert.equal(Object.hasOwn(extracted, "__proto__"), true);
  assert.equal(extracted["__proto__"], "x");
  const h = req({
    headers: { Constructor: "c", ["__proto__"]: "p", "X-A": "1", "x-a": "2" },
  });
  const extractedHeaders = extractHeaders(
    h,
    s.object({
      constructor: s.string(),
      ["__proto__"]: s.string(),
      "x-a": s.string(),
    }),
  ) as Record<string, string>;
  assert.equal(extractedHeaders["constructor"], "c");
  assert.equal(Object.hasOwn(extractedHeaders, "__proto__"), true);
  assert.equal(extractedHeaders["__proto__"], "p");
  assert.equal(extractedHeaders["x-a"], "1, 2");
  const router = new Router();
  router.use(async (r, next) => {
    r.context["__proto__"] = "ctx";
    return next();
  });
  router.get("/u/:__proto__", (r) =>
    jsonResponse(200, {
      ctx: r.context["__proto__"],
      own: Object.hasOwn(r.context, "__proto__"),
      param: r.params["__proto__"],
    }),
  );
  const res = await router.dispatch({ method: "GET", path: "/u/val" });
  assert.equal(res.body, '{"ctx":"ctx","own":true,"param":"val"}');
});

test("query raw non-BMP preserved in key and value; lone surrogate invalid", () => {
  assert.deepEqual({ ...query(req({ path: "/x?😀=🎉&q=😀" })) }, {
    "😀": "🎉",
    q: "😀",
  });
  assert.deepEqual({ ...query(req({ path: "/x?q=%F0%9F%98%80" })) }, { q: "😀" });
  assert.equal(
    codeOf(() => query(req({ path: "/x?q=\ud800" }))),
    "http.bad_request",
  );
});

test("query BOM preserved in key and value, percent-encoded and raw", () => {
  // U+FEFF is data: TextDecoder must not strip it (Cue, msg 364).
  assert.deepEqual({ ...query(req({ path: "/x?q=%EF%BB%BFx" })) }, {
    q: "\uFEFFx",
  });
  assert.deepEqual({ ...query(req({ path: "/x?%EF%BB%BFk=v" })) }, {
    "\uFEFFk": "v",
  });
  assert.deepEqual({ ...query(req({ path: "/x?q=\uFEFFx&\uFEFFk=v" })) }, {
    q: "\uFEFFx",
    "\uFEFFk": "v",
  });
});

test("json body: deep nesting, primitives, Content-Type not required", () => {
  // ~12k nested arrays: http.bad_request, never RangeError/500.
  for (const n of [129, 5000, 12000]) {
    try {
      extractJsonBody(req({ body: "[".repeat(n) + "]".repeat(n) }));
      assert.fail(`expected throw at depth ${n}`);
    } catch (err) {
      assert.ok(err instanceof KianError);
      assert.equal(err.code, "http.bad_request");
      assert.equal(err.details.reason, "invalid");
    }
  }
  assert.ok(Array.isArray(extractJsonBody(req({ body: "[".repeat(128) + "]".repeat(128) }))));
  // Primitive JSON accepted; no Content-Type needed (Cue, msg 355).
  assert.equal(extractJsonBody(req({ body: "42" })), 42);
  assert.equal(extractJsonBody(req({ body: '"x"' })), "x");
  assert.equal(extractJsonBody(req({ body: "true" })), true);
  assert.equal(extractJsonBody(req({ body: "null" })), null);
  assert.deepEqual(
    extractJsonBody(req({ body: '{"a":1}', headers: { "content-type": "text/plain" } })),
    { a: 1 },
  );
});

function normalizeProblem(body: string): string {
  return body.replace(/"requestId":"[^"]*"/, '"requestId":"req_test"');
}

test("extractor errors on the wire: problem shape, details never", async () => {
  const app = createApp({ name: "extract-wire" }, { logSink: () => {} });
  app.router.get("/q", (r) => jsonResponse(200, extractQuery(r, s.object({}))));
  app.router.post("/j", (r) =>
    jsonResponse(200, extractJsonBody(r, s.object({ name: s.string() })) as object),
  );
  app.start();
  const server = await serve(app, {});
  try {
    const base = `http://127.0.0.1:${server.port}`;
    const badQuery = await fetch(`${base}/q?a=%zz`);
    assert.equal(badQuery.status, 400);
    assert.equal(
      normalizeProblem(await badQuery.text()),
      '{"type":"about:blank","title":"Bad Request","status":400,"detail":"Invalid query string.","code":"http.bad_request","requestId":"req_test"}',
    );
    const badJson = await fetch(`${base}/j`, { method: "POST", body: "{" });
    assert.equal(badJson.status, 400);
    assert.equal(
      normalizeProblem(await badJson.text()),
      '{"type":"about:blank","title":"Bad Request","status":400,"detail":"Request body must be valid JSON.","code":"http.bad_request","requestId":"req_test"}',
    );
    // BOM body: preserved by the decoder, rejected as invalid JSON,
    // exactly like Rust (Cue, msg 368; FireFox, msg 366).
    const bomJson = await fetch(`${base}/j`, {
      method: "POST",
      body: new Uint8Array([0xef, 0xbb, 0xbf, 0x7b, 0x7d]),
    });
    assert.equal(bomJson.status, 400);
    assert.equal(
      normalizeProblem(await bomJson.text()),
      '{"type":"about:blank","title":"Bad Request","status":400,"detail":"Request body must be valid JSON.","code":"http.bad_request","requestId":"req_test"}',
    );
    const mismatch = await fetch(`${base}/j`, {
      method: "POST",
      body: '{"name":1}',
    });
    assert.equal(mismatch.status, 422);
    const mismatchBody = await mismatch.text();
    assert.ok(mismatchBody.includes('"code":"validation.failed"'));
    assert.ok(!mismatchBody.includes("details"));
    assert.ok(!mismatchBody.includes("reason"));
  } finally {
    await server.stop();
    app.stop();
  }
});
