//! Slice 16: `multipart/form-data` parsing. Observable behavior
//! matches the TypeScript edition; zero external dependencies.
//! Malformed input is `upload.invalid`, limit breaches are
//! `upload.too_large`, both with a `key` detail naming the culprit.

use crate::error::{ErrorCode, KianError, Result};

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::UploadInvalid,
        format!("Invalid upload: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
}

/// Limit breach, same shape as the TypeScript edition:
/// `Invalid upload: "<key>" must be at most <limit> <unit>.`
fn too_large(key: &str, limit: i64, unit: &str) -> KianError {
    KianError::new(
        ErrorCode::UploadTooLarge,
        format!("Invalid upload: \"{key}\" must be at most {limit} {unit}."),
    )
    .with_remediation(format!("Set \"{key}\" to at most {limit} {unit}."))
    .with_detail("key", key)
}

const CONTENT_TYPE_EXPECTED: &str =
    "multipart/form-data with exactly one boundary parameter (1-70 boundary characters)";
const BODY_EXPECTED: &str = "a multipart body with a final boundary delimiter";
const HEADERS_EXPECTED: &str =
    "part header lines \"Name: value\" (block at most 16384 bytes, no duplicates)";
const DISPOSITION_EXPECTED: &str =
    "a Content-Disposition: form-data header with a name parameter (max 256 characters, no control characters)";
const PART_CONTENT_TYPE_EXPECTED: &str = "a valid token/token Content-Type";
const CTE_EXPECTED: &str = "binary, 7bit or 8bit Content-Transfer-Encoding";

/// Parse limits. Values are i64 so out-of-range input is a structured
/// error, not unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultipartOptions {
    pub max_parts: i64,
    pub max_field_bytes: i64,
    pub max_file_bytes: i64,
    pub max_total_bytes: i64,
}

impl Default for MultipartOptions {
    fn default() -> Self {
        Self {
            max_parts: 100,
            max_field_bytes: 1_048_576,
            max_file_bytes: 10_485_760,
            max_total_bytes: 33_554_432,
        }
    }
}

impl MultipartOptions {
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadedFile {
    pub name: String,
    pub filename: String,
    pub content_type: String,
    pub size: usize,
    pub data: Vec<u8>,
}

/// Parsed form: field and file order are each preserved as sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Multipart {
    pub fields: Vec<(String, String)>,
    pub files: Vec<UploadedFile>,
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

fn is_valid_token(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(is_token_char)
}

/// Split `main; name=value; ...` into the trimmed main value and the
/// parameters (names lowercased, values unescaped). Values are tokens
/// or quoted-strings with backslash escapes. The one exception, when
/// `loose_boundary` is set (the request Content-Type), is an unquoted
/// `boundary` value: any text up to the next `;`, trimmed, because the
/// boundary charset includes non-token characters and spaces. Every
/// other unquoted value must be an RFC token. `None` on any syntax
/// defect.
fn parse_parameters(value: &str, loose_boundary: bool) -> Option<(String, Vec<(String, String)>)> {
    let bytes = value.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() && bytes[pos] != b';' {
        pos += 1;
    }
    let main = value[..pos].trim_matches([' ', '\t']).to_string();
    let mut params: Vec<(String, String)> = Vec::new();
    while pos < bytes.len() {
        // bytes[pos] == ';'
        pos += 1;
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= bytes.len() {
            // A trailing ';' (plus padding) ends the list.
            break;
        }
        let name_start = pos;
        while pos < bytes.len() && is_token_char(bytes[pos]) {
            pos += 1;
        }
        if pos == name_start {
            return None;
        }
        let name = value[name_start..pos].to_ascii_lowercase();
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= bytes.len() || bytes[pos] != b'=' {
            return None;
        }
        pos += 1;
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let param_value = if bytes[pos] == b'"' {
            pos += 1;
            let mut out = String::new();
            loop {
                if pos >= bytes.len() {
                    return None;
                }
                match bytes[pos] {
                    b'"' => {
                        pos += 1;
                        break;
                    }
                    b'\\' => {
                        pos += 1;
                        if pos >= bytes.len() {
                            return None;
                        }
                        let ch_len = utf8_len(bytes[pos]);
                        let ch = value.get(pos..pos + ch_len)?;
                        if ch
                            .chars()
                            .any(|c| ((c as u32) < 0x20 && c != '\t') || c == '\u{7f}')
                        {
                            return None;
                        }
                        out.push_str(ch);
                        pos += ch_len;
                    }
                    _ => {
                        let ch_len = utf8_len(bytes[pos]);
                        let ch = value.get(pos..pos + ch_len)?;
                        if ch
                            .chars()
                            .any(|c| ((c as u32) < 0x20 && c != '\t') || c == '\u{7f}')
                        {
                            return None;
                        }
                        out.push_str(ch);
                        pos += ch_len;
                    }
                }
            }
            out
        } else if loose_boundary && name == "boundary" {
            // Unquoted boundary: loose, up to the next ';', trimmed.
            let value_start = pos;
            while pos < bytes.len() && bytes[pos] != b';' {
                pos += 1;
            }
            let raw = value[value_start..pos].trim_matches([' ', '\t']);
            if raw.is_empty() {
                return None;
            }
            raw.to_string()
        } else {
            // Unquoted value: an RFC token, nothing else. The
            // post-value check below rejects any non-token tail.
            let value_start = pos;
            while pos < bytes.len() && is_token_char(bytes[pos]) {
                pos += 1;
            }
            if pos == value_start {
                return None;
            }
            value[value_start..pos].to_string()
        };
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos < bytes.len() && bytes[pos] != b';' {
            return None;
        }
        params.push((name, param_value));
    }
    Some((main, params))
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >= 0xf0 {
        4
    } else if first >= 0xe0 {
        3
    } else {
        2
    }
}

fn is_valid_boundary(boundary: &str) -> bool {
    let count = boundary.chars().count();
    (1..=70).contains(&count)
        && !boundary.ends_with(' ')
        && boundary.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'\''
                        | b'('
                        | b')'
                        | b'+'
                        | b'_'
                        | b','
                        | b'-'
                        | b'.'
                        | b'/'
                        | b':'
                        | b'='
                        | b'?'
                        | b' '
                )
        })
}

struct Delimiter {
    /// Index of the `--` starting the delimiter line.
    start: usize,
    /// Index just past the line's CRLF (or end of body for a final
    /// delimiter without one).
    line_end: usize,
    is_final: bool,
}

/// A full delimiter line at `pos` (a line start): `--<boundary>`,
/// optional `--`, optional transport padding, then CRLF — or end of
/// body for the final delimiter only.
fn delimiter_at(body: &[u8], pos: usize, boundary: &[u8]) -> Option<Delimiter> {
    let mut cursor = pos;
    if body.get(cursor..cursor + 2) != Some(b"--") {
        return None;
    }
    cursor += 2;
    if body.get(cursor..cursor + boundary.len()) != Some(boundary) {
        return None;
    }
    cursor += boundary.len();
    let is_final = if body.get(cursor..cursor + 2) == Some(b"--") {
        cursor += 2;
        true
    } else {
        false
    };
    while matches!(body.get(cursor), Some(b' ' | b'\t')) {
        cursor += 1;
    }
    if body.get(cursor..cursor + 2) == Some(b"\r\n") {
        Some(Delimiter {
            start: pos,
            line_end: cursor + 2,
            is_final,
        })
    } else if cursor == body.len() && is_final {
        Some(Delimiter {
            start: pos,
            line_end: cursor,
            is_final,
        })
    } else {
        None
    }
}

/// First delimiter line at or after `from`, where `from` is a line
/// start. Later candidates must be preceded by CRLF; boundary-like
/// bytes that are not a full delimiter line are skipped as content.
fn find_delimiter(body: &[u8], from: usize, boundary: &[u8]) -> Option<Delimiter> {
    if let Some(delimiter) = delimiter_at(body, from, boundary) {
        return Some(delimiter);
    }
    let mut search = from;
    while search + 1 < body.len() {
        // Find the next CRLF, then test the line after it.
        let mut crlf = None;
        let mut i = search;
        while i + 1 < body.len() {
            if body[i] == b'\r' && body[i + 1] == b'\n' {
                crlf = Some(i);
                break;
            }
            i += 1;
        }
        let crlf = crlf?;
        if let Some(delimiter) = delimiter_at(body, crlf + 2, boundary) {
            return Some(delimiter);
        }
        search = crlf + 2;
    }
    None
}

/// Parse one part's header block starting at `start`; returns the
/// headers (names lowercased) and the content start.
fn parse_headers(
    body: &[u8],
    start: usize,
    boundary: &[u8],
) -> Result<(Vec<(String, String)>, usize)> {
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut pos = start;
    loop {
        if delimiter_at(body, pos, boundary).is_some() {
            // The next part began before this header block ended.
            return Err(invalid("headers", HEADERS_EXPECTED));
        }
        let mut crlf = None;
        let mut i = pos;
        while i + 1 < body.len() {
            if body[i] == b'\r' && body[i + 1] == b'\n' {
                crlf = Some(i);
                break;
            }
            i += 1;
        }
        let Some(crlf) = crlf else {
            return Err(if body.len() - start > 16384 {
                invalid("headers", HEADERS_EXPECTED)
            } else {
                invalid("body", BODY_EXPECTED)
            });
        };
        let line = &body[pos..crlf];
        pos = crlf + 2;
        if pos - start > 16384 {
            return Err(invalid("headers", HEADERS_EXPECTED));
        }
        if line.is_empty() {
            return Ok((headers, pos));
        }
        let text = std::str::from_utf8(line).map_err(|_| invalid("headers", HEADERS_EXPECTED))?;
        let Some((name, value)) = text.split_once(':') else {
            return Err(invalid("headers", HEADERS_EXPECTED));
        };
        let value = value.trim_matches([' ', '\t']);
        if !is_valid_token(name)
            || value
                .chars()
                .any(|c| ((c as u32) < 0x20 && c != '\t') || c == '\u{7f}')
        {
            return Err(invalid("headers", HEADERS_EXPECTED));
        }
        let name = name.to_ascii_lowercase();
        if headers.iter().any(|(seen, _)| *seen == name) {
            return Err(invalid("headers", HEADERS_EXPECTED));
        }
        headers.push((name, value.to_string()));
    }
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(seen, _)| seen == name)
        .map(|(_, value)| value.as_str())
}

/// Parse a `multipart/form-data` body. `content_type` is the request
/// Content-Type header value carrying the boundary parameter.
pub fn parse_multipart(
    body: &[u8],
    content_type: &str,
    options: MultipartOptions,
) -> Result<Multipart> {
    if !(1..=1000).contains(&options.max_parts) {
        return Err(invalid("maxParts", "an integer between 1 and 1000"));
    }
    if !(0..=67_108_864).contains(&options.max_field_bytes) {
        return Err(invalid(
            "maxFieldBytes",
            "an integer between 0 and 67108864",
        ));
    }
    if !(0..=268_435_456).contains(&options.max_file_bytes) {
        return Err(invalid(
            "maxFileBytes",
            "an integer between 0 and 268435456",
        ));
    }
    if !(0..=536_870_912).contains(&options.max_total_bytes) {
        return Err(invalid(
            "maxTotalBytes",
            "an integer between 0 and 536870912",
        ));
    }
    let Some((media_type, params)) = parse_parameters(content_type, true) else {
        return Err(invalid("contentType", CONTENT_TYPE_EXPECTED));
    };
    let boundaries: Vec<&String> = params
        .iter()
        .filter(|(name, _)| name == "boundary")
        .map(|(_, value)| value)
        .collect();
    if !media_type.eq_ignore_ascii_case("multipart/form-data")
        || boundaries.len() != 1
        || !is_valid_boundary(boundaries[0])
    {
        return Err(invalid("contentType", CONTENT_TYPE_EXPECTED));
    }
    let boundary = boundaries[0].as_bytes();
    if body.len() as i64 > options.max_total_bytes {
        return Err(too_large("maxTotalBytes", options.max_total_bytes, "bytes"));
    }

    let Some(first) = find_delimiter(body, 0, boundary) else {
        return Err(invalid("body", BODY_EXPECTED));
    };
    let mut result = Multipart::default();
    if first.is_final {
        return Ok(result);
    }
    let mut part_start = first.line_end;
    let mut part_count: i64 = 0;
    loop {
        part_count += 1;
        if part_count > options.max_parts {
            return Err(too_large("maxParts", options.max_parts, "parts"));
        }
        let (headers, content_start) = parse_headers(body, part_start, boundary)?;

        // Content-Disposition: form-data with a valid name; filename
        // (even empty) makes the part a file.
        let Some(disposition) = header_value(&headers, "content-disposition") else {
            return Err(invalid("headers", DISPOSITION_EXPECTED));
        };
        let Some((kind, params)) = parse_parameters(disposition, false) else {
            return Err(invalid("headers", DISPOSITION_EXPECTED));
        };
        if !kind.eq_ignore_ascii_case("form-data") {
            return Err(invalid("headers", DISPOSITION_EXPECTED));
        }
        let mut seen_params: Vec<&str> = Vec::new();
        for (name, _) in &params {
            if seen_params.contains(&name.as_str()) {
                return Err(invalid("headers", DISPOSITION_EXPECTED));
            }
            seen_params.push(name);
        }
        let param = |wanted: &str| {
            params
                .iter()
                .find(|(name, _)| name == wanted)
                .map(|(_, value)| value.clone())
        };
        let Some(name) = param("name") else {
            return Err(invalid("headers", DISPOSITION_EXPECTED));
        };
        if name.is_empty()
            || name.chars().count() > 256
            || name.chars().any(|c| (c as u32) <= 0x1f || c == '\u{7f}')
        {
            return Err(invalid("headers", DISPOSITION_EXPECTED));
        }
        let filename = param("filename");
        if filename.is_none() && param("filename*").is_some() {
            return Err(invalid("headers", DISPOSITION_EXPECTED));
        }
        let is_file = filename.is_some();

        // Part Content-Type: stored as the lowercased media type.
        let part_content_type = match header_value(&headers, "content-type") {
            None => {
                if is_file {
                    "application/octet-stream".to_string()
                } else {
                    "text/plain".to_string()
                }
            }
            Some(value) => {
                let media = value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim_matches([' ', '\t'])
                    .to_ascii_lowercase();
                let valid = match media.split_once('/') {
                    Some((top, sub)) => {
                        is_valid_token(top) && is_valid_token(sub) && !sub.contains('/')
                    }
                    None => false,
                };
                if !valid {
                    return Err(invalid("headers", PART_CONTENT_TYPE_EXPECTED));
                }
                media
            }
        };
        if let Some(encoding) = header_value(&headers, "content-transfer-encoding") {
            if !["binary", "7bit", "8bit"]
                .iter()
                .any(|known| encoding.eq_ignore_ascii_case(known))
            {
                return Err(invalid("headers", CTE_EXPECTED));
            }
        }

        let Some(next) = find_delimiter(body, content_start, boundary) else {
            return Err(invalid("body", BODY_EXPECTED));
        };
        // Content ends at the CRLF preceding the delimiter line; a
        // delimiter right at the content start means empty content.
        let content_end = if next.start == content_start {
            content_start
        } else {
            next.start - 2
        };
        let content = &body[content_start..content_end];
        if let Some(filename) = filename {
            if content.len() as i64 > options.max_file_bytes {
                return Err(too_large("maxFileBytes", options.max_file_bytes, "bytes"));
            }
            result.files.push(UploadedFile {
                name,
                filename,
                content_type: part_content_type,
                size: content.len(),
                data: content.to_vec(),
            });
        } else {
            // Size limit before UTF-8 validation, as in TS.
            if content.len() as i64 > options.max_field_bytes {
                return Err(too_large("maxFieldBytes", options.max_field_bytes, "bytes"));
            }
            let Ok(value) = std::str::from_utf8(content) else {
                return Err(invalid("body", "valid UTF-8 in field parts"));
            };
            result.fields.push((name, value.to_string()));
        }
        if next.is_final {
            return Ok(result);
        }
        part_start = next.line_end;
    }
}

/// Make a client-supplied filename safe to store: basename only, no
/// control characters, no leading/trailing spaces or dots, single
/// spaces, at most 255 characters; empty becomes `"file"`.
pub fn safe_filename(name: &str) -> String {
    let base = match name.rfind(['/', '\\']) {
        Some(index) => &name[index + 1..],
        None => name,
    };
    let cleaned: String = base
        .chars()
        .filter(|c| (*c as u32) > 0x1f && *c != '\u{7f}')
        .collect();
    let trimmed = cleaned.trim_matches([' ', '.']);
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut previous_space = false;
    for c in trimmed.chars() {
        if c == ' ' {
            if previous_space {
                continue;
            }
            previous_space = true;
        } else {
            previous_space = false;
        }
        collapsed.push(c);
    }
    let truncated: String = collapsed.chars().take(255).collect();
    let result = truncated.trim_end_matches([' ', '.']);
    if result.is_empty() {
        "file".to_string()
    } else {
        result.to_string()
    }
}
