//! Slice 19: static file serving — content types, traversal-safe
//! path resolution, strong ETags (FNV-1a), conditional requests and
//! single-range responses. Observable behavior matches the
//! TypeScript edition; zero external dependencies. The IMF-fixdate
//! helpers are hand-written and shared with the HTTP client.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::error::{ErrorCode, KianError, Result};

// ---------------------------------------------------------------------
// IMF-fixdate (RFC 9110): `Wed, 21 Oct 2015 07:28:00 GMT`
// ---------------------------------------------------------------------

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Days from civil date (Howard Hinnant's algorithm); 1970-01-01 = 0.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64; // Mar=0..Feb=11
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Civil date from days since 1970-01-01: `(year, month, day)`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153; // Mar=0..Feb=11
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { y + 1 } else { y }, month, day)
}

fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Format epoch seconds as an IMF-fixdate in GMT.
pub(crate) fn format_imf_fixdate(epoch_sec: i64) -> String {
    let days = epoch_sec.div_euclid(86_400);
    let secs = epoch_sec.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    // 1970-01-01 was a Thursday (index 4 with Sunday = 0).
    let weekday = WEEKDAYS[(days + 4).rem_euclid(7) as usize];
    format!(
        "{weekday}, {day:02} {} {year:04} {:02}:{:02}:{:02} GMT",
        MONTHS[(month - 1) as usize],
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60,
    )
}

/// Parse a strict IMF-fixdate to epoch seconds. Anything else —
/// including a weekday that does not match the date — is `None`.
pub(crate) fn parse_imf_fixdate(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    // "Wed, 21 Oct 2015 07:28:00 GMT" is exactly 29 bytes.
    if bytes.len() != 29
        || &bytes[3..5] != b", "
        || bytes[7] != b' '
        || bytes[11] != b' '
        || bytes[16] != b' '
        || bytes[19] != b':'
        || bytes[22] != b':'
        || &bytes[25..29] != b" GMT"
    {
        return None;
    }
    let weekday = WEEKDAYS
        .iter()
        .position(|name| name.as_bytes() == &bytes[0..3])?;
    let month = MONTHS
        .iter()
        .position(|name| name.as_bytes() == &bytes[8..11])? as u32
        + 1;
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let slice = &bytes[range];
        if !slice.iter().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut parsed: i64 = 0;
        for byte in slice {
            parsed = parsed * 10 + i64::from(byte - b'0');
        }
        Some(parsed)
    };
    let day = digits(5..7)? as u32;
    let year = digits(12..16)?;
    let hour = digits(17..19)?;
    let minute = digits(20..22)?;
    let second = digits(23..25)?;
    if day == 0 || day > days_in_month(year, month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if (days + 4).rem_euclid(7) as usize != weekday {
        return None;
    }
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

// ---------------------------------------------------------------------
// Content types
// ---------------------------------------------------------------------

/// Content type for a path's extension (after the last `.` in the
/// final segment, case-insensitive); unknown or missing extensions
/// are `application/octet-stream`.
pub fn content_type_for(path: &str) -> &'static str {
    let segment = path.rsplit('/').next().unwrap_or(path);
    let extension = match segment.rfind('.') {
        None => return "application/octet-stream",
        Some(index) => segment[index + 1..].to_ascii_lowercase(),
    };
    match extension.as_str() {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "wasm" => "application/wasm",
        "xml" => "application/xml",
        "csv" => "text/csv; charset=utf-8",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => "application/octet-stream",
    }
}

// ---------------------------------------------------------------------
// Serving
// ---------------------------------------------------------------------

/// Serve options. `max_age_sec` is `i64` so out-of-range input is a
/// structured error. `index: None` disables directory indexes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticOptions {
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub index: Option<String>,
    pub max_age_sec: i64,
}

impl Default for StaticOptions {
    fn default() -> Self {
        Self {
            method: "GET".to_string(),
            headers: Vec::new(),
            index: Some("index.html".to_string()),
            max_age_sec: 0,
        }
    }
}

impl StaticOptions {
    pub fn new() -> Self {
        Self::default()
    }
}

/// A static response value: status, lowercase headers, body bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

fn invalid(message: &str) -> KianError {
    KianError::new(ErrorCode::StaticInvalid, message)
}

fn forbidden(url_path: &str) -> KianError {
    KianError::new(ErrorCode::StaticForbidden, "Static path is forbidden.")
        .with_detail("path", url_path)
}

fn not_found(url_path: &str) -> KianError {
    KianError::new(ErrorCode::StaticNotFound, "Static file not found.")
        .with_detail("path", url_path)
}

fn percent_decode(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = path.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Strong ETag: `"<fnv1a64-hex-16-lowercase>-<size>"`.
fn etag_for(bytes: &[u8]) -> String {
    let mut hash: u64 = 14_695_981_039_346_656_037;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    format!("\"{hash:016x}-{}\"", bytes.len())
}

fn request_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(seen, _)| seen.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// Parse a single `bytes=` range against `size`. `None` means the
/// header is malformed and must be ignored (serve 200); `Some(Err)`
/// is unsatisfiable (416); `Some(Ok((start, end)))` is inclusive.
fn parse_range(value: &str, size: u64) -> Option<std::result::Result<(u64, u64), ()>> {
    let value = value.trim_matches([' ', '\t']);
    let rest = value.strip_prefix("bytes=")?;
    if rest.contains(',') {
        return None;
    }
    let (start_text, end_text) = rest.split_once('-')?;
    if end_text.contains('-') {
        return None;
    }
    let digits = |text: &str| -> Option<u64> {
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut parsed: u64 = 0;
        for digit in text.bytes() {
            parsed = parsed
                .saturating_mul(10)
                .saturating_add(u64::from(digit - b'0'));
        }
        Some(parsed)
    };
    match (start_text.is_empty(), end_text.is_empty()) {
        (true, true) => None,
        (true, false) => {
            // Suffix range: the last N bytes.
            let suffix = digits(end_text)?;
            if suffix == 0 || size == 0 {
                Some(Err(()))
            } else {
                Some(Ok((size.saturating_sub(suffix), size - 1)))
            }
        }
        (false, true) => {
            let start = digits(start_text)?;
            if start >= size {
                Some(Err(()))
            } else {
                Some(Ok((start, size - 1)))
            }
        }
        (false, false) => {
            let start = digits(start_text)?;
            let end = digits(end_text)?;
            if start > end || start >= size {
                Some(Err(()))
            } else {
                Some(Ok((start, end.min(size - 1))))
            }
        }
    }
}

/// Serve `url_path` from under `root`. Traversal (`..` segments,
/// encoded or not), backslashes, NUL and symlink escapes are
/// `static.forbidden`; a missing file (or directory without an
/// index) is `static.not_found`. Conditional headers yield 304 and
/// a satisfiable single range yields 206 (GET only); a 304 wins
/// over a range.
pub fn serve_static(
    root: &Path,
    url_path: &str,
    options: &StaticOptions,
) -> Result<StaticResponse> {
    if !(0..=31_536_000).contains(&options.max_age_sec) {
        return Err(invalid(
            "Static maxAgeSec must be an integer between 0 and 31536000.",
        ));
    }
    let method = options.method.to_ascii_uppercase();
    if method != "GET" && method != "HEAD" {
        return Err(invalid("Static method must be GET or HEAD."));
    }
    let canonical_root = match fs::canonicalize(root) {
        Ok(path) if path.is_dir() => path,
        _ => return Err(invalid("Static root must be an existing directory.")),
    };
    let path_only = url_path.split('?').next().unwrap_or(url_path);
    if !path_only.starts_with('/') {
        return Err(invalid("Static path must start with \"/\"."));
    }
    let decoded = percent_decode(path_only)
        .ok_or_else(|| invalid("Static path is not valid percent-encoding."))?;
    if decoded.contains('\0') || decoded.contains('\\') {
        return Err(forbidden(url_path));
    }
    let mut resolved: PathBuf = canonical_root.clone();
    for segment in decoded.split('/') {
        match segment {
            "" | "." => {}
            ".." => return Err(forbidden(url_path)),
            segment => resolved.push(segment),
        }
    }
    // Directories resolve to their index file; everything else must
    // be a regular file. The canonical path must stay under the
    // canonical root (symlink escape is forbidden).
    let candidate = if resolved.is_dir() {
        match &options.index {
            Some(index) => resolved.join(index),
            None => return Err(not_found(url_path)),
        }
    } else {
        resolved
    };
    let canonical = match fs::canonicalize(&candidate) {
        Ok(path) => path,
        Err(_) => return Err(not_found(url_path)),
    };
    if !canonical.starts_with(&canonical_root) {
        return Err(forbidden(url_path));
    }
    let metadata = match fs::metadata(&canonical) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return Err(not_found(url_path)),
    };
    let bytes = fs::read(&canonical).map_err(|_| not_found(url_path))?;
    let size = bytes.len() as u64;
    let etag = etag_for(&bytes);
    let mtime_sec = match metadata.modified() {
        Ok(modified) => match modified.duration_since(UNIX_EPOCH) {
            Ok(duration) => duration.as_secs() as i64,
            Err(error) => -(error.duration().as_secs() as i64),
        },
        Err(_) => 0,
    };
    let last_modified = format_imf_fixdate(mtime_sec);
    let cache_control = format!("public, max-age={}", options.max_age_sec);

    // Conditional requests; If-None-Match takes precedence over
    // If-Modified-Since, and a 304 wins over a range.
    let not_modified = match request_header(&options.headers, "if-none-match") {
        Some(value) => value.split(',').any(|entry| {
            let entry = entry.trim_matches([' ', '\t']);
            entry == "*" || entry == etag || entry == format!("W/{etag}")
        }),
        None => match request_header(&options.headers, "if-modified-since") {
            Some(value) => parse_imf_fixdate(value.trim_matches([' ', '\t']))
                .is_some_and(|since| since >= mtime_sec),
            None => false,
        },
    };
    if not_modified {
        return Ok(StaticResponse {
            status: 304,
            headers: vec![
                ("etag".to_string(), etag),
                ("cache-control".to_string(), cache_control),
                ("last-modified".to_string(), last_modified),
            ],
            body: Vec::new(),
        });
    }

    // Content type follows the requested name (or the index file
    // name for a directory), not a symlink target's name.
    let content_type = content_type_for(
        candidate
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .as_deref()
            .unwrap_or(""),
    );
    let mut headers = vec![
        ("content-type".to_string(), content_type.to_string()),
        ("content-length".to_string(), size.to_string()),
    ];
    let mut status = 200;
    let mut body = bytes;
    if method == "GET" {
        if let Some(range) = request_header(&options.headers, "range") {
            match parse_range(range, size) {
                Some(Ok((start, end))) => {
                    status = 206;
                    body = body[start as usize..=end as usize].to_vec();
                    headers[1].1 = body.len().to_string();
                    headers.push((
                        "content-range".to_string(),
                        format!("bytes {start}-{end}/{size}"),
                    ));
                }
                Some(Err(())) => {
                    return Ok(StaticResponse {
                        status: 416,
                        headers: vec![
                            ("content-range".to_string(), format!("bytes */{size}")),
                            ("content-length".to_string(), "0".to_string()),
                        ],
                        body: Vec::new(),
                    });
                }
                None => {}
            }
        }
    }
    headers.push(("etag".to_string(), etag));
    headers.push(("last-modified".to_string(), last_modified));
    headers.push(("cache-control".to_string(), cache_control));
    headers.push(("accept-ranges".to_string(), "bytes".to_string()));
    if method == "HEAD" {
        body = Vec::new();
    }
    Ok(StaticResponse {
        status,
        headers,
        body,
    })
}
