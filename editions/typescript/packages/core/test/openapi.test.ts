import assert from "node:assert/strict";
import test from "node:test";
import {
  KianError,
  openApiDocument,
  openApiJson,
  s,
  schemaToJsonSchema,
  type OpenApiOptions,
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

test("schemaToJsonSchema: every kind, exact shape and key order", () => {
  assert.deepEqual(schemaToJsonSchema(s.string()), { type: "string" });
  assert.deepEqual(
    Object.entries(schemaToJsonSchema(s.string({ minLength: 1, maxLength: 5 }))),
    [
      ["type", "string"],
      ["minLength", 1],
      ["maxLength", 5],
    ],
  );
  assert.deepEqual(schemaToJsonSchema(s.number({ min: 0.5 })), {
    type: "number",
    minimum: 0.5,
  });
  assert.deepEqual(schemaToJsonSchema(s.integer({ min: 1, max: 9 })), {
    type: "integer",
    minimum: 1,
    maximum: 9,
  });
  assert.deepEqual(schemaToJsonSchema(s.boolean()), { type: "boolean" });
  assert.deepEqual(schemaToJsonSchema(s.enum(["b", "a"])), {
    type: "string",
    enum: ["b", "a"],
  });
  assert.deepEqual(
    schemaToJsonSchema(s.array(s.integer(), { minItems: 1, maxItems: 3 })),
    {
      type: "array",
      items: { type: "integer" },
      minItems: 1,
      maxItems: 3,
    },
  );
  // optional unwraps; nullable wraps in anyOf; default appends last,
  // also after a nullable anyOf.
  assert.deepEqual(schemaToJsonSchema(s.string().optional()), { type: "string" });
  assert.deepEqual(schemaToJsonSchema(s.string().nullable()), {
    anyOf: [{ type: "string" }, { type: "null" }],
  });
  assert.deepEqual(
    Object.entries(schemaToJsonSchema(s.integer().nullable().default(null))),
    [
      ["anyOf", [{ type: "integer" }, { type: "null" }]],
      ["default", null],
    ],
  );
  assert.deepEqual(schemaToJsonSchema(s.string().default("x")), {
    type: "string",
    default: "x",
  });
});

test("schemaToJsonSchema: object properties, required, additionalProperties", () => {
  const schema = s.object({
    id: s.integer(),
    nick: s.string().optional(),
    role: s.enum(["admin", "user"]).default("user"),
    bio: s.string().nullable(),
    nested: s.object({ flag: s.boolean().optional() }),
  });
  const mapped = schemaToJsonSchema(schema);
  assert.deepEqual(Object.keys(mapped), [
    "type",
    "properties",
    "required",
    "additionalProperties",
  ]);
  assert.deepEqual(Object.keys(mapped["properties"] as object), [
    "id",
    "nick",
    "role",
    "bio",
    "nested",
  ]);
  // nullable is required; optional/default are not.
  assert.deepEqual(mapped["required"], ["id", "bio", "nested"]);
  assert.equal(mapped["additionalProperties"], false);
  // No required fields -> required key omitted entirely.
  const allOptional = schemaToJsonSchema(
    s.object({ a: s.string().optional(), b: s.integer().default(1) }),
  );
  assert.deepEqual(Object.keys(allOptional), [
    "type",
    "properties",
    "additionalProperties",
  ]);
  // Non-schema input is openapi.invalid.
  const err = errOf(() => schemaToJsonSchema({} as never));
  assert.equal(err.code, "openapi.invalid");
  assert.deepEqual(err.details, { key: "schema" });
});

const VECTOR_OPTIONS: OpenApiOptions = {
  title: "Pet API",
  version: "1.0.0",
  description: "Pets.",
  routes: [
    {
      method: "GET",
      path: "/pets/:petId",
      summary: "Get pet",
      operationId: "getPet",
      tags: ["pets"],
      params: s.object({ petId: s.integer({ min: 1 }) }),
      query: s.object({ verbose: s.boolean().optional() }),
      responses: {
        200: {
          description: "A pet",
          schema: s.object({
            name: s.string({ minLength: 1 }),
            tag: s.enum(["a", "b"]).nullable(),
            score: s.number({ min: 0, max: 9.5 }).default(1.5),
          }),
        },
        404: { description: "Not found" },
      },
    },
    {
      method: "post",
      path: "/pets",
      operationId: "createPet",
      body: s.object({ name: s.string() }),
      responses: { 201: { description: "Created" } },
    },
  ],
};

// Hand-computed from the slice 15 contract: paths sorted (/pets before
// /pets/{petId}), operation/parameter/response key order normative.
const VECTOR_JSON =
  '{"openapi":"3.1.0","info":{"title":"Pet API","version":"1.0.0","description":"Pets."},' +
  '"paths":{"/pets":{"post":{"operationId":"createPet",' +
  '"requestBody":{"required":true,"content":{"application/json":{"schema":' +
  '{"type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}}}},' +
  '"responses":{"201":{"description":"Created"}}}},' +
  '"/pets/{petId}":{"get":{"operationId":"getPet","summary":"Get pet","tags":["pets"],' +
  '"parameters":[{"name":"petId","in":"path","required":true,"schema":{"type":"integer","minimum":1}},' +
  '{"name":"verbose","in":"query","required":false,"schema":{"type":"boolean"}}],' +
  '"responses":{"200":{"description":"A pet","content":{"application/json":{"schema":' +
  '{"type":"object","properties":{"name":{"type":"string","minLength":1},' +
  '"tag":{"anyOf":[{"type":"string","enum":["a","b"]},{"type":"null"}]},' +
  '"score":{"type":"number","minimum":0,"maximum":9.5,"default":1.5}},' +
  '"required":["name","tag"],"additionalProperties":false}}}},' +
  '"404":{"description":"Not found"}}}}}}';

test("openApiJson: exact string vector (params/query/body/responses/nullable/default/enum)", () => {
  assert.equal(openApiJson(VECTOR_OPTIONS), VECTOR_JSON);
  assert.deepEqual(openApiDocument(VECTOR_OPTIONS), JSON.parse(VECTOR_JSON));
});

test("openApiDocument: empty routes, description rules, trimming", () => {
  assert.deepEqual(openApiDocument({ title: " T ", version: " 2 " }), {
    openapi: "3.1.0",
    info: { title: "T", version: "2" },
    paths: {},
  });
  // Empty description is omitted, not an error.
  assert.deepEqual(
    openApiDocument({ title: "T", version: "2", description: "   ", routes: [] }),
    { openapi: "3.1.0", info: { title: "T", version: "2" }, paths: {} },
  );
});

test("openApiDocument: method order within path, parameter order, defaults", () => {
  const doc = openApiDocument({
    title: "T",
    version: "1",
    routes: [
      {
        method: "DELETE",
        path: "/a/:id",
        responses: { 204: { description: "Gone" } },
      },
      {
        method: "get",
        path: "/a/:id",
        query: s.object({ q: s.string(), page: s.integer().default(1) }),
        headers: s.object({ "x-trace": s.string().optional() }),
        body: s.string().optional(),
        responses: {
          500: { description: "Error" },
          200: { description: "OK" },
        },
      },
      { method: "PUT", path: "/a/:id", responses: { 200: { description: "OK" } } },
    ],
  });
  const paths = doc["paths"] as Record<string, Record<string, unknown>>;
  assert.deepEqual(Object.keys(paths), ["/a/{id}"]);
  assert.deepEqual(Object.keys(paths["/a/{id}"] as object), [
    "get",
    "put",
    "delete",
  ]);
  const get = (paths["/a/{id}"] as Record<string, Record<string, unknown>>)[
    "get"
  ] as Record<string, unknown>;
  // Path param without a params schema defaults to {type:"string"} and
  // is required; query default-wrapped is not required; header last.
  assert.deepEqual(get["parameters"], [
    { name: "id", in: "path", required: true, schema: { type: "string" } },
    { name: "q", in: "query", required: true, schema: { type: "string" } },
    { name: "page", in: "query", required: false, schema: { type: "integer", default: 1 } },
    { name: "x-trace", in: "header", required: false, schema: { type: "string" } },
  ]);
  assert.deepEqual(get["requestBody"], {
    required: false,
    content: { "application/json": { schema: { type: "string" } } },
  });
  // Responses sorted ascending regardless of declaration order.
  assert.deepEqual(Object.keys(get["responses"] as object), ["200", "500"]);
});

test("openApiDocument: tags trimmed/deduped, empty tags omitted, root path", () => {
  const doc = openApiDocument({
    title: "T",
    version: "1",
    routes: [
      {
        method: "get",
        path: "/",
        tags: [" pets ", "pets", "admin"],
        responses: { 200: { description: "OK" } },
      },
      {
        method: "get",
        path: "/x",
        tags: [],
        responses: { 200: { description: "OK" } },
      },
    ],
  });
  const paths = doc["paths"] as Record<string, Record<string, Record<string, unknown>>>;
  assert.deepEqual(Object.keys(paths), ["/", "/x"]);
  assert.deepEqual(paths["/"]?.["get"]?.["tags"], ["pets", "admin"]);
  assert.equal("tags" in (paths["/x"]?.["get"] as object), false);
});

test("openApiDocument invalid: info before routes, first route defect wins", () => {
  const base = { title: "T", version: "1" };
  const cases: [OpenApiOptions, string][] = [
    [{ title: "  ", version: "1" }, "title"],
    [{ title: "x".repeat(201), version: "1" }, "title"],
    [{ title: "T", version: "" }, "version"],
    [{ ...base, description: "a\u0001b" }, "description"],
    [{ ...base, description: "x".repeat(2001) }, "description"],
    // Info defect beats a route defect.
    [
      {
        title: "",
        version: "1",
        routes: [{ method: "nope", path: "/x", responses: {} }],
      },
      "title",
    ],
    [
      { ...base, routes: [{ method: "fetch", path: "/x", responses: { 200: { description: "OK" } } }] },
      "method",
    ],
    [
      { ...base, routes: [{ method: "get", path: "x", responses: { 200: { description: "OK" } } }] },
      "path",
    ],
    [
      { ...base, routes: [{ method: "get", path: "/x/", responses: { 200: { description: "OK" } } }] },
      "path",
    ],
    [
      { ...base, routes: [{ method: "get", path: "/x//y", responses: { 200: { description: "OK" } } }] },
      "path",
    ],
    [
      { ...base, routes: [{ method: "get", path: "/x?q=1", responses: { 200: { description: "OK" } } }] },
      "path",
    ],
    [
      { ...base, routes: [{ method: "get", path: "/x/{id}", responses: { 200: { description: "OK" } } }] },
      "path",
    ],
    [
      { ...base, routes: [{ method: "get", path: "/x/a:id", responses: { 200: { description: "OK" } } }] },
      "path",
    ],
    [
      { ...base, routes: [{ method: "get", path: "/:id/:id", responses: { 200: { description: "OK" } } }] },
      "path",
    ],
    [
      { ...base, routes: [{ method: "get", path: "/:1bad", responses: { 200: { description: "OK" } } }] },
      "path",
    ],
    [
      {
        ...base,
        routes: [
          {
            method: "get",
            path: "/x",
            summary: " ",
            responses: { 200: { description: "OK" } },
          },
        ],
      },
      "summary",
    ],
    [
      {
        ...base,
        routes: [
          {
            method: "get",
            path: "/x",
            operationId: "1bad",
            responses: { 200: { description: "OK" } },
          },
        ],
      },
      "operationId",
    ],
    [
      {
        ...base,
        routes: [
          {
            method: "get",
            path: "/x",
            tags: ["ok", " "],
            responses: { 200: { description: "OK" } },
          },
        ],
      },
      "tags",
    ],
    [
      {
        ...base,
        routes: [
          {
            method: "get",
            path: "/x/:id",
            params: s.string() as never,
            responses: { 200: { description: "OK" } },
          },
        ],
      },
      "params",
    ],
    [
      {
        ...base,
        routes: [
          {
            method: "get",
            path: "/x/:id",
            params: s.object({ other: s.string() }),
            responses: { 200: { description: "OK" } },
          },
        ],
      },
      "params",
    ],
    [
      {
        ...base,
        routes: [
          {
            method: "get",
            path: "/x",
            query: s.object({ q: s.string() }).optional() as never,
            responses: { 200: { description: "OK" } },
          },
        ],
      },
      "query",
    ],
    [
      {
        ...base,
        routes: [
          {
            method: "get",
            path: "/x",
            headers: s.array(s.string()) as never,
            responses: { 200: { description: "OK" } },
          },
        ],
      },
      "headers",
    ],
    [
      {
        ...base,
        routes: [
          {
            method: "post",
            path: "/x",
            body: {} as never,
            responses: { 200: { description: "OK" } },
          },
        ],
      },
      "body",
    ],
    [{ ...base, routes: [{ method: "get", path: "/x", responses: {} }] }, "responses"],
    [
      { ...base, routes: [{ method: "get", path: "/x", responses: { 99: { description: "OK" } } }] },
      "responses",
    ],
    [
      { ...base, routes: [{ method: "get", path: "/x", responses: { 600: { description: "OK" } } }] },
      "responses",
    ],
    [
      {
        ...base,
        routes: [{ method: "get", path: "/x", responses: { 200: { description: " " } } }],
      },
      "responses",
    ],
  ];
  for (const [options, key] of cases) {
    const err = errOf(() => openApiDocument(options));
    assert.equal(err.code, "openapi.invalid", JSON.stringify(options));
    assert.deepEqual(err.details, { key }, JSON.stringify(options));
    assert.ok(
      err.message.startsWith(`Invalid OpenAPI: "${key}" must be `),
      err.message,
    );
  }
});

test("openApiDocument invalid: duplicate route shape and operationId", () => {
  const dupRoute = errOf(() =>
    openApiDocument({
      title: "T",
      version: "1",
      routes: [
        { method: "get", path: "/pets/:id", responses: { 200: { description: "OK" } } },
        { method: "GET", path: "/pets/:name", responses: { 200: { description: "OK" } } },
      ],
    }),
  );
  assert.equal(dupRoute.code, "openapi.invalid");
  assert.deepEqual(dupRoute.details, { key: "routes" });
  assert.equal(
    dupRoute.message,
    'Invalid OpenAPI: "routes" must be unique method + path combinations.',
  );

  const dupOperation = errOf(() =>
    openApiDocument({
      title: "T",
      version: "1",
      routes: [
        {
          method: "get",
          path: "/a",
          operationId: "same",
          responses: { 200: { description: "OK" } },
        },
        {
          method: "post",
          path: "/b",
          operationId: "same",
          responses: { 200: { description: "OK" } },
        },
      ],
    }),
  );
  assert.deepEqual(dupOperation.details, { key: "operationId" });
});

test("exact invalid messages mirror the Rust edition (path, responses, ...)", () => {
  const base = { title: "T", version: "1" };
  const path = errOf(() =>
    openApiDocument({
      ...base,
      routes: [{ method: "get", path: "/x/", responses: { 200: { description: "OK" } } }],
    }),
  );
  assert.equal(
    path.message,
    'Invalid OpenAPI: "path" must be a path starting with "/" (max 512 characters, non-empty segments, :param segments, no query, fragment or trailing slash).',
  );
  assert.equal(
    path.remediation,
    'Set "path" to a path starting with "/" (max 512 characters, non-empty segments, :param segments, no query, fragment or trailing slash).',
  );
  assert.deepEqual(path.details, { key: "path" });
  const responses = errOf(() =>
    openApiDocument({
      ...base,
      routes: [{ method: "get", path: "/x", responses: {} }],
    }),
  );
  assert.equal(
    responses.message,
    'Invalid OpenAPI: "responses" must be a non-empty map of status codes (100-599) to {description, schema?}.',
  );
  assert.equal(
    responses.remediation,
    'Set "responses" to a non-empty map of status codes (100-599) to {description, schema?}.',
  );
  assert.deepEqual(responses.details, { key: "responses" });
  // A bad response description uses the shared text expected string.
  assert.equal(
    errOf(() =>
      openApiDocument({
        ...base,
        routes: [{ method: "get", path: "/x", responses: { 200: { description: " " } } }],
      }),
    ).message,
    'Invalid OpenAPI: "responses" must be a non-empty string of at most 500 characters without control characters.',
  );
  assert.equal(
    errOf(() =>
      openApiDocument({
        ...base,
        routes: [{ method: "fetch", path: "/x", responses: { 200: { description: "OK" } } }],
      }),
    ).message,
    'Invalid OpenAPI: "method" must be one of get, put, post, delete, options, head, patch, trace.',
  );
  assert.equal(
    errOf(() =>
      openApiDocument({
        ...base,
        routes: [
          {
            method: "get",
            path: "/x",
            operationId: "1bad",
            responses: { 200: { description: "OK" } },
          },
        ],
      }),
    ).message,
    'Invalid OpenAPI: "operationId" must be a string matching [A-Za-z][A-Za-z0-9_-]*, at most 128 characters.',
  );
  assert.equal(
    errOf(() =>
      openApiDocument({
        ...base,
        routes: [
          {
            method: "get",
            path: "/x/:id",
            params: s.object({ other: s.string() }),
            responses: { 200: { description: "OK" } },
          },
        ],
      }),
    ).message,
    'Invalid OpenAPI: "params" must be an object schema declaring only path parameters.',
  );
  assert.equal(
    errOf(() =>
      openApiDocument({
        ...base,
        routes: [
          { method: "get", path: "/x", tags: [" "], responses: { 200: { description: "OK" } } },
        ],
      }),
    ).message,
    'Invalid OpenAPI: "tags" must be a non-empty string of at most 64 characters without control characters.',
  );
});
