//! Slice 20: internationalization — locale normalization, fallback
//! chains, `Accept-Language` negotiation, and a message translator
//! with plural variants and `{name}` interpolation. Observable
//! behavior matches the TypeScript edition; zero external dependencies.

use crate::error::{ErrorCode, KianError, Result};

fn invalid(message: String) -> KianError {
    KianError::new(ErrorCode::I18nInvalid, message)
}

/// Canonical locale: surrounding whitespace trimmed, `_` becomes `-`,
/// first subtag lowercase, a later 2-char subtag uppercase (region),
/// a later 4-char subtag titlecase (script), any other later subtag
/// lowercase. Shape: `^[A-Za-z]{2,3}(-[A-Za-z0-9]{2,8})*$`.
pub fn normalize_locale(input: &str) -> Result<String> {
    let replaced = input.trim().replace('_', "-");
    let mut subtags = replaced.split('-');
    let first = subtags.next().unwrap_or("");
    let valid_first =
        (2..=3).contains(&first.len()) && first.bytes().all(|b| b.is_ascii_alphabetic());
    let rest: Vec<&str> = subtags.collect();
    let valid_rest = rest.iter().all(|subtag| {
        (2..=8).contains(&subtag.len()) && subtag.bytes().all(|b| b.is_ascii_alphanumeric())
    });
    if !valid_first || !valid_rest {
        return Err(invalid(format!("Invalid locale: \"{input}\".")).with_detail("locale", input));
    }
    let mut out = first.to_ascii_lowercase();
    for subtag in rest {
        out.push('-');
        match subtag.len() {
            2 => out.push_str(&subtag.to_ascii_uppercase()),
            4 => {
                let lower = subtag.to_ascii_lowercase();
                let mut chars = lower.chars();
                if let Some(head) = chars.next() {
                    out.extend(head.to_uppercase());
                    out.push_str(chars.as_str());
                }
            }
            _ => out.push_str(&subtag.to_ascii_lowercase()),
        }
    }
    Ok(out)
}

/// The normalized locale with subtags stripped one at a time:
/// `zh-Hans-CN` -> `[zh-Hans-CN, zh-Hans, zh]`.
pub fn locale_fallback_chain(locale: &str) -> Result<Vec<String>> {
    let normalized = normalize_locale(locale)?;
    let mut chain = Vec::new();
    let mut current = normalized.as_str();
    loop {
        chain.push(current.to_string());
        match current.rfind('-') {
            Some(index) => current = &current[..index],
            None => break,
        }
    }
    Ok(chain)
}

/// Parse a quality value: a decimal in 0..=1 (`0`, `0.8`, `1`, `1.0`).
fn parse_quality(text: &str) -> Option<f64> {
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (text, None),
    };
    if whole != "0" && whole != "1" {
        return None;
    }
    if let Some(fraction) = fraction {
        if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // Above 1 only trailing zeros are in range (`1.0`, `1.00`).
        if whole == "1" && fraction.bytes().any(|b| b != b'0') {
            return None;
        }
    }
    text.parse::<f64>().ok()
}

/// Negotiate an `Accept-Language`-style header against the available
/// locales. Entries are tried in descending quality order (ties keep
/// header order); `*` and no match yield the default. An entry first
/// tries its fallback chain for an exact match, then the first
/// available locale sharing its first subtag.
pub fn negotiate_locale(
    header: Option<&str>,
    available: &[&str],
    default_locale: &str,
) -> Result<String> {
    if available.is_empty() {
        return Err(invalid("Available locales must not be empty.".to_string()));
    }
    let mut normalized_available = Vec::with_capacity(available.len());
    for entry in available {
        normalized_available.push(normalize_locale(entry)?);
    }
    let default = normalize_locale(default_locale)?;
    let header = match header {
        Some(header) if !header.trim().is_empty() => header,
        _ => return Ok(default),
    };

    // (quality, header index, tag); `*` keeps its literal tag.
    let mut entries: Vec<(f64, usize, String)> = Vec::new();
    for (index, raw_entry) in header.split(',').enumerate() {
        let mut parts = raw_entry.split(';');
        let tag = parts.next().unwrap_or("").trim();
        let mut quality = 1.0_f64;
        let mut usable = true;
        for parameter in parts {
            // Other parameters are ignored; a repeated `q` takes the
            // last value, an invalid one discards the entry.
            let Some((name, value)) = parameter.split_once('=') else {
                continue;
            };
            if name.trim().eq_ignore_ascii_case("q") {
                match parse_quality(value.trim()) {
                    Some(parsed) => quality = parsed,
                    None => {
                        usable = false;
                        break;
                    }
                }
            }
        }
        if !usable || quality == 0.0 {
            continue;
        }
        if tag == "*" {
            entries.push((quality, index, tag.to_string()));
        } else if let Ok(normalized) = normalize_locale(tag) {
            entries.push((quality, index, normalized));
        }
        // Entries with an invalid tag are ignored.
    }
    entries.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

    for (_, _, tag) in &entries {
        if tag == "*" {
            return Ok(default);
        }
        for candidate in locale_fallback_chain(tag)? {
            if normalized_available.contains(&candidate) {
                return Ok(candidate);
            }
        }
        let first_subtag = tag.split('-').next().unwrap_or(tag);
        for candidate in &normalized_available {
            if candidate.split('-').next() == Some(first_subtag) {
                return Ok(candidate.clone());
            }
        }
    }
    Ok(default)
}

/// What `Translator::t` does when a key is missing everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MissingPolicy {
    /// Return the key unchanged (no interpolation).
    #[default]
    Key,
    /// Fail with `i18n.missing`.
    Throw,
}

/// Message catalogs per locale with fallback to the default locale,
/// `.one`/`.other` plural variants driven by a numeric `count`
/// parameter, and `{name}` interpolation (`{{`/`}}` escape braces).
#[derive(Debug, Clone)]
pub struct Translator {
    default_locale: String,
    // (normalized locale, messages in insertion order)
    catalogs: Vec<(String, Vec<(String, String)>)>,
    missing: MissingPolicy,
}

impl Translator {
    pub fn new(
        default_locale: &str,
        catalogs: Vec<(String, Vec<(String, String)>)>,
        missing: MissingPolicy,
    ) -> Result<Self> {
        let default_locale = normalize_locale(default_locale)?;
        let mut normalized_catalogs: Vec<(String, Vec<(String, String)>)> = Vec::new();
        for (locale, messages) in catalogs {
            let locale = normalize_locale(&locale)?;
            if normalized_catalogs
                .iter()
                .any(|(known, _)| *known == locale)
            {
                return Err(invalid(format!("Duplicate locale catalog: \"{locale}\"."))
                    .with_detail("locale", locale));
            }
            let mut deduped: Vec<(String, String)> = Vec::new();
            for (key, message) in messages {
                if key.is_empty() {
                    return Err(invalid("Message key must not be empty.".to_string()));
                }
                // Duplicate keys: last wins, first position kept.
                match deduped.iter_mut().find(|(known, _)| *known == key) {
                    Some(slot) => slot.1 = message,
                    None => deduped.push((key, message)),
                }
            }
            normalized_catalogs.push((locale, deduped));
        }
        Ok(Self {
            default_locale,
            catalogs: normalized_catalogs,
            missing,
        })
    }

    pub fn default_locale(&self) -> &str {
        &self.default_locale
    }

    /// Sorted catalog locales.
    pub fn locales(&self) -> Vec<String> {
        let mut locales: Vec<String> = self
            .catalogs
            .iter()
            .map(|(locale, _)| locale.clone())
            .collect();
        locales.sort();
        locales
    }

    /// Sorted union of all message keys across catalogs.
    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for (_, messages) in &self.catalogs {
            for (key, _) in messages {
                if !keys.contains(key) {
                    keys.push(key.clone());
                }
            }
        }
        keys.sort();
        keys
    }

    /// Lookup locales: the requested locale's fallback chain followed
    /// by the default locale's, deduplicated.
    fn lookup_locales(&self, locale: Option<&str>) -> Result<(String, Vec<String>)> {
        let requested = match locale {
            Some(locale) => normalize_locale(locale)?,
            None => self.default_locale.clone(),
        };
        let mut chain = locale_fallback_chain(&requested)?;
        for candidate in locale_fallback_chain(&self.default_locale)? {
            if !chain.contains(&candidate) {
                chain.push(candidate);
            }
        }
        Ok((requested, chain))
    }

    fn message(&self, locale: &str, key: &str) -> Option<&str> {
        let (_, messages) = self.catalogs.iter().find(|(known, _)| known == locale)?;
        messages
            .iter()
            .find(|(known, _)| known == key)
            .map(|(_, message)| message.as_str())
    }

    /// Whether the plain key resolves through the same lookup `t`
    /// uses (no plural variants).
    pub fn has(&self, key: &str, locale: Option<&str>) -> Result<bool> {
        let (_, chain) = self.lookup_locales(locale)?;
        Ok(chain
            .iter()
            .any(|candidate| self.message(candidate, key).is_some()))
    }

    pub fn t(&self, key: &str, params: &[(&str, &str)], locale: Option<&str>) -> Result<String> {
        let (requested, chain) = self.lookup_locales(locale)?;
        let count = lookup_param(params, "count").and_then(parse_count);
        for candidate in &chain {
            if let Some(count) = count {
                let variant = if count == 1.0 {
                    format!("{key}.one")
                } else {
                    format!("{key}.other")
                };
                if let Some(message) = self.message(candidate, &variant) {
                    return Ok(interpolate(message, params));
                }
            }
            if let Some(message) = self.message(candidate, key) {
                return Ok(interpolate(message, params));
            }
        }
        match self.missing {
            MissingPolicy::Key => Ok(key.to_string()),
            MissingPolicy::Throw => Err(KianError::new(
                ErrorCode::I18nMissing,
                format!("Missing translation: \"{key}\" for locale \"{requested}\"."),
            )
            .with_detail("key", key)
            .with_detail("locale", requested)),
        }
    }
}

/// A `count` parameter as a finite number, with the TypeScript
/// edition's `Number(value)` reading: surrounding whitespace is
/// trimmed, `0x`/`0o`/`0b` integers parse, blank is not a number.
fn parse_count(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = trimmed.strip_prefix(prefix) {
            return i64::from_str_radix(digits, radix)
                .ok()
                .map(|n| n as f64)
                .filter(|n| n.is_finite());
        }
    }
    trimmed.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// Duplicate parameter names: last wins.
fn lookup_param<'a>(params: &[(&str, &'a str)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .rev()
        .find(|(known, _)| *known == name)
        .map(|(_, value)| *value)
}

/// `{name}` (name = `[A-Za-z0-9_]+`) is replaced by the parameter
/// value; `{{` and `}}` escape to single braces; a placeholder with
/// no matching parameter and any lone brace stay literal.
fn interpolate(message: &str, params: &[(&str, &str)]) -> String {
    let bytes = message.as_bytes();
    let mut out = String::with_capacity(message.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' if bytes.get(i + 1) == Some(&b'{') => {
                out.push('{');
                i += 2;
            }
            b'}' if bytes.get(i + 1) == Some(&b'}') => {
                out.push('}');
                i += 2;
            }
            b'{' => {
                let start = i + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
                {
                    end += 1;
                }
                if end > start && bytes.get(end) == Some(&b'}') {
                    let name = &message[start..end];
                    match lookup_param(params, name) {
                        Some(value) => out.push_str(value),
                        None => out.push_str(&message[i..=end]),
                    }
                    i = end + 1;
                } else {
                    out.push('{');
                    i += 1;
                }
            }
            _ => {
                let rest = &message[i..];
                let ch = rest.chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}
