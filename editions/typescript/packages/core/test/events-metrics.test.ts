import assert from "node:assert/strict";
import test from "node:test";
import {
  errorStatus,
  EventBus,
  KianError,
  MetricsRegistry,
  metricsMiddleware,
  Router,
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

test("events: order, payload, wildcard matching", async () => {
  const bus = new EventBus();
  const seen: string[] = [];
  bus.on("user.created", (p) => {
    seen.push(`a:${String(p)}`);
  });
  bus.on("user.*", (p) => {
    seen.push(`b:${String(p)}`);
  });
  bus.on("*", () => {
    seen.push("c");
  });
  bus.on("user.profile.updated", () => {
    seen.push("d");
  });
  const result = await bus.emit("user.created", 42);
  assert.deepEqual(result, { delivered: 2, failures: [] });
  assert.deepEqual(seen, ["a:42", "b:42"]);
  await bus.emit("ping");
  assert.deepEqual(seen, ["a:42", "b:42", "c"]);
  assert.equal(bus.listenerCount(), 4);
  assert.equal(bus.listenerCount("user.*"), 1);
  assert.deepEqual(bus.eventNames(), [
    "*",
    "user.*",
    "user.created",
    "user.profile.updated",
  ]);
});

test("events: once removed before handler, off, ids not reused", async () => {
  const bus = new EventBus();
  let calls = 0;
  const id = bus.once("tick", async () => {
    calls++;
    await bus.emit("tick"); // re-entrant: once already removed
  });
  await bus.emit("tick");
  await bus.emit("tick");
  assert.equal(calls, 1);
  assert.equal(bus.off(id), false); // already gone
  const id2 = bus.on("tick", () => {});
  assert.ok(id2 > id);
  assert.equal(bus.off(id2), true);
  assert.equal(bus.off(9999), false);
  assert.equal(bus.clear("tick"), 0);
  bus.on("a.b", () => {});
  bus.on("a.c", () => {});
  assert.equal(bus.clear(), 2);
  assert.equal(bus.listenerCount(), 0);
});

test("events: failures collected, others still run, snapshot semantics", async () => {
  const bus = new EventBus();
  const seen: string[] = [];
  bus.on("job.done", () => {
    seen.push("first");
    bus.on("job.done", () => {
      seen.push("late");
    });
  });
  bus.on("job.done", () => {
    throw new KianError("auth.forbidden", "Insufficient role.");
  });
  bus.on("job.done", async () => {
    throw new Error("secret internals");
  });
  bus.on("job.done", () => {
    seen.push("last");
  });
  const result = await bus.emit("job.done");
  assert.deepEqual(seen, ["first", "last"]); // late not called this emit
  assert.equal(result.delivered, 2);
  assert.deepEqual(result.failures, [
    { code: "auth.forbidden", message: "Insufficient role." },
    { code: "handler.error", message: "Handler failed." },
  ]);
});

test("events: invalid names and maxListeners", async () => {
  const bus = new EventBus({ maxListeners: 2 });
  bus.on("a.b", () => {});
  bus.on("a.b", () => {});
  const err = errOf(() => bus.on("a.b", () => {}));
  assert.equal(err.code, "event.invalid");
  assert.equal(
    err.message,
    'Invalid event: "maxListeners" must be at most 2 listeners per event.',
  );
  for (const bad of ["User.created", "a..b", "", "a.", ".a", "1a.b", "a".repeat(129)]) {
    assert.equal(errOf(() => bus.on(bad, () => {})).code, "event.invalid");
  }
  await assert.rejects(bus.emit("a.*"), (e: unknown) => {
    assert.ok(e instanceof KianError);
    assert.equal(e.code, "event.invalid");
    return true;
  });
  assert.equal(
    errOf(() => new EventBus({ maxListeners: 0 })).message,
    'Invalid event: "maxListeners" must be an integer between 1 and 10000.',
  );
});

test("metrics: counter/gauge/histogram snapshot exact", () => {
  const registry = new MetricsRegistry();
  registry.counter("http_requests_total", "Total requests.");
  registry.increment("http_requests_total", 1, { method: "GET", status: "200" });
  registry.increment("http_requests_total", 2, { status: "200", method: "GET" });
  registry.increment("http_requests_total", 1, { method: "POST", status: "500" });
  registry.set("queue_depth", 5);
  registry.add("queue_depth", -2);
  registry.histogram("latency_seconds", { buckets: [0.1, 0.5, 1] });
  registry.observe("latency_seconds", 0.05);
  registry.observe("latency_seconds", 0.5);
  registry.observe("latency_seconds", 7);
  assert.deepEqual(registry.snapshot(), [
    {
      name: "http_requests_total",
      type: "counter",
      help: "Total requests.",
      series: [
        { labels: { method: "GET", status: "200" }, value: 3 },
        { labels: { method: "POST", status: "500" }, value: 1 },
      ],
    },
    {
      name: "latency_seconds",
      type: "histogram",
      help: null,
      series: [
        {
          labels: {},
          buckets: [
            { le: 0.1, count: 1 },
            { le: 0.5, count: 2 },
            { le: 1, count: 2 },
            { le: "+Inf", count: 3 },
          ],
          sum: 7.55,
          count: 3,
        },
      ],
    },
    {
      name: "queue_depth",
      type: "gauge",
      help: null,
      series: [{ labels: {}, value: 3 }],
    },
  ]);
});

test("metrics: prometheus exact text with escaping", () => {
  const registry = new MetricsRegistry();
  assert.equal(registry.prometheus(), "");
  registry.counter("jobs_total", "Jobs \\ done.");
  registry.increment("jobs_total", 3, { queue: 'a"b\\c' });
  registry.set("temperature", -0);
  registry.histogram("size_bytes", { buckets: [10, 100] });
  registry.observe("size_bytes", 10, { kind: "small" });
  assert.equal(
    registry.prometheus(),
    [
      "# HELP jobs_total Jobs \\\\ done.",
      "# TYPE jobs_total counter",
      'jobs_total{queue="a\\"b\\\\c"} 3',
      "# TYPE size_bytes histogram",
      'size_bytes_bucket{kind="small",le="10"} 1',
      'size_bytes_bucket{kind="small",le="100"} 1',
      'size_bytes_bucket{kind="small",le="+Inf"} 1',
      'size_bytes_sum{kind="small"} 10',
      'size_bytes_count{kind="small"} 1',
      "# TYPE temperature gauge",
      "temperature 0",
      "",
    ].join("\n"),
  );
});

test("metrics: registration conflicts and help-once rule", () => {
  const registry = new MetricsRegistry();
  registry.increment("hits_total"); // auto-register, no help
  registry.counter("hits_total", "Hits."); // help set once: ok
  registry.counter("hits_total", "Hits."); // identical: ok
  assert.equal(
    errOf(() => registry.counter("hits_total", "Other.")).message,
    'Invalid metric: "name" must be a name not already registered with a different type, help, or buckets.',
  );
  assert.equal(errOf(() => registry.gauge("hits_total")).code, "metric.invalid");
  assert.equal(errOf(() => registry.set("hits_total", 1)).code, "metric.invalid");
  registry.observe("lat", 0.2); // default buckets
  assert.equal(
    errOf(() => registry.histogram("lat", { buckets: [1, 2] })).code,
    "metric.invalid",
  );
  registry.histogram("lat"); // same defaults: ok
});

test("metrics: invalid name/labels/amount/value/buckets/help", () => {
  const registry = new MetricsRegistry();
  assert.equal(
    errOf(() => registry.increment("1bad")).message,
    'Invalid metric: "name" must be a metric name matching ^[a-zA-Z_:][a-zA-Z0-9_:]{0,127}$.',
  );
  assert.equal(errOf(() => registry.increment("ok_total", -1)).code, "metric.invalid");
  assert.equal(errOf(() => registry.increment("ok_total", Number.NaN)).code, "metric.invalid");
  assert.equal(errOf(() => registry.set("g", Number.POSITIVE_INFINITY)).code, "metric.invalid");
  assert.equal(errOf(() => registry.observe("h", -0.1)).code, "metric.invalid");
  assert.equal(
    errOf(() => registry.increment("ok_total", 1, { "bad-name": "x" })).message,
    'Invalid metric: "labels" must be at most 10 labels with names matching ^[a-zA-Z_:][a-zA-Z0-9_:]{0,127}$ and string values up to 256 characters without control characters.',
  );
  const many: Record<string, string> = {};
  for (let i = 0; i < 11; i++) many[`l${i}`] = "v";
  assert.equal(errOf(() => registry.increment("ok_total", 1, many)).code, "metric.invalid");
  assert.equal(
    errOf(() => registry.histogram("h2", { buckets: [1, 1] })).message,
    'Invalid metric: "buckets" must be 1 to 64 strictly increasing finite numbers greater than 0.',
  );
  assert.equal(
    errOf(() => registry.counter("c2", "bad\nhelp")).message,
    'Invalid metric: "help" must be a string of at most 256 characters without control characters.',
  );
});

test("metrics: reset keeps registrations, clear removes all", () => {
  const registry = new MetricsRegistry();
  registry.increment("a_total", 5);
  registry.observe("b_hist", 0.3);
  registry.reset();
  const snap = registry.snapshot();
  assert.equal(snap[0]?.series[0]?.value, 0);
  assert.equal(snap[1]?.series[0]?.count, 0);
  assert.equal(snap[1]?.series[0]?.sum, 0);
  registry.clear();
  assert.deepEqual(registry.snapshot(), []);
  assert.equal(registry.prometheus(), "");
});

test("metrics middleware: success and thrown error recorded", async () => {
  const registry = new MetricsRegistry();
  let now = 1000;
  const router = new Router();
  router.use(
    metricsMiddleware(registry, {
      nowMs: () => {
        now += 250;
        return now;
      },
    }),
  );
  router.get("/ok", () => ({ status: 201, headers: {}, body: "ok" }));
  router.get("/fail", () => {
    throw new KianError("auth.forbidden", "Insufficient role.");
  });
  const ok = await router.dispatch({ method: "GET", path: "/ok" });
  assert.equal(ok.status, 201);
  await assert.rejects(router.dispatch({ method: "GET", path: "/fail" }), /Insufficient/);
  const text = registry.prometheus();
  assert.ok(text.includes('http_requests_total{method="GET",status="201"} 1'));
  assert.ok(text.includes('http_requests_total{method="GET",status="403"} 1'));
  assert.ok(text.includes('http_request_duration_seconds_count{method="GET"} 2'));
  assert.ok(text.includes('http_request_duration_seconds_sum{method="GET"} 0.5'));
});

test("slice 13 error statuses", () => {
  assert.equal(errorStatus("event.invalid"), 400);
  assert.equal(errorStatus("metric.invalid"), 400);
});

test("parity: metric validation order is name, then amount, then labels", () => {
  const registry = new MetricsRegistry();
  assert.equal(
    errOf(() => registry.increment("1bad", -1, { "bad-name": "x" })).details.key,
    "name",
  );
  assert.equal(
    errOf(() => registry.increment("ok_total", -1, { "bad-name": "x" })).details.key,
    "amount",
  );
  assert.equal(
    errOf(() => registry.counter("1bad", "bad\nhelp")).details.key,
    "name",
  );
});
