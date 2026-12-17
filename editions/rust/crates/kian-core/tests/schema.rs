use kian_core::{parse, validate, ErrorCode, Schema, Value};

fn user_schema() -> Schema {
    Schema::object(vec![
        (
            "name",
            Schema::string()
                .min_length(1)
                .unwrap()
                .max_length(50)
                .unwrap(),
        ),
        (
            "age",
            Schema::integer().min(0.0).unwrap().max(150.0).unwrap(),
        ),
        (
            "role",
            Schema::enumeration(&["admin", "member"])
                .unwrap()
                .default(Value::from("member"))
                .unwrap(),
        ),
        ("nick", Schema::string().optional()),
        ("bio", Schema::string().nullable()),
        (
            "tags",
            Schema::array(Schema::string()).max_items(3).unwrap(),
        ),
    ])
    .unwrap()
}

fn obj(fields: Vec<(&str, Value)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

#[test]
fn valid_object_defaults_applied_optional_absent_stays_absent() {
    let value = obj(vec![
        ("name", Value::from("Soren")),
        ("age", Value::from(30)),
        ("bio", Value::Null),
        ("tags", Value::Array(vec![Value::from("a")])),
    ]);
    let normalized = validate(&user_schema(), &value).unwrap();
    assert_eq!(
        normalized,
        obj(vec![
            ("name", Value::from("Soren")),
            ("age", Value::from(30)),
            ("role", Value::from("member")),
            ("bio", Value::Null),
            ("tags", Value::Array(vec![Value::from("a")])),
        ])
    );
}

#[test]
fn all_field_errors_collected_in_declaration_order_unknown_last_sorted() {
    let value = obj(vec![
        ("name", Value::from("")),
        ("age", Value::from("30")),
        ("role", Value::from("root")),
        ("bio", Value::from(7)),
        (
            "tags",
            Value::Array(vec![Value::from("ok"), Value::from(5)]),
        ),
        ("zeta", Value::from(1)),
        ("alpha", Value::from(2)),
    ]);
    let errors = validate(&user_schema(), &value).unwrap_err();
    let summary: Vec<(&str, &str, &str)> = errors
        .iter()
        .map(|e| (e.path.as_str(), e.code.as_str(), e.received.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("name", "validation.length", "string"),
            ("age", "validation.type", "string"),
            ("role", "validation.enum", "string"),
            ("bio", "validation.type", "number"),
            ("tags[1]", "validation.type", "number"),
            ("alpha", "validation.unknown_field", "number"),
            ("zeta", "validation.unknown_field", "number"),
        ]
    );
}

#[test]
fn missing_required_fields_report_validation_required() {
    let value = obj(vec![("name", Value::from("x"))]);
    let errors = validate(&user_schema(), &value).unwrap_err();
    let summary: Vec<(&str, &str)> = errors
        .iter()
        .map(|e| (e.path.as_str(), e.code.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("age", "validation.required"),
            ("bio", "validation.required"),
            ("tags", "validation.required"),
        ]
    );
}

#[test]
fn no_coercion_non_finite_and_fractional_integers_rejected() {
    assert!(validate(&Schema::number(), &Value::from("42")).is_err());
    assert!(validate(&Schema::number(), &Value::Number(f64::NAN)).is_err());
    assert!(validate(&Schema::number(), &Value::Number(f64::INFINITY)).is_err());
    let errors = validate(&Schema::integer(), &Value::Number(1.5)).unwrap_err();
    assert_eq!(errors[0].code.as_str(), "validation.type");
    let errors = validate(&Schema::integer().min(0.0).unwrap(), &Value::from(-1)).unwrap_err();
    assert_eq!(errors[0].code.as_str(), "validation.range");
    assert_eq!(errors[0].expected, "integer >= 0");
    assert_eq!(errors[0].path, "");
}

#[test]
fn string_length_counts_code_points() {
    let schema = Schema::string().max_length(2).unwrap();
    assert!(validate(&schema, &Value::from("🍑🍑")).is_ok());
    let schema = Schema::string().max_length(1).unwrap();
    assert!(validate(&schema, &Value::from("🍑🍑")).is_err());
}

#[test]
fn nested_paths_and_array_length_errors() {
    let schema = Schema::object(vec![(
        "user",
        Schema::object(vec![(
            "tags",
            Schema::array(Schema::string()).min_items(2).unwrap(),
        )])
        .unwrap(),
    )])
    .unwrap();
    let value = obj(vec![(
        "user",
        obj(vec![("tags", Value::Array(vec![Value::from(1)]))]),
    )]);
    let errors = validate(&schema, &value).unwrap_err();
    let summary: Vec<(&str, &str)> = errors
        .iter()
        .map(|e| (e.path.as_str(), e.code.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("user.tags", "validation.length"),
            ("user.tags[0]", "validation.type"),
        ]
    );
}

#[test]
fn invalid_schema_definitions_fail_at_construction_with_schema_invalid() {
    let cases: Vec<kian_core::Result<Schema>> = vec![
        Schema::string().min_length(5).unwrap().max_length(2),
        Schema::integer().min(10.0).unwrap().max(1.0),
        Schema::enumeration(&[]),
        Schema::enumeration(&["a", "a"]),
        Schema::integer().min(0.0).unwrap().default(Value::from(-1)),
    ];
    for case in cases {
        assert_eq!(case.unwrap_err().code, ErrorCode::SchemaInvalid);
    }
}

#[test]
fn parse_returns_one_validation_failed_error_with_counts() {
    let value = obj(vec![("name", Value::from("x"))]);
    let err = parse(&user_schema(), &value).unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    assert_eq!(err.detail("errorCount"), Some("3"));
    assert_eq!(err.detail("firstPath"), Some("age"));
    assert_eq!(err.detail("firstCode"), Some("validation.required"));
    assert_eq!(
        parse(&Schema::boolean(), &Value::Bool(true)).unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn review_rulings_safe_integers_neg_zero_escaped_paths_duplicate_keys() {
    assert!(validate(&Schema::integer(), &Value::Number(9007199254740992.0)).is_err());
    assert!(validate(&Schema::integer(), &Value::Number(9007199254740991.0)).is_ok());
    let normalized = validate(&Schema::number(), &Value::Number(-0.0)).unwrap();
    assert_eq!(normalized, Value::Number(0.0));
    if let Value::Number(n) = normalized {
        assert!(n.is_sign_positive());
    }
    let schema = Schema::object(vec![("a.b", Schema::string())]).unwrap();
    let errors = validate(&schema, &obj(vec![("a.b", Value::from(1))])).unwrap_err();
    assert_eq!(errors[0].path, "a\\.b");
    let schema = Schema::object(vec![("name", Schema::string())]).unwrap();
    let dup = obj(vec![("name", Value::from("x")), ("name", Value::from("y"))]);
    let errors = validate(&schema, &dup).unwrap_err();
    assert_eq!(errors[0].code.as_str(), "validation.unknown_field");
    assert_eq!(errors[0].expected, "unique field names");
}
