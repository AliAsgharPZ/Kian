import { KianError } from "./error.ts";

/**
 * Schema & validation (slice 2). One schema drives runtime validation and
 * typed values. Behavioral contract (identical in the Rust edition):
 * - types: string, number/integer, boolean, string enum, array, object,
 *   plus optional / nullable / default wrappers;
 * - no coercion ("42" is not a number);
 * - all field errors are collected, never fail-fast, in deterministic order
 *   (schema declaration order, then unknown fields alphabetically, array
 *   items by index);
 * - unknown object fields are rejected; string length counts code points;
 * - an invalid schema fails at construction with `schema.invalid`;
 * - success returns a normalized copy with defaults applied.
 */

export type FieldErrorCode =
  | "validation.required"
  | "validation.type"
  | "validation.enum"
  | "validation.range"
  | "validation.length"
  | "validation.unknown_field";

export interface FieldError {
  /** "" for the root, "user.tags[1]" style below it. */
  readonly path: string;
  readonly code: FieldErrorCode;
  readonly expected: string;
  /** Type name of what was received: string|number|boolean|array|object|null|missing. */
  readonly received: string;
}

export type ValidationResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly errors: readonly FieldError[] };

type SchemaKind =
  | { kind: "string"; minLength?: number; maxLength?: number }
  | { kind: "number"; integer: boolean; min?: number; max?: number }
  | { kind: "boolean" }
  | { kind: "enum"; values: readonly string[] }
  | { kind: "array"; item: Schema<unknown>; minItems?: number; maxItems?: number }
  | { kind: "object"; fields: readonly (readonly [string, Schema<unknown>])[] }
  | { kind: "optional"; inner: Schema<unknown> }
  | { kind: "nullable"; inner: Schema<unknown> }
  | { kind: "default"; inner: Schema<unknown>; value: unknown };

export class Schema<T> {
  /** Phantom carrier for the validated value type; never set at runtime. */
  declare readonly _type: T;
  readonly def: SchemaKind;

  constructor(def: SchemaKind) {
    this.def = def;
  }

  optional(): Schema<T | undefined> {
    return new Schema({ kind: "optional", inner: this as Schema<unknown> });
  }

  nullable(): Schema<T | null> {
    return new Schema({ kind: "nullable", inner: this as Schema<unknown> });
  }

  default(value: T): Schema<T> {
    const check = validate(this, value);
    if (!check.ok) {
      throw schemaInvalid(
        `default value does not satisfy the schema (${check.errors[0]?.code ?? "invalid"})`,
      );
    }
    return new Schema({ kind: "default", inner: this as Schema<unknown>, value });
  }
}

export type Infer<S> = S extends Schema<infer T> ? T : never;

function schemaInvalid(reason: string): KianError {
  return new KianError("schema.invalid", `Invalid schema: ${reason}.`, {
    remediation: "Fix the schema definition; see the reason in the message.",
    details: { reason },
  });
}

function checkBounds(min: number | undefined, max: number | undefined, what: string): void {
  for (const bound of [min, max]) {
    if (bound !== undefined && (!Number.isFinite(bound) || bound < 0 || !Number.isInteger(bound))) {
      throw schemaInvalid(`${what} bounds must be non-negative integers`);
    }
  }
  if (min !== undefined && max !== undefined && min > max) {
    throw schemaInvalid(`${what} minimum ${min} exceeds maximum ${max}`);
  }
}

export const s = {
  string(options: { minLength?: number; maxLength?: number } = {}): Schema<string> {
    checkBounds(options.minLength, options.maxLength, "string length");
    return new Schema({ kind: "string", ...options });
  },

  number(options: { min?: number; max?: number } = {}): Schema<number> {
    return numberSchema(false, options);
  },

  integer(options: { min?: number; max?: number } = {}): Schema<number> {
    return numberSchema(true, options);
  },

  boolean(): Schema<boolean> {
    return new Schema({ kind: "boolean" });
  },

  enum<const V extends readonly string[]>(values: V): Schema<V[number]> {
    if (values.length === 0) throw schemaInvalid("enum must declare at least one value");
    if (new Set(values).size !== values.length) {
      throw schemaInvalid("enum values must be unique");
    }
    return new Schema({ kind: "enum", values: [...values] });
  },

  array<T>(
    item: Schema<T>,
    options: { minItems?: number; maxItems?: number } = {},
  ): Schema<T[]> {
    checkBounds(options.minItems, options.maxItems, "array length");
    return new Schema({ kind: "array", item: item as Schema<unknown>, ...options });
  },

  object<F extends Record<string, Schema<unknown>>>(
    fields: F,
  ): Schema<{ [K in keyof F]: Infer<F[K]> }> {
    const entries = Object.entries(fields) as [string, Schema<unknown>][];
    for (const [name] of entries) {
      if (name === "") throw schemaInvalid("object field names must be non-empty");
    }
    return new Schema({ kind: "object", fields: entries });
  },
};

function numberSchema(
  integer: boolean,
  options: { min?: number; max?: number },
): Schema<number> {
  for (const bound of [options.min, options.max]) {
    if (bound !== undefined && !Number.isFinite(bound)) {
      throw schemaInvalid("number bounds must be finite");
    }
    if (integer && bound !== undefined && !Number.isInteger(bound)) {
      throw schemaInvalid("integer bounds must be integers");
    }
  }
  if (options.min !== undefined && options.max !== undefined && options.min > options.max) {
    throw schemaInvalid(`number minimum ${options.min} exceeds maximum ${options.max}`);
  }
  return new Schema({ kind: "number", integer, ...options });
}

function typeName(value: unknown): string {
  if (value === null) return "null";
  if (value === undefined) return "missing";
  if (Array.isArray(value)) return "array";
  return typeof value;
}

function expectedOf(def: SchemaKind): string {
  switch (def.kind) {
    case "string":
      return "string";
    case "number":
      return def.integer ? "integer" : "number";
    case "boolean":
      return "boolean";
    case "enum":
      return `one of ${def.values.map((v) => JSON.stringify(v)).join("|")}`;
    case "array":
      return "array";
    case "object":
      return "object";
    case "optional":
    case "default":
      return expectedOf(def.inner.def);
    case "nullable":
      return `${expectedOf(def.inner.def)} or null`;
  }
}

function joinPath(base: string, field: string): string {
  const escaped = field.replace(/\\/g, "\\\\").replace(/\./g, "\\.").replace(/\[/g, "\\[").replace(/\]/g, "\\]");
  return base === "" ? escaped : `${base}.${escaped}`;
}

/** Sort by Unicode scalar values, matching the Rust edition (not UTF-16 units). */
function compareScalars(a: string, b: string): number {
  const ai = [...a];
  const bi = [...b];
  for (let i = 0; i < Math.min(ai.length, bi.length); i++) {
    const diff = (ai[i]?.codePointAt(0) ?? 0) - (bi[i]?.codePointAt(0) ?? 0);
    if (diff !== 0) return diff;
  }
  return ai.length - bi.length;
}

type Outcome = { ok: true; value: unknown } | { ok: false };

function run(
  schema: Schema<unknown>,
  value: unknown,
  path: string,
  errors: FieldError[],
): Outcome {
  const def = schema.def;
  const fail = (code: FieldErrorCode, expected: string, received: unknown): Outcome => {
    errors.push({ path, code, expected, received: typeName(received) });
    return { ok: false };
  };

  switch (def.kind) {
    case "optional":
      return value === undefined ? { ok: true, value: undefined } : run(def.inner, value, path, errors);
    case "nullable":
      return value === null ? { ok: true, value: null } : run(def.inner, value, path, errors);
    case "default":
      return value === undefined
        ? run(def.inner, structuredClone(def.value), path, errors)
        : run(def.inner, value, path, errors);
    case "string": {
      if (typeof value !== "string") return fail("validation.type", "string", value);
      const length = [...value].length;
      if (def.minLength !== undefined && length < def.minLength) {
        return fail("validation.length", `string with at least ${def.minLength} characters`, value);
      }
      if (def.maxLength !== undefined && length > def.maxLength) {
        return fail("validation.length", `string with at most ${def.maxLength} characters`, value);
      }
      return { ok: true, value };
    }
    case "number": {
      const expected = def.integer ? "integer" : "number";
      if (typeof value !== "number" || !Number.isFinite(value)) {
        return fail("validation.type", expected, value);
      }
      if (def.integer && !Number.isSafeInteger(value)) return fail("validation.type", expected, value);
      if (def.min !== undefined && value < def.min) {
        return fail("validation.range", `${expected} >= ${def.min}`, value);
      }
      if (def.max !== undefined && value > def.max) {
        return fail("validation.range", `${expected} <= ${def.max}`, value);
      }
      return { ok: true, value: value === 0 ? 0 : value }; // normalize -0
    }
    case "boolean":
      return typeof value === "boolean"
        ? { ok: true, value }
        : fail("validation.type", "boolean", value);
    case "enum": {
      if (typeof value !== "string") return fail("validation.type", expectedOf(def), value);
      return def.values.includes(value)
        ? { ok: true, value }
        : fail("validation.enum", expectedOf(def), value);
    }
    case "array": {
      if (!Array.isArray(value)) return fail("validation.type", "array", value);
      let ok = true;
      if (def.minItems !== undefined && value.length < def.minItems) {
        fail("validation.length", `array with at least ${def.minItems} items`, value);
        ok = false;
      }
      if (def.maxItems !== undefined && value.length > def.maxItems) {
        fail("validation.length", `array with at most ${def.maxItems} items`, value);
        ok = false;
      }
      const out: unknown[] = [];
      value.forEach((item, index) => {
        const result = run(def.item, item, `${path}[${index}]`, errors);
        if (result.ok) out.push(result.value);
        else ok = false;
      });
      return ok ? { ok: true, value: out } : { ok: false };
    }
    case "object": {
      const proto =
        typeof value === "object" && value !== null ? Object.getPrototypeOf(value) : undefined;
      if (
        typeof value !== "object" ||
        value === null ||
        Array.isArray(value) ||
        (proto !== Object.prototype && proto !== null)
      ) {
        return fail("validation.type", "object", value);
      }
      const raw = value as Record<string, unknown>;
      const declared = new Set(def.fields.map(([name]) => name));
      let ok = true;
      const out: Record<string, unknown> = {};
      for (const [name, fieldSchema] of def.fields) {
        const fieldPath = joinPath(path, name);
        const present = Object.prototype.hasOwnProperty.call(raw, name) && raw[name] !== undefined;
        if (!present) {
          const kind = fieldSchema.def.kind;
          if (kind === "optional") continue;
          if (kind === "default") {
            const result = run(fieldSchema, undefined, fieldPath, errors);
            if (result.ok) out[name] = result.value;
            else ok = false;
            continue;
          }
          errors.push({
            path: fieldPath,
            code: "validation.required",
            expected: expectedOf(fieldSchema.def),
            received: "missing",
          });
          ok = false;
          continue;
        }
        const result = run(fieldSchema, raw[name], fieldPath, errors);
        if (result.ok) {
          if (result.value !== undefined) out[name] = result.value;
        } else ok = false;
      }
      const unknown = Object.keys(raw)
        .filter((key) => !declared.has(key))
        .sort(compareScalars);
      for (const key of unknown) {
        errors.push({
          path: joinPath(path, key),
          code: "validation.unknown_field",
          expected: "a declared field",
          received: typeName(raw[key]),
        });
        ok = false;
      }
      return ok ? { ok: true, value: out } : { ok: false };
    }
  }
}

/** Validate a value against a schema; collects every field error. */
export function validate<T>(schema: Schema<T>, value: unknown): ValidationResult<T> {
  const errors: FieldError[] = [];
  const result = run(schema as Schema<unknown>, value, "", errors);
  return result.ok
    ? { ok: true, value: result.value as T }
    : { ok: false, errors };
}

/** Validate or throw one structured `validation.failed` KianError. */
export function parse<T>(schema: Schema<T>, value: unknown): T {
  const result = validate(schema, value);
  if (result.ok) return result.value;
  const first = result.errors[0];
  throw new KianError(
    "validation.failed",
    `Validation failed with ${result.errors.length} error(s)` +
      (first ? `; first at "${first.path}": expected ${first.expected}.` : "."),
    {
      remediation: "Fix the listed fields and retry.",
      details: {
        errorCount: String(result.errors.length),
        firstPath: first?.path ?? "",
        firstCode: first?.code ?? "",
      },
    },
  );
}
