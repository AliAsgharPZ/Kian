//! Slice 14: OpenAPI 3.1 document generation. Deterministic output:
//! paths sorted, methods in a fixed order, parameters/responses sorted,
//! schema conversion from slice-2 schemas. `openapi_json` is byte-identical
//! to the TypeScript edition for the same input (shared golden vector in
//! tests). No server, no UI, no external dependencies.

use crate::error::{ErrorCode, KianError, Result};
use crate::schema::{Schema, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenApiInfo {
    pub title: String,
    pub version: String,
    pub description: Option<String>,
}

impl OpenApiInfo {
    pub fn new(title: impl Into<String>, version: impl Into<String>) -> Self {
        OpenApiInfo {
            title: title.into(),
            version: version.into(),
            description: None,
        }
    }
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterLocation {
    Query,
    Header,
}

impl ParameterLocation {
    pub fn as_str(&self) -> &'static str {
        match self {
            ParameterLocation::Query => "query",
            ParameterLocation::Header => "header",
        }
    }
}

#[derive(Debug, Clone)]
pub struct OpenApiParameter {
    pub name: String,
    pub location: ParameterLocation,
    pub required: bool,
    pub description: Option<String>,
    pub schema: Option<Schema>,
}

impl OpenApiParameter {
    pub fn query(name: impl Into<String>) -> Self {
        OpenApiParameter {
            name: name.into(),
            location: ParameterLocation::Query,
            required: false,
            description: None,
            schema: None,
        }
    }
    pub fn header(name: impl Into<String>) -> Self {
        OpenApiParameter {
            location: ParameterLocation::Header,
            ..OpenApiParameter::query(name)
        }
    }
    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }
    pub fn with_schema(mut self, schema: Schema) -> Self {
        self.schema = Some(schema);
        self
    }
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

#[derive(Debug, Clone)]
pub struct OpenApiResponse {
    pub status: u16,
    pub description: String,
    pub schema: Option<Schema>,
}

impl OpenApiResponse {
    pub fn new(status: u16, description: impl Into<String>) -> Self {
        OpenApiResponse {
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

#[derive(Debug, Clone)]
pub struct OpenApiRequestBody {
    pub schema: Schema,
    pub required: bool,
    pub description: Option<String>,
}

impl OpenApiRequestBody {
    pub fn new(schema: Schema) -> Self {
        OpenApiRequestBody {
            schema,
            required: true,
            description: None,
        }
    }
    pub fn optional(mut self) -> Self {
        self.required = false;
        self
    }
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

#[derive(Debug, Clone)]
pub struct OpenApiOperation {
    pub method: String,
    /// Router pattern, e.g. "/users/:id" (converted to "/users/{id}").
    pub path: String,
    pub operation_id: Option<String>,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub tags: Vec<String>,
    pub deprecated: bool,
    pub parameters: Vec<OpenApiParameter>,
    pub request_body: Option<OpenApiRequestBody>,
    pub responses: Vec<OpenApiResponse>,
}

impl OpenApiOperation {
    pub fn new(method: impl Into<String>, path: impl Into<String>) -> Self {
        OpenApiOperation {
            method: method.into(),
            path: path.into(),
            operation_id: None,
            summary: None,
            description: None,
            tags: Vec::new(),
            deprecated: false,
            parameters: Vec::new(),
            request_body: None,
            responses: Vec::new(),
        }
    }
    pub fn operation_id(mut self, id: impl Into<String>) -> Self {
        self.operation_id = Some(id.into());
        self
    }
    pub fn summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = Some(summary.into());
        self
    }
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
    pub fn tags(mut self, tags: &[&str]) -> Self {
        self.tags = tags.iter().map(|t| t.to_string()).collect();
        self
    }
    pub fn deprecated(mut self) -> Self {
        self.deprecated = true;
        self
    }
    pub fn parameter(mut self, parameter: OpenApiParameter) -> Self {
        self.parameters.push(parameter);
        self
    }
    pub fn request_body(mut self, body: OpenApiRequestBody) -> Self {
        self.request_body = Some(body);
        self
    }
    pub fn response(mut self, response: OpenApiResponse) -> Self {
        self.responses.push(response);
        self
    }
}

const METHODS: [&str; 7] = ["get", "post", "put", "patch", "delete", "head", "options"];

fn invalid(reason: String) -> KianError {
    KianError::new(
        ErrorCode::OpenApiInvalid,
        format!("Invalid OpenAPI operation: {reason}."),
    )
    .with_remediation("Fix the operation definition; see the reason in the message.")
    .with_detail("reason", reason)
}

fn require_text(value: &str, what: &str) -> Result<String> {
    if value.is_empty() {
        return Err(invalid(format!("{what} must be a non-empty string")));
    }
    Ok(value.to_string())
}

/// Slice-2 schema -> JSON Schema (OpenAPI 3.1 dialect), deterministic keys.
pub fn schema_to_json_schema(schema: &Schema) -> Value {
    schema.json_schema()
}

fn is_param_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn convert_path(pattern: &str) -> Result<(String, Vec<String>)> {
    require_text(pattern, "path")?;
    if !pattern.starts_with('/') {
        return Err(invalid(format!("path must start with \"/\": {pattern}")));
    }
    if pattern.contains('{') || pattern.contains('}') || pattern.contains('?') {
        return Err(invalid(format!(
            "path must use :param segments, not braces/query: {pattern}"
        )));
    }
    if pattern == "/" {
        return Ok(("/".to_string(), Vec::new()));
    }
    if pattern.ends_with('/') {
        return Err(invalid(format!("path must not end with \"/\": {pattern}")));
    }
    let mut params: Vec<String> = Vec::new();
    let mut converted: Vec<String> = Vec::new();
    for segment in pattern[1..].split('/') {
        if segment.is_empty() {
            return Err(invalid(format!("path has an empty segment: {pattern}")));
        }
        if let Some(name) = segment.strip_prefix(':') {
            if !is_param_name(name) {
                return Err(invalid(format!("invalid path parameter name: {segment}")));
            }
            if params.iter().any(|p| p == name) {
                return Err(invalid(format!("duplicate path parameter: {name}")));
            }
            params.push(name.to_string());
            converted.push(format!("{{{name}}}"));
        } else if segment.contains(':') {
            return Err(invalid(format!(
                "\":\" is only allowed as a whole segment: {segment}"
            )));
        } else {
            converted.push(segment.to_string());
        }
    }
    Ok((format!("/{}", converted.join("/")), params))
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

fn default_operation_id(method: &str, pattern: &str) -> String {
    if pattern == "/" {
        return format!("{method}Root");
    }
    let mut out = method.to_string();
    for segment in pattern[1..].split('/') {
        if let Some(name) = segment.strip_prefix(':') {
            out.push_str("By");
            out.push_str(&capitalize(name));
        } else {
            // Non-alphanumeric runs camelize the next character (TS parity).
            let mut cleaned = String::new();
            let mut upper_next = false;
            for c in segment.chars() {
                if c.is_ascii_alphanumeric() {
                    if upper_next {
                        cleaned.extend(c.to_uppercase());
                        upper_next = false;
                    } else {
                        cleaned.push(c);
                    }
                } else {
                    upper_next = true;
                }
            }
            out.push_str(&capitalize(&cleaned));
        }
    }
    out
}

fn is_operation_id(id: &str) -> bool {
    let mut chars = id.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn obj(fields: Vec<(&str, Value)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn parameter_object(
    name: &str,
    location: &str,
    required: bool,
    description: Option<&str>,
    schema: Option<&Schema>,
) -> Result<Value> {
    let mut fields = vec![
        ("name", Value::String(name.to_string())),
        ("in", Value::String(location.to_string())),
        ("required", Value::Bool(required)),
    ];
    if let Some(description) = description {
        fields.push((
            "description",
            Value::String(require_text(description, "parameter description")?),
        ));
    }
    fields.push((
        "schema",
        match schema {
            Some(schema) => schema.json_schema(),
            None => obj(vec![("type", Value::from("string"))]),
        },
    ));
    Ok(obj(fields))
}

pub fn generate_openapi(info: &OpenApiInfo, operations: &[OpenApiOperation]) -> Result<Value> {
    let mut info_fields = vec![
        ("title", Value::String(require_text(&info.title, "info.title")?)),
        (
            "version",
            Value::String(require_text(&info.version, "info.version")?),
        ),
    ];
    if let Some(description) = &info.description {
        info_fields.push((
            "description",
            Value::String(require_text(description, "info.description")?),
        ));
    }

    let mut seen_operations: Vec<String> = Vec::new();
    let mut seen_ids: Vec<String> = Vec::new();
    // (converted path, method index, operation object)
    let mut entries: Vec<(String, usize, Value)> = Vec::new();

    for op in operations {
        let method = op.method.to_lowercase();
        let method_index = match METHODS.iter().position(|m| *m == method) {
            Some(index) => index,
            None => return Err(invalid(format!("unsupported method: {}", op.method))),
        };
        let (path, params) = convert_path(&op.path)?;
        let key = format!("{method} {path}");
        if seen_operations.contains(&key) {
            return Err(invalid(format!("duplicate operation: {key}")));
        }
        seen_operations.push(key);

        let operation_id = match &op.operation_id {
            Some(id) => id.clone(),
            None => default_operation_id(&method, &op.path),
        };
        if !is_operation_id(&operation_id) {
            return Err(invalid(format!("invalid operationId: {operation_id}")));
        }
        if seen_ids.contains(&operation_id) {
            return Err(invalid(format!("duplicate operationId: {operation_id}")));
        }
        seen_ids.push(operation_id.clone());

        let mut fields: Vec<(&str, Value)> =
            vec![("operationId", Value::String(operation_id))];
        if let Some(summary) = &op.summary {
            fields.push(("summary", Value::String(require_text(summary, "summary")?)));
        }
        if let Some(description) = &op.description {
            fields.push((
                "description",
                Value::String(require_text(description, "description")?),
            ));
        }
        if !op.tags.is_empty() {
            let mut tags: Vec<Value> = Vec::new();
            for tag in &op.tags {
                require_text(tag, "tag")?;
                let value = Value::String(tag.clone());
                if !tags.contains(&value) {
                    tags.push(value);
                }
            }
            fields.push(("tags", Value::Array(tags)));
        }
        if op.deprecated {
            fields.push(("deprecated", Value::Bool(true)));
        }

        let mut parameters: Vec<Value> = Vec::new();
        for name in &params {
            parameters.push(parameter_object(name, "path", true, None, None)?);
        }
        let mut declared: Vec<&OpenApiParameter> = op.parameters.iter().collect();
        let mut seen_params: Vec<String> = Vec::new();
        for param in &declared {
            require_text(&param.name, "parameter name")?;
            if param.name.chars().any(|c| c.is_whitespace()) {
                return Err(invalid(format!(
                    "parameter name must not contain spaces: {}",
                    param.name
                )));
            }
            let p_key = format!("{}:{}", param.location.as_str(), param.name);
            if seen_params.contains(&p_key) {
                return Err(invalid(format!("duplicate parameter: {p_key}")));
            }
            seen_params.push(p_key);
        }
        declared.sort_by(|a, b| {
            a.location
                .as_str()
                .cmp(b.location.as_str())
                .then_with(|| a.name.cmp(&b.name))
        });
        for param in declared {
            parameters.push(parameter_object(
                &param.name,
                param.location.as_str(),
                param.required,
                param.description.as_deref(),
                param.schema.as_ref(),
            )?);
        }
        if !parameters.is_empty() {
            fields.push(("parameters", Value::Array(parameters)));
        }

        if let Some(body) = &op.request_body {
            if method == "get" || method == "head" {
                return Err(invalid(format!(
                    "requestBody is not allowed for {}",
                    method.to_uppercase()
                )));
            }
            let mut body_fields = vec![("required", Value::Bool(body.required))];
            if let Some(description) = &body.description {
                body_fields.push((
                    "description",
                    Value::String(require_text(description, "requestBody description")?),
                ));
            }
            body_fields.push((
                "content",
                obj(vec![(
                    "application/json",
                    obj(vec![("schema", body.schema.json_schema())]),
                )]),
            ));
            fields.push(("requestBody", obj(body_fields)));
        }

        let default_responses;
        let responses: &[OpenApiResponse] = if op.responses.is_empty() {
            default_responses = vec![OpenApiResponse::new(200, "OK")];
            &default_responses
        } else {
            &op.responses
        };
        let mut sorted: Vec<&OpenApiResponse> = responses.iter().collect();
        sorted.sort_by_key(|r| r.status);
        let mut seen_status: Vec<u16> = Vec::new();
        let mut response_fields: Vec<(String, Value)> = Vec::new();
        for response in sorted {
            if !(100..=599).contains(&response.status) {
                return Err(invalid(format!(
                    "response status must be an integer in 100..599: {}",
                    response.status
                )));
            }
            if seen_status.contains(&response.status) {
                return Err(invalid(format!(
                    "duplicate response status: {}",
                    response.status
                )));
            }
            seen_status.push(response.status);
            let mut entry = vec![(
                "description",
                Value::String(require_text(&response.description, "response description")?),
            )];
            if let Some(schema) = &response.schema {
                entry.push((
                    "content",
                    obj(vec![(
                        "application/json",
                        obj(vec![("schema", schema.json_schema())]),
                    )]),
                ));
            }
            response_fields.push((response.status.to_string(), obj(entry)));
        }
        fields.push(("responses", Value::Object(response_fields)));

        entries.push((path, method_index, obj(fields)));
    }

    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut paths: Vec<(String, Value)> = Vec::new();
    for (path, method_index, operation) in entries {
        let method = METHODS[method_index].to_string();
        match paths.last_mut() {
            Some((last_path, Value::Object(methods))) if *last_path == path => {
                methods.push((method, operation));
            }
            _ => paths.push((path, Value::Object(vec![(method, operation)]))),
        }
    }

    Ok(obj(vec![
        ("openapi", Value::from("3.1.0")),
        ("info", obj(info_fields)),
        ("paths", Value::Object(paths)),
    ]))
}

fn escape_json_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn format_number(value: f64) -> String {
    if value == value.trunc() && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// JSON.stringify(value, null, 2) equivalent for `Value`.
fn write_json(value: &Value, indent: usize, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => out.push_str(&format_number(*n)),
        Value::String(s) => escape_json_string(s, out),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                out.push_str(&"  ".repeat(indent + 1));
                write_json(item, indent + 1, out);
                if i + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push(']');
        }
        Value::Object(fields) => {
            if fields.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (i, (key, field)) in fields.iter().enumerate() {
                out.push_str(&"  ".repeat(indent + 1));
                escape_json_string(key, out);
                out.push_str(": ");
                write_json(field, indent + 1, out);
                if i + 1 < fields.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push('}');
        }
    }
}

/// Canonical JSON text (2-space indent, trailing newline). Byte-identical
/// to the TypeScript edition's `openApiJson` for the same input.
pub fn openapi_json(info: &OpenApiInfo, operations: &[OpenApiOperation]) -> Result<String> {
    let document = generate_openapi(info, operations)?;
    let mut out = String::new();
    write_json(&document, 0, &mut out);
    out.push('\n');
    Ok(out)
}
