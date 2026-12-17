import assert from "node:assert/strict";
import { test } from "node:test";
import { KianError, parse, s, validate, type Infer } from "../src/index.ts";

const userSchema = s.object({
  name: s.string({ minLength: 1, maxLength: 50 }),
  age: s.integer({ min: 0, max: 150 }),
  role: s.enum(["admin", "member"]).default("member"),
  nick: s.string().optional(),
  bio: s.string().nullable(),
  tags: s.array(s.string(), { maxItems: 3 }),
});
type User = Infer<typeof userSchema>;

test("valid object: defaults applied, optional absent stays absent", () => {
  const result = validate(userSchema, {
    name: "Soren",
    age: 30,
    bio: null,
    tags: ["a"],
  });
  assert.deepEqual(result, {
    ok: true,
    value: { name: "Soren", age: 30, role: "member", bio: null, tags: ["a"] },
  });
  if (result.ok) {
    const user: User = result.value;
    assert.equal(user.role, "member");
  }
});

test("all field errors collected in declaration order, unknown last sorted", () => {
  const result = validate(userSchema, {
    name: "",
    age: "30",
    role: "root",
    bio: 7,
    tags: ["ok", 5],
    zeta: 1,
    alpha: 2,
  });
  assert.equal(result.ok, false);
  if (!result.ok) {
    assert.deepEqual(
      result.errors.map((e) => [e.path, e.code, e.received]),
      [
        ["name", "validation.length", "string"],
        ["age", "validation.type", "string"],
        ["role", "validation.enum", "string"],
        ["bio", "validation.type", "number"],
        ["tags[1]", "validation.type", "number"],
        ["alpha", "validation.unknown_field", "number"],
        ["zeta", "validation.unknown_field", "number"],
      ],
    );
  }
});

test("missing required fields report validation.required", () => {
  const result = validate(userSchema, { name: "x" });
  assert.equal(result.ok, false);
  if (!result.ok) {
    assert.deepEqual(
      result.errors.map((e) => [e.path, e.code]),
      [
        ["age", "validation.required"],
        ["bio", "validation.required"],
        ["tags", "validation.required"],
      ],
    );
  }
});

test("no coercion; non-finite and fractional integers rejected", () => {
  assert.equal(validate(s.number(), "42").ok, false);
  assert.equal(validate(s.number(), Number.NaN).ok, false);
  assert.equal(validate(s.number(), Number.POSITIVE_INFINITY).ok, false);
  const frac = validate(s.integer(), 1.5);
  assert.equal(frac.ok, false);
  if (!frac.ok) assert.equal(frac.errors[0]?.code, "validation.type");
  const range = validate(s.integer({ min: 0 }), -1);
  assert.equal(range.ok, false);
  if (!range.ok) {
    assert.equal(range.errors[0]?.code, "validation.range");
    assert.equal(range.errors[0]?.expected, "integer >= 0");
    assert.equal(range.errors[0]?.path, "");
  }
});

test("string length counts code points, not UTF-16 units", () => {
  assert.equal(validate(s.string({ maxLength: 2 }), "🍑🍑").ok, true);
  assert.equal(validate(s.string({ maxLength: 1 }), "🍑🍑").ok, false);
});

test("nested paths and array length errors", () => {
  const schema = s.object({ user: s.object({ tags: s.array(s.string(), { minItems: 2 }) }) });
  const result = validate(schema, { user: { tags: [1] } });
  assert.equal(result.ok, false);
  if (!result.ok) {
    assert.deepEqual(
      result.errors.map((e) => [e.path, e.code]),
      [
        ["user.tags", "validation.length"],
        ["user.tags[0]", "validation.type"],
      ],
    );
  }
});

test("invalid schema definitions fail at construction with schema.invalid", () => {
  for (const build of [
    () => s.string({ minLength: 5, maxLength: 2 }),
    () => s.integer({ min: 10, max: 1 }),
    () => s.enum([]),
    () => s.enum(["a", "a"]),
    () => s.integer({ min: 0 }).default(-1),
    () => s.array(s.string(), { minItems: -1 }),
  ]) {
    assert.throws(build, (err: unknown) => err instanceof KianError && err.code === "schema.invalid");
  }
});

test("parse throws one validation.failed KianError with counts", () => {
  assert.throws(
    () => parse(userSchema, { name: "x" }),
    (err: unknown) =>
      err instanceof KianError &&
      err.code === "validation.failed" &&
      err.details.errorCount === "3" &&
      err.details.firstPath === "age" &&
      err.details.firstCode === "validation.required",
  );
  assert.equal(parse(s.boolean(), true), true);
});

test("review rulings: safe integers, -0, escaped paths, plain objects only", () => {
  assert.equal(validate(s.integer(), 9007199254740992).ok, false);
  assert.equal(validate(s.integer(), 9007199254740991).ok, true);
  const negZero = validate(s.number(), -0);
  assert.equal(negZero.ok && Object.is(negZero.value, 0) && !Object.is(negZero.value, -0), true);
  const dotted = validate(s.object({ "a.b": s.string() }), { "a.b": 1 });
  assert.equal(dotted.ok, false);
  if (!dotted.ok) assert.equal(dotted.errors[0]?.path, "a\\.b");
  class Box { name = "x"; }
  assert.equal(validate(s.object({ name: s.string() }), new Box()).ok, false);
});
