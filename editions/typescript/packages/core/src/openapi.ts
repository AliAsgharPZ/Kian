import { KianError } from "./error.ts";
import { Schema } from "./schema.ts";

/**
 * Slice 15: OpenAPI 3.1 generation from schemas and route descriptions.
 * Observable behavior is identical in the Rust edition; no code is
 * shared. Key order in every emitted object is normative, so
 * `openApiJson` bytes match across editions for the contract vectors.
 * Invalid options fail with `openapi.invalid`, message
 * `Invalid OpenAPI: "<key>" must be <expected>.`
 */

export type JsonSchema = Record<string, unknown>;

export interface OpenApiResponse {
  description: string;
  schema?: Schema<unknown>;
}

export interface OpenApiRoute {
  /** Case-insensitive; stored lowercase. */
  method: string;
  /** `/pets/:petId` style; `:name` segments become `{name}`. */
  path: string;
  summary?: string;
  operationId?: string;
  tags?: string[];
  /** Object schema; fields must be declared path parameters. */
  params?: Schema<unknown>;
  /** Object schema; fields become query parameters. */
  query?: Schema<unknown>;
  /** Object schema; fields become header parameters. */
  headers?: Schema<unknown>;
  body?: Schema<unknown>;
  /** Status code -> response; at least one entry. */
  responses: Readonly<Record<string, OpenApiResponse>>;
}

export interface OpenApiOptions {
  title: string;
  version: string;
  description?: string;
  routes?: readonly OpenApiRoute[];
}

export type OpenApiDocument = Record<string, unknown>;

const METHOD_ORDER = [
  "get",
  "put",
  "post",
  "delete",
  "options",
  "head",
  "patch",
  "trace",
] as const;

const PARAM_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;
const OPERATION_ID = /^[A-Za-z][A-Za-z0-9_-]*$/;

function invalid(key: string, expected: string): KianError {
  return new KianError(
    "openapi.invalid",
    `Invalid OpenAPI: "${key}" must be ${expected}.`,
    { remediation: `Set "${key}" to ${expected}.`, details: { key } },
  );
}

function hasControlChar(text: string): boolean {
  for (const char of text) {
    const cp = char.codePointAt(0) as number;
    if (cp <= 0x1f || cp === 0x7f) return true;
  }
  return false;
}

/** Map a schema to JSON Schema; key order per the slice 15 contract. */
export function schemaToJsonSchema(schema: Schema<unknown>): JsonSchema {
  if (!(schema instanceof Schema)) throw invalid("schema", "a schema");
  const def = schema.def;
  switch (def.kind) {
    case "string": {
      const out: JsonSchema = { type: "string" };
      if (def.minLength !== undefined) out["minLength"] = def.minLength;
      if (def.maxLength !== undefined) out["maxLength"] = def.maxLength;
      return out;
    }
    case "number": {
      const out: JsonSchema = { type: def.integer ? "integer" : "number" };
      if (def.min !== undefined) out["minimum"] = def.min;
      if (def.max !== undefined) out["maximum"] = def.max;
      return out;
    }
    case "boolean":
      return { type: "boolean" };
    case "enum":
      return { type: "string", enum: [...def.values] };
    case "array": {
      const out: JsonSchema = {
        type: "array",
        items: schemaToJsonSchema(def.item),
      };
      if (def.minItems !== undefined) out["minItems"] = def.minItems;
      if (def.maxItems !== undefined) out["maxItems"] = def.maxItems;
      return out;
    }
    case "object": {
      const properties: Record<string, unknown> = {};
      const required: string[] = [];
      for (const [name, field] of def.fields) {
        Object.defineProperty(properties, name, {
          value: schemaToJsonSchema(field),
          enumerable: true,
          writable: true,
          configurable: true,
        });
        const kind = field.def.kind;
        if (kind !== "optional" && kind !== "default") required.push(name);
      }
      const out: JsonSchema = { type: "object", properties };
      if (required.length > 0) out["required"] = required;
      out["additionalProperties"] = false;
      return out;
    }
    case "optional":
      return schemaToJsonSchema(def.inner);
    case "nullable":
      return { anyOf: [schemaToJsonSchema(def.inner), { type: "null" }] };
    case "default": {
      const out = schemaToJsonSchema(def.inner);
      out["default"] = structuredClone(def.value);
      return out;
    }
  }
}

function parseText(
  value: unknown,
  key: string,
  maxChars: number,
  allowEmpty: boolean,
): string | undefined {
  const expected = allowEmpty
    ? `a string of at most ${maxChars} characters without control characters`
    : `a non-empty string of at most ${maxChars} characters without control characters`;
  if (typeof value !== "string") throw invalid(key, expected);
  const trimmed = value.trim();
  if (trimmed === "") {
    if (allowEmpty) return undefined;
    throw invalid(key, expected);
  }
  if ([...trimmed].length > maxChars || hasControlChar(trimmed)) {
    throw invalid(key, expected);
  }
  return trimmed;
}

interface ParsedPath {
  converted: string;
  shape: string;
  params: string[];
}

const PATH_EXPECTED =
  'a path starting with "/" (max 512 characters, non-empty segments, :param segments, no query, fragment or trailing slash)';

function parsePath(value: unknown): ParsedPath {
  if (
    typeof value !== "string" ||
    !value.startsWith("/") ||
    [...value].length > 512 ||
    hasControlChar(value) ||
    value.includes("?") ||
    value.includes("#")
  ) {
    throw invalid("path", PATH_EXPECTED);
  }
  if (value === "/") return { converted: "/", shape: "/", params: [] };
  const segments = value.slice(1).split("/");
  const params: string[] = [];
  const converted: string[] = [];
  const shape: string[] = [];
  for (const segment of segments) {
    if (segment === "" || segment.includes("{") || segment.includes("}")) {
      throw invalid("path", PATH_EXPECTED);
    }
    if (segment.startsWith(":")) {
      const name = segment.slice(1);
      if (!PARAM_NAME.test(name) || params.includes(name)) {
        throw invalid("path", PATH_EXPECTED);
      }
      params.push(name);
      converted.push(`{${name}}`);
      shape.push(":");
    } else {
      if (segment.includes(":")) throw invalid("path", PATH_EXPECTED);
      converted.push(segment);
      shape.push(segment);
    }
  }
  return {
    converted: `/${converted.join("/")}`,
    shape: `/${shape.join("/")}`,
    params,
  };
}

function objectFields(
  value: unknown,
  key: "params" | "query" | "headers",
): readonly (readonly [string, Schema<unknown>])[] | undefined {
  if (value === undefined) return undefined;
  if (!(value instanceof Schema) || value.def.kind !== "object") {
    throw invalid(key, "an object schema");
  }
  return value.def.fields;
}

interface ParsedRoute {
  method: string;
  path: ParsedPath;
  operation: Record<string, unknown>;
}

function parseRoute(
  route: unknown,
  seenRoutes: Set<string>,
  seenOperationIds: Set<string>,
): ParsedRoute {
  if (typeof route !== "object" || route === null || Array.isArray(route)) {
    throw invalid("routes", "a list of route objects");
  }
  const input = route as OpenApiRoute;

  const method =
    typeof input.method === "string" ? input.method.toLowerCase() : "";
  if (!(METHOD_ORDER as readonly string[]).includes(method)) {
    throw invalid("method", `one of ${METHOD_ORDER.join(", ")}`);
  }
  const path = parsePath(input.path);
  const routeKey = `${method} ${path.shape}`;
  if (seenRoutes.has(routeKey)) {
    throw invalid("routes", "unique method + path combinations");
  }
  seenRoutes.add(routeKey);

  const operation: Record<string, unknown> = {};
  if (input.operationId !== undefined) {
    const operationId = input.operationId;
    if (
      typeof operationId !== "string" ||
      operationId.length > 128 ||
      !OPERATION_ID.test(operationId)
    ) {
      throw invalid(
        "operationId",
        "a string matching [A-Za-z][A-Za-z0-9_-]*, at most 128 characters",
      );
    }
    if (seenOperationIds.has(operationId)) {
      throw invalid("operationId", "unique across routes");
    }
    seenOperationIds.add(operationId);
    operation["operationId"] = operationId;
  }
  if (input.summary !== undefined) {
    operation["summary"] = parseText(input.summary, "summary", 200, false);
  }
  if (input.tags !== undefined) {
    if (!Array.isArray(input.tags)) {
      throw invalid(
        "tags",
        "a list of non-empty strings of at most 64 characters without control characters",
      );
    }
    const tags: string[] = [];
    for (const tag of input.tags) {
      const parsed = parseText(tag, "tags", 64, false) as string;
      if (!tags.includes(parsed)) tags.push(parsed);
    }
    if (tags.length > 0) operation["tags"] = tags;
  }

  const paramsFields = objectFields(input.params, "params");
  if (paramsFields !== undefined) {
    for (const [name] of paramsFields) {
      if (!path.params.includes(name)) {
        throw invalid(
          "params",
          "an object schema declaring only path parameters",
        );
      }
    }
  }
  const queryFields = objectFields(input.query, "query");
  const headerFields = objectFields(input.headers, "headers");

  const parameters: Record<string, unknown>[] = [];
  for (const name of path.params) {
    const field = paramsFields?.find(([fieldName]) => fieldName === name)?.[1];
    parameters.push({
      name,
      in: "path",
      required: true,
      schema: field === undefined ? { type: "string" } : schemaToJsonSchema(field),
    });
  }
  const addParameters = (
    fields: readonly (readonly [string, Schema<unknown>])[] | undefined,
    location: "query" | "header",
  ): void => {
    for (const [name, field] of fields ?? []) {
      const kind = field.def.kind;
      parameters.push({
        name,
        in: location,
        required: kind !== "optional" && kind !== "default",
        schema: schemaToJsonSchema(field),
      });
    }
  };
  addParameters(queryFields, "query");
  addParameters(headerFields, "header");
  if (parameters.length > 0) operation["parameters"] = parameters;

  if (input.body !== undefined) {
    if (!(input.body instanceof Schema)) throw invalid("body", "a schema");
    const kind = input.body.def.kind;
    operation["requestBody"] = {
      required: kind !== "optional" && kind !== "default",
      content: {
        "application/json": { schema: schemaToJsonSchema(input.body) },
      },
    };
  }

  const responsesInput: unknown = input.responses;
  const RESPONSES_EXPECTED =
    "a non-empty map of status codes (100-599) to {description, schema?}";
  if (
    typeof responsesInput !== "object" ||
    responsesInput === null ||
    Array.isArray(responsesInput)
  ) {
    throw invalid("responses", RESPONSES_EXPECTED);
  }
  const entries = Object.entries(responsesInput as Record<string, unknown>);
  if (entries.length === 0) throw invalid("responses", RESPONSES_EXPECTED);
  const parsed: { status: number; value: Record<string, unknown> }[] = [];
  for (const [statusKey, response] of entries) {
    const status = Number(statusKey);
    if (
      !/^[0-9]+$/.test(statusKey) ||
      String(status) !== statusKey ||
      status < 100 ||
      status > 599 ||
      typeof response !== "object" ||
      response === null ||
      Array.isArray(response)
    ) {
      throw invalid("responses", RESPONSES_EXPECTED);
    }
    const { description, schema } = response as OpenApiResponse;
    const value: Record<string, unknown> = {
      description: parseText(description, "responses", 500, false),
    };
    if (schema !== undefined) {
      if (!(schema instanceof Schema)) throw invalid("responses", RESPONSES_EXPECTED);
      value["content"] = {
        "application/json": { schema: schemaToJsonSchema(schema) },
      };
    }
    parsed.push({ status, value });
  }
  parsed.sort((a, b) => a.status - b.status);
  const responses: Record<string, unknown> = {};
  for (const { status, value } of parsed) responses[String(status)] = value;
  operation["responses"] = responses;

  return { method, path, operation };
}

/**
 * Build the OpenAPI 3.1 document. Info is validated before routes;
 * routes in registration order, first defect wins. Paths are sorted
 * lexicographically, methods in get/put/post/delete/options/head/
 * patch/trace order.
 */
export function openApiDocument(options: OpenApiOptions): OpenApiDocument {
  if (typeof options !== "object" || options === null || Array.isArray(options)) {
    throw invalid("options", "an object");
  }
  const title = parseText(options.title, "title", 200, false) as string;
  const version = parseText(options.version, "version", 200, false) as string;
  const description =
    options.description === undefined
      ? undefined
      : parseText(options.description, "description", 2000, true);
  const routesInput = options.routes ?? [];
  if (!Array.isArray(routesInput)) {
    throw invalid("routes", "a list of route objects");
  }

  const seenRoutes = new Set<string>();
  const seenOperationIds = new Set<string>();
  const byPath = new Map<string, Map<string, Record<string, unknown>>>();
  for (const route of routesInput) {
    const parsed = parseRoute(route, seenRoutes, seenOperationIds);
    let methods = byPath.get(parsed.path.converted);
    if (methods === undefined) {
      methods = new Map();
      byPath.set(parsed.path.converted, methods);
    }
    methods.set(parsed.method, parsed.operation);
  }

  const paths: Record<string, unknown> = {};
  for (const converted of [...byPath.keys()].sort((a, b) =>
    a < b ? -1 : a > b ? 1 : 0,
  )) {
    const methods = byPath.get(converted) as Map<string, Record<string, unknown>>;
    const pathItem: Record<string, unknown> = {};
    for (const method of METHOD_ORDER) {
      const operation = methods.get(method);
      if (operation !== undefined) pathItem[method] = operation;
    }
    paths[converted] = pathItem;
  }

  const info: Record<string, unknown> = { title, version };
  if (description !== undefined) info["description"] = description;
  return { openapi: "3.1.0", info, paths };
}

/** Compact JSON of the document, keys in insertion order. */
export function openApiJson(options: OpenApiOptions): string {
  return JSON.stringify(openApiDocument(options));
}
