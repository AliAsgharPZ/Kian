import { KianError } from "./error.ts";
import { Schema } from "./schema.ts";

/**
 * Slice 14: OpenAPI 3.1 document generation. Deterministic output:
 * paths sorted, methods in a fixed order, parameters/responses sorted,
 * schema conversion from slice-2 schemas. `openApiJson` is byte-identical
 * to the Rust edition for the same input (shared golden vector in tests).
 * No server, no UI, no external dependencies.
 */

export interface OpenApiInfo {
  title: string;
  version: string;
  description?: string;
}

export interface OpenApiParameter {
  name: string;
  in: "query" | "header";
  required?: boolean;
  description?: string;
  schema?: Schema<unknown>;
}

export interface OpenApiResponse {
  status: number;
  description: string;
  schema?: Schema<unknown>;
}

export interface OpenApiRequestBody {
  schema: Schema<unknown>;
  required?: boolean;
  description?: string;
}

export interface OpenApiOperation {
  method: string;
  /** Router pattern, e.g. "/users/:id" (converted to "/users/{id}"). */
  path: string;
  operationId?: string;
  summary?: string;
  description?: string;
  tags?: readonly string[];
  deprecated?: boolean;
  parameters?: readonly OpenApiParameter[];
  requestBody?: OpenApiRequestBody;
  responses?: readonly OpenApiResponse[];
}

const METHODS = ["get", "post", "put", "patch", "delete", "head", "options"] as const;
const PARAM_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;
const OPERATION_ID = /^[A-Za-z][A-Za-z0-9_-]*$/;

function invalid(reason: string): KianError {
  return new KianError("openapi.invalid", `Invalid OpenAPI operation: ${reason}.`, {
    remediation: "Fix the operation definition; see the reason in the message.",
    details: { reason },
  });
}

function requireText(value: unknown, what: string): string {
  if (typeof value !== "string" || value.length === 0) {
    throw invalid(`${what} must be a non-empty string`);
  }
  return value;
}

/** Slice-2 schema -> JSON Schema (OpenAPI 3.1 dialect), deterministic keys. */
export function schemaToJsonSchema(schema: Schema<unknown>): Record<string, unknown> {
  const def = schema.def;
  switch (def.kind) {
    case "string": {
      const out: Record<string, unknown> = { type: "string" };
      if (def.minLength !== undefined) out.minLength = def.minLength;
      if (def.maxLength !== undefined) out.maxLength = def.maxLength;
      return out;
    }
    case "number": {
      const out: Record<string, unknown> = { type: def.integer ? "integer" : "number" };
      if (def.min !== undefined) out.minimum = def.min;
      if (def.max !== undefined) out.maximum = def.max;
      return out;
    }
    case "boolean":
      return { type: "boolean" };
    case "enum":
      return { type: "string", enum: [...def.values] };
    case "array": {
      const out: Record<string, unknown> = {
        type: "array",
        items: schemaToJsonSchema(def.item),
      };
      if (def.minItems !== undefined) out.minItems = def.minItems;
      if (def.maxItems !== undefined) out.maxItems = def.maxItems;
      return out;
    }
    case "object": {
      const properties: Record<string, unknown> = {};
      const required: string[] = [];
      for (const [name, field] of def.fields) {
        properties[name] = schemaToJsonSchema(field);
        if (field.def.kind !== "optional" && field.def.kind !== "default") {
          required.push(name);
        }
      }
      const out: Record<string, unknown> = { type: "object", properties };
      if (required.length > 0) out.required = required;
      out.additionalProperties = false;
      return out;
    }
    case "optional":
      return schemaToJsonSchema(def.inner);
    case "nullable":
      return { anyOf: [schemaToJsonSchema(def.inner), { type: "null" }] };
    case "default": {
      const out = schemaToJsonSchema(def.inner);
      out.default = structuredClone(def.value);
      return out;
    }
  }
}

function convertPath(pattern: string): { path: string; params: string[] } {
  requireText(pattern, "path");
  if (!pattern.startsWith("/")) throw invalid(`path must start with "/": ${pattern}`);
  if (pattern.includes("{") || pattern.includes("}") || pattern.includes("?")) {
    throw invalid(`path must use :param segments, not braces/query: ${pattern}`);
  }
  if (pattern === "/") return { path: "/", params: [] };
  if (pattern.endsWith("/")) throw invalid(`path must not end with "/": ${pattern}`);
  const params: string[] = [];
  const segments = pattern.slice(1).split("/");
  const converted = segments.map((segment) => {
    if (segment === "") throw invalid(`path has an empty segment: ${pattern}`);
    if (segment.startsWith(":")) {
      const name = segment.slice(1);
      if (!PARAM_NAME.test(name)) throw invalid(`invalid path parameter name: ${segment}`);
      if (params.includes(name)) throw invalid(`duplicate path parameter: ${name}`);
      params.push(name);
      return `{${name}}`;
    }
    if (segment.includes(":")) throw invalid(`":" is only allowed as a whole segment: ${segment}`);
    return segment;
  });
  return { path: `/${converted.join("/")}`, params };
}

function capitalize(text: string): string {
  return text.length === 0 ? text : text[0]!.toUpperCase() + text.slice(1);
}

function defaultOperationId(method: string, pattern: string, params: string[]): string {
  if (pattern === "/") return `${method}Root`;
  const parts = pattern
    .slice(1)
    .split("/")
    .map((segment) =>
      segment.startsWith(":")
        ? `By${capitalize(segment.slice(1))}`
        : capitalize(segment.replace(/[^A-Za-z0-9]+(.)?/g, (_m, c: string | undefined) =>
            c === undefined ? "" : c.toUpperCase(),
          )),
    );
  void params;
  return method + parts.join("");
}

function parameterObject(
  name: string,
  location: string,
  required: boolean,
  description: string | undefined,
  schema: Schema<unknown> | undefined,
): Record<string, unknown> {
  const out: Record<string, unknown> = { name, in: location, required };
  if (description !== undefined) out.description = requireText(description, "parameter description");
  out.schema = schema === undefined ? { type: "string" } : schemaToJsonSchema(schema);
  return out;
}

export function generateOpenApi(
  info: OpenApiInfo,
  operations: readonly OpenApiOperation[],
): Record<string, unknown> {
  const title = requireText(info?.title, "info.title");
  const version = requireText(info?.version, "info.version");
  const infoOut: Record<string, unknown> = { title, version };
  if (info.description !== undefined) {
    infoOut.description = requireText(info.description, "info.description");
  }

  const seenOperations = new Set<string>();
  const seenIds = new Set<string>();
  // path -> method -> operation object
  const byPath = new Map<string, Map<string, Record<string, unknown>>>();

  for (const op of operations) {
    const method = typeof op.method === "string" ? op.method.toLowerCase() : "";
    if (!(METHODS as readonly string[]).includes(method)) {
      throw invalid(`unsupported method: ${String(op.method)}`);
    }
    const { path, params } = convertPath(op.path);
    const key = `${method} ${path}`;
    if (seenOperations.has(key)) throw invalid(`duplicate operation: ${key}`);
    seenOperations.add(key);

    const operationId = op.operationId ?? defaultOperationId(method, op.path, params);
    if (!OPERATION_ID.test(operationId)) throw invalid(`invalid operationId: ${operationId}`);
    if (seenIds.has(operationId)) throw invalid(`duplicate operationId: ${operationId}`);
    seenIds.add(operationId);

    const out: Record<string, unknown> = { operationId };
    if (op.summary !== undefined) out.summary = requireText(op.summary, "summary");
    if (op.description !== undefined) out.description = requireText(op.description, "description");
    if (op.tags !== undefined) {
      const tags: string[] = [];
      for (const tag of op.tags) {
        requireText(tag, "tag");
        if (!tags.includes(tag)) tags.push(tag);
      }
      if (tags.length > 0) out.tags = tags;
    }
    if (op.deprecated === true) out.deprecated = true;

    const parameters: Record<string, unknown>[] = params.map((name) =>
      parameterObject(name, "path", true, undefined, undefined),
    );
    const declared = [...(op.parameters ?? [])];
    const seenParams = new Set<string>();
    for (const param of declared) {
      requireText(param.name, "parameter name");
      if (/\s/.test(param.name)) throw invalid(`parameter name must not contain spaces: ${param.name}`);
      if (param.in !== "query" && param.in !== "header") {
        throw invalid(`parameter "in" must be "query" or "header": ${String(param.in)}`);
      }
      const pKey = `${param.in}:${param.name}`;
      if (seenParams.has(pKey)) throw invalid(`duplicate parameter: ${pKey}`);
      seenParams.add(pKey);
    }
    declared.sort((a, b) =>
      a.in === b.in ? (a.name < b.name ? -1 : a.name > b.name ? 1 : 0) : a.in < b.in ? -1 : 1,
    );
    for (const param of declared) {
      parameters.push(
        parameterObject(param.name, param.in, param.required === true, param.description, param.schema),
      );
    }
    if (parameters.length > 0) out.parameters = parameters;

    if (op.requestBody !== undefined) {
      if (method === "get" || method === "head") {
        throw invalid(`requestBody is not allowed for ${method.toUpperCase()}`);
      }
      const body: Record<string, unknown> = { required: op.requestBody.required !== false };
      if (op.requestBody.description !== undefined) {
        body.description = requireText(op.requestBody.description, "requestBody description");
      }
      body.content = {
        "application/json": { schema: schemaToJsonSchema(op.requestBody.schema) },
      };
      out.requestBody = body;
    }

    const responses =
      op.responses === undefined || op.responses.length === 0
        ? [{ status: 200, description: "OK" }]
        : op.responses;
    const seenStatus = new Set<number>();
    const responsesOut: Record<string, unknown> = {};
    for (const response of [...responses].sort((a, b) => a.status - b.status)) {
      if (!Number.isInteger(response.status) || response.status < 100 || response.status > 599) {
        throw invalid(`response status must be an integer in 100..599: ${String(response.status)}`);
      }
      if (seenStatus.has(response.status)) {
        throw invalid(`duplicate response status: ${response.status}`);
      }
      seenStatus.add(response.status);
      const entry: Record<string, unknown> = {
        description: requireText(response.description, "response description"),
      };
      if (response.schema !== undefined) {
        entry.content = {
          "application/json": { schema: schemaToJsonSchema(response.schema) },
        };
      }
      responsesOut[String(response.status)] = entry;
    }
    out.responses = responsesOut;

    if (!byPath.has(path)) byPath.set(path, new Map());
    byPath.get(path)!.set(method, out);
  }

  const paths: Record<string, unknown> = {};
  for (const path of [...byPath.keys()].sort()) {
    const methods = byPath.get(path)!;
    const entry: Record<string, unknown> = {};
    for (const method of METHODS) {
      const operation = methods.get(method);
      if (operation !== undefined) entry[method] = operation;
    }
    paths[path] = entry;
  }

  return { openapi: "3.1.0", info: infoOut, paths };
}

/** Canonical JSON text (2-space indent, trailing newline). Byte-identical
 *  to the Rust edition's `openapi_json` for the same input. */
export function openApiJson(
  info: OpenApiInfo,
  operations: readonly OpenApiOperation[],
): string {
  return `${JSON.stringify(generateOpenApi(info, operations), null, 2)}\n`;
}
