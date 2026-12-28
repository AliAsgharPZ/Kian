//! Extractors (slice 4): typed access to query, headers, params and JSON
//! body. Observable behavior is identical in both editions; see the slice
//! contract. Zero dependencies: the strict JSON parser below is hand-written.

use crate::error::{ErrorCode, KianError, Result};
use crate::router::Request;
use crate::schema::{parse, Schema, Value};

fn bad_query() -> KianError {
    KianError::new(ErrorCode::HttpBadRequest, "Invalid query string.")
        .with_remediation("Percent-encode the query as UTF-8.")
        .with_detail("reason", "invalid_query")
}

fn percent_decode_strict(value: &str) -> Result<String> {
    // Strict percent-decoding (msg-354 lock): every `%` must be followed
    // by two hex digits and the decoded bytes must be valid UTF-8,
    // otherwise http.bad_request. Raw non-ASCII bytes pass through, so
    // raw non-BMP text is preserved exactly as in the TS edition.
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
            match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(byte) => {
                    out.push(byte);
                    i += 3;
                    continue;
                }
                None => return Err(bad_query()),
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).map_err(|_| bad_query())
}

/// Query map: `+` is space, duplicate keys last-wins, bare key → "".
/// Invalid percent-encoding or UTF-8 is `http.bad_request`.
pub fn query(req: &Request) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let Some(q_index) = req.path.find('?') else {
        return Ok(out);
    };
    for segment in req.path[q_index + 1..].split('&') {
        if segment.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = match segment.split_once('=') {
            Some((k, v)) => (k, v),
            None => (segment, ""),
        };
        let key = percent_decode_strict(&raw_key.replace('+', " "))?;
        let value = percent_decode_strict(&raw_value.replace('+', " "))?;
        match out.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => out.push((key, value)),
        }
    }
    Ok(out)
}

/// Header lookup: ASCII case-insensitive; duplicate values join with
/// ", " (msg-354 lock, same as the HTTP adapter). Absent → None.
pub fn header(req: &Request, name: &str) -> Option<String> {
    let mut joined: Option<String> = None;
    for (key, value) in &req.headers {
        if key.eq_ignore_ascii_case(name) {
            joined = Some(match joined {
                None => value.clone(),
                Some(prev) => format!("{prev}, {value}"),
            });
        }
    }
    joined
}

fn string_map_value(pairs: Vec<(String, String)>) -> Value {
    // Duplicate keys collapse last-wins (first position kept), exactly
    // like query/JSON above and the TS edition's record assignment.
    // Route params need this: `/:id/:id` on `/first/second` extracts
    // `second`, never a duplicate-key validation failure.
    let mut entries: Vec<(String, Value)> = Vec::new();
    for (key, value) in pairs {
        match entries.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = Value::String(value),
            None => entries.push((key, Value::String(value))),
        }
    }
    Value::Object(entries)
}

/// Route params validated against a schema; a param name repeated in
/// the pattern (`/:id/:id`) collapses last-wins before validation,
/// identical to the TS edition.
pub fn extract_params(req: &Request, schema: &Schema) -> Result<Value> {
    parse(schema, &string_map_value(req.params.clone()))
}

pub fn extract_query(req: &Request, schema: &Schema) -> Result<Value> {
    parse(schema, &string_map_value(query(req)?))
}

/// Header names ASCII-lowercased before validation; duplicates join ", ".
pub fn extract_headers(req: &Request, schema: &Schema) -> Result<Value> {
    let mut map: Vec<(String, String)> = Vec::new();
    for (key, value) in &req.headers {
        let lower = key.to_ascii_lowercase();
        match map.iter_mut().find(|(k, _)| *k == lower) {
            Some(slot) => {
                slot.1.push_str(", ");
                slot.1.push_str(value);
            }
            None => map.push((lower, value.clone())),
        }
    }
    parse(schema, &string_map_value(map))
}

fn bad_body(reason: &str) -> KianError {
    KianError::new(
        ErrorCode::HttpBadRequest,
        "Request body must be valid JSON.",
    )
    .with_remediation("Send a JSON request body.")
    .with_detail("reason", reason)
}

/// Parse the JSON body without a schema. Content-Type is not required
/// and primitive JSON values are accepted (Cue, msg 355).
pub fn extract_json_body(req: &Request) -> Result<Value> {
    let body = match &req.body {
        Some(body)
            if !body
                .bytes()
                .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) =>
        {
            body
        }
        _ => return Err(bad_body("empty")),
    };
    JsonParser::new(body)
        .parse_document()
        .ok_or_else(|| bad_body("invalid"))
}

/// Parse the JSON body and validate it against a schema.
pub fn extract_json_body_with(req: &Request, schema: &Schema) -> Result<Value> {
    parse(schema, &extract_json_body(req)?)
}

const MAX_DEPTH: usize = 128;

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn parse_document(mut self) -> Option<Value> {
        let value = self.value(0)?;
        self.ws();
        if self.pos == self.bytes.len() {
            Some(value)
        } else {
            None
        }
    }

    fn ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn literal(&mut self, text: &str) -> Option<()> {
        if self.bytes[self.pos..].starts_with(text.as_bytes()) {
            self.pos += text.len();
            Some(())
        } else {
            None
        }
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        self.ws();
        match self.peek()? {
            b'n' => {
                self.literal("null")?;
                Some(Value::Null)
            }
            b't' => {
                self.literal("true")?;
                Some(Value::Bool(true))
            }
            b'f' => {
                self.literal("false")?;
                Some(Value::Bool(false))
            }
            b'"' => self.string().map(Value::String),
            b'[' if depth < MAX_DEPTH => {
                self.pos += 1;
                let mut items = Vec::new();
                self.ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Some(Value::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    match self.peek()? {
                        b',' => self.pos += 1,
                        b']' => {
                            self.pos += 1;
                            return Some(Value::Array(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'{' if depth < MAX_DEPTH => {
                self.pos += 1;
                let mut entries: Vec<(String, Value)> = Vec::new();
                self.ws();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Some(Value::Object(entries));
                }
                loop {
                    self.ws();
                    let key = self.string()?;
                    self.ws();
                    if self.peek()? != b':' {
                        return None;
                    }
                    self.pos += 1;
                    let value = self.value(depth + 1)?;
                    // Duplicate keys: last wins, first position kept.
                    match entries.iter_mut().find(|(k, _)| *k == key) {
                        Some(slot) => slot.1 = value,
                        None => entries.push((key, value)),
                    }
                    self.ws();
                    match self.peek()? {
                        b',' => self.pos += 1,
                        b'}' => {
                            self.pos += 1;
                            return Some(Value::Object(entries));
                        }
                        _ => return None,
                    }
                }
            }
            b'-' | b'0'..=b'9' => self.number(),
            _ => None,
        }
    }

    fn number(&mut self) -> Option<Value> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek()? {
            b'0' => self.pos += 1,
            b'1'..=b'9' => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return None,
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return None;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return None;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        text.parse::<f64>().ok().map(Value::Number)
    }

    fn hex4(&mut self) -> Option<u32> {
        let text = std::str::from_utf8(self.bytes.get(self.pos..self.pos + 4)?).ok()?;
        if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.pos += 4;
        u32::from_str_radix(text, 16).ok()
    }

    fn string(&mut self) -> Option<String> {
        if self.peek()? != b'"' {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let byte = self.peek()?;
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Some(out);
                }
                b'\\' => {
                    self.pos += 1;
                    match self.peek()? {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            self.pos += 1;
                            let unit = self.hex4()?;
                            if (0xd800..=0xdbff).contains(&unit) {
                                // High surrogate must pair with \uDC00-\uDFFF;
                                // lone surrogates are invalid (both editions).
                                if self.peek() != Some(b'\\') {
                                    return None;
                                }
                                self.pos += 1;
                                if self.peek() != Some(b'u') {
                                    return None;
                                }
                                self.pos += 1;
                                let low = self.hex4()?;
                                if !(0xdc00..=0xdfff).contains(&low) {
                                    return None;
                                }
                                let code = 0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00);
                                out.push(char::from_u32(code)?);
                            } else if (0xdc00..=0xdfff).contains(&unit) {
                                return None;
                            } else {
                                out.push(char::from_u32(unit)?);
                            }
                            continue;
                        }
                        _ => return None,
                    }
                    self.pos += 1;
                }
                0x00..=0x1f => return None,
                _ => {
                    // Copy one UTF-8 scalar; input is a &str, already valid.
                    let rest = std::str::from_utf8(&self.bytes[self.pos..]).ok()?;
                    let ch = rest.chars().next()?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
    }
}
