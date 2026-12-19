import { test } from "node:test";
import assert from "node:assert/strict";
import {
  Router,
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
  assert.deepEqual(query(req({ path: "/x" })), {});
  assert.deepEqual(
    query(req({ path: "/x?a=1&b=hello+world&c=%D8%B3%D9%84%D8%A7%D9%85&a=2&bare&&d=" })),
    { a: "2", b: "hello world", c: "سلام", bare: "", d: "" },
  );
  assert.deepEqual(query(req({ path: "/x?a=%zz&b=%FF" })), {
    a: "%zz",
    b: "�",
  });
});

test("header lookup case-insensitive, first wins", () => {
  const r = req({ headers: { "X-Token": "first", "x-token": "second" } });
  assert.equal(header(r, "x-TOKEN"), "first");
  assert.equal(header(r, "missing"), undefined);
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
