//! Slice 14 vectors: OpenAPI generation. The golden JSON is byte-identical
//! to the TypeScript edition test for the same input.

use kian_core::{
    builtin_registry, error_status, generate_openapi, openapi_json, schema_to_json_schema,
    ErrorCode, OpenApiInfo, OpenApiOperation, OpenApiParameter, OpenApiRequestBody,
    OpenApiResponse, Schema, Value,
};

const GOLDEN: &str = r#"{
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
"#;

fn body_schema() -> Schema {
    Schema::object(vec![
        ("name", Schema::string().min_length(1).unwrap()),
        (
            "role",
            Schema::enumeration(&["admin", "user"])
                .unwrap()
                .default(Value::from("user"))
                .unwrap(),
        ),
        ("nick", Schema::string().nullable().optional()),
    ])
    .unwrap()
}

#[test]
fn openapi_golden_exact_json() {
    let info = OpenApiInfo::new("Demo API", "1.0.0");
    let operations = vec![
        OpenApiOperation::new("GET", "/users/:id")
            .summary("Get user")
            .tags(&["users"])
            .parameter(OpenApiParameter::query("verbose").with_schema(Schema::boolean()))
            .response(OpenApiResponse::new(404, "Not found"))
            .response(OpenApiResponse::new(200, "OK").with_schema(body_schema())),
        OpenApiOperation::new("POST", "/users")
            .request_body(OpenApiRequestBody::new(body_schema()))
            .response(OpenApiResponse::new(201, "Created")),
    ];
    assert_eq!(openapi_json(&info, &operations).unwrap(), GOLDEN);
}

#[test]
fn openapi_defaults_and_schema_conversion() {
    let info = OpenApiInfo::new("T", "2");
    let doc = generate_openapi(
        &info,
        &[
            OpenApiOperation::new("get", "/"),
            OpenApiOperation::new("DELETE", "/user-profiles/:user_id")
                .deprecated()
                .tags(&["a", "a"]),
        ],
    )
    .unwrap();
    let paths = doc.get("paths").unwrap();
    let root = paths.get("/").unwrap().get("get").unwrap();
    assert_eq!(root.get("operationId"), Some(&Value::from("getRoot")));
    let del = paths
        .get("/user-profiles/{user_id}")
        .unwrap()
        .get("delete")
        .unwrap();
    assert_eq!(
        del.get("operationId"),
        Some(&Value::from("deleteUserProfilesByUser_id"))
    );
    assert_eq!(del.get("deprecated"), Some(&Value::Bool(true)));

    assert_eq!(
        schema_to_json_schema(&Schema::number().min(0.5).unwrap().max(2.0).unwrap()),
        Value::Object(vec![
            ("type".to_string(), Value::from("number")),
            ("minimum".to_string(), Value::Number(0.5)),
            ("maximum".to_string(), Value::Number(2.0)),
        ])
    );
}

#[test]
fn openapi_invalid_cases() {
    let info = OpenApiInfo::new("T", "1");
    let cases: Vec<Vec<OpenApiOperation>> = vec![
        vec![OpenApiOperation::new("FETCH", "/x")],
        vec![OpenApiOperation::new("GET", "x")],
        vec![OpenApiOperation::new("GET", "/x/{id}")],
        vec![OpenApiOperation::new("GET", "/x/:id/:id")],
        vec![OpenApiOperation::new("GET", "/x/")],
        vec![
            OpenApiOperation::new("GET", "/x"),
            OpenApiOperation::new("get", "/x"),
        ],
        vec![
            OpenApiOperation::new("GET", "/x").operation_id("same"),
            OpenApiOperation::new("POST", "/y").operation_id("same"),
        ],
        vec![OpenApiOperation::new("GET", "/x")
            .request_body(OpenApiRequestBody::new(Schema::string()))],
        vec![OpenApiOperation::new("GET", "/x").response(OpenApiResponse::new(99, "x"))],
        vec![OpenApiOperation::new("GET", "/x")
            .parameter(OpenApiParameter::query("q"))
            .parameter(OpenApiParameter::query("q"))],
    ];
    for case in &cases {
        let err = generate_openapi(&info, case).unwrap_err();
        assert_eq!(err.code, ErrorCode::OpenApiInvalid, "{case:?}");
    }
    let err = generate_openapi(&OpenApiInfo::new("", "1"), &[]).unwrap_err();
    assert_eq!(err.code, ErrorCode::OpenApiInvalid);
    assert_eq!(error_status(ErrorCode::OpenApiInvalid), 400);
    assert_eq!(ErrorCode::OpenApiInvalid.as_str(), "openapi.invalid");
    assert!(builtin_registry().has("openapi.document"));
}
