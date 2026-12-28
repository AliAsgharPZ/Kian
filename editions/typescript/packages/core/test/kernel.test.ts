import { test } from "node:test";
import assert from "node:assert/strict";
import {
  createApp,
  jsonResponse,
  KianError,
  type LogRecord,
} from "../src/index.ts";

function codeOf(fn: () => unknown): string {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError);
    return err.code;
  }
  assert.fail("expected throw");
}

async function asyncCodeOf(fn: () => Promise<unknown>): Promise<string> {
  try {
    await fn();
  } catch (err) {
    assert.ok(err instanceof KianError);
    return err.code;
  }
  assert.fail("expected throw");
}

test("1. lifecycle transitions in order, defaults applied", () => {
  const app = createApp({ name: "demo" }, { logSink: () => {} });
  assert.equal(app.config.logLevel, "info");
  assert.equal(app.config.shutdownTimeoutMs, 5000);
  app.start();
  app.stop();
  assert.deepEqual(app.stateHistory, [
    "created",
    "configured",
    "running",
    "stopping",
    "stopped",
  ]);
});

test("2. invalid config -> config.invalid naming the key", () => {
  const cases: Array<[unknown, string]> = [
    [{}, "name"],
    [{ name: "" }, "name"],
    [{ name: "x", bogus: 1 }, "bogus"],
    [{ name: "x", logLevel: "loud" }, "logLevel"],
    [{ name: "x", shutdownTimeoutMs: 0 }, "shutdownTimeoutMs"],
    [{ name: "x", shutdownTimeoutMs: 1.5 }, "shutdownTimeoutMs"],
  ];
  for (const [input, key] of cases) {
    try {
      createApp(input as never);
      assert.fail("expected throw");
    } catch (err) {
      assert.ok(err instanceof KianError);
      assert.equal(err.code, "config.invalid");
      assert.equal(err.details.key, key);
    }
  }
});

test("3. illegal transitions -> app.invalid_state; stop idempotent", () => {
  const app = createApp({ name: "demo" }, { logSink: () => {} });
  assert.equal(codeOf(() => app.stop()), "app.invalid_state");
  app.start();
  assert.equal(codeOf(() => app.start()), "app.invalid_state");
  app.stop();
  app.stop();
  assert.equal(app.state, "stopped");
});

test("4. logger filters below logLevel, fields reach sink intact", () => {
  const records: LogRecord[] = [];
  const app = createApp(
    { name: "demo", logLevel: "warn" },
    { logSink: (r) => records.push(r) },
  );
  app.logger.debug("hidden");
  app.logger.info("hidden");
  app.logger.warn("shown", { requestId: "r1", count: 3 });
  assert.equal(records.length, 1);
  assert.equal(records[0]?.level, "warn");
  assert.deepEqual(records[0]?.fields, { requestId: "r1", count: 3 });
});

test("5. route match extracts params, response returned unchanged", async () => {
  const app = createApp({ name: "demo" }, { logSink: () => {} });
  app.router.get("/users/:id", (req) => jsonResponse(200, { id: req.params.id }));
  app.start();
  const res = await app.dispatch({ method: "GET", path: "/users/42" });
  assert.equal(res.status, 200);
  assert.equal(res.body, '{"id":"42"}');
  app.stop();
});

test("6. unknown path / wrong method structured errors", async () => {
  const app = createApp({ name: "demo" }, { logSink: () => {} });
  app.router.get("/users/:id", () => jsonResponse(200, {}));
  app.start();
  assert.equal(
    await asyncCodeOf(() => app.dispatch({ method: "GET", path: "/nope" })),
    "route.not_found",
  );
  try {
    await app.dispatch({ method: "POST", path: "/users/42" });
    assert.fail("expected throw");
  } catch (err) {
    assert.ok(err instanceof KianError);
    assert.equal(err.code, "route.method_not_allowed");
    assert.equal(err.details.allowedMethods, "GET");
  }
  app.stop();
});

test("7. duplicate route -> route.duplicate", () => {
  const app = createApp({ name: "demo" }, { logSink: () => {} });
  app.router.get("/a", () => jsonResponse(200, {}));
  assert.equal(
    codeOf(() => app.router.get("/a", () => jsonResponse(200, {}))),
    "route.duplicate",
  );
});

test("8. handler errors propagate structured, code preserved", async () => {
  const app = createApp({ name: "demo" }, { logSink: () => {} });
  app.router.get("/boom", () => {
    throw new KianError("route.not_found", "gone");
  });
  app.router.get("/crash", () => {
    throw new Error("kaboom");
  });
  app.start();
  assert.equal(
    await asyncCodeOf(() => app.dispatch({ method: "GET", path: "/boom" })),
    "route.not_found",
  );
  assert.equal(
    await asyncCodeOf(() => app.dispatch({ method: "GET", path: "/crash" })),
    "handler.error",
  );
  app.stop();
});

test("9. static route beats param; param-name-only difference is duplicate", async () => {
  const app = createApp({ name: "demo" }, { logSink: () => {} });
  app.router.get("/users/:id", (req) => jsonResponse(200, { who: req.params.id }));
  app.router.get("/users/me", () => jsonResponse(200, { who: "me-static" }));
  assert.equal(
    codeOf(() => app.router.get("/users/:userId", () => jsonResponse(200, {}))),
    "route.duplicate",
  );
  app.start();
  const res = await app.dispatch({ method: "GET", path: "/users/me" });
  assert.equal(res.body, '{"who":"me-static"}');
  app.stop();
});

test("10. path normalization: slashes, query, percent-decoded params", async () => {
  const app = createApp({ name: "demo" }, { logSink: () => {} });
  app.router.get("/users/:id", (req) => jsonResponse(200, { id: req.params.id }));
  app.start();
  for (const path of ["/users/42/", "//users//42", "/users/42?tab=a"]) {
    const res = await app.dispatch({ method: "get", path });
    assert.equal(res.body, '{"id":"42"}', path);
  }
  const res = await app.dispatch({ method: "GET", path: "/users/a%20b" });
  assert.equal(res.body, '{"id":"a b"}');
  app.stop();
});

test("11. throwing log sink is isolated", () => {
  const app = createApp(
    { name: "demo" },
    {
      logSink: () => {
        throw new Error("sink down");
      },
    },
  );
  app.logger.error("still fine");
  app.start();
  app.stop();
  assert.equal(app.state, "stopped");
});

test("param decoding and duplicate name parity", async () => {
  const app = createApp({ name: "param-parity" }, { logSink: () => {} });
  app.router.get("/p/:id/:id", (req) => jsonResponse(200, { id: req.params.id }));
  app.start();
  for (const [path, expected] of [
    ["/p/first/second", '{"id":"second"}'],
    ["/p/x/%41%42", '{"id":"AB"}'],
    ["/p/x/%FF", '{"id":"%FF"}'],
    ["/p/x/%41%zz", '{"id":"%41%zz"}'],
    ["/p/x/%C3%A9", '{"id":"é"}'],
    ["/p/x/%", '{"id":"%"}'],
  ] as const) {
    const res = await app.dispatch({ method: "GET", path });
    assert.equal(res.body, expected, path);
  }
  app.stop();
});
