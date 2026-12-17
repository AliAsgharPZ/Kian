//! Shared slice-2 vectors (Leader locks 262/266/275, from FireFox's table
//! topics: scalar precedence/canonical expected, dangerous field names,
//! exact number/string boundaries, schema.invalid/snapshot,
//! optional/default/array, input domain). The TypeScript edition carries
//! the same vectors with identical inputs and expected outputs; TS-only
//! vectors (lone surrogate, sparse hole, unknown options, cyclic schema)
//! have no Rust counterpart because those inputs are unrepresentable here.

use kian_core::{validate, ErrorCode, Schema, Value};

fn obj(fields: Vec<(&str, Value)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn errors(schema: &Schema, value: &Value) -> Vec<(String, String, String, String)> {
    validate(schema, value)
        .unwrap_err()
        .iter()
        .map(|e| {
            (
                e.path.clone(),
                e.code.as_str().to_string(),
                e.expected.clone(),
                e.received.clone(),
            )
        })
        .collect()
}

fn err(path: &str, code: &str, expected: &str, received: &str) -> (String, String, String, String) {
    (
        path.to_string(),
        code.to_string(),
        expected.to_string(),
        received.to_string(),
    )
}

#[test]
fn vectors_scalar_precedence_type_enum_length_range_first_error_only() {
    let schema = Schema::enumeration(&["ab", "cd"]).unwrap();
    assert_eq!(
        errors(&schema, &Value::from(7)),
        vec![err("", "validation.type", "one of \"ab\"|\"cd\"", "number")]
    );
    assert_eq!(
        errors(&schema, &Value::from("a")),
        vec![err("", "validation.enum", "one of \"ab\"|\"cd\"", "string")]
    );
    let schema = Schema::string()
        .min_length(2)
        .unwrap()
        .max_length(3)
        .unwrap();
    assert_eq!(
        errors(&schema, &Value::from("a")),
        vec![err(
            "",
            "validation.length",
            "string with at least 2 characters",
            "string"
        )]
    );
    assert_eq!(
        errors(&schema, &Value::from("abcd")),
        vec![err(
            "",
            "validation.length",
            "string with at most 3 characters",
            "string"
        )]
    );
    assert!(validate(&schema, &Value::from("ab")).is_ok());
    assert!(validate(&schema, &Value::from("abc")).is_ok());
    let schema = Schema::integer().min(2.0).unwrap().max(3.0).unwrap();
    assert_eq!(
        errors(&schema, &Value::from(1)),
        vec![err("", "validation.range", "integer >= 2", "number")]
    );
    assert_eq!(
        errors(&schema, &Value::from(4)),
        vec![err("", "validation.range", "integer <= 3", "number")]
    );
    assert!(validate(&schema, &Value::from(2)).is_ok());
    let schema = Schema::number().min(0.5).unwrap().max(1.5).unwrap();
    assert!(validate(&schema, &Value::Number(1.5)).is_ok());
    assert_eq!(
        errors(&Schema::number().min(0.5).unwrap(), &Value::Number(0.25)),
        vec![err("", "validation.range", "number >= 0.5", "number")]
    );
    assert_eq!(
        errors(&Schema::integer().min(10.0).unwrap(), &Value::Number(1.5)),
        vec![err("", "validation.type", "integer", "number")]
    );
}

#[test]
fn vectors_canonical_expected_received() {
    let schema = Schema::object(vec![("a", Schema::string())]).unwrap();
    assert_eq!(
        errors(&schema, &obj(vec![])),
        vec![err("a", "validation.required", "string", "missing")]
    );
    let schema = Schema::object(vec![("a", Schema::string().nullable())]).unwrap();
    assert_eq!(
        errors(&schema, &obj(vec![])),
        vec![err("a", "validation.required", "string or null", "missing")]
    );
    let schema =
        Schema::object(vec![("a", Schema::enumeration(&["x"]).unwrap().optional())]).unwrap();
    assert_eq!(validate(&schema, &obj(vec![])).unwrap(), obj(vec![]));
    let schema = Schema::object(vec![("a", Schema::string())]).unwrap();
    assert_eq!(
        errors(
            &schema,
            &obj(vec![("a", Value::from("x")), ("b", Value::from(1))])
        ),
        vec![err(
            "b",
            "validation.unknown_field",
            "a declared field",
            "number"
        )]
    );
    assert_eq!(
        errors(&Schema::string(), &Value::from(42)),
        vec![err("", "validation.type", "string", "number")]
    );
    assert_eq!(
        errors(&Schema::string(), &Value::Null),
        vec![err("", "validation.type", "string", "null")]
    );
    assert_eq!(
        errors(&Schema::string(), &Value::Array(vec![])),
        vec![err("", "validation.type", "string", "array")]
    );
    assert_eq!(
        errors(&Schema::string(), &obj(vec![])),
        vec![err("", "validation.type", "string", "object")]
    );
    assert_eq!(
        errors(&Schema::boolean(), &Value::from("true")),
        vec![err("", "validation.type", "boolean", "string")]
    );
    assert_eq!(
        errors(&schema, &Value::Array(vec![Value::from(1)])),
        vec![err("", "validation.type", "object", "array")]
    );
    assert_eq!(
        errors(&Schema::array(Schema::string()), &obj(vec![])),
        vec![err("", "validation.type", "array", "object")]
    );
}

#[test]
fn vectors_dangerous_and_empty_field_names_are_legal() {
    let schema = Schema::object(vec![
        ("__proto__", Schema::string()),
        ("constructor", Schema::integer()),
        ("prototype", Schema::boolean()),
        ("", Schema::string()),
    ])
    .unwrap();
    let input = obj(vec![
        ("__proto__", Value::from("x")),
        ("constructor", Value::from(1)),
        ("prototype", Value::from(true)),
        ("", Value::from("empty")),
    ]);
    assert_eq!(validate(&schema, &input).unwrap(), input);
    let schema = Schema::object(vec![("a", Schema::string())]).unwrap();
    // Undeclared dangerous/empty names are plain unknown_field, sorted.
    assert_eq!(
        errors(
            &schema,
            &obj(vec![
                ("a", Value::from("x")),
                ("__proto__", Value::from(1)),
                ("constructor", Value::from(2)),
                ("prototype", Value::from(3)),
                ("", Value::from(4)),
            ])
        ),
        vec![
            err("", "validation.unknown_field", "a declared field", "number"),
            err(
                "__proto__",
                "validation.unknown_field",
                "a declared field",
                "number"
            ),
            err(
                "constructor",
                "validation.unknown_field",
                "a declared field",
                "number"
            ),
            err(
                "prototype",
                "validation.unknown_field",
                "a declared field",
                "number"
            ),
        ]
    );
    // Raw JSON text is a string, never parsed into an object.
    assert_eq!(
        errors(&schema, &Value::from("{\"a\":\"x\"}")),
        vec![err("", "validation.type", "object", "string")]
    );
}

#[test]
fn vectors_exact_number_boundaries() {
    assert!(validate(&Schema::integer(), &Value::Number(9_007_199_254_740_991.0)).is_ok());
    assert!(validate(&Schema::integer(), &Value::Number(-9_007_199_254_740_991.0)).is_ok());
    assert_eq!(
        errors(&Schema::integer(), &Value::Number(9_007_199_254_740_992.0)),
        vec![err("", "validation.type", "integer", "number")]
    );
    assert_eq!(
        errors(&Schema::integer(), &Value::Number(-9_007_199_254_740_992.0)),
        vec![err("", "validation.type", "integer", "number")]
    );
    assert!(validate(&Schema::number(), &Value::Number(9_007_199_254_740_992.0)).is_ok());
    assert_eq!(
        errors(&Schema::number(), &Value::Number(f64::NAN)),
        vec![err("", "validation.type", "number", "number")]
    );
    assert_eq!(
        errors(&Schema::number(), &Value::Number(f64::INFINITY)),
        vec![err("", "validation.type", "number", "number")]
    );
    for schema in [Schema::number(), Schema::integer()] {
        let normalized = validate(&schema, &Value::Number(-0.0)).unwrap();
        assert_eq!(normalized, Value::Number(0.0));
        if let Value::Number(n) = normalized {
            assert!(n.is_sign_positive());
        }
    }
    // Bound formatting matches JS number-to-string, character for character.
    assert_eq!(
        errors(&Schema::number().min(1e21).unwrap(), &Value::from(0)),
        vec![err("", "validation.range", "number >= 1e+21", "number")]
    );
    assert_eq!(
        errors(&Schema::number().max(1e-7).unwrap(), &Value::from(1)),
        vec![err("", "validation.range", "number <= 1e-7", "number")]
    );
}

#[test]
fn vectors_exact_string_boundaries_code_points_no_normalization() {
    let schema = Schema::string().max_length(1).unwrap();
    assert!(validate(&schema, &Value::from("🍑")).is_ok());
    assert_eq!(
        errors(&schema, &Value::from("🍑🍑")),
        vec![err(
            "",
            "validation.length",
            "string with at most 1 characters",
            "string"
        )]
    );
    let nfc = "\u{00e9}";
    let nfd = "e\u{0301}";
    let schema = Schema::enumeration(&[nfc]).unwrap();
    assert!(validate(&schema, &Value::from(nfc)).is_ok());
    assert_eq!(
        errors(&schema, &Value::from(nfd)),
        vec![err(
            "",
            "validation.enum",
            &format!("one of \"{nfc}\""),
            "string"
        )]
    );
    assert!(validate(&Schema::string().max_length(2).unwrap(), &Value::from(nfd)).is_ok());
    assert_eq!(
        errors(&Schema::string().max_length(1).unwrap(), &Value::from(nfd)),
        vec![err(
            "",
            "validation.length",
            "string with at most 1 characters",
            "string"
        )]
    );
    assert_eq!(
        errors(
            &Schema::enumeration(&["Admin"]).unwrap(),
            &Value::from("admin")
        ),
        vec![err("", "validation.enum", "one of \"Admin\"", "string")]
    );
}

#[test]
fn vectors_schema_invalid_at_construction() {
    let cases: Vec<kian_core::Result<Schema>> = vec![
        Schema::string().min_length(3).unwrap().max_length(2),
        Schema::array(Schema::string())
            .min_items(2)
            .unwrap()
            .max_items(1),
        Schema::number().min(f64::NAN),
        Schema::number().min(2.0).unwrap().max(1.0),
        Schema::integer().min(0.5),
        Schema::enumeration(&[]),
        Schema::enumeration(&["a", "a"]),
        Schema::integer().min(0.0).unwrap().default(Value::from(-1)),
        Schema::string().nullable().default(Value::from(7)),
    ];
    for case in cases {
        assert_eq!(case.unwrap_err().code, ErrorCode::SchemaInvalid);
    }
}

#[test]
fn vectors_schema_snapshot_default_deep_copied_per_use() {
    // Rust schemas own their definition by construction; the observable
    // vector is default stability across uses.
    let schema = Schema::object(vec![(
        "cfg",
        Schema::object(vec![("tags", Schema::array(Schema::string()))])
            .unwrap()
            .default(obj(vec![("tags", Value::Array(vec![Value::from("x")]))]))
            .unwrap(),
    )])
    .unwrap();
    let expected = obj(vec![(
        "cfg",
        obj(vec![("tags", Value::Array(vec![Value::from("x")]))]),
    )]);
    assert_eq!(validate(&schema, &obj(vec![])).unwrap(), expected);
    assert_eq!(validate(&schema, &obj(vec![])).unwrap(), expected);
}

#[test]
fn vectors_optional_default_null_semantics() {
    let schema = Schema::object(vec![
        ("a", Schema::string().optional()),
        ("b", Schema::string().default(Value::from("d")).unwrap()),
        ("c", Schema::string().nullable()),
    ])
    .unwrap();
    assert_eq!(
        validate(&schema, &obj(vec![("c", Value::Null)])).unwrap(),
        obj(vec![("b", Value::from("d")), ("c", Value::Null)])
    );
    assert_eq!(
        errors(&schema, &obj(vec![("a", Value::Null), ("c", Value::Null)])),
        vec![err("a", "validation.type", "string", "null")]
    );
    assert_eq!(
        errors(&schema, &obj(vec![("b", Value::Null), ("c", Value::Null)])),
        vec![err("b", "validation.type", "string", "null")]
    );
    let nested = Schema::object(vec![(
        "parent",
        Schema::object(vec![(
            "child",
            Schema::string().default(Value::from("x")).unwrap(),
        )])
        .unwrap(),
    )])
    .unwrap();
    assert_eq!(
        errors(&nested, &obj(vec![])),
        vec![err("parent", "validation.required", "object", "missing")]
    );
    assert_eq!(
        validate(&nested, &obj(vec![("parent", obj(vec![]))])).unwrap(),
        obj(vec![("parent", obj(vec![("child", Value::from("x"))]))])
    );
}

#[test]
fn vectors_arrays_length_plus_item_errors_index_order() {
    let schema = Schema::array(Schema::integer()).min_items(3).unwrap();
    assert_eq!(
        errors(
            &schema,
            &Value::Array(vec![Value::from("a"), Value::Number(1.5)])
        ),
        vec![
            err(
                "",
                "validation.length",
                "array with at least 3 items",
                "array"
            ),
            err("[0]", "validation.type", "integer", "string"),
            err("[1]", "validation.type", "integer", "number"),
        ]
    );
}

#[test]
fn vectors_error_order_depth_first_unknown_sorted_by_code_point() {
    let schema = Schema::object(vec![
        (
            "user",
            Schema::object(vec![("name", Schema::string()), ("age", Schema::integer())]).unwrap(),
        ),
        ("tags", Schema::array(Schema::string())),
    ])
    .unwrap();
    let input = obj(vec![
        (
            "user",
            obj(vec![
                ("name", Value::from(1)),
                ("age", Value::from("x")),
                ("zz", Value::from(1)),
                ("aa", Value::from(2)),
            ]),
        ),
        ("tags", Value::Array(vec![Value::from(1), Value::from(2)])),
        ("m", Value::from(1)),
    ]);
    assert_eq!(
        errors(&schema, &input),
        vec![
            err("user.name", "validation.type", "string", "number"),
            err("user.age", "validation.type", "integer", "string"),
            err(
                "user.aa",
                "validation.unknown_field",
                "a declared field",
                "number"
            ),
            err(
                "user.zz",
                "validation.unknown_field",
                "a declared field",
                "number"
            ),
            err("tags[0]", "validation.type", "string", "number"),
            err("tags[1]", "validation.type", "string", "number"),
            err(
                "m",
                "validation.unknown_field",
                "a declared field",
                "number"
            ),
        ]
    );
    let schema = Schema::object(vec![("a.b", Schema::string())]).unwrap();
    assert_eq!(
        errors(&schema, &obj(vec![("a.b", Value::from(1))])),
        vec![err("a\\.b", "validation.type", "string", "number")]
    );
}
