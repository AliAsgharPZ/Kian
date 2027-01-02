//! Slice 21: config files — dotenv parsing, JSON config parsing,
//! deep merge, dot-path lookup, and flattening. Observable behavior
//! matches the TypeScript edition; zero external dependencies.

use crate::error::{ErrorCode, KianError, Result};
use crate::schema::Value;

fn invalid(message: &str) -> KianError {
    KianError::new(ErrorCode::ConfigFileInvalid, message)
}

fn invalid_line(line: usize) -> KianError {
    invalid(&format!("Invalid dotenv line {line}.")).with_detail("line", line.to_string())
}

fn is_space(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

/// Parse dotenv text into ordered pairs (first-insertion order;
/// a duplicate key keeps its first position and takes the last
/// value). No variable expansion.
pub fn parse_dotenv(text: &str) -> Result<Vec<(String, String)>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut entries: Vec<(String, String)> = Vec::new();
    for (index, raw_line) in text.split('\n').enumerate() {
        let line_number = index + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let bytes = line.as_bytes();
        let mut pos = 0;
        while pos < bytes.len() && is_space(bytes[pos]) {
            pos += 1;
        }
        if pos == bytes.len() || bytes[pos] == b'#' {
            continue;
        }
        // Optional `export ` prefix (`export=1` is a key named
        // `export`; `export = 1` is an invalid line).
        if line[pos..].starts_with("export") && bytes.get(pos + 6).is_some_and(|b| is_space(*b)) {
            pos += 6;
            while pos < bytes.len() && is_space(bytes[pos]) {
                pos += 1;
            }
        }
        // Key: [A-Za-z_][A-Za-z0-9_.-]*
        if pos >= bytes.len() || !(bytes[pos].is_ascii_alphabetic() || bytes[pos] == b'_') {
            return Err(invalid_line(line_number));
        }
        let key_start = pos;
        pos += 1;
        while pos < bytes.len()
            && (bytes[pos].is_ascii_alphanumeric() || matches!(bytes[pos], b'_' | b'.' | b'-'))
        {
            pos += 1;
        }
        let key = &line[key_start..pos];
        while pos < bytes.len() && is_space(bytes[pos]) {
            pos += 1;
        }
        if pos >= bytes.len() || bytes[pos] != b'=' {
            return Err(invalid_line(line_number));
        }
        pos += 1;
        let value = parse_dotenv_value(&line[pos..]).ok_or_else(|| invalid_line(line_number))?;
        match entries.iter_mut().find(|(known, _)| known == key) {
            Some(slot) => slot.1 = value,
            None => entries.push((key.to_string(), value)),
        }
    }
    Ok(entries)
}

/// The raw text after `=`. `None` marks an invalid line.
fn parse_dotenv_value(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() && is_space(bytes[pos]) {
        pos += 1;
    }
    if pos == bytes.len() {
        return Some(String::new());
    }
    match bytes[pos] {
        b'\'' => {
            let rest = &raw[pos + 1..];
            let end = rest.find('\'')?;
            let value = &rest[..end];
            check_quoted_tail(&rest[end + 1..])?;
            Some(value.to_string())
        }
        b'"' => {
            let mut value = String::new();
            let mut i = pos + 1;
            loop {
                let byte = *bytes.get(i)?;
                match byte {
                    b'"' => {
                        check_quoted_tail(&raw[i + 1..])?;
                        return Some(value);
                    }
                    b'\\' => {
                        let escaped = *bytes.get(i + 1)?;
                        match escaped {
                            b'n' => value.push('\n'),
                            b'r' => value.push('\r'),
                            b't' => value.push('\t'),
                            b'\\' => value.push('\\'),
                            b'"' => value.push('"'),
                            b'$' => value.push('$'),
                            // Any other \x stays as \x, backslash kept.
                            _ => {
                                value.push('\\');
                                let rest = &raw[i + 1..];
                                let ch = rest.chars().next()?;
                                value.push(ch);
                                i += 1 + ch.len_utf8();
                                continue;
                            }
                        }
                        i += 2;
                    }
                    _ => {
                        let rest = &raw[i..];
                        let ch = rest.chars().next()?;
                        value.push(ch);
                        i += ch.len_utf8();
                    }
                }
            }
        }
        _ => {
            // Unquoted: spaces after `=` are already consumed, then
            // an inline comment starts at the first ` #` (space then
            // #); a `#` not preceded by a space is part of the value
            // (so `KEY= # comment` is the value `# comment`).
            let rest = &raw[pos..];
            let without_comment = match rest.find(" #") {
                Some(index) => &rest[..index],
                None => rest,
            };
            Some(
                without_comment
                    .trim_matches(|c| c == ' ' || c == '\t')
                    .to_string(),
            )
        }
    }
}

/// After a quoted value only spaces and an optional `# comment` may
/// follow.
fn check_quoted_tail(tail: &str) -> Option<()> {
    let bytes = tail.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() && is_space(bytes[pos]) {
        pos += 1;
    }
    if pos == bytes.len() || bytes[pos] == b'#' {
        Some(())
    } else {
        None
    }
}

/// Parse a JSON config document; the top level must be an object.
/// Duplicate keys: last wins, first position kept.
pub fn parse_json_config(text: &str) -> Result<Value> {
    let value = JsonParser::new(text)
        .parse_document()
        .ok_or_else(|| invalid("Invalid JSON config."))?;
    match value {
        Value::Object(_) => Ok(value),
        _ => Err(invalid("JSON config must be an object.")),
    }
}

/// Deep-merge two config values into a new value; inputs are not
/// mutated. Two plain objects merge recursively key by key (base
/// key order first, override-only keys appended in override order);
/// anything else is replaced wholesale by the override (arrays and
/// null replace, never concatenate).
pub fn merge_config(base: &Value, override_value: &Value) -> Value {
    match (base, override_value) {
        (Value::Object(base_entries), Value::Object(override_entries)) => {
            let mut merged: Vec<(String, Value)> = Vec::new();
            for (key, base_value) in base_entries {
                match override_entries.iter().find(|(known, _)| known == key) {
                    Some((_, override_entry)) => {
                        merged.push((key.clone(), merge_config(base_value, override_entry)));
                    }
                    None => merged.push((key.clone(), base_value.clone())),
                }
            }
            for (key, override_entry) in override_entries {
                if !base_entries.iter().any(|(known, _)| known == key) {
                    merged.push((key.clone(), override_entry.clone()));
                }
            }
            Value::Object(merged)
        }
        _ => override_value.clone(),
    }
}

/// Dot-separated path lookup: object segments by key, array segments
/// must be decimal indices in range; any miss is `None`.
pub fn config_get<'a>(config: &'a Value, path: &str) -> Result<Option<&'a Value>> {
    if path.is_empty() {
        return Err(invalid("Config path must not be empty."));
    }
    let segments: Vec<&str> = path.split('.').collect();
    if segments.iter().any(|segment| segment.is_empty()) {
        return Err(invalid("Config path must not contain empty segments."));
    }
    let mut current = config;
    for segment in segments {
        current = match current {
            Value::Object(entries) => match entries.iter().find(|(key, _)| key == segment) {
                Some((_, value)) => value,
                None => return Ok(None),
            },
            Value::Array(items) => {
                // Decimal index without leading zeros (`0` or [1-9][0-9]*).
                let valid_index = segment == "0"
                    || (segment.starts_with(|c: char| c.is_ascii_digit() && c != '0')
                        && segment.bytes().all(|b| b.is_ascii_digit()));
                if !valid_index {
                    return Ok(None);
                }
                match segment.parse::<usize>().ok().and_then(|i| items.get(i)) {
                    Some(value) => value,
                    None => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
    }
    Ok(Some(current))
}

/// Flatten nested plain objects into ordered `[path, leaf]` pairs
/// with dot paths, depth-first in insertion order. Arrays, scalars,
/// null and empty objects are leaves. The top level must be an
/// object.
pub fn flatten_config(config: &Value) -> Result<Vec<(String, Value)>> {
    let entries = match config {
        Value::Object(entries) => entries,
        _ => return Err(invalid("JSON config must be an object.")),
    };
    let mut flattened = Vec::new();
    for (key, value) in entries {
        flatten_into(key, value, &mut flattened);
    }
    Ok(flattened)
}

fn flatten_into(path: &str, value: &Value, out: &mut Vec<(String, Value)>) {
    match value {
        Value::Object(entries) if !entries.is_empty() => {
            for (key, nested) in entries {
                flatten_into(&format!("{path}.{key}"), nested, out);
            }
        }
        _ => out.push((path.to_string(), value.clone())),
    }
}

// Strict JSON parser producing the kernel `Value` (same rules as the
// extractor's parser: duplicate keys last-wins, lone surrogates and
// nesting deeper than 128 rejected, numbers as f64).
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
                    let rest = std::str::from_utf8(&self.bytes[self.pos..]).ok()?;
                    let ch = rest.chars().next()?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
    }
}
