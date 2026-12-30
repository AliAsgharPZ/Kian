import assert from "node:assert/strict";
import test from "node:test";
import {
  builtinRegistry,
  errorStatus,
  generateOpenApi,
  KianError,
  openApiJson,
  s,
  schemaToJsonSchema,
} from "../src/index.ts";

function codeOf(fn: () => unknown): KianError {
  try { fn(); } catch (err) {
    assert.ok(err instanceof KianError);
    return err;
  }
  assert.fail("expected throw");
}

// Shared golden vector: byte-identical to the Rust edition test.
const GOLDEN = `{
  "openapi": "3.1.0",
  "info": {
    "title": "Demo API",
    "version": "1.0.0"
  },
  "paths": {
    "/users": {
      "post": {
        "operationId": "postUsers",
        "requestBody": {
          "required": true,
          "content": {
            "application/json": {
              "schema": {
                "type": "object",
                "properties": {
                  "name": {
                    "type": "string",
                    "minLength": 1
                  },
                  "role": {
                    "type": "string",
                    "enum": [
                      "admin",
                      "user"
                    ],
                    "default": "user"
                  },
                  "nick": {
                    "anyOf": [
                      {
                        "type": "string"
                      },
                      {
                        "type": "null"
                      }
                    ]
                  }
                },
                "required": [
                  "name"
                ],
                "additionalProperties": false
              }
            }
          }
        },
        "responses": {
          "201": {
            "description": "Created"
          }
        }
      }
    },
    "/users/{id}": {
      "get": {
        "operationId": "getUsersById",
        "summary": "Get user",
        "tags": [
          "users"
        ],
        "parameters": [
          {
            "name": "id",
            "in": "path",
            "required": true,
            "schema": {
              "type": "string"
            }
          },
          {
            "name": "verbose",
            "in": "query",
            "required": false,
            "schema": {
              "type": "boolean"
            }
          }
        ],
        "responses": {
          "200": {
            "description": "OK",
            "content": {
              "application/json": {
                "schema": {
                  "type": "object",
                  "properties": {
                    "name": {
                      "type": "string",
                      "minLength": 1
                    },
                    "role": {
                      "type": "string",
                      "enum": [
                        "admin",
                        "user"
                      ],
                      "default": "user"
                    },
                    "nick": {
                      "anyOf": [
                        {
                          "type": "string"
                        },
                        {
                          "type": "null"
                        }
                      ]
                    }
                  },
                  "required": [
                    "name"
                  ],
                  "additionalProperties": false
                }
              }
            }
          },
          "404": {
            "description": "Not found"
          }
        }
      }
    }
  }
}
`;

test("openapi golden: exact JSON, sorted paths/responses, schema conversion", () => {
  const body = s.object({
    name: s.string({ minLength: 1 }),
    role: s.enum(["admin", "user"]).default("user"),
    nick: s.string().nullable().optional(),
  });
  const json = openApiJson({ title: "Demo API", version: "1.0.0" }, [
    {
      method: "GET", path: "/users/:id", summary: "Get user", tags: ["users"],
      parameters: [{ name: "verbose", in: "query", schema: s.boolean() }],
      responses: [
        { status: 404, description: "Not found" },
        { status: 200, description: "OK", schema: body },
      ],
    },
    {
      method: "POST", path: "/users", requestBody: { schema: body },
      responses: [{ status: 201, description: "Created" }],
    },
  ]);
  assert.equal(json, GOLDEN);
  assert.deepEqual(JSON.parse(json).openapi, "3.1.0");
});

test("openapi defaults: root operationId, default 200, deprecated/tags dedupe", () => {
  const doc = generateOpenApi({ title: "T", version: "2" }, [
    { method: "get", path: "/" },
    { method: "DELETE", path: "/user-profiles/:user_id", deprecated: true, tags: ["a", "a"] },
  ]) as any;
  assert.equal(doc.paths["/"].get.operationId, "getRoot");
  assert.deepEqual(doc.paths["/"].get.responses, { "200": { description: "OK" } });
  const del = doc.paths["/user-profiles/{user_id}"].delete;
  assert.equal(del.operationId, "deleteUserProfilesByUser_id");
  assert.equal(del.deprecated, true);
  assert.deepEqual(del.tags, ["a"]);
});

test("openapi schema conversion: number/array/object required", () => {
  assert.deepEqual(schemaToJsonSchema(s.number({ min: 0.5, max: 2 })), {
    type: "number", minimum: 0.5, maximum: 2,
  });
  assert.deepEqual(schemaToJsonSchema(s.array(s.integer(), { minItems: 1 })), {
    type: "array", items: { type: "integer" }, minItems: 1,
  });
  assert.deepEqual(schemaToJsonSchema(s.object({ a: s.boolean().optional() })), {
    type: "object",
    properties: { a: { type: "boolean" } },
    additionalProperties: false,
  });
});

test("openapi invalid: duplicates, path, method, body, status, capability", () => {
  const info = { title: "T", version: "1" };
  const cases: Array<() => unknown> = [
    () => generateOpenApi({ title: "", version: "1" }, []),
    () => generateOpenApi(info, [{ method: "FETCH", path: "/x" }]),
    () => generateOpenApi(info, [{ method: "GET", path: "x" }]),
    () => generateOpenApi(info, [{ method: "GET", path: "/x/{id}" }]),
    () => generateOpenApi(info, [{ method: "GET", path: "/x/:id/:id" }]),
    () => generateOpenApi(info, [{ method: "GET", path: "/x/" }]),
    () => generateOpenApi(info, [
      { method: "GET", path: "/x" }, { method: "get", path: "/x" },
    ]),
    () => generateOpenApi(info, [
      { method: "GET", path: "/x", operationId: "same" },
      { method: "POST", path: "/y", operationId: "same" },
    ]),
    () => generateOpenApi(info, [
      { method: "GET", path: "/x", requestBody: { schema: s.string() } },
    ]),
    () => generateOpenApi(info, [
      { method: "GET", path: "/x", responses: [{ status: 99, description: "x" }] },
    ]),
    () => generateOpenApi(info, [
      { method: "GET", path: "/x", parameters: [
        { name: "q", in: "query" }, { name: "q", in: "query" },
      ] },
    ]),
  ];
  for (const fn of cases) assert.equal(codeOf(fn).code, "openapi.invalid");
  assert.equal(errorStatus("openapi.invalid"), 400);
  assert.ok(builtinRegistry().has("openapi.document"));
});
