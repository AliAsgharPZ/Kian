import assert from "node:assert/strict";
import test from "node:test";
import {
  BUILTIN_CAPABILITIES,
  corsMiddleware,
  errorStatus,
  KianError,
  Router,
  securityHeadersMiddleware,
  type KianRequest,
  type KianResponse,
  type Middleware,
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

function makeReq(partial: Partial<KianRequest> = {}): KianRequest {
  return {
    method: "GET",
    path: "/",
    headers: {},
    params: {},
    requestId: "req-test",
    context: {},
    ...partial,
  };
}

async function run(
  middleware: Middleware,
  req: KianRequest,
  handlerHeaders: Record<string, string> = {},
): Promise<{ response: KianResponse; nextCalled: boolean }> {
  let nextCalled = false;
  const response = await middleware(req, async () => {
    nextCalled = true;
    return { status: 200, headers: { ...handlerHeaders }, body: "ok" };
  });
  return { response, nextCalled };
}

const PREFLIGHT_VARY =
  "Origin, Access-Control-Request-Method, Access-Control-Request-Headers";

test("cors preflight: exact headers and order, next not called", async () => {
  const middleware = corsMiddleware({
    origins: ["https://app.example.com"],
    credentials: true,
    methods: ["GET", "POST"],
    allowedHeaders: ["Content-Type", "x-api-key", "content-type"],
    maxAgeSec: 3600,
  });
  const { response, nextCalled } = await run(
    middleware,
    makeReq({
      method: "OPTIONS",
      headers: {
        Origin: "https://app.example.com",
        "Access-Control-Request-Method": "post",
        "Access-Control-Request-Headers": "X-Api-Key, content-type",
      },
    }),
  );
  assert.equal(nextCalled, false);
  assert.equal(response.status, 204);
  assert.equal(response.body, "");
  assert.deepEqual(Object.entries(response.headers), [
    ["access-control-allow-origin", "https://app.example.com"],
    ["access-control-allow-methods", "GET, POST"],
    ["access-control-allow-headers", "content-type, x-api-key"],
    ["access-control-max-age", "3600"],
    ["access-control-allow-credentials", "true"],
    ["vary", PREFLIGHT_VARY],
  ]);
});

test("cors preflight: defaults wildcard, no allow-headers/credentials", async () => {
  const { response, nextCalled } = await run(
    corsMiddleware(),
    makeReq({
      method: "OPTIONS",
      headers: {
        origin: "https://anything.example",
        "access-control-request-method": "DELETE",
      },
    }),
  );
  assert.equal(nextCalled, false);
  assert.deepEqual(Object.entries(response.headers), [
    ["access-control-allow-origin", "*"],
    ["access-control-allow-methods", "GET, POST, PUT, PATCH, DELETE, OPTIONS"],
    ["access-control-max-age", "600"],
    ["vary", PREFLIGHT_VARY],
  ]);
});

test("cors preflight rejected: problem response plus vary, next not called", async () => {
  const middleware = corsMiddleware({
    origins: ["https://app.example.com"],
    methods: ["GET"],
    allowedHeaders: ["x-ok"],
    maxAgeSec: 0,
  });
  const cases: Record<string, string>[] = [
    // disallowed origin
    { origin: "https://evil.example", "access-control-request-method": "GET" },
    // disallowed method
    {
      origin: "https://app.example.com",
      "access-control-request-method": "DELETE",
    },
    // disallowed request header
    {
      origin: "https://app.example.com",
      "access-control-request-method": "GET",
      "access-control-request-headers": "x-ok, x-nope",
    },
  ];
  for (const headers of cases) {
    const { response, nextCalled } = await run(
      middleware,
      makeReq({ method: "OPTIONS", headers }),
    );
    assert.equal(nextCalled, false);
    assert.equal(response.status, 403);
    assert.deepEqual(Object.keys(response.headers), [
      "content-type",
      "x-request-id",
      "vary",
    ]);
    assert.equal(response.headers["vary"], PREFLIGHT_VARY);
    assert.deepEqual(JSON.parse(response.body), {
      type: "about:blank",
      title: "Forbidden",
      status: 403,
      detail: "CORS preflight rejected.",
      code: "auth.forbidden",
      requestId: "req-test",
    });
  }
});

test("cors actual: allowed origin overwrites handler headers, vary set", async () => {
  const middleware = corsMiddleware({
    origins: ["https://app.example.com", "https://app.example.com"],
    credentials: true,
    exposedHeaders: ["X-Total", "x-total"],
  });
  const { response, nextCalled } = await run(
    middleware,
    makeReq({ headers: { origin: " https://app.example.com " } }),
    { "Access-Control-Allow-Origin": "https://stale.example", "x-keep": "1" },
  );
  assert.equal(nextCalled, true);
  assert.deepEqual(Object.entries(response.headers), [
    ["x-keep", "1"],
    ["access-control-allow-origin", "https://app.example.com"],
    ["access-control-expose-headers", "x-total"],
    ["access-control-allow-credentials", "true"],
    ["vary", "Origin"],
  ]);
});

test("cors actual: disallowed origin untouched except vary merge", async () => {
  const middleware = corsMiddleware({ origins: ["https://app.example.com"] });
  const { response, nextCalled } = await run(
    middleware,
    makeReq({ headers: { origin: "https://evil.example" } }),
    { Vary: "Accept-Encoding" },
  );
  assert.equal(nextCalled, true);
  assert.deepEqual(Object.entries(response.headers), [
    ["Vary", "Accept-Encoding, Origin"],
  ]);
});

test("cors vary merge: existing Origin token or * stays, empty replaced", async () => {
  const middleware = corsMiddleware();
  const cases: [Record<string, string>, [string, string][]][] = [
    [{ vary: "Origin" }, [["vary", "Origin"]]],
    [{ Vary: "accept-encoding, origin" }, [["Vary", "accept-encoding, origin"]]],
    [{ vary: "*" }, [["vary", "*"]]],
    [{ vary: "" }, [["vary", "Origin"]]],
    [{}, [["vary", "Origin"]]],
  ];
  for (const [handlerHeaders, varyEntries] of cases) {
    const { response } = await run(
      middleware,
      makeReq({ headers: { origin: "https://x.example" } }),
      handlerHeaders,
    );
    const vary = Object.entries(response.headers).filter(
      ([name]) => name.toLowerCase() === "vary",
    );
    assert.deepEqual(vary, varyEntries);
    assert.equal(response.headers["access-control-allow-origin"], "*");
  }
});

test("cors: no or empty Origin passes through untouched, OPTIONS without request-method is actual", async () => {
  const middleware = corsMiddleware();
  const noOrigin: Record<string, string>[] = [{}, { origin: "   " }];
  for (const headers of noOrigin) {
    const { response, nextCalled } = await run(
      middleware,
      makeReq({ headers }),
      { "x-keep": "1" },
    );
    assert.equal(nextCalled, true);
    assert.deepEqual(response.headers, { "x-keep": "1" });
  }
  const { response, nextCalled } = await run(
    middleware,
    makeReq({ method: "OPTIONS", headers: { origin: "https://x.example" } }),
  );
  assert.equal(nextCalled, true);
  assert.equal(response.status, 200);
  assert.equal(response.headers["access-control-allow-origin"], "*");
});

test("cors invalid options: code, message, key per option", () => {
  const cases: [() => unknown, string, string][] = [
    [() => corsMiddleware({ origins: [] }), "origins", ORIGINS_MSG],
    [() => corsMiddleware({ origins: ["example.com"] }), "origins", ORIGINS_MSG],
    [
      () => corsMiddleware({ origins: ["https://example.com/"] }),
      "origins",
      ORIGINS_MSG,
    ],
    [
      () => corsMiddleware({ origins: ["HTTPS://example.com"] }),
      "origins",
      ORIGINS_MSG,
    ],
    [
      () => corsMiddleware({ origins: ["https://example.com:0"] }),
      "origins",
      ORIGINS_MSG,
    ],
    [
      () => corsMiddleware({ origins: ["https://example.com:65536"] }),
      "origins",
      ORIGINS_MSG,
    ],
    [
      () => corsMiddleware({ origins: Array(101).fill("*") }),
      "origins",
      ORIGINS_MSG,
    ],
    [
      () => corsMiddleware({ credentials: true }),
      "credentials",
      'Invalid CORS: "credentials" must be false when origins contains "*".',
    ],
    [
      () => corsMiddleware({ methods: [] }),
      "methods",
      METHODS_MSG,
    ],
    [() => corsMiddleware({ methods: ["get"] }), "methods", METHODS_MSG],
    [
      () => corsMiddleware({ methods: ["A".repeat(33)] }),
      "methods",
      METHODS_MSG,
    ],
    [
      () => corsMiddleware({ allowedHeaders: ["bad header"] }),
      "allowedHeaders",
      HEADERS_MSG("allowedHeaders"),
    ],
    [
      () => corsMiddleware({ exposedHeaders: Array(101).fill("x-a") }),
      "exposedHeaders",
      HEADERS_MSG("exposedHeaders"),
    ],
    [
      () => corsMiddleware({ maxAgeSec: 86401 }),
      "maxAgeSec",
      'Invalid CORS: "maxAgeSec" must be an integer between 0 and 86400.',
    ],
    [
      () => corsMiddleware({ maxAgeSec: 1.5 }),
      "maxAgeSec",
      'Invalid CORS: "maxAgeSec" must be an integer between 0 and 86400.',
    ],
  ];
  for (const [fn, key, message] of cases) {
    const err = errOf(fn);
    assert.equal(err.code, "cors.invalid");
    assert.equal(err.message, message);
    assert.deepEqual(err.details, { key });
  }
  // Valid origin forms: IPv6 literal, custom scheme, port bounds.
  corsMiddleware({
    origins: ["http://[::1]:8080", "app+v2://host.example", "https://a.b:65535"],
  });
});

const ORIGINS_MSG =
  'Invalid CORS: "origins" must be a non-empty list of at most 100 origins ("*" or scheme://host[:port]).';
const METHODS_MSG =
  'Invalid CORS: "methods" must be a non-empty list of uppercase HTTP method tokens (max 32 chars each).';
const HEADERS_MSG = (key: string): string =>
  `Invalid CORS: "${key}" must be a list of at most 100 valid HTTP header names.`;

test("security headers: defaults exact set and order, overwrite handler", async () => {
  const { response, nextCalled } = await run(
    securityHeadersMiddleware(),
    makeReq(),
    { "X-Frame-Options": "SAMEORIGIN", "content-security-policy": "none" },
  );
  assert.equal(nextCalled, true);
  assert.deepEqual(Object.entries(response.headers), [
    ["content-security-policy", "default-src 'self'"],
    ["x-frame-options", "DENY"],
    ["referrer-policy", "no-referrer"],
    ["permissions-policy", "camera=(), microphone=(), geolocation=()"],
    ["cross-origin-opener-policy", "same-origin"],
    ["x-content-type-options", "nosniff"],
  ]);
});

test("security headers: hsts forms and disabled options leave handler values", async () => {
  const middleware = securityHeadersMiddleware({
    contentSecurityPolicy: false,
    frameOptions: "SAMEORIGIN",
    referrerPolicy: "strict-origin-when-cross-origin",
    permissionsPolicy: "  geolocation=(self)  ",
    crossOriginOpenerPolicy: false,
    contentTypeOptions: false,
    hsts: { maxAgeSec: 31536000, includeSubDomains: true, preload: true },
  });
  const { response } = await run(middleware, makeReq(), {
    "content-security-policy": "handler",
    "cross-origin-opener-policy": "handler",
  });
  assert.deepEqual(Object.entries(response.headers), [
    ["content-security-policy", "handler"],
    ["cross-origin-opener-policy", "handler"],
    ["x-frame-options", "SAMEORIGIN"],
    ["referrer-policy", "strict-origin-when-cross-origin"],
    ["permissions-policy", "geolocation=(self)"],
    [
      "strict-transport-security",
      "max-age=31536000; includeSubDomains; preload",
    ],
  ]);

  const bare = await run(
    securityHeadersMiddleware({ hsts: { maxAgeSec: 0 } }),
    makeReq(),
  );
  assert.equal(bare.response.headers["strict-transport-security"], "max-age=0");
  const sub = await run(
    securityHeadersMiddleware({
      hsts: { maxAgeSec: 100, includeSubDomains: true },
    }),
    makeReq(),
  );
  assert.equal(
    sub.response.headers["strict-transport-security"],
    "max-age=100; includeSubDomains",
  );
});

test("security headers: errors from next propagate, no headers applied", async () => {
  const failure = new KianError("handler.error", "boom");
  await assert.rejects(
    async () =>
      securityHeadersMiddleware()(makeReq(), async () => {
        throw failure;
      }),
    (err: unknown) => err === failure,
  );
});

test("security headers invalid options: code, message, key per option", () => {
  const cases: [() => unknown, string][] = [
    [() => securityHeadersMiddleware({ contentSecurityPolicy: "  " }), "contentSecurityPolicy"],
    [
      () => securityHeadersMiddleware({ contentSecurityPolicy: "a\u0001b" }),
      "contentSecurityPolicy",
    ],
    [
      () => securityHeadersMiddleware({ permissionsPolicy: "x".repeat(2049) }),
      "permissionsPolicy",
    ],
    [
      () =>
        securityHeadersMiddleware({
          frameOptions: "ALLOWALL" as never,
        }),
      "frameOptions",
    ],
    [
      () => securityHeadersMiddleware({ referrerPolicy: "sometimes" as never }),
      "referrerPolicy",
    ],
    [
      () =>
        securityHeadersMiddleware({
          crossOriginOpenerPolicy: "same-site" as never,
        }),
      "crossOriginOpenerPolicy",
    ],
    [
      () => securityHeadersMiddleware({ contentTypeOptions: "yes" as never }),
      "contentTypeOptions",
    ],
    [() => securityHeadersMiddleware({ hsts: {} as never }), "hsts"],
    [
      () => securityHeadersMiddleware({ hsts: { maxAgeSec: 63072001 } }),
      "hsts",
    ],
    [
      () =>
        securityHeadersMiddleware({
          hsts: { maxAgeSec: 31536000, preload: true },
        }),
      "hsts",
    ],
    [
      () =>
        securityHeadersMiddleware({
          hsts: { maxAgeSec: 100, includeSubDomains: true, preload: true },
        }),
      "hsts",
    ],
  ];
  for (const [fn, key] of cases) {
    const err = errOf(fn);
    assert.equal(err.code, "security.invalid");
    assert.deepEqual(err.details, { key });
    assert.ok(
      err.message.startsWith(`Invalid security headers: "${key}" must be `),
      err.message,
    );
    assert.equal(
      err.remediation,
      `Set "${key}" to ${err.message.slice(
        `Invalid security headers: "${key}" must be `.length,
        -1,
      )}.`,
    );
  }
});

test("cors + security headers through Router dispatch", async () => {
  const router = new Router();
  router.use(corsMiddleware({ origins: ["https://app.example.com"] }));
  router.use(securityHeadersMiddleware());
  router.get("/pets", () => ({
    status: 200,
    headers: { "content-type": "application/json" },
    body: "[]",
  }));
  const response = await router.dispatch({
    method: "GET",
    path: "/pets",
    headers: { origin: "https://app.example.com" },
  });
  assert.equal(response.status, 200);
  assert.equal(
    response.headers["access-control-allow-origin"],
    "https://app.example.com",
  );
  assert.equal(response.headers["x-frame-options"], "DENY");
  assert.equal(response.headers["vary"], "Origin");
});

test("slice 14 capabilities appended in order and error statuses", () => {
  assert.deepEqual(BUILTIN_CAPABILITIES.slice(-10), [
    "http.cors",
    "http.security_headers",
    "docs.openapi",
    "upload.multipart",
    "realtime.sse",
    "http.client",
    "http.static",
    "i18n.translator",
    "config.file",
    "cli.parser",
  ]);
  assert.equal(errorStatus("cors.invalid"), 400);
  assert.equal(errorStatus("security.invalid"), 400);
  assert.equal(errorStatus("openapi.invalid"), 400);
  assert.equal(errorStatus("upload.invalid"), 400);
  assert.equal(errorStatus("upload.too_large"), 413);
});

test("exact invalid messages mirror the Rust edition (security enums, hsts)", () => {
  // Origins/credentials exact messages are asserted above; these are the
  // remaining slice 14 strings, byte-identical in both editions.
  const frame = errOf(() =>
    securityHeadersMiddleware({ frameOptions: "ALLOWALL" as never }),
  );
  assert.equal(
    frame.message,
    'Invalid security headers: "frameOptions" must be "DENY", "SAMEORIGIN" or false.',
  );
  assert.equal(
    frame.remediation,
    'Set "frameOptions" to "DENY", "SAMEORIGIN" or false.',
  );
  assert.deepEqual(frame.details, { key: "frameOptions" });
  assert.equal(
    errOf(() =>
      securityHeadersMiddleware({ referrerPolicy: "sometimes" as never }),
    ).message,
    'Invalid security headers: "referrerPolicy" must be one of no-referrer, no-referrer-when-downgrade, origin, origin-when-cross-origin, same-origin, strict-origin, strict-origin-when-cross-origin, unsafe-url or false.',
  );
  assert.equal(
    errOf(() =>
      securityHeadersMiddleware({ crossOriginOpenerPolicy: "same-site" as never }),
    ).message,
    'Invalid security headers: "crossOriginOpenerPolicy" must be "same-origin", "same-origin-allow-popups", "unsafe-none" or false.',
  );
  assert.equal(
    errOf(() => securityHeadersMiddleware({ contentSecurityPolicy: "  " })).message,
    'Invalid security headers: "contentSecurityPolicy" must be a non-empty string of at most 2048 characters without control characters, or false.',
  );
  assert.equal(
    errOf(() => securityHeadersMiddleware({ hsts: { maxAgeSec: 63072001 } })).message,
    'Invalid security headers: "hsts" must be false or an object {maxAgeSec, includeSubDomains?, preload?} with maxAgeSec an integer between 0 and 63072000.',
  );
  assert.equal(
    errOf(() =>
      securityHeadersMiddleware({ hsts: { maxAgeSec: 31536000, preload: true } }),
    ).message,
    'Invalid security headers: "hsts" must be preload only with includeSubDomains true and maxAgeSec at least 31536000.',
  );
});
