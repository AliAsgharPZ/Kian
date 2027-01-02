import assert from "node:assert/strict";
import test from "node:test";
import {
  BUILTIN_CAPABILITIES,
  configGet,
  errorStatus,
  flattenConfig,
  formatCliHelp,
  KianError,
  localeFallbackChain,
  mergeConfig,
  negotiateLocale,
  normalizeLocale,
  parseCli,
  parseDotEnv,
  parseJsonConfig,
  Translator,
  type CliSpec,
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

test("i18n: normalizeLocale canonicalizes and rejects", () => {
  assert.equal(normalizeLocale("FA-ir"), "fa-IR");
  assert.equal(normalizeLocale("zh-hans-cn"), "zh-Hans-CN");
  assert.equal(normalizeLocale("es-419"), "es-419");
  assert.equal(normalizeLocale(" EN "), "en");
  assert.equal(normalizeLocale("pt_BR"), "pt-BR");
  assert.equal(errOf(() => normalizeLocale("e")).message, 'Invalid locale: "e".');
  assert.equal(errOf(() => normalizeLocale("en-")).code, "i18n.invalid");
  assert.equal(errOf(() => normalizeLocale("")).code, "i18n.invalid");
  assert.deepEqual(localeFallbackChain("zh-Hans-CN"), ["zh-Hans-CN", "zh-Hans", "zh"]);
  assert.deepEqual(localeFallbackChain("fa"), ["fa"]);
});

test("i18n: negotiateLocale honors q, wildcard, prefix, invalid entries", () => {
  const available = ["en", "fa-IR", "de"];
  assert.equal(negotiateLocale("fa;q=0.9, en;q=0.5", available, "en"), "fa-IR");
  assert.equal(negotiateLocale("de-DE, en;q=0.5", available, "en"), "de");
  assert.equal(negotiateLocale("fr, *;q=0.1", available, "de"), "de");
  assert.equal(negotiateLocale("fa-IR;q=0, de;q=0.5", available, "en"), "de");
  assert.equal(negotiateLocale("!!bad, de;q=2, en;q=abc", available, "en"), "en");
  assert.equal(negotiateLocale(null, available, "de"), "de");
  assert.equal(negotiateLocale("", available, "de"), "de");
  assert.equal(negotiateLocale("en-US", available, "de"), "en");
  assert.equal(
    errOf(() => negotiateLocale("en", [], "en")).message,
    "Available locales must not be empty.",
  );
});

test("i18n: translator fallback, plural, interpolation, missing", () => {
  const translator = new Translator({
    defaultLocale: "en",
    catalogs: {
      en: {
        hello: "Hello {name}!",
        "items.one": "{count} item",
        "items.other": "{count} items",
        only: "Only English",
        braces: "{{literal}} {missing} {",
      },
      fa: { hello: "سلام {name}!" },
      "fa-IR": { bye: "خداحافظ" },
    },
  });
  assert.equal(translator.t("hello", { name: "Ali" }, "fa-IR"), "سلام Ali!");
  assert.equal(translator.t("bye", undefined, "fa-IR"), "خداحافظ");
  assert.equal(translator.t("only", undefined, "fa"), "Only English");
  assert.equal(translator.t("items", { count: 1 }), "1 item");
  assert.equal(translator.t("items", { count: 3 }), "3 items");
  assert.equal(translator.t("braces"), "{literal} {missing} {");
  assert.equal(translator.t("nope", undefined, "fa"), "nope");
  assert.equal(translator.has("hello", "fa-IR"), true);
  assert.equal(translator.has("nope"), false);
  assert.deepEqual(translator.locales(), ["en", "fa", "fa-IR"]);
  assert.deepEqual(translator.keys(), [
    "braces",
    "bye",
    "hello",
    "items.one",
    "items.other",
    "only",
  ]);
  assert.equal(translator.defaultLocale, "en");

  const throwing = new Translator({
    defaultLocale: "en",
    catalogs: { en: {} },
    missing: "throw",
  });
  const err = errOf(() => throwing.t("ghost", undefined, "fa-IR"));
  assert.equal(err.code, "i18n.missing");
  assert.equal(err.message, 'Missing translation: "ghost" for locale "fa-IR".');
  assert.deepEqual(err.details, { key: "ghost", locale: "fa-IR" });

  assert.equal(
    errOf(
      () =>
        new Translator({
          defaultLocale: "en",
          catalogs: { "fa-ir": {}, "FA-IR": {} },
        }),
    ).message,
    'Duplicate locale catalog: "fa-IR".',
  );
  assert.equal(
    errOf(() => new Translator({ defaultLocale: "en", catalogs: { en: { "": "x" } } }))
      .message,
    "Message key must not be empty.",
  );
});

test("config: parseDotEnv full surface", () => {
  const parsed = parseDotEnv(
    [
      "# comment",
      "",
      "HOST=localhost",
      "export PORT = 8080 # the port",
      "EMPTY=",
      "SINGLE='literal $HOME # not comment'",
      'DOUBLE="line\\nbreak \\"q\\" \\$5 \\\\ end"',
      "HASH=value#kept",
      "DUP=first",
      "DUP=second",
      "SPACED=  padded value  ",
    ].join("\n"),
  );
  assert.deepEqual(parsed, {
    HOST: "localhost",
    PORT: "8080",
    EMPTY: "",
    SINGLE: "literal $HOME # not comment",
    DOUBLE: 'line\nbreak "q" $5 \\ end',
    HASH: "value#kept",
    DUP: "second",
    SPACED: "padded value",
  });
  assert.deepEqual(parseDotEnv("﻿A=1\r\nB=2\r\n"), { A: "1", B: "2" });
  const err = errOf(() => parseDotEnv("OK=1\nnot valid\n"));
  assert.equal(err.code, "config.file_invalid");
  assert.equal(err.message, "Invalid dotenv line 2.");
  assert.deepEqual(err.details, { line: "2" });
  assert.equal(errOf(() => parseDotEnv("A='unterminated")).message, "Invalid dotenv line 1.");
  assert.equal(errOf(() => parseDotEnv("A='x' junk")).message, "Invalid dotenv line 1.");
  assert.equal(errOf(() => parseDotEnv("9BAD=1")).message, "Invalid dotenv line 1.");
});

test("config: JSON, merge, get, flatten", () => {
  assert.deepEqual(parseJsonConfig('{"a":1,"a":2}'), { a: 2 });
  assert.equal(errOf(() => parseJsonConfig("{nope")).message, "Invalid JSON config.");
  assert.equal(
    errOf(() => parseJsonConfig("[1,2]")).message,
    "JSON config must be an object.",
  );

  const base = { server: { host: "a", port: 80, tags: ["x"] }, debug: true };
  const override = { server: { port: 443, tags: ["y", "z"] }, extra: null };
  const merged = mergeConfig(base, override) as typeof base & { extra: null };
  assert.deepEqual(merged, {
    server: { host: "a", port: 443, tags: ["y", "z"] },
    debug: true,
    extra: null,
  });
  assert.deepEqual(base.server.tags, ["x"]);
  assert.equal(mergeConfig({ a: { b: 1 } }, { a: null }) !== null, true);
  assert.deepEqual(mergeConfig({ a: { b: 1 } }, { a: null }), { a: null });
  assert.deepEqual(Object.keys(mergeConfig({ b: 1, a: 2 }, { c: 3 }) as object), [
    "b",
    "a",
    "c",
  ]);

  const config = { server: { ports: [80, 443] }, name: "kian" };
  assert.equal(configGet(config, "server.ports.1"), 443);
  assert.equal(configGet(config, "server.missing", "fallback"), "fallback");
  assert.equal(configGet(config, "name.length", "fallback"), "fallback");
  assert.equal(configGet(config, "server.ports.9"), undefined);
  assert.equal(errOf(() => configGet(config, "")).message, "Config path must not be empty.");
  assert.equal(
    errOf(() => configGet(config, "a..b")).message,
    "Config path must not contain empty segments.",
  );

  assert.deepEqual(flattenConfig({ a: { b: 1, c: [1, 2] }, d: {}, e: null }), [
    ["a.b", 1],
    ["a.c", [1, 2]],
    ["d", {}],
    ["e", null],
  ]);
  assert.equal(errOf(() => flattenConfig([1])).message, "JSON config must be an object.");
});

const SPEC: CliSpec = {
  name: "kian",
  description: "Kian framework CLI.",
  version: "1.2.3",
  options: [
    { name: "port", short: "p", type: "number", default: 8080, description: "Port to listen on" },
    { name: "verbose", short: "v", description: "Verbose output" },
    { name: "mode", type: "string", required: true, choices: ["dev", "prod"], description: "Run mode" },
  ],
  positionals: [
    { name: "file", required: true, description: "Input file" },
    { name: "rest", variadic: true, description: "Extra files" },
  ],
};

test("cli: parseCli forms, defaults, terminator, negatives", () => {
  const result = parseCli(SPEC, ["--mode=dev", "-vp9090", "main.ts", "a.ts", "-1"]);
  assert.deepEqual(result.options, { port: 9090, verbose: true, mode: "dev" });
  assert.deepEqual(result.positionals, ["main.ts", "a.ts", "-1"]);
  assert.equal(result.help, false);

  const negated = parseCli(SPEC, ["--mode", "prod", "--verbose", "--no-verbose", "--", "--mode"]);
  assert.equal(negated.options["verbose"], false);
  assert.deepEqual(negated.positionals, ["--mode"]);

  const defaults = parseCli(SPEC, ["--mode", "dev", "x"]);
  assert.equal(defaults.options["port"], 8080);
  assert.equal(defaults.options["verbose"], false);

  const help = parseCli(SPEC, ["--help"]);
  assert.equal(help.help, true);
  const version = parseCli(SPEC, ["-V"]);
  assert.equal(version.version, true);
});

test("cli: parseCli errors are exact", () => {
  assert.equal(
    errOf(() => parseCli(SPEC, ["--nope"])).message,
    'Unknown option: "--nope".',
  );
  assert.equal(errOf(() => parseCli(SPEC, ["-z"])).message, 'Unknown option: "-z".');
  assert.equal(
    errOf(() => parseCli(SPEC, ["--port"])).message,
    'Option "--port" requires a value.',
  );
  assert.equal(
    errOf(() => parseCli(SPEC, ["--port=abc"])).message,
    'Option "--port" must be a number.',
  );
  assert.equal(
    errOf(() => parseCli(SPEC, ["--mode=stage", "x"])).message,
    'Option "--mode" must be one of: dev, prod.',
  );
  assert.equal(
    errOf(() => parseCli(SPEC, ["x"])).message,
    'Missing required option: "--mode".',
  );
  assert.equal(
    errOf(() => parseCli(SPEC, ["--mode=dev"])).message,
    'Missing required argument: "file".',
  );
  assert.equal(
    errOf(() => parseCli(SPEC, ["--verbose=yes"])).message,
    'Option "--verbose" does not take a value.',
  );
  const small: CliSpec = { name: "tool", positionals: [{ name: "one", required: true }] };
  assert.equal(
    errOf(() => parseCli(small, ["a", "b"])).message,
    'Unexpected argument: "b".',
  );
  assert.equal(errOf(() => parseCli(SPEC, ["--help", "--nope"])).code, "cli.invalid");
});

test("cli: spec validation messages", () => {
  assert.equal(
    errOf(() => parseCli({ name: "bad name" }, [])).message,
    'Invalid CLI program name: "bad name".',
  );
  assert.equal(
    errOf(() => parseCli({ name: "x", options: [{ name: "Bad" }] }, [])).message,
    'Invalid CLI option name: "Bad".',
  );
  assert.equal(
    errOf(() => parseCli({ name: "x", options: [{ name: "help" }] }, [])).message,
    'Duplicate CLI option: "--help".',
  );
  assert.equal(
    errOf(() =>
      parseCli({ name: "x", options: [{ name: "a", short: "h" }] }, []),
    ).message,
    'Duplicate CLI short option: "-h".',
  );
  assert.equal(
    errOf(() =>
      parseCli({ name: "x", options: [{ name: "a", choices: ["1"] }] }, []),
    ).message,
    'CLI choices require a string option: "--a".',
  );
  assert.equal(
    errOf(() =>
      parseCli(
        { name: "x", options: [{ name: "a", type: "string", required: true, default: "d" }] },
        [],
      ),
    ).message,
    'CLI option "--a" cannot be both required and have a default.',
  );
  assert.equal(
    errOf(() =>
      parseCli(
        {
          name: "x",
          positionals: [{ name: "rest", variadic: true }, { name: "tail" }],
        },
        [],
      ),
    ).message,
    'CLI variadic argument "rest" must be last.',
  );
});

test("cli: formatCliHelp exact vector", () => {
  const expected = [
    "Usage: kian [options] <file> [rest...]",
    "",
    "Kian framework CLI.",
    "",
    "Options:",
    "  -p, --port <number>  Port to listen on (default: 8080)",
    "  -v, --verbose        Verbose output",
    "      --mode <string>  Run mode (required) (choices: dev, prod)",
    "  -h, --help           Show this help",
    "  -V, --version        Show version",
    "",
    "Arguments:",
    "  <file>     Input file",
    "  [rest...]  Extra files",
    "",
  ].join("\n");
  assert.equal(formatCliHelp(SPEC), expected);
});

test("slices 20-22: capabilities and error statuses", () => {
  assert.deepEqual(BUILTIN_CAPABILITIES.slice(-3), [
    "i18n.translator",
    "config.file",
    "cli.parser",
  ]);
  assert.equal(BUILTIN_CAPABILITIES.length, 20);
  assert.equal(errorStatus("i18n.invalid"), 400);
  assert.equal(errorStatus("i18n.missing"), 404);
  assert.equal(errorStatus("config.file_invalid"), 400);
  assert.equal(errorStatus("cli.invalid"), 400);
});
