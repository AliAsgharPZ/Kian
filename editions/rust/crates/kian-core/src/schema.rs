//! Schema & validation (slice 2). One schema drives runtime validation and
//! typed values. Behavioral contract (identical in the TypeScript edition):
//! - types: string, number/integer, boolean, string enum, array, object,
//!   plus optional / nullable / default wrappers;
//! - no coercion ("42" is not a number);
//! - all field errors are collected, never fail-fast, in deterministic order
//!   (schema declaration order, then unknown fields alphabetically, array
//!   items by index);
//! - unknown object fields are rejected; string length counts code points;
//! - an invalid schema fails at construction with `schema.invalid`;
//! - success returns a normalized copy with defaults applied.

use crate::error::{ErrorCode, KianError, Result};

/// Language-neutral input/output value (the Rust edition has no JSON crate
/// in the kernel; adapters convert at the boundary).
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    }

    pub fn get(&self, field: &str) -> Option<&Value> {
        match self {
            Value::Object(fields) => fields.iter().find(|(k, _)| k == field).map(|(_, v)| v),
            _ => None,
        }
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::String(v.to_string())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::String(v)
    }
}
impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Number(v)
    }
}
impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Value::Number(v as f64)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldErrorCode {
    Required,
    Type,
    Enum,
    Range,
    Length,
    UnknownField,
}

impl FieldErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            FieldErrorCode::Required => "validation.required",
            FieldErrorCode::Type => "validation.type",
            FieldErrorCode::Enum => "validation.enum",
            FieldErrorCode::Range => "validation.range",
            FieldErrorCode::Length => "validation.length",
            FieldErrorCode::UnknownField => "validation.unknown_field",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    /// "" for the root, "user.tags[1]" style below it.
    pub path: String,
    pub code: FieldErrorCode,
    pub expected: String,
    /// Type name of what was received, or "missing".
    pub received: String,
}

#[derive(Debug, Clone)]
enum Kind {
    String {
        min_length: Option<usize>,
        max_length: Option<usize>,
    },
    Number {
        integer: bool,
        min: Option<f64>,
        max: Option<f64>,
    },
    Boolean,
    Enum {
        values: Vec<String>,
    },
    Array {
        item: Box<Schema>,
        min_items: Option<usize>,
        max_items: Option<usize>,
    },
    Object {
        fields: Vec<(String, Schema)>,
    },
    Optional(Box<Schema>),
    Nullable(Box<Schema>),
    Default {
        inner: Box<Schema>,
        value: Value,
    },
}

#[derive(Debug, Clone)]
pub struct Schema {
    kind: Kind,
}

fn schema_invalid(reason: String) -> KianError {
    KianError::new(
        ErrorCode::SchemaInvalid,
        format!("Invalid schema: {reason}."),
    )
    .with_remediation("Fix the schema definition; see the reason in the message.")
    .with_detail("reason", reason)
}

fn check_bounds(min: Option<usize>, max: Option<usize>, what: &str) -> Result<()> {
    if let (Some(min), Some(max)) = (min, max) {
        if min > max {
            return Err(schema_invalid(format!(
                "{what} minimum {min} exceeds maximum {max}"
            )));
        }
    }
    Ok(())
}

impl Schema {
    pub fn string() -> Self {
        Schema {
            kind: Kind::String {
                min_length: None,
                max_length: None,
            },
        }
    }

    pub fn min_length(mut self, min: usize) -> Result<Self> {
        if let Kind::String {
            min_length,
            max_length,
        } = &mut self.kind
        {
            *min_length = Some(min);
            check_bounds(*min_length, *max_length, "string length")?;
        }
        Ok(self)
    }

    pub fn max_length(mut self, max: usize) -> Result<Self> {
        if let Kind::String {
            min_length,
            max_length,
        } = &mut self.kind
        {
            *max_length = Some(max);
            check_bounds(*min_length, *max_length, "string length")?;
        }
        Ok(self)
    }

    pub fn number() -> Self {
        Schema {
            kind: Kind::Number {
                integer: false,
                min: None,
                max: None,
            },
        }
    }

    pub fn integer() -> Self {
        Schema {
            kind: Kind::Number {
                integer: true,
                min: None,
                max: None,
            },
        }
    }

    pub fn min(mut self, min: f64) -> Result<Self> {
        if let Kind::Number {
            integer,
            min: slot,
            max,
        } = &mut self.kind
        {
            check_number_bound(*integer, min)?;
            *slot = Some(min);
            check_number_range(*slot, *max)?;
        }
        Ok(self)
    }

    pub fn max(mut self, max: f64) -> Result<Self> {
        if let Kind::Number {
            integer,
            min,
            max: slot,
        } = &mut self.kind
        {
            check_number_bound(*integer, max)?;
            *slot = Some(max);
            check_number_range(*min, *slot)?;
        }
        Ok(self)
    }

    pub fn boolean() -> Self {
        Schema {
            kind: Kind::Boolean,
        }
    }

    pub fn enumeration(values: &[&str]) -> Result<Self> {
        if values.is_empty() {
            return Err(schema_invalid(
                "enum must declare at least one value".to_string(),
            ));
        }
        let mut seen: Vec<&str> = Vec::new();
        for value in values {
            if seen.contains(value) {
                return Err(schema_invalid("enum values must be unique".to_string()));
            }
            seen.push(value);
        }
        Ok(Schema {
            kind: Kind::Enum {
                values: values.iter().map(|v| v.to_string()).collect(),
            },
        })
    }

    pub fn array(item: Schema) -> Self {
        Schema {
            kind: Kind::Array {
                item: Box::new(item),
                min_items: None,
                max_items: None,
            },
        }
    }

    pub fn min_items(mut self, min: usize) -> Result<Self> {
        if let Kind::Array {
            min_items,
            max_items,
            ..
        } = &mut self.kind
        {
            *min_items = Some(min);
            check_bounds(*min_items, *max_items, "array length")?;
        }
        Ok(self)
    }

    pub fn max_items(mut self, max: usize) -> Result<Self> {
        if let Kind::Array {
            min_items,
            max_items,
            ..
        } = &mut self.kind
        {
            *max_items = Some(max);
            check_bounds(*min_items, *max_items, "array length")?;
        }
        Ok(self)
    }

    pub fn object(fields: Vec<(&str, Schema)>) -> Result<Self> {
        let mut seen: Vec<&str> = Vec::new();
        for (name, _) in &fields {
            if seen.contains(name) {
                return Err(schema_invalid(format!(
                    "object field \"{name}\" is declared twice"
                )));
            }
            seen.push(name);
        }
        Ok(Schema {
            kind: Kind::Object {
                fields: fields
                    .into_iter()
                    .map(|(name, schema)| (name.to_string(), schema))
                    .collect(),
            },
        })
    }

    pub fn optional(self) -> Self {
        Schema {
            kind: Kind::Optional(Box::new(self)),
        }
    }

    pub fn nullable(self) -> Self {
        Schema {
            kind: Kind::Nullable(Box::new(self)),
        }
    }

    /// Underlying kind of an object field ("string" | "number" |
    /// "integer" | "boolean" | "enum" | "array" | "object"), unwrapping
    /// optional / nullable / default; `None` when this schema is not an
    /// object or the field is not declared. Adapters (slice 9 typed
    /// queries) use it to map host values that have no schema
    /// representation (SQLite BLOB, integers beyond the safe bound)
    /// onto the exact validation error.
    pub fn object_field_kind(&self, name: &str) -> Option<&'static str> {
        let fields = match &self.kind {
            Kind::Object { fields } => fields,
            _ => return None,
        };
        let mut schema = fields
            .iter()
            .find(|(field_name, _)| field_name == name)
            .map(|(_, schema)| schema)?;
        loop {
            match &schema.kind {
                Kind::Optional(inner) | Kind::Nullable(inner) => schema = inner,
                Kind::Default { inner, .. } => schema = inner,
                Kind::String { .. } => return Some("string"),
                Kind::Number { integer, .. } => {
                    return Some(if *integer { "integer" } else { "number" })
                }
                Kind::Boolean => return Some("boolean"),
                Kind::Enum { .. } => return Some("enum"),
                Kind::Array { .. } => return Some("array"),
                Kind::Object { .. } => return Some("object"),
            }
        }
    }

    pub fn default(self, value: Value) -> Result<Self> {
        if let Err(errors) = validate(&self, &value) {
            let code = errors.first().map(|e| e.code.as_str()).unwrap_or("invalid");
            return Err(schema_invalid(format!(
                "default value does not satisfy the schema ({code})"
            )));
        }
        Ok(Schema {
            kind: Kind::Default {
                inner: Box::new(self),
                value,
            },
        })
    }


    /// Slice 14: JSON Schema (OpenAPI 3.1 dialect) for this schema,
    /// deterministic key order, identical to the TS edition.
    pub fn json_schema(&self) -> Value {
        fn obj(fields: Vec<(&str, Value)>) -> Value {
            Value::Object(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
        }
        match &self.kind {
            Kind::String { min_length, max_length } => {
                let mut fields = vec![("type", Value::from("string"))];
                if let Some(min) = min_length { fields.push(("minLength", Value::Number(*min as f64))); }
                if let Some(max) = max_length { fields.push(("maxLength", Value::Number(*max as f64))); }
                obj(fields)
            }
            Kind::Number { integer, min, max } => {
                let mut fields = vec![("type", Value::from(if *integer { "integer" } else { "number" }))];
                if let Some(min) = min { fields.push(("minimum", Value::Number(*min))); }
                if let Some(max) = max { fields.push(("maximum", Value::Number(*max))); }
                obj(fields)
            }
            Kind::Boolean => obj(vec![("type", Value::from("boolean"))]),
            Kind::Enum { values } => obj(vec![
                ("type", Value::from("string")),
                ("enum", Value::Array(values.iter().map(|v| Value::String(v.clone())).collect())),
            ]),
            Kind::Array { item, min_items, max_items } => {
                let mut fields = vec![("type", Value::from("array")), ("items", item.json_schema())];
                if let Some(min) = min_items { fields.push(("minItems", Value::Number(*min as f64))); }
                if let Some(max) = max_items { fields.push(("maxItems", Value::Number(*max as f64))); }
                obj(fields)
            }
            Kind::Object { fields } => {
                let mut properties = Vec::new();
                let mut required = Vec::new();
                for (name, field) in fields {
                    properties.push((name.clone(), field.json_schema()));
                    if !matches!(field.kind, Kind::Optional(_) | Kind::Default { .. }) {
                        required.push(Value::String(name.clone()));
                    }
                }
                let mut out = vec![
                    ("type", Value::from("object")),
                    ("properties", Value::Object(properties)),
                ];
                if !required.is_empty() { out.push(("required", Value::Array(required))); }
                out.push(("additionalProperties", Value::Bool(false)));
                obj(out)
            }
            Kind::Optional(inner) => inner.json_schema(),
            Kind::Nullable(inner) => obj(vec![(
                "anyOf",
                Value::Array(vec![inner.json_schema(), obj(vec![("type", Value::from("null"))])]),
            )]),
            Kind::Default { inner, value } => {
                let mut out = match inner.json_schema() {
                    Value::Object(fields) => fields,
                    _ => Vec::new(),
                };
                out.push(("default".to_string(), value.clone()));
                Value::Object(out)
            }
        }
    }

    fn expected(&self) -> String {
        match &self.kind {
            Kind::String { .. } => "string".to_string(),
            Kind::Number { integer, .. } => {
                if *integer {
                    "integer".to_string()
                } else {
                    "number".to_string()
                }
            }
            Kind::Boolean => "boolean".to_string(),
            Kind::Enum { values } => format!(
                "one of {}",
                values
                    .iter()
                    .map(|v| json_string(v))
                    .collect::<Vec<_>>()
                    .join("|")
            ),
            Kind::Array { .. } => "array".to_string(),
            Kind::Object { .. } => "object".to_string(),
            Kind::Optional(inner) | Kind::Default { inner, .. } => inner.expected(),
            Kind::Nullable(inner) => format!("{} or null", inner.expected()),
        }
    }
}

fn check_number_bound(integer: bool, bound: f64) -> Result<()> {
    if !bound.is_finite() {
        return Err(schema_invalid("number bounds must be finite".to_string()));
    }
    if integer && bound.fract() != 0.0 {
        return Err(schema_invalid(
            "integer bounds must be integers".to_string(),
        ));
    }
    Ok(())
}

fn check_number_range(min: Option<f64>, max: Option<f64>) -> Result<()> {
    if let (Some(min), Some(max)) = (min, max) {
        if min > max {
            return Err(schema_invalid(format!(
                "number minimum {} exceeds maximum {}",
                fmt_num(min),
                fmt_num(max)
            )));
        }
    }
    Ok(())
}

/// JSON string literal, matching JSON.stringify in the TS edition.
fn json_string(v: &str) -> String {
    let mut out = String::from("\"");
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Match JS Number-to-string in messages, character for character
/// (lock 266): decimal in [1e-6, 1e21), exponent outside, -0 as "0".
fn fmt_num(n: f64) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    let abs = n.abs();
    if abs >= 1e21 || abs < 1e-6 {
        // Rust {:e} gives "1e21" / "1.5e-7"; JS gives "1e+21" / "1.5e-7".
        let raw = format!("{n:e}");
        match raw.split_once('e') {
            Some((mantissa, exp)) if !exp.starts_with('-') => format!("{mantissa}e+{exp}"),
            _ => raw,
        }
    } else if n == n.trunc() {
        format!("{n:.0}")
    } else {
        format!("{n}")
    }
}

fn join_path(base: &str, field: &str) -> String {
    let escaped = field
        .replace('\\', "\\\\")
        .replace('.', "\\.")
        .replace('[', "\\[")
        .replace(']', "\\]");
    if base.is_empty() {
        escaped
    } else {
        format!("{base}.{escaped}")
    }
}

fn fail(
    errors: &mut Vec<FieldError>,
    path: &str,
    code: FieldErrorCode,
    expected: String,
    received: &str,
) {
    errors.push(FieldError {
        path: path.to_string(),
        code,
        expected,
        received: received.to_string(),
    });
}

/// `None` input means "absent" (missing object field); only optional and
/// default wrappers accept it. Returns the normalized value on success.
fn run(
    schema: &Schema,
    value: Option<&Value>,
    path: &str,
    errors: &mut Vec<FieldError>,
) -> Option<Value> {
    match &schema.kind {
        Kind::Optional(inner) => match value {
            None => Some(Value::Null), // sentinel; object layer drops it
            Some(v) => run(inner, Some(v), path, errors),
        },
        Kind::Default {
            inner,
            value: fallback,
        } => match value {
            None => run(inner, Some(fallback), path, errors),
            Some(v) => run(inner, Some(v), path, errors),
        },
        Kind::Nullable(inner) => match value {
            Some(Value::Null) => Some(Value::Null),
            // Missing is not null: required, with "or null" in expected.
            None => {
                fail(
                    errors,
                    path,
                    FieldErrorCode::Required,
                    schema.expected(),
                    "missing",
                );
                None
            }
            other => run(inner, other, path, errors),
        },
        kind => {
            let value = match value {
                Some(v) => v,
                None => {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Required,
                        schema.expected(),
                        "missing",
                    );
                    return None;
                }
            };
            run_present(kind, schema, value, path, errors)
        }
    }
}

fn run_present(
    kind: &Kind,
    schema: &Schema,
    value: &Value,
    path: &str,
    errors: &mut Vec<FieldError>,
) -> Option<Value> {
    match kind {
        Kind::String {
            min_length,
            max_length,
        } => {
            let text = match value {
                Value::String(text) => text,
                other => {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Type,
                        "string".into(),
                        other.type_name(),
                    );
                    return None;
                }
            };
            let length = text.chars().count();
            if let Some(min) = min_length {
                if length < *min {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Length,
                        format!("string with at least {min} characters"),
                        "string",
                    );
                    return None;
                }
            }
            if let Some(max) = max_length {
                if length > *max {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Length,
                        format!("string with at most {max} characters"),
                        "string",
                    );
                    return None;
                }
            }
            Some(value.clone())
        }
        Kind::Number { integer, min, max } => {
            let expected = if *integer { "integer" } else { "number" };
            let n = match value {
                Value::Number(n) if n.is_finite() => *n,
                other => {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Type,
                        expected.into(),
                        other.type_name(),
                    );
                    return None;
                }
            };
            // Safe-integer bound (2^53 - 1), matching the TypeScript edition.
            if *integer && (n.fract() != 0.0 || n.abs() > 9_007_199_254_740_991.0) {
                fail(
                    errors,
                    path,
                    FieldErrorCode::Type,
                    expected.into(),
                    "number",
                );
                return None;
            }
            if let Some(min) = min {
                if n < *min {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Range,
                        format!("{expected} >= {}", fmt_num(*min)),
                        "number",
                    );
                    return None;
                }
            }
            if let Some(max) = max {
                if n > *max {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Range,
                        format!("{expected} <= {}", fmt_num(*max)),
                        "number",
                    );
                    return None;
                }
            }
            // Normalize -0 to 0.
            Some(Value::Number(if n == 0.0 { 0.0 } else { n }))
        }
        Kind::Boolean => match value {
            Value::Bool(_) => Some(value.clone()),
            other => {
                fail(
                    errors,
                    path,
                    FieldErrorCode::Type,
                    "boolean".into(),
                    other.type_name(),
                );
                None
            }
        },
        Kind::Enum { values } => match value {
            Value::String(text) => {
                if values.contains(text) {
                    Some(value.clone())
                } else {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Enum,
                        schema.expected(),
                        "string",
                    );
                    None
                }
            }
            other => {
                fail(
                    errors,
                    path,
                    FieldErrorCode::Type,
                    schema.expected(),
                    other.type_name(),
                );
                None
            }
        },
        Kind::Array {
            item,
            min_items,
            max_items,
        } => {
            let items = match value {
                Value::Array(items) => items,
                other => {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Type,
                        "array".into(),
                        other.type_name(),
                    );
                    return None;
                }
            };
            let mut ok = true;
            if let Some(min) = min_items {
                if items.len() < *min {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Length,
                        format!("array with at least {min} items"),
                        "array",
                    );
                    ok = false;
                }
            }
            if let Some(max) = max_items {
                if items.len() > *max {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Length,
                        format!("array with at most {max} items"),
                        "array",
                    );
                    ok = false;
                }
            }
            let mut out = Vec::new();
            for (index, entry) in items.iter().enumerate() {
                match run(item, Some(entry), &format!("{path}[{index}]"), errors) {
                    Some(normalized) => out.push(normalized),
                    None => ok = false,
                }
            }
            if ok {
                Some(Value::Array(out))
            } else {
                None
            }
        }
        Kind::Object { fields } => {
            let raw = match value {
                Value::Object(raw) => raw,
                other => {
                    fail(
                        errors,
                        path,
                        FieldErrorCode::Type,
                        "object".into(),
                        other.type_name(),
                    );
                    return None;
                }
            };
            let mut ok = true;
            let mut out: Vec<(String, Value)> = Vec::new();
            for (name, field_schema) in fields {
                let field_path = join_path(path, name);
                let present = raw.iter().find(|(k, _)| k == name).map(|(_, v)| v);
                match present {
                    None if matches!(field_schema.kind, Kind::Optional(_)) => {}
                    _ => match run(field_schema, present, &field_path, errors) {
                        Some(normalized) => out.push((name.clone(), normalized)),
                        None => ok = false,
                    },
                }
            }
            // Unknown fields and duplicate keys (impossible in a JS object,
            // possible in this Vec) are rejected in one alphabetically
            // sorted phase; first occurrence of a declared field wins.
            let mut extras: Vec<(&String, &Value, &str)> = Vec::new();
            let mut seen: Vec<&String> = Vec::new();
            for (key, entry) in raw {
                if seen.contains(&key) {
                    extras.push((key, entry, "unique field names"));
                } else if !fields.iter().any(|(name, _)| name == key) {
                    extras.push((key, entry, "a declared field"));
                }
                seen.push(key);
            }
            extras.sort_by(|a, b| a.0.cmp(b.0));
            for (key, entry, expected) in extras {
                fail(
                    errors,
                    &join_path(path, key),
                    FieldErrorCode::UnknownField,
                    expected.into(),
                    entry.type_name(),
                );
                ok = false;
            }
            if ok {
                Some(Value::Object(out))
            } else {
                None
            }
        }
        Kind::Optional(_) | Kind::Nullable(_) | Kind::Default { .. } => {
            unreachable!("wrappers are handled in run()")
        }
    }
}

/// Validate a value against a schema; collects every field error.
pub fn validate(schema: &Schema, value: &Value) -> std::result::Result<Value, Vec<FieldError>> {
    let mut errors = Vec::new();
    match run(schema, Some(value), "", &mut errors) {
        Some(normalized) if errors.is_empty() => Ok(normalized),
        _ => Err(errors),
    }
}

/// Validate or return one structured `validation.failed` KianError.
pub fn parse(schema: &Schema, value: &Value) -> Result<Value> {
    validate(schema, value).map_err(|errors| {
        let first = errors.first();
        let message = match first {
            Some(first) => format!(
                "Validation failed with {} error(s); first at \"{}\": expected {}.",
                errors.len(),
                first.path,
                first.expected
            ),
            None => "Validation failed with 0 error(s).".to_string(),
        };
        KianError::new(ErrorCode::ValidationFailed, message)
            .with_remediation("Fix the listed fields and retry.")
            .with_detail("errorCount", errors.len().to_string())
            .with_detail(
                "firstPath",
                first.map(|e| e.path.clone()).unwrap_or_default(),
            )
            .with_detail(
                "firstCode",
                first
                    .map(|e| e.code.as_str().to_string())
                    .unwrap_or_default(),
            )
    })
}
