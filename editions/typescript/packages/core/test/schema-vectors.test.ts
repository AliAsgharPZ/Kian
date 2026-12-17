import assert from "node:assert/strict";
import { test } from "node:test";
import { KianError, Schema, s, validate, type Schema as SchemaType } from "../src/index.ts";

/**
 * Shared slice-2 vectors (Leader locks 262/266/275, from FireFox's table
 * topics: scalar precedence/canonical expected, dangerous field names,
 * exact number/string boundaries, schema.invalid/snapshot,
 * optional/default/array, input domain). The Rust edition carries the
 * same vectors with identical inputs and expected outputs; TS-only
 * vectors (lone surrogate, sparse hole, unknown options, cyclic schema)
 * are marked as such.
 */

type Err = [string, string, string, string];

function errors(schema: SchemaType<unknown>, value: unknown): Err[] {
  const result = validate(schema, value);
  assert.equal(result.ok, false, `expected failure for ${JSON.stringify(value)}`);
  return result.ok
    ? []
    : result.errors.map((e) => [e.path, e.code, e.expected, e.received] as Err);
}

function value<T>(schema: SchemaType<T>, input: unknown): T {
  const result = validate(schema, input);
  assert.equal(result.ok, true, `expected success for ${JSON.stringify(input)}`);
  if (!result.ok) throw new Error("unreachable");
  return result.value;
}

test("vectors: scalar precedence type -> enum -> length/range, first error only", () => {
  // type beats enum and length
  assert.deepEqual(errors(s.enum(["ab", "cd"]), 7), [
    ["", "validation.type", 'one of "ab"|"cd"', "number"],
  ]);
  // enum beats nothing else; wrong member is enum, canonical expected
  assert.deepEqual(errors(s.enum(["ab", "cd"]), "a"), [
    ["", "validation.enum", 'one of "ab"|"cd"', "string"],
  ]);
  // length: min before max, exact boundaries pass
  assert.deepEqual(errors(s.string({ minLength: 2, maxLength: 3 }), "a"), [
    ["", "validation.length", "string with at least 2 characters", "string"],
  ]);
  assert.deepEqual(errors(s.string({ minLength: 2, maxLength: 3 }), "abcd"), [
    ["", "validation.length", "string with at most 3 characters", "string"],
  ]);
  assert.equal(value(s.string({ minLength: 2, maxLength: 3 }), "ab"), "ab");
  assert.equal(value(s.string({ minLength: 2, maxLength: 3 }), "abc"), "abc");
  // range: min before max, exact boundaries pass
  assert.deepEqual(errors(s.integer({ min: 2, max: 3 }), 1), [
    ["", "validation.range", "integer >= 2", "number"],
  ]);
  assert.deepEqual(errors(s.integer({ min: 2, max: 3 }), 4), [
    ["", "validation.range", "integer <= 3", "number"],
  ]);
  assert.equal(value(s.integer({ min: 2, max: 3 }), 2), 2);
  assert.equal(value(s.number({ min: 0.5, max: 1.5 }), 1.5), 1.5);
  assert.deepEqual(errors(s.number({ min: 0.5 }), 0.25), [
    ["", "validation.range", "number >= 0.5", "number"],
  ]);
  // fractional integer is type, not range, even below min
  assert.deepEqual(errors(s.integer({ min: 10 }), 1.5), [
    ["", "validation.type", "integer", "number"],
  ]);
});

test("vectors: canonical expected/received", () => {
  assert.deepEqual(errors(s.object({ a: s.string() }), {}), [
    ["a", "validation.required", "string", "missing"],
  ]);
  assert.deepEqual(errors(s.object({ a: s.string().nullable() }), {}), [
    ["a", "validation.required", "string or null", "missing"],
  ]);
  assert.deepEqual(value(s.object({ a: s.enum(["x"]).optional() }), {}), {});
  assert.deepEqual(errors(s.object({ a: s.string() }), { a: "x", b: 1 }), [
    ["b", "validation.unknown_field", "a declared field", "number"],
  ]);
  // received is canonical: integer input is "number", null/array/object named
  assert.deepEqual(errors(s.string(), 42), [["", "validation.type", "string", "number"]]);
  assert.deepEqual(errors(s.string(), null), [["", "validation.type", "string", "null"]]);
  assert.deepEqual(errors(s.string(), []), [["", "validation.type", "string", "array"]]);
  assert.deepEqual(errors(s.string(), {}), [["", "validation.type", "string", "object"]]);
  assert.deepEqual(errors(s.boolean(), "true"), [["", "validation.type", "boolean", "string"]]);
  // root wrong type
  assert.deepEqual(errors(s.object({ a: s.string() }), [1]), [
    ["", "validation.type", "object", "array"],
  ]);
  assert.deepEqual(errors(s.array(s.string()), {}), [
    ["", "validation.type", "array", "object"],
  ]);
});

test("vectors: dangerous and empty field names are legal", () => {
  const schema = s.object({
    ["__proto__"]: s.string(),
    constructor: s.integer(),
    prototype: s.boolean(),
    [""]: s.string(),
  });
  const input = JSON.parse(
    '{"__proto__":"x","constructor":1,"prototype":true,"":"empty"}',
  ) as unknown;
  const out = value(schema, input) as Record<string, unknown>;
  assert.equal(Object.prototype.hasOwnProperty.call(out, "__proto__"), true);
  assert.equal(Object.getOwnPropertyDescriptor(out, "__proto__")?.enumerable, true);
  assert.equal(out["__proto__"], "x");
  assert.equal(out[""], "empty");
  assert.equal(Object.getPrototypeOf(out), Object.prototype);
  // all four are own enumerable data properties; nothing polluted
  assert.deepEqual(Object.keys(out).sort(), ["", "__proto__", "constructor", "prototype"]);
  assert.equal(({} as Record<string, unknown>)["x"], undefined);
  // undeclared dangerous/empty names are plain unknown_field, sorted
  assert.deepEqual(
    errors(
      s.object({ a: s.string() }),
      JSON.parse('{"a":"x","__proto__":1,"constructor":2,"prototype":3,"":4}'),
    ),
    [
      ["", "validation.unknown_field", "a declared field", "number"],
      ["__proto__", "validation.unknown_field", "a declared field", "number"],
      ["constructor", "validation.unknown_field", "a declared field", "number"],
      ["prototype", "validation.unknown_field", "a declared field", "number"],
    ],
  );
});

test("vectors: exact number boundaries", () => {
  assert.equal(value(s.integer(), 9007199254740991), 9007199254740991);
  assert.equal(value(s.integer(), -9007199254740991), -9007199254740991);
  assert.deepEqual(errors(s.integer(), 9007199254740992), [
    ["", "validation.type", "integer", "number"],
  ]);
  assert.deepEqual(errors(s.integer(), -9007199254740992), [
    ["", "validation.type", "integer", "number"],
  ]);
  // number (non-integer) accepts beyond safe-integer, finite only
  assert.equal(value(s.number(), 9007199254740992), 9007199254740992);
  assert.deepEqual(errors(s.number(), Number.NaN), [
    ["", "validation.type", "number", "number"],
  ]);
  assert.deepEqual(errors(s.number(), Number.POSITIVE_INFINITY), [
    ["", "validation.type", "number", "number"],
  ]);
  // -0 normalizes to +0 in both kinds
  for (const schema of [s.number(), s.integer()]) {
    const out = value(schema, -0);
    assert.equal(Object.is(out, 0) && !Object.is(out, -0), true);
  }
  // bound formatting matches JS number-to-string
  assert.deepEqual(errors(s.number({ min: 1e21 }), 0), [
    ["", "validation.range", "number >= 1e+21", "number"],
  ]);
  assert.deepEqual(errors(s.number({ max: 1e-7 }), 1), [
    ["", "validation.range", "number <= 1e-7", "number"],
  ]);
});

test("vectors: exact string boundaries, code points, no normalization", () => {
  assert.equal(value(s.string({ maxLength: 1 }), "🍑"), "🍑");
  assert.deepEqual(errors(s.string({ maxLength: 1 }), "🍑🍑"), [
    ["", "validation.length", "string with at most 1 characters", "string"],
  ]);
  // NFC vs NFD are distinct: no normalization for enum or length
  const nfc = "é"; // single code point
  const nfd = "é"; // e + combining acute
  assert.equal(value(s.enum([nfc]), nfc), nfc);
  assert.deepEqual(errors(s.enum([nfc]), nfd), [
    ["", "validation.enum", `one of ${JSON.stringify(nfc)}`, "string"],
  ]);
  assert.equal(value(s.string({ maxLength: 2 }), nfd), nfd);
  assert.deepEqual(errors(s.string({ maxLength: 1 }), nfd), [
    ["", "validation.length", "string with at most 1 characters", "string"],
  ]);
  // enum is case-sensitive
  assert.deepEqual(errors(s.enum(["Admin"]), "admin"), [
    ["", "validation.enum", 'one of "Admin"', "string"],
  ]);
  // TS-only: lone surrogate is a type error
  assert.deepEqual(errors(s.string(), "\uD800"), [
    ["", "validation.type", "string", "string"],
  ]);
  assert.deepEqual(errors(s.enum(["x"]), "\uDC00"), [
    ["", "validation.type", 'one of "x"', "string"],
  ]);
});

test("vectors: schema.invalid at construction", () => {
  const invalid: (() => unknown)[] = [
    () => s.string({ minLength: -1 }),
    () => s.string({ minLength: 1.5 }),
    () => s.string({ maxLength: Number.POSITIVE_INFINITY }),
    () => s.string({ minLength: 3, maxLength: 2 }),
    () => s.array(s.string(), { minItems: -1 }),
    () => s.array(s.string(), { minItems: 2, maxItems: 1 }),
    () => s.number({ min: Number.NaN }),
    () => s.number({ min: 2, max: 1 }),
    () => s.integer({ min: 0.5 }),
    () => s.enum([]),
    () => s.enum(["a", "a"]),
    () => s.integer({ min: 0 }).default(-1),
    () => s.string().nullable().default(7 as never),
    // TS-only: unknown options
    () => s.string({ minlength: 1 } as never),
    // TS-only (V4.3): cyclic schema definition; unrepresentable in Rust
    () => {
      const def: Record<string, unknown> = { kind: "array" };
      def["item"] = def;
      return new Schema(def as never);
    },
    () => s.number({ minimum: 1 } as never),
    () => s.array(s.string(), { max: 1 } as never),
  ];
  for (const build of invalid) {
    assert.throws(
      build,
      (err: unknown) => err instanceof KianError && err.code === "schema.invalid",
    );
  }
});

test("vectors: shared sub-schema reuse is not cyclic", () => {
  const shared = s.string();
  assert.deepEqual(value(s.object({ a: shared, b: shared }), { a: "x", b: "y" }), {
    a: "x",
    b: "y",
  });
});

test("vectors: schema snapshot/freeze — later mutation has no effect", () => {
  const options = { minLength: 2 };
  const schema = s.string(options);
  options.minLength = 99;
  assert.equal(value(schema, "ab"), "ab");

  const values = ["a", "b"];
  const enumSchema = s.enum(values);
  values.push("c");
  assert.deepEqual(errors(enumSchema, "c"), [
    ["", "validation.enum", 'one of "a"|"b"', "string"],
  ]);

  const fields: Record<string, SchemaType<unknown>> = { a: s.string() };
  const objectSchema = s.object(fields);
  fields.b = s.string();
  assert.deepEqual(value(objectSchema, { a: "x" }), { a: "x" });

  // default value is snapshotted and deep-copied per use
  const fallback = { tags: ["x"] };
  const withDefault = s.object({ cfg: s.object({ tags: s.array(s.string()) }).default(fallback) });
  fallback.tags.push("mutated");
  const first = value(withDefault, {}) as { cfg: { tags: string[] } };
  assert.deepEqual(first, { cfg: { tags: ["x"] } });
  first.cfg.tags.push("used");
  assert.deepEqual(value(withDefault, {}), { cfg: { tags: ["x"] } });

  // array default directly: push on the source after construction is unseen
  const fallbackTags = ["x"];
  const tagsSchema = s.object({ tags: s.array(s.string()).default(fallbackTags) });
  fallbackTags.push("mutated");
  const firstTags = value(tagsSchema, {}) as { tags: string[] };
  assert.deepEqual(firstTags, { tags: ["x"] });
  firstTags.tags.push("used");
  assert.deepEqual(value(tagsSchema, {}), { tags: ["x"] });
});

test("vectors: optional/default/null semantics", () => {
  const schema = s.object({
    a: s.string().optional(),
    b: s.string().default("d"),
    c: s.string().nullable(),
  });
  assert.deepEqual(value(schema, { c: null }), { b: "d", c: null });
  // explicit null is not absent: default/optional do not rescue it
  assert.deepEqual(errors(schema, { a: null, c: null }), [
    ["a", "validation.type", "string", "null"],
  ]);
  assert.deepEqual(errors(schema, { b: null, c: null }), [
    ["b", "validation.type", "string", "null"],
  ]);
  // root optional/default accept undefined
  assert.equal(value(s.string().optional(), undefined), undefined);
  assert.equal(value(s.string().default("d"), undefined), "d");
  // nested default does not create a missing required parent
  const nested = s.object({ parent: s.object({ child: s.string().default("x") }) });
  assert.deepEqual(errors(nested, {}), [
    ["parent", "validation.required", "object", "missing"],
  ]);
  assert.deepEqual(value(nested, { parent: {} }), { parent: { child: "x" } });
});

test("vectors: arrays — length plus item errors, index order", () => {
  const schema = s.array(s.integer(), { minItems: 3 });
  assert.deepEqual(errors(schema, ["a", 1.5]), [
    ["", "validation.length", "array with at least 3 items", "array"],
    ["[0]", "validation.type", "integer", "string"],
    ["[1]", "validation.type", "integer", "number"],
  ]);
  // TS-only: sparse hole = missing
  const sparse: unknown[] = ["a", , "c"];
  assert.deepEqual(errors(s.array(s.string()), sparse), [
    ["[1]", "validation.required", "string", "missing"],
  ]);
  assert.deepEqual(value(s.array(s.string().default("d")), sparse), ["a", "d", "c"]);
  const optionalItems = value(s.array(s.string().optional()), sparse) as unknown[];
  assert.equal(optionalItems.length, 3);
  assert.equal(optionalItems[1], undefined);
  // TS-only (V5.8): non-index property on an array is ignored
  const withExtra = ["a"] as string[] & { extra?: number };
  withExtra.extra = 1;
  const cleaned = value(s.array(s.string()), withExtra) as string[];
  assert.deepEqual(cleaned, ["a"]);
  assert.equal(cleaned.length, 1);
});

test("vectors: error order depth-first, unknown sorted by code point", () => {
  const schema = s.object({
    user: s.object({ name: s.string(), age: s.integer() }),
    tags: s.array(s.string()),
  });
  const result = errors(schema, {
    user: { name: 1, age: "x", zz: 1, aa: 2 },
    tags: [1, 2],
    m: 1,
  });
  assert.deepEqual(result, [
    ["user.name", "validation.type", "string", "number"],
    ["user.age", "validation.type", "integer", "string"],
    ["user.aa", "validation.unknown_field", "a declared field", "number"],
    ["user.zz", "validation.unknown_field", "a declared field", "number"],
    ["tags[0]", "validation.type", "string", "number"],
    ["tags[1]", "validation.type", "string", "number"],
    ["m", "validation.unknown_field", "a declared field", "number"],
  ]);
  // dotted field name escapes in path
  assert.deepEqual(errors(s.object({ "a.b": s.string() }), { "a.b": 1 }), [
    ["a\\.b", "validation.type", "string", "number"],
  ]);
});

test("vectors: input domain — plain objects only, non-JSON is type error", () => {
  class Box {
    a = "x";
  }
  assert.deepEqual(errors(s.object({ a: s.string() }), new Box()), [
    ["", "validation.type", "object", "object"],
  ]);
  assert.deepEqual(errors(s.object({ a: s.string() }), new Date(0)), [
    ["", "validation.type", "object", "object"],
  ]);
  // raw JSON text is a string, never parsed into an object
  assert.deepEqual(errors(s.object({ a: s.string() }), '{"a":"x"}'), [
    ["", "validation.type", "object", "string"],
  ]);
  const nullProto = Object.create(null) as Record<string, unknown>;
  nullProto.a = "x";
  assert.deepEqual(value(s.object({ a: s.string() }), nullProto), { a: "x" });
  assert.deepEqual(errors(s.string(), () => 1), [
    ["", "validation.type", "string", "object"],
  ]);
});
