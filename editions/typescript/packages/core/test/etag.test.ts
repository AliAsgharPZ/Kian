import assert from "node:assert/strict";
import test from "node:test";
import {
  BUILTIN_CAPABILITIES,
  builtinRegistry,
  errorStatus,
  etagFor,
  etagMatches,
  etagMiddleware,
  KianError,
  Router,
} from "../src/index.ts";

// Shared golden vector: byte-identical to the Rust edition test.
const GOLDEN = `{
  "etag": "\\"a430d84680aabd0b-5\\"",
  "status": 304,
  "headers": {
    "cache-control": "public, max-age=60",
    "etag": "\\"a430d84680aabd0b-5\\""
  },
  "body": ""
}`;

test("etag golden: etag value + 304 response byte-identical", async () => {
  const router = new Router();
  router.use(etagMiddleware({ cacheControl: "public, max-age=60" }));
  router.get("/hello", () => ({
    status: 200,
    headers: { "content-type": "text/plain" },
    body: "hello",
  }));
  const first = await router.dispatch({ method: "GET", path: "/hello" });
  assert.equal(first.status, 200);
  assert.equal(first.headers["etag"], '"a430d84680aabd0b-5"');
  const second = await router.dispatch({
    method: "GET",
    path: "/hello",
    headers: { "if-none-match": first.headers["etag"] as string },
  });
  const headers = Object.fromEntries(
    Object.entries(second.headers).sort(([a], [b]) => (a < b ? -1 : 1)),
  );
  assert.equal(
    JSON.stringify({ etag: etagFor("hello"), status: second.status, headers, body: second.body }, null, 2),
    GOLDEN,
  );
});

test("etag values: empty, json and utf-8 bodies deterministic", () => {
  assert.equal(etagFor(""), '"cbf29ce484222325-0"');
  assert.equal(etagFor('{"ok":true}'), '"1b4b9c59b3854dc5-11"');
  assert.equal(etagFor("سلام"), '"c8636eb4851a0976-8"');
  assert.notEqual(etagFor("hello"), etagFor("hellp"));
});

test("etag matches: weak, list, star, malformed", () => {
  const etag = etagFor("hello");
  assert.equal(etagMatches(etag, etag), true);
  assert.equal(etagMatches(`W/${etag}`, etag), true);
  assert.equal(etagMatches(`"other", ${etag}`, etag), true);
  assert.equal(etagMatches("*", etag), true);
  assert.equal(etagMatches('"other"', etag), false);
  assert.equal(etagMatches("", etag), false);
  assert.equal(etagMatches(undefined, etag), false);
  assert.equal(etagMatches("garbage,,", etag), false);
});

test("etag middleware: non-GET and non-200 pass through untouched", async () => {
  const router = new Router();
  router.use(etagMiddleware({ cacheControl: "public" }));
  router.post("/x", () => ({ status: 200, headers: {}, body: "hi" }));
  router.get("/missing-ish", () => ({ status: 404, headers: {}, body: "no" }));
  const post = await router.dispatch({
    method: "POST",
    path: "/x",
    headers: { "if-none-match": "*" },
  });
  assert.equal(post.status, 200);
  assert.equal(post.headers["etag"], undefined);
  const get = await router.dispatch({
    method: "GET",
    path: "/missing-ish",
    headers: { "if-none-match": "*" },
  });
  assert.equal(get.status, 404);
  assert.equal(get.headers["etag"], undefined);
});

test("etag middleware: handler etag and cache-control respected", async () => {
  const router = new Router();
  router.use(etagMiddleware({ cacheControl: "public" }));
  router.get("/x", () => ({
    status: 200,
    headers: { etag: '"custom"', "cache-control": "private" },
    body: "hi",
  }));
  const res = await router.dispatch({
    method: "GET",
    path: "/x",
    headers: { "if-none-match": 'W/"custom"' },
  });
  assert.equal(res.status, 304);
  assert.equal(res.headers["etag"], '"custom"');
  assert.equal(res.headers["cache-control"], "private");
});

test("etag invalid cacheControl: etag.invalid with details.key", () => {
  for (const cacheControl of ["", "  ", "a\r\nb", "x".repeat(257)]) {
    assert.throws(
      () => etagMiddleware({ cacheControl }),
      (err: unknown) =>
        err instanceof KianError &&
        err.code === "etag.invalid" &&
        err.details["key"] === "cacheControl",
    );
  }
});

test("etag capability and error status", () => {
  assert.ok(BUILTIN_CAPABILITIES.includes("http.etag"));
  assert.equal(builtinRegistry().has("http.etag"), true);
  assert.equal(errorStatus("etag.invalid"), 400);
});
