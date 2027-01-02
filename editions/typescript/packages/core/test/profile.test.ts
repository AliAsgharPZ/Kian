import assert from "node:assert/strict";
import test from "node:test";
import {
  CapabilityRegistry,
  createApp,
  errorStatus,
  isProduction,
  isValidCapabilityName,
  KianError,
  loadConfig,
  validateConfig,
} from "../src/index.ts";

function codeOf(fn: () => unknown): KianError {
  try {
    fn();
  } catch (err) {
    assert.ok(err instanceof KianError, `expected KianError, got ${String(err)}`);
    return err;
  }
  assert.fail("expected throw");
}

test("profile 1. defaults per profile; development unchanged from slice 1", () => {
  assert.deepEqual(validateConfig({ name: "x" }), {
    name: "x",
    profile: "development",
    logLevel: "info",
    shutdownTimeoutMs: 5000,
  });
  assert.deepEqual(validateConfig({ name: "x", profile: "test" }), {
    name: "x",
    profile: "test",
    logLevel: "warn",
    shutdownTimeoutMs: 1000,
  });
  const prod = validateConfig({ name: "x", profile: "production" });
  assert.equal(prod.logLevel, "info");
  assert.equal(prod.shutdownTimeoutMs, 10000);
  assert.equal(isProduction(prod), true);
  assert.equal(isProduction(validateConfig({ name: "x" })), false);
});

test("profile 2. explicit values win over profile defaults", () => {
  const cfg = validateConfig({
    name: "x",
    profile: "test",
    logLevel: "debug",
    shutdownTimeoutMs: 42,
  });
  assert.equal(cfg.logLevel, "debug");
  assert.equal(cfg.shutdownTimeoutMs, 42);
});

test("profile 3. invalid profile fails fast with exact code/details", () => {
  for (const bad of ["prod", "Production", "", 3, null]) {
    const err = codeOf(() => validateConfig({ name: "x", profile: bad }));
    assert.equal(err.code, "config.invalid");
    assert.deepEqual(err.details, {
      key: "profile",
      expected: "one of development|test|production",
    });
    assert.equal(
      err.message,
      'Invalid config: "profile" must be one of development|test|production.',
    );
  }
});

test("profile 4. shutdownTimeoutMs capped at 2^31-1 both ways", () => {
  assert.equal(
    validateConfig({ name: "x", shutdownTimeoutMs: 2147483647 }).shutdownTimeoutMs,
    2147483647,
  );
  const err = codeOf(() => validateConfig({ name: "x", shutdownTimeoutMs: 2147483648 }));
  assert.equal(err.details.key, "shutdownTimeoutMs");
});

test("env 1. overrides win over explicit config; non-KIAN keys ignored", () => {
  const cfg = loadConfig(
    { name: "x", logLevel: "debug", shutdownTimeoutMs: 42 },
    {
      PATH: "/usr/bin",
      KIAN_NAME: "y",
      KIAN_LOG_LEVEL: "error",
      KIAN_SHUTDOWN_TIMEOUT_MS: "250",
    },
  );
  assert.deepEqual(cfg, {
    name: "y",
    profile: "development",
    logLevel: "error",
    shutdownTimeoutMs: 250,
  });
});

test("env 2. env profile re-defaults unset fields, explicit fields survive", () => {
  const cfg = loadConfig({ name: "x", logLevel: "debug" }, { KIAN_PROFILE: "test" });
  assert.equal(cfg.profile, "test");
  assert.equal(cfg.logLevel, "debug");
  assert.equal(cfg.shutdownTimeoutMs, 1000);
  const cfg2 = loadConfig({ name: "x", profile: "test" }, { KIAN_PROFILE: "production" });
  assert.equal(cfg2.logLevel, "info");
  assert.equal(cfg2.shutdownTimeoutMs, 10000);
});

test("env 3. unknown KIAN_* fails fast, alphabetical first, before other checks", () => {
  const err = codeOf(() =>
    loadConfig({ name: "x" }, { KIAN_ZZZ: "1", KIAN_AAA: "2", KIAN_PROFILE: "bogus" }),
  );
  assert.equal(err.code, "config.invalid");
  assert.deepEqual(err.details, {
    key: "KIAN_AAA",
    expected: "a known KIAN_* environment variable",
  });
});

test("env 4. invalid env values carry the config key, exact order profile>name>logLevel>timeout", () => {
  const cases: [Record<string, string>, string][] = [
    [{ KIAN_PROFILE: "prod", KIAN_NAME: "" }, "profile"],
    [{ KIAN_NAME: "  ", KIAN_LOG_LEVEL: "loud" }, "name"],
    [{ KIAN_LOG_LEVEL: "loud", KIAN_SHUTDOWN_TIMEOUT_MS: "x" }, "logLevel"],
    [{ KIAN_SHUTDOWN_TIMEOUT_MS: "" }, "shutdownTimeoutMs"],
    [{ KIAN_SHUTDOWN_TIMEOUT_MS: "0" }, "shutdownTimeoutMs"],
    [{ KIAN_SHUTDOWN_TIMEOUT_MS: "-5" }, "shutdownTimeoutMs"],
    [{ KIAN_SHUTDOWN_TIMEOUT_MS: "1.5" }, "shutdownTimeoutMs"],
    [{ KIAN_SHUTDOWN_TIMEOUT_MS: " 5" }, "shutdownTimeoutMs"],
    [{ KIAN_SHUTDOWN_TIMEOUT_MS: "2147483648" }, "shutdownTimeoutMs"],
    [{ KIAN_SHUTDOWN_TIMEOUT_MS: "99999999999999999999" }, "shutdownTimeoutMs"],
  ];
  for (const [env, key] of cases) {
    const err = codeOf(() => loadConfig({ name: "x" }, env));
    assert.equal(err.code, "config.invalid", JSON.stringify(env));
    assert.equal(err.details.key, key, JSON.stringify(env));
  }
  assert.equal(
    loadConfig({ name: "x" }, { KIAN_SHUTDOWN_TIMEOUT_MS: "007" }).shutdownTimeoutMs,
    7,
  );
});

test("env 5. env override rescues invalid explicit value; final value validated", () => {
  assert.deepEqual(
    loadConfig(
      { name: "", profile: "bogus", logLevel: "loud", shutdownTimeoutMs: 0 } as never,
      {
        KIAN_NAME: "y",
        KIAN_PROFILE: "test",
        KIAN_LOG_LEVEL: "error",
        KIAN_SHUTDOWN_TIMEOUT_MS: "100",
      },
    ),
    { name: "y", profile: "test", logLevel: "error", shutdownTimeoutMs: 100 },
  );
  // Without an env replacement the invalid explicit value still fails.
  const err = codeOf(() => loadConfig({ name: "x", shutdownTimeoutMs: 0 }, {}));
  assert.equal(err.details.key, "shutdownTimeoutMs");
});

test("env 6. empty base name beats invalid env logLevel/timeout", () => {
  for (const env of [
    { KIAN_LOG_LEVEL: "loud" },
    { KIAN_SHUTDOWN_TIMEOUT_MS: "0" },
    { KIAN_SHUTDOWN_TIMEOUT_MS: "x" },
  ]) {
    const err = codeOf(() => loadConfig({ name: "" }, env));
    assert.equal(err.code, "config.invalid", JSON.stringify(env));
    assert.equal(err.details.key, "name", JSON.stringify(env));
  }
});

test("capability 1. name grammar", () => {
  for (const good of ["a", "http.server", "a-b_c.d2", "x".repeat(128)]) {
    assert.equal(isValidCapabilityName(good), true, good);
  }
  for (const bad of ["", "Http", "1http", ".http", "http.", "http..server", "http server", "x".repeat(129), 3, null]) {
    assert.equal(isValidCapabilityName(bad), false, String(bad));
  }
});

test("capability 2. register/has/require/list, sorted, no silent fallback", () => {
  const reg = new CapabilityRegistry();
  reg.register("zeta", true);
  reg.register("alpha.beta", false);
  assert.equal(reg.has("zeta"), true);
  assert.equal(reg.has("alpha.beta"), false);
  assert.equal(reg.has("unknown"), false);
  assert.equal(reg.has("Not Valid"), false);
  reg.require("zeta");
  for (const name of ["alpha.beta", "unknown"]) {
    const err = codeOf(() => reg.require(name));
    assert.equal(err.code, "capability.unsupported");
    assert.deepEqual(err.details, { capability: name });
    assert.equal(err.message, `Capability "${name}" is not supported.`);
    assert.ok(err.remediation?.includes(name));
  }
  assert.deepEqual(reg.list(), [
    { name: "alpha.beta", supported: false },
    { name: "zeta", supported: true },
  ]);
});

test("capability 3. duplicate and invalid registration errors", () => {
  const reg = new CapabilityRegistry();
  reg.register("http.server", true);
  const dup = codeOf(() => reg.register("http.server", false));
  assert.equal(dup.code, "capability.duplicate");
  assert.deepEqual(dup.details, { capability: "http.server" });
  const inv = codeOf(() => reg.register("HTTP", true));
  assert.equal(inv.code, "capability.invalid");
  assert.deepEqual(inv.details, { capability: "HTTP" });
});

test("capability 4. app built-ins, require shortcut, status mapping", () => {
  const app = createApp({ name: "x", profile: "production" });
  assert.deepEqual(app.capabilities.list(), [
    { name: "auth.core", supported: true },
    { name: "cache.memory", supported: true },
    { name: "cli.parser", supported: true },
    { name: "config.file", supported: true },
    { name: "config.profiles", supported: true },
    { name: "docs.openapi", supported: true },
    { name: "error.problem", supported: true },
    { name: "events.bus", supported: true },
    { name: "http.client", supported: true },
    { name: "http.cors", supported: true },
    { name: "http.security_headers", supported: true },
    { name: "http.server", supported: true },
    { name: "http.static", supported: true },
    { name: "i18n.translator", supported: true },
    { name: "jobs.queue", supported: true },
    { name: "metrics.registry", supported: true },
    { name: "rate.limit", supported: true },
    { name: "realtime.sse", supported: true },
    { name: "schema.validation", supported: true },
    { name: "upload.multipart", supported: true },
  ]);
  app.requireCapability("http.server");
  assert.equal(codeOf(() => app.requireCapability("data.sql")).code, "capability.unsupported");
  app.capabilities.register("data.sql", true);
  app.requireCapability("data.sql");
  assert.equal(errorStatus("capability.unsupported"), 501);
  assert.equal(errorStatus("capability.duplicate"), 500);
  assert.equal(errorStatus("capability.invalid"), 500);
});
