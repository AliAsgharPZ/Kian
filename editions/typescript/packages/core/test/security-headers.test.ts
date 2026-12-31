import assert from "node:assert/strict";
import test from "node:test";
import {
  BUILTIN_CAPABILITIES,
  builtinRegistry,
  errorStatus,
  KianError,
  Router,
  securityHeaders,
  securityHeadersMiddleware,
} from "../src/index.ts";

// Shared golden vector: byte-identical to the Rust edition test.
const GOLDEN = `{
  "content-security-policy": "frame-ancestors 'none'",
  "cross-origin-opener-policy": "same-origin",
  "cross-origin-resource-policy": "same-origin",
  "referrer-policy": "no-referrer",
  "x-content-type-options": "nosniff",
  "x-frame-options": "DENY"
}`;

test("security headers golden: defaults byte-identical", () => {
  assert.equal(JSON.stringify(securityHeaders(), null, 2), GOLDEN);
  assert.equal(JSON.stringify(securityHeaders({}), null, 2), GOLDEN);
});

test("security headers middleware: applied to any method/status, sorted defaults", async () => {
  const router = new Router();
  router.use(securityHeadersMiddleware());
  router.post("/x", () => ({ status: 201, headers: {}, body: "hi" }));
  router.get("/missing-ish", () => ({ status: 404, headers: {}, body: "no" }));
  const post = await router.dispatch({ method: "POST", path: "/x" });
  assert.equal(post.status, 201);
  assert.equal(post.headers["x-content-type-options"], "nosniff");
  assert.equal(post.headers["x-frame-options"], "DENY");
  assert.equal(post.headers["strict-transport-security"], undefined);
  const get = await router.dispatch({ method: "GET", path: "/missing-ish" });
  assert.equal(get.status, 404);
  assert.equal(get.headers["referrer-policy"], "no-referrer");
});

test("security headers: handler-set headers never overwritten (any case)", async () => {
  const router = new Router();
  router.use(securityHeadersMiddleware());
  router.get("/x", () => ({
    status: 200,
    headers: { "X-Frame-Options": "SAMEORIGIN", "referrer-policy": "origin" },
    body: "hi",
  }));
  const res = await router.dispatch({ method: "GET", path: "/x" });
  assert.equal(res.headers["X-Frame-Options"], "SAMEORIGIN");
  assert.equal(res.headers["x-frame-options"], undefined);
  assert.equal(res.headers["referrer-policy"], "origin");
  assert.equal(res.headers["x-content-type-options"], "nosniff");
});

test("security headers: configure, omit with false, opt-in HSTS/permissions, extra", () => {
  const resolved = securityHeaders({
    xFrameOptions: "SAMEORIGIN",
    contentSecurityPolicy: "default-src 'self'; frame-ancestors 'self'",
    referrerPolicy: false,
    strictTransportSecurity: "max-age=63072000; includeSubDomains",
    permissionsPolicy: "camera=(), microphone=()",
    extraHeaders: { "X-Custom-Flag": "on" },
  });
  assert.equal(resolved["x-frame-options"], "SAMEORIGIN");
  assert.equal(
    resolved["content-security-policy"],
    "default-src 'self'; frame-ancestors 'self'",
  );
  assert.equal(resolved["referrer-policy"], undefined);
  assert.equal(
    resolved["strict-transport-security"],
    "max-age=63072000; includeSubDomains",
  );
  assert.equal(resolved["permissions-policy"], "camera=(), microphone=()");
  assert.equal(resolved["x-custom-flag"], "on");
  assert.deepEqual(Object.keys(resolved), [...Object.keys(resolved)].sort());
});

test("security headers invalid: security_headers.invalid with details.key", () => {
  const cases: Array<[Record<string, unknown>, string]> = [
    [{ xFrameOptions: "ALLOWALL" }, "xFrameOptions"],
    [{ xContentTypeOptions: "sniff" }, "xContentTypeOptions"],
    [{ referrerPolicy: "sometimes" }, "referrerPolicy"],
    [{ crossOriginOpenerPolicy: "cross-origin" }, "crossOriginOpenerPolicy"],
    [{ contentSecurityPolicy: "a\r\nb" }, "contentSecurityPolicy"],
    [{ strictTransportSecurity: "" }, "strictTransportSecurity"],
    [{ permissionsPolicy: "x".repeat(513) }, "permissionsPolicy"],
    [{ extraHeaders: { "bad name": "v" } }, "extraHeaders"],
    [{ extraHeaders: { "X-Frame-Options": "DENY" } }, "extraHeaders"],
    [{ extraHeaders: { "x-a": "1", "X-A": "2" } }, "extraHeaders"],
    [{ extraHeaders: { "x-a": "a\nb" } }, "extraHeaders"],
  ];
  for (const [options, key] of cases) {
    assert.throws(
      () => securityHeadersMiddleware(options as never),
      (err: unknown) =>
        err instanceof KianError &&
        err.code === "security_headers.invalid" &&
        err.details["key"] === key,
    );
  }
});

test("security headers capability and error status", () => {
  assert.ok(BUILTIN_CAPABILITIES.includes("http.security_headers"));
  assert.equal(builtinRegistry().has("http.security_headers"), true);
  assert.equal(errorStatus("security_headers.invalid"), 400);
});
