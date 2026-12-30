import assert from "node:assert/strict";
import test from "node:test";
import {
  BUILTIN_CAPABILITIES,
  builtinRegistry,
  corsMiddleware,
  createCors,
  errorStatus,
  KianError,
  Router,
} from "../src/index.ts";

function codeOf(fn: () => unknown): KianError {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError);
    return err;
  }
  assert.fail("expected throw");
}

const POLICY = {
  origins: ["https://app.example.com", "https://admin.example.com"],
  credentials: true,
  methods: ["POST", "GET"],
  allowedHeaders: ["X-Token", "Content-Type"],
  exposedHeaders: ["X-Total"],
  maxAgeSeconds: 3600,
};

// Shared golden vector: byte-identical to the Rust edition test.
const GOLDEN = `{
  "preflight": {
    "status": 204,
    "headers": {
      "access-control-allow-credentials": "true",
      "access-control-allow-headers": "content-type, x-token",
      "access-control-allow-methods": "GET, POST",
      "access-control-allow-origin": "https://app.example.com",
      "access-control-max-age": "3600",
      "vary": "Origin, Access-Control-Request-Method, Access-Control-Request-Headers"
    },
    "body": ""
  },
  "actual": {
    "access-control-allow-credentials": "true",
    "access-control-allow-origin": "https://app.example.com",
    "access-control-expose-headers": "x-total",
    "vary": "Origin"
  }
}`;

test("cors golden: preflight + actual headers byte-identical", () => {
  const policy = createCors(POLICY);
  const preflight = policy.preflightResponse({
    method: "OPTIONS",
    headers: {
      Origin: "https://app.example.com",
      "Access-Control-Request-Method": "POST",
      "Access-Control-Request-Headers": "content-type, x-token",
    },
  });
  const actual = policy.actualHeaders({
    method: "GET",
    headers: { origin: "https://app.example.com" },
  });
  assert.equal(JSON.stringify({ preflight, actual }, null, 2), GOLDEN);
});

test("cors defaults: sorted methods, max-age 600, no credentials", () => {
  const policy = createCors({ origins: ["https://a.example"] });
  assert.deepEqual(policy.methods, ["DELETE", "GET", "HEAD", "PATCH", "POST", "PUT"]);
  assert.equal(policy.maxAgeSeconds, 600);
  assert.equal(policy.credentials, false);
  const res = policy.preflightResponse({
    method: "options",
    headers: { origin: "https://a.example", "access-control-request-method": "patch" },
  });
  assert.equal(res?.status, 204);
  assert.equal(res?.headers["access-control-max-age"], "600");
  assert.equal(res?.headers["access-control-allow-credentials"], undefined);
  assert.equal(res?.headers["access-control-allow-headers"], undefined);
});

test("cors wildcard: ACAO *, exposed headers, no vary-origin echo", () => {
  const policy = createCors({ origins: ["*"], exposedHeaders: ["X-Total"] });
  assert.deepEqual(
    policy.actualHeaders({ method: "GET", headers: { origin: "https://x.example" } }),
    {
      "access-control-allow-origin": "*",
      "access-control-expose-headers": "x-total",
      vary: "Origin",
    },
  );
});

test("cors no Origin: no headers, not preflight, middleware passes through", async () => {
  const policy = createCors({ origins: ["https://a.example"] });
  assert.deepEqual(policy.actualHeaders({ method: "GET" }), {});
  assert.equal(policy.isPreflight({ method: "OPTIONS", headers: {} }), false);
  assert.equal(
    policy.preflightResponse({
      method: "OPTIONS",
      headers: { "access-control-request-method": "GET" },
    }),
    null,
  );
  const router = new Router();
  router.use(corsMiddleware({ origins: ["https://a.example"] }));
  router.get("/x", () => ({ status: 200, headers: {}, body: "ok" }));
  const res = await router.dispatch({ method: "GET", path: "/x" });
  assert.deepEqual(res.headers, {});
  assert.equal(res.body, "ok");
});

test("cors disallowed origin: actual gets vary only, preflight 204 vary only", () => {
  const policy = createCors(POLICY);
  assert.deepEqual(
    policy.actualHeaders({ method: "GET", headers: { origin: "https://evil.example" } }),
    { vary: "Origin" },
  );
  const res = policy.preflightResponse({
    method: "OPTIONS",
    headers: {
      origin: "https://evil.example",
      "access-control-request-method": "GET",
    },
  });
  assert.deepEqual(res, {
    status: 204,
    headers: {
      vary: "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
    },
    body: "",
  });
});

test("cors preflight denied: method or header not allowed", () => {
  const policy = createCors(POLICY);
  const base = { origin: "https://app.example.com" };
  const badMethod = policy.preflightResponse({
    method: "OPTIONS",
    headers: { ...base, "access-control-request-method": "DELETE" },
  });
  assert.equal(badMethod?.headers["access-control-allow-origin"], undefined);
  const badHeader = policy.preflightResponse({
    method: "OPTIONS",
    headers: {
      ...base,
      "access-control-request-method": "GET",
      "access-control-request-headers": "x-secret",
    },
  });
  assert.equal(badHeader?.headers["access-control-allow-origin"], undefined);
});

test("cors middleware: preflight short-circuits, actual merges and wins", async () => {
  const router = new Router();
  let handlerCalls = 0;
  router.use(corsMiddleware(POLICY));
  router.add("OPTIONS", "/items", () => {
    handlerCalls++;
    return { status: 200, headers: {}, body: "handler" };
  });
  router.get("/items", () => ({
    status: 200,
    headers: { "Access-Control-Allow-Origin": "https://wrong.example", "x-keep": "1" },
    body: "items",
  }));
  const pre = await router.dispatch({
    method: "OPTIONS",
    path: "/items",
    headers: {
      origin: "https://app.example.com",
      "access-control-request-method": "POST",
    },
  });
  assert.equal(pre.status, 204);
  assert.equal(handlerCalls, 0);
  const actual = await router.dispatch({
    method: "GET",
    path: "/items",
    headers: { origin: "https://app.example.com" },
  });
  assert.equal(actual.headers["access-control-allow-origin"], "https://app.example.com");
  assert.equal(actual.headers["Access-Control-Allow-Origin"], undefined);
  assert.equal(actual.headers["x-keep"], "1");
});

test("cors invalid config: cors.invalid with details.key", () => {
  const cases: [unknown, string][] = [
    [null, "options"],
    [{}, "origins"],
    [{ origins: [] }, "origins"],
    [{ origins: ["https://a.example/path"] }, "origins"],
    [{ origins: ["ftp://a.example"] }, "origins"],
    [{ origins: ["https://a.example:99999"] }, "origins"],
    [{ origins: ["https://a.example", "https://A.example"] }, "origins"],
    [{ origins: ["*"], credentials: true }, "origins"],
    [{ origins: ["https://a.example"], credentials: "yes" }, "credentials"],
    [{ origins: ["https://a.example"], methods: [] }, "methods"],
    [{ origins: ["https://a.example"], methods: ["get", "GET"] }, "methods"],
    [{ origins: ["https://a.example"], methods: ["GE T"] }, "methods"],
    [{ origins: ["https://a.example"], allowedHeaders: ["x token"] }, "allowedHeaders"],
    [{ origins: ["https://a.example"], exposedHeaders: ["x-a", "X-A"] }, "exposedHeaders"],
    [{ origins: ["https://a.example"], maxAgeSeconds: -1 }, "maxAgeSeconds"],
    [{ origins: ["https://a.example"], maxAgeSeconds: 86401 }, "maxAgeSeconds"],
    [{ origins: ["https://a.example"], maxAgeSeconds: 1.5 }, "maxAgeSeconds"],
  ];
  for (const [options, key] of cases) {
    const err = codeOf(() => createCors(options as never));
    assert.equal(err.code, "cors.invalid");
    assert.equal(err.details.key, key);
  }
});

test("cors null origin only when explicitly allowlisted", () => {
  const denied = createCors({ origins: ["https://a.example"] });
  assert.deepEqual(
    denied.actualHeaders({ method: "GET", headers: { origin: "null" } }),
    { vary: "Origin" },
  );
  const allowed = createCors({ origins: ["null"] });
  assert.equal(
    allowed.actualHeaders({ method: "GET", headers: { origin: "null" } })[
      "access-control-allow-origin"
    ],
    "null",
  );
});

test("cors capability and error status", () => {
  assert.ok(BUILTIN_CAPABILITIES.includes("cors.middleware"));
  assert.equal(builtinRegistry().has("cors.middleware"), true);
  assert.equal(errorStatus("cors.invalid"), 400);
});
