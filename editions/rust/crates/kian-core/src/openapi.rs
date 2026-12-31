//! Slice 15: OpenAPI 3.1 generation from Kian schemas and route
//! descriptions. Observable behavior matches the TypeScript edition;
//! zero external dependencies. Validation happens in
//! [`OpenApiBuilder::document`] / [`OpenApiBuilder::to_json`], info
//! first, then routes in registration order, first defect wins.

use crate::error::{ErrorCode, KianError, Result};
use crate::problem::json_escape;
use crate::schema::{Kind, Schema, Value};

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::OpenApiInvalid,
        format!("Invalid OpenAPI: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
}

fn has_control(text: &str) -> bool {
    text.chars().any(|c| (c as u32) <= 0x1f || c == '\u{7f}')
}

fn object(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn text(value: &str) -> Value {
    Value::String(value.to_string())
}

/// True when the schema's outermost wrapper is optional or default:
/// such fields/body are not required.
fn is_optional_or_default(schema: &Schema) -> bool {
    matches!(schema.kind, Kind::Optional(_) | Kind::Default { .. })
}

/// Map a Kian schema to its JSON Schema (OpenAPI 3.1) form. Key
/// order is normative and identical in both editions.
pub fn schema_to_json_schema(schema: &Schema) -> Value {
    match &schema.kind {
        Kind::String {
            min_length,
            max_length,
        } => {
            let mut pairs = vec![("type", text("string"))];
            if let Some(min) = min_length {
                pairs.push(("minLength", Value::Number(*min as f64)));
            }
            if let Some(max) = max_length {
                pairs.push(("maxLength", Value::Number(*max as f64)));
            }
            object(pairs)
        }
        Kind::Number { integer, min, max } => {
            let mut pairs = vec![("type", text(if *integer { "integer" } else { "number" }))];
            if let Some(min) = min {
                pairs.push(("minimum", Value::Number(*min)));
            }
            if let Some(max) = max {
                pairs.push(("maximum", Value::Number(*max)));
            }
            object(pairs)
        }
        Kind::Boolean => object(vec![("type", text("boolean"))]),
        Kind::Enum { values } => object(vec![
            ("type", text("string")),
            (
                "enum",
                Value::Array(values.iter().map(|value| text(value)).collect()),
            ),
        ]),
        Kind::Array {
            item,
            min_items,
            max_items,
        } => {
            let mut pairs = vec![
                ("type", text("array")),
                ("items", schema_to_json_schema(item)),
            ];
            if let Some(min) = min_items {
                pairs.push(("minItems", Value::Number(*min as f64)));
            }
            if let Some(max) = max_items {
                pairs.push(("maxItems", Value::Number(*max as f64)));
            }
            object(pairs)
        }
        Kind::Object { fields } => {
            let properties = Value::Object(
                fields
                    .iter()
                    .map(|(name, field)| (name.clone(), schema_to_json_schema(field)))
                    .collect(),
            );
            let mut pairs = vec![("type", text("object")), ("properties", properties)];
            let required: Vec<Value> = fields
                .iter()
                .filter(|(_, field)| !is_optional_or_default(field))
                .map(|(name, _)| text(name))
                .collect();
            if !required.is_empty() {
                pairs.push(("required", Value::Array(required)));
            }
            pairs.push(("additionalProperties", Value::Bool(false)));
            object(pairs)
        }
        Kind::Optional(inner) => schema_to_json_schema(inner),
        Kind::Nullable(inner) => object(vec![(
            "anyOf",
            Value::Array(vec![
                schema_to_json_schema(inner),
                object(vec![("type", text("null"))]),
            ]),
        )]),
        Kind::Default { inner, value } => {
            let mut mapped = schema_to_json_schema(inner);
            if let Value::Object(pairs) = &mut mapped {
                // `default` goes last; a nested default's key keeps its
                // position and takes the outer value (object-spread
                // semantics, identical in both editions).
                match pairs.iter_mut().find(|(key, _)| key == "default") {
                    Some(slot) => slot.1 = value.clone(),
                    None => pairs.push(("default".to_string(), value.clone())),
                }
            }
            mapped
        }
    }
}

/// One documented response. `status` is i64 so out-of-range input is
/// a structured error, not unrepresentable.
#[derive(Debug, Clone)]
pub struct OpenApiResponse {
    pub status: i64,
    pub description: String,
    pub schema: Option<Schema>,
}

impl OpenApiResponse {
    pub fn new(status: i64, description: impl Into<String>) -> Self {
        Self {
            status,
            description: description.into(),
            schema: None,
        }
    }

    pub fn with_schema(mut self, schema: Schema) -> Self {
        self.schema = Some(schema);
        self
    }
}

/// One documented route. `params` / `query` / `headers` must be
/// object schemas (exactly, no unwrapping); `body` may be any schema.
#[derive(Debug, Clone, Default)]
pub struct OpenApiRoute {
    pub method: String,
    pub path: String,
    pub summary: Option<String>,
    pub operation_id: Option<String>,
    pub tags: Vec<String>,
    pub params: Option<Schema>,
    pub query: Option<Schema>,
    pub headers: Option<Schema>,
    pub body: Option<Schema>,
    pub responses: Vec<OpenApiResponse>,
}

impl OpenApiRoute {
    pub fn new(method: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            method: method.into(),
            path: path.into(),
            ..Self::default()
        }
    }
}

/// OpenAPI document builder. Nothing is validated until
/// [`OpenApiBuilder::document`] or [`OpenApiBuilder::to_json`].
#[derive(Debug, Clone)]
pub struct OpenApiBuilder {
    title: String,
    version: String,
    description: Option<String>,
    routes: Vec<OpenApiRoute>,
}

const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

fn validate_text(value: &str, key: &str, max_chars: usize, expected: &str) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars || has_control(trimmed) {
        Err(invalid(key, expected))
    } else {
        Ok(trimmed.to_string())
    }
}

/// A validated route, ready to render.
struct CheckedRoute {
    method: String,
    converted_path: String,
    shape: String,
    operation: Value,
    operation_id: Option<String>,
}

fn check_path(path: &str) -> Result<(String, String, Vec<String>)> {
    let expected = "a path starting with \"/\" (max 512 characters, non-empty segments, :param segments, no query, fragment or trailing slash)";
    let fail = || invalid("path", expected);
    if !path.starts_with('/')
        || path.chars().count() > 512
        || has_control(path)
        || path.contains('?')
        || path.contains('#')
    {
        return Err(fail());
    }
    if path == "/" {
        return Ok(("/".to_string(), "/".to_string(), Vec::new()));
    }
    let mut converted = String::new();
    let mut shape = String::new();
    let mut params: Vec<String> = Vec::new();
    for segment in path[1..].split('/') {
        if segment.is_empty() || segment.contains('{') || segment.contains('}') {
            return Err(fail());
        }
        converted.push('/');
        shape.push('/');
        if let Some(name) = segment.strip_prefix(':') {
            let mut chars = name.chars();
            let valid_name = matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !valid_name || params.iter().any(|seen| seen == name) {
                return Err(fail());
            }
            params.push(name.to_string());
            converted.push('{');
            converted.push_str(name);
            converted.push('}');
            shape.push_str("{}");
        } else if segment.contains(':') {
            return Err(fail());
        } else {
            converted.push_str(segment);
            shape.push_str(segment);
        }
    }
    Ok((converted, shape, params))
}

fn object_fields<'a>(
    schema: &'a Option<Schema>,
    key: &str,
) -> Result<Option<&'a [(String, Schema)]>> {
    match schema {
        None => Ok(None),
        Some(schema) => match &schema.kind {
            Kind::Object { fields } => Ok(Some(fields)),
            _ => Err(invalid(key, "an object schema")),
        },
    }
}

fn parameter(name: &str, location: &str, required: bool, schema: Value) -> Value {
    object(vec![
        ("name", text(name)),
        ("in", text(location)),
        ("required", Value::Bool(required)),
        ("schema", schema),
    ])
}

fn json_content(schema: &Schema) -> Value {
    object(vec![(
        "application/json",
        object(vec![("schema", schema_to_json_schema(schema))]),
    )])
}

impl OpenApiBuilder {
    pub fn new(title: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            version: version.into(),
            description: None,
            routes: Vec::new(),
        }
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn route(mut self, route: OpenApiRoute) -> Self {
        self.routes.push(route);
        self
    }

    fn check_route(
        &self,
        route: &OpenApiRoute,
        seen_routes: &[(String, String)],
        seen_operation_ids: &[String],
    ) -> Result<CheckedRoute> {
        let method = route.method.to_ascii_lowercase();
        if !METHODS.contains(&method.as_str()) {
            return Err(invalid(
                "method",
                "one of get, put, post, delete, options, head, patch, trace",
            ));
        }
        let (converted_path, shape, path_params) = check_path(&route.path)?;
        if seen_routes
            .iter()
            .any(|(seen_method, seen_shape)| *seen_method == method && *seen_shape == shape)
        {
            return Err(invalid("routes", "unique method + path combinations"));
        }
        let operation_id = match &route.operation_id {
            None => None,
            Some(id) => {
                let mut chars = id.chars();
                let valid = id.chars().count() <= 128
                    && matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
                    && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
                if !valid {
                    return Err(invalid(
                        "operationId",
                        "a string matching [A-Za-z][A-Za-z0-9_-]*, at most 128 characters",
                    ));
                }
                if seen_operation_ids.contains(id) {
                    return Err(invalid("operationId", "unique across routes"));
                }
                Some(id.clone())
            }
        };
        let summary = match &route.summary {
            None => None,
            Some(summary) => Some(validate_text(
                summary,
                "summary",
                200,
                "a non-empty string of at most 200 characters without control characters",
            )?),
        };
        let mut tags: Vec<String> = Vec::new();
        for tag in &route.tags {
            let tag = validate_text(
                tag,
                "tags",
                64,
                "a non-empty string of at most 64 characters without control characters",
            )?;
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        let params_fields = object_fields(&route.params, "params")?;
        if let Some(fields) = params_fields {
            if fields.iter().any(|(name, _)| !path_params.contains(name)) {
                return Err(invalid(
                    "params",
                    "an object schema declaring only path parameters",
                ));
            }
        }
        let query_fields = object_fields(&route.query, "query")?;
        let header_fields = object_fields(&route.headers, "headers")?;
        // Same expected string as the TypeScript edition for every
        // responses defect except a bad description, which uses the
        // shared text expected string (also as in TS).
        const RESPONSES_EXPECTED: &str =
            "a non-empty map of status codes (100-599) to {description, schema?}";
        if route.responses.is_empty() {
            return Err(invalid("responses", RESPONSES_EXPECTED));
        }
        let mut responses: Vec<(i64, Value)> = Vec::new();
        for response in &route.responses {
            if !(100..=599).contains(&response.status) {
                return Err(invalid("responses", RESPONSES_EXPECTED));
            }
            if responses
                .iter()
                .any(|(status, _)| *status == response.status)
            {
                return Err(invalid("responses", RESPONSES_EXPECTED));
            }
            let description = validate_text(
                &response.description,
                "responses",
                500,
                "a non-empty string of at most 500 characters without control characters",
            )?;
            let mut pairs = vec![("description", text(&description))];
            if let Some(schema) = &response.schema {
                pairs.push(("content", json_content(schema)));
            }
            responses.push((response.status, object(pairs)));
        }
        responses.sort_by_key(|(status, _)| *status);

        let mut parameters: Vec<Value> = Vec::new();
        for name in &path_params {
            let schema = params_fields
                .and_then(|fields| fields.iter().find(|(field, _)| field == name))
                .map(|(_, field)| schema_to_json_schema(field))
                .unwrap_or_else(|| object(vec![("type", text("string"))]));
            parameters.push(parameter(name, "path", true, schema));
        }
        for (fields, location) in [(query_fields, "query"), (header_fields, "header")] {
            if let Some(fields) = fields {
                for (name, field) in fields {
                    parameters.push(parameter(
                        name,
                        location,
                        !is_optional_or_default(field),
                        schema_to_json_schema(field),
                    ));
                }
            }
        }

        let mut operation: Vec<(&str, Value)> = Vec::new();
        if let Some(id) = &operation_id {
            operation.push(("operationId", text(id)));
        }
        if let Some(summary) = &summary {
            operation.push(("summary", text(summary)));
        }
        if !tags.is_empty() {
            operation.push((
                "tags",
                Value::Array(tags.iter().map(|tag| text(tag)).collect()),
            ));
        }
        if !parameters.is_empty() {
            operation.push(("parameters", Value::Array(parameters)));
        }
        if let Some(body) = &route.body {
            operation.push((
                "requestBody",
                object(vec![
                    ("required", Value::Bool(!is_optional_or_default(body))),
                    ("content", json_content(body)),
                ]),
            ));
        }
        operation.push((
            "responses",
            Value::Object(
                responses
                    .into_iter()
                    .map(|(status, value)| (status.to_string(), value))
                    .collect(),
            ),
        ));
        Ok(CheckedRoute {
            method,
            converted_path,
            shape,
            operation: object(operation),
            operation_id,
        })
    }

    /// Validate and build the OpenAPI 3.1 document value. Paths are
    /// sorted lexicographically; methods within a path follow the
    /// fixed get/put/post/delete/options/head/patch/trace order.
    pub fn document(&self) -> Result<Value> {
        let title = validate_text(
            &self.title,
            "title",
            200,
            "a non-empty string of at most 200 characters without control characters",
        )?;
        let version = validate_text(
            &self.version,
            "version",
            200,
            "a non-empty string of at most 200 characters without control characters",
        )?;
        let description = match &self.description {
            None => None,
            Some(description) if description.trim().is_empty() => None,
            Some(description) => Some(validate_text(
                description,
                "description",
                2000,
                "a string of at most 2000 characters without control characters",
            )?),
        };
        let mut checked: Vec<CheckedRoute> = Vec::new();
        for route in &self.routes {
            let seen_routes: Vec<(String, String)> = checked
                .iter()
                .map(|route| (route.method.clone(), route.shape.clone()))
                .collect();
            let seen_operation_ids: Vec<String> = checked
                .iter()
                .filter_map(|route| route.operation_id.clone())
                .collect();
            checked.push(self.check_route(route, &seen_routes, &seen_operation_ids)?);
        }
        let mut paths: Vec<(String, Vec<(String, Value)>)> = Vec::new();
        for route in checked {
            match paths
                .iter_mut()
                .find(|(path, _)| *path == route.converted_path)
            {
                Some((_, operations)) => operations.push((route.method, route.operation)),
                None => paths.push((route.converted_path, vec![(route.method, route.operation)])),
            }
        }
        paths.sort_by(|a, b| a.0.cmp(&b.0));
        let paths = Value::Object(
            paths
                .into_iter()
                .map(|(path, mut operations)| {
                    operations.sort_by_key(|(method, _)| {
                        METHODS
                            .iter()
                            .position(|known| known == method)
                            .unwrap_or(usize::MAX)
                    });
                    (path, Value::Object(operations))
                })
                .collect(),
        );
        let mut info = vec![("title", text(&title)), ("version", text(&version))];
        if let Some(description) = &description {
            info.push(("description", text(description)));
        }
        Ok(object(vec![
            ("openapi", text("3.1.0")),
            ("info", object(info)),
            ("paths", paths),
        ]))
    }

    /// Compact JSON of the document, keys in insertion order,
    /// byte-identical to the TypeScript edition's `openApiJson`.
    pub fn to_json(&self) -> Result<String> {
        Ok(value_to_json(&self.document()?))
    }
}

/// JS `Number`-to-string, character for character: decimal in
/// [1e-6, 1e21), exponent outside, -0 as "0", non-finite as `null`
/// (JSON.stringify semantics). Integer-valued numbers print without
/// a fraction; others use the shortest round-trip decimal.
fn number_to_json(n: f64) -> String {
    if !n.is_finite() {
        return "null".to_string();
    }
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
    } else {
        format!("{n}")
    }
}

/// Compact JSON serializer for [`Value`], insertion order preserved.
fn value_to_json(value: &Value) -> String {
    let mut out = String::new();
    write_json(value, &mut out);
    out
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => out.push_str(&number_to_json(*n)),
        Value::String(text) => {
            out.push('"');
            out.push_str(&json_escape(text));
            out.push('"');
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Object(pairs) => {
            out.push('{');
            for (index, (key, entry)) in pairs.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push('"');
                out.push_str(&json_escape(key));
                out.push_str("\":");
                write_json(entry, out);
            }
            out.push('}');
        }
    }
}
