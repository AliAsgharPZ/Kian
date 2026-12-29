//! Slice 11: authentication core. Password hashing
//! (PBKDF2-HMAC-SHA256), HMAC-SHA256 signed tokens, an in-memory
//! session store, Bearer middleware and a role guard. Observable
//! behavior is identical in the TypeScript edition; no code is
//! shared. Zero external crates: SHA-256, HMAC, PBKDF2, base64url
//! and the strict token-payload JSON parser are hand-written here,
//! and randomness comes from `/dev/urandom` (fail closed).

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{ErrorCode, KianError, Result};
use crate::problem::json_escape;
use crate::router::{Middleware, Request};

/// Default PBKDF2 iteration count when none is supplied.
pub const DEFAULT_PASSWORD_ITERATIONS: u32 = 600_000;
/// Default token lifetime in seconds when none is supplied.
pub const DEFAULT_TOKEN_EXPIRES_IN_SEC: i64 = 3_600;
/// Default session idle (sliding) TTL in seconds.
pub const DEFAULT_SESSION_TTL_SEC: i64 = 86_400;
/// Default session absolute TTL in seconds.
pub const DEFAULT_SESSION_ABSOLUTE_TTL_SEC: i64 = 604_800;

const MAX_ITERATIONS: u32 = 2_000_000;
const MAX_SECRET_BYTES: usize = 1_024;
const MIN_SECRET_BYTES: usize = 32;
const MAX_TOKEN_CHARS: usize = 8_192;
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991; // 2^53 - 1
const TOKEN_HEADER_JSON: &str = "{\"alg\":\"HS256\",\"typ\":\"KIAN\"}";
const RESERVED_CLAIMS: [&str; 7] = ["sub", "roles", "iss", "aud", "iat", "nbf", "exp"];

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::AuthInvalid,
        format!("Invalid auth: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
}

fn unauthenticated(message: &str) -> KianError {
    KianError::new(ErrorCode::AuthUnauthenticated, message)
}

fn authentication_required() -> KianError {
    unauthenticated("Authentication required.").with_detail("scheme", "Bearer")
}

fn invalid_token() -> KianError {
    unauthenticated("Invalid token.")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn system_now_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Random bytes from `/dev/urandom`; any failure is fail-closed
/// `auth.invalid` with key `entropy`, never a weaker fallback.
fn random_bytes(count: usize) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; count];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut buf));
    match read {
        Ok(()) => Ok(buf),
        Err(_) => Err(invalid("entropy", "available")),
    }
}

// ---------------------------------------------------------------------
// Shared validation
// ---------------------------------------------------------------------

fn is_control(c: char) -> bool {
    (c as u32) <= 0x1f || c as u32 == 0x7f
}

/// Subject / issuer / audience shape: non-empty, at most 256 chars,
/// no control characters.
fn is_valid_subject_like(value: &str) -> bool {
    !value.is_empty() && value.chars().count() <= 256 && !value.chars().any(is_control)
}

fn validate_subject_like(value: &str, key: &str) -> Result<()> {
    if is_valid_subject_like(value) {
        Ok(())
    } else {
        Err(invalid(
            key,
            "a non-empty string of at most 256 characters without control characters",
        ))
    }
}

/// Role grammar `^[a-z][a-z0-9_-]{0,63}$`.
fn is_valid_role(role: &str) -> bool {
    let bytes = role.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

fn roles_are_valid<S: AsRef<str>>(roles: &[S]) -> bool {
    roles.iter().all(|role| is_valid_role(role.as_ref()))
        && roles
            .iter()
            .enumerate()
            .all(|(i, role)| !roles[..i].iter().any(|prev| prev.as_ref() == role.as_ref()))
}

fn validate_roles<S: AsRef<str>>(roles: &[S]) -> Result<()> {
    if roles_are_valid(roles) {
        Ok(())
    } else {
        Err(invalid(
            "roles",
            "unique roles matching ^[a-z][a-z0-9_-]{0,63}$",
        ))
    }
}

fn validate_secret(secret: &[u8]) -> Result<()> {
    if (MIN_SECRET_BYTES..=MAX_SECRET_BYTES).contains(&secret.len()) {
        Ok(())
    } else {
        Err(invalid("secret", "32 to 1024 bytes"))
    }
}

fn validate_iterations(iterations: Option<u32>) -> Result<u32> {
    let iterations = iterations.unwrap_or(DEFAULT_PASSWORD_ITERATIONS);
    if (1..=MAX_ITERATIONS).contains(&iterations) {
        Ok(iterations)
    } else {
        Err(invalid("iterations", "an integer between 1 and 2000000"))
    }
}

fn validate_now_sec(now_sec: Option<i64>) -> Result<i64> {
    match now_sec {
        Some(now) if now < 0 => Err(invalid("nowSec", "a non-negative integer")),
        Some(now) => Ok(now),
        None => Ok(system_now_sec()),
    }
}

fn validate_clock_skew(clock_skew_sec: Option<i64>) -> Result<i64> {
    let skew = clock_skew_sec.unwrap_or(0);
    if (0..=3_600).contains(&skew) {
        Ok(skew)
    } else {
        Err(invalid("clockSkewSec", "an integer between 0 and 3600"))
    }
}

/// Claim key grammar `^[a-z][a-z0-9_]{0,63}$`, reserved keys excluded.
fn is_valid_claim_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
        && !RESERVED_CLAIMS.contains(&key)
}

fn is_valid_claim_value(value: &str) -> bool {
    value.chars().count() <= 1_024 && !value.chars().any(is_control)
}

// ---------------------------------------------------------------------
// SHA-256 / HMAC / PBKDF2 / base64url (hand-written, zero crates)
// ---------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let (blocks, _) = padded.as_chunks::<64>();
    for block in blocks {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h) = (
            state[0], state[1], state[2], state[3], state[4], state[5], state[6], state[7],
        );
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
    let mut out = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        key_block[..32].copy_from_slice(&sha256(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + message.len());
    inner.extend(key_block.iter().map(|b| b ^ 0x36));
    inner.extend_from_slice(message);
    let inner_hash = sha256(&inner);
    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend(key_block.iter().map(|b| b ^ 0x5c));
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

/// PBKDF2-HMAC-SHA256 with a 32-byte derived key (one block).
fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut first = Vec::with_capacity(salt.len() + 4);
    first.extend_from_slice(salt);
    first.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha256(password, &first);
    let mut derived = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for (byte, next) in derived.iter_mut().zip(u.iter()) {
            *byte ^= next;
        }
    }
    derived
}

/// Constant-time equality for equal-length inputs; the length itself
/// is not secret.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

const BASE64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(BASE64URL_ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(BASE64URL_ALPHABET[(triple >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(BASE64URL_ALPHABET[(triple >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(BASE64URL_ALPHABET[triple as usize & 63] as char);
        }
    }
    out
}

fn base64url_value(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some((byte - b'A') as u32),
        b'a'..=b'z' => Some((byte - b'a' + 26) as u32),
        b'0'..=b'9' => Some((byte - b'0' + 52) as u32),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

/// Canonical base64url without padding only: re-encoding the decoded
/// bytes must reproduce the segment exactly (rejects padding and
/// non-zero trailing bits).
fn base64url_decode(segment: &str) -> Option<Vec<u8>> {
    let bytes = segment.as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut values = [0u32; 4];
        for (i, byte) in chunk.iter().enumerate() {
            values[i] = base64url_value(*byte)?;
        }
        let triple = (values[0] << 18) | (values[1] << 12) | (values[2] << 6) | values[3];
        out.push((triple >> 16) as u8);
        if chunk.len() > 2 {
            out.push((triple >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(triple as u8);
        }
    }
    if base64url_encode(&out) != segment {
        return None;
    }
    Some(out)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

// ---------------------------------------------------------------------
// 1. Password hashing
// ---------------------------------------------------------------------

fn password_is_valid(password: &str) -> bool {
    !password.is_empty() && password.len() <= 1_024
}

/// Hash a password with PBKDF2-HMAC-SHA256. `iterations` defaults to
/// 600,000 (valid 1..=2,000,000); `salt` defaults to 16 random bytes
/// (a supplied salt must be 8..=64 bytes). Encoded form:
/// `kian-pbkdf2-sha256$v1$<iterations>$<salt>$<hash>` with canonical
/// base64url (no padding) salt and 32-byte hash.
pub fn hash_password(
    password: &str,
    iterations: Option<u32>,
    salt: Option<&[u8]>,
) -> Result<String> {
    if !password_is_valid(password) {
        return Err(invalid(
            "password",
            "a non-empty string of at most 1024 UTF-8 bytes",
        ));
    }
    let iterations = validate_iterations(iterations)?;
    let salt: Vec<u8> = match salt {
        Some(salt) => {
            if !(8..=64).contains(&salt.len()) {
                return Err(invalid("salt", "8 to 64 bytes"));
            }
            salt.to_vec()
        }
        None => random_bytes(16)?,
    };
    let derived = pbkdf2_sha256(password.as_bytes(), &salt, iterations);
    Ok(format!(
        "kian-pbkdf2-sha256$v1${iterations}${}${}",
        base64url_encode(&salt),
        base64url_encode(&derived)
    ))
}

struct ParsedPasswordHash {
    iterations: u32,
    salt: Vec<u8>,
    hash: Vec<u8>,
}

/// Strict parse of the encoded form; any defect is `None`.
fn parse_password_hash(encoded: &str) -> Option<ParsedPasswordHash> {
    let segments: Vec<&str> = encoded.split('$').collect();
    if segments.len() != 5 || segments[0] != "kian-pbkdf2-sha256" || segments[1] != "v1" {
        return None;
    }
    let digits = segments[2];
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    let mut iterations: u64 = 0;
    for byte in digits.bytes() {
        iterations = iterations * 10 + u64::from(byte - b'0');
        if iterations > u64::from(MAX_ITERATIONS) {
            return None;
        }
    }
    if iterations == 0 {
        return None;
    }
    let salt = base64url_decode(segments[3])?;
    if !(8..=64).contains(&salt.len()) {
        return None;
    }
    let hash = base64url_decode(segments[4])?;
    if hash.len() != 32 {
        return None;
    }
    Some(ParsedPasswordHash {
        iterations: iterations as u32,
        salt,
        hash,
    })
}

/// Verify a password against an encoded hash in constant time. Any
/// malformed encoded value (or empty/overlong password) is `false`,
/// never an error.
pub fn verify_password(password: &str, encoded: &str) -> bool {
    if !password_is_valid(password) {
        return false;
    }
    let Some(parsed) = parse_password_hash(encoded) else {
        return false;
    };
    let derived = pbkdf2_sha256(password.as_bytes(), &parsed.salt, parsed.iterations);
    constant_time_eq(&derived, &parsed.hash)
}

/// True when the encoded hash is malformed or its iteration count is
/// below the target (`iterations` defaults to 600,000; an invalid
/// target is `auth.invalid` with key `iterations`).
pub fn password_needs_rehash(encoded: &str, iterations: Option<u32>) -> Result<bool> {
    let target = validate_iterations(iterations)?;
    match parse_password_hash(encoded) {
        Some(parsed) => Ok(parsed.iterations < target),
        None => Ok(true),
    }
}

// ---------------------------------------------------------------------
// 2. Signed tokens
// ---------------------------------------------------------------------

/// Inputs for [`sign_token`]. Defaults: no roles, no custom claims,
/// no issuer/audience/not-before, `expires_in_sec` 3600, `now_sec`
/// the system time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignTokenOptions {
    pub subject: String,
    pub roles: Vec<String>,
    pub claims: Vec<(String, String)>,
    pub issuer: Option<String>,
    pub audience: Option<String>,
    pub expires_in_sec: Option<i64>,
    pub not_before_sec: Option<i64>,
    pub now_sec: Option<i64>,
}

impl SignTokenOptions {
    pub fn new(subject: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
            ..Self::default()
        }
    }

    pub fn with_roles(mut self, roles: Vec<String>) -> Self {
        self.roles = roles;
        self
    }

    pub fn with_claims(mut self, claims: Vec<(String, String)>) -> Self {
        self.claims = claims;
        self
    }

    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.issuer = Some(issuer.into());
        self
    }

    pub fn with_audience(mut self, audience: impl Into<String>) -> Self {
        self.audience = Some(audience.into());
        self
    }

    pub fn with_expires_in_sec(mut self, expires_in_sec: i64) -> Self {
        self.expires_in_sec = Some(expires_in_sec);
        self
    }

    pub fn with_not_before_sec(mut self, not_before_sec: i64) -> Self {
        self.not_before_sec = Some(not_before_sec);
        self
    }

    pub fn with_now_sec(mut self, now_sec: i64) -> Self {
        self.now_sec = Some(now_sec);
        self
    }
}

/// Inputs for [`verify_token`]. Defaults: `now_sec` the system time,
/// no expected issuer/audience, `clock_skew_sec` 0.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifyTokenOptions {
    pub now_sec: Option<i64>,
    pub issuer: Option<String>,
    pub audience: Option<String>,
    pub clock_skew_sec: Option<i64>,
}

impl VerifyTokenOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_now_sec(mut self, now_sec: i64) -> Self {
        self.now_sec = Some(now_sec);
        self
    }

    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.issuer = Some(issuer.into());
        self
    }

    pub fn with_audience(mut self, audience: impl Into<String>) -> Self {
        self.audience = Some(audience.into());
        self
    }

    pub fn with_clock_skew_sec(mut self, clock_skew_sec: i64) -> Self {
        self.clock_skew_sec = Some(clock_skew_sec);
        self
    }
}

/// The verified contents of a token. `claims` are the custom claims,
/// sorted by key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenClaims {
    pub subject: String,
    pub roles: Vec<String>,
    pub issuer: Option<String>,
    pub audience: Option<String>,
    pub issued_at: i64,
    pub not_before: Option<i64>,
    pub expires_at: i64,
    pub claims: Vec<(String, String)>,
}

/// Sign a compact HMAC-SHA256 token:
/// `<header>.<payload>.<signature>`, base64url without padding.
/// Payload field order is normative: `sub`, `roles`, `iss`?, `aud`?,
/// `iat`, `nbf`?, `exp`, then custom claims sorted by key.
pub fn sign_token(secret: &[u8], options: SignTokenOptions) -> Result<String> {
    validate_secret(secret)?;
    validate_subject_like(&options.subject, "subject")?;
    validate_roles(&options.roles)?;
    let mut claims = options.claims.clone();
    claims.sort_by(|a, b| a.0.cmp(&b.0));
    let claims_valid = claims
        .iter()
        .all(|(key, value)| is_valid_claim_key(key) && is_valid_claim_value(value))
        && claims.windows(2).all(|pair| pair[0].0 != pair[1].0);
    if !claims_valid {
        return Err(invalid(
            "claims",
            "string claims with keys matching ^[a-z][a-z0-9_]{0,63}$, no reserved or duplicate keys, and values of at most 1024 characters without control characters",
        ));
    }
    if let Some(issuer) = &options.issuer {
        validate_subject_like(issuer, "issuer")?;
    }
    if let Some(audience) = &options.audience {
        validate_subject_like(audience, "audience")?;
    }
    let expires_in_sec = options
        .expires_in_sec
        .unwrap_or(DEFAULT_TOKEN_EXPIRES_IN_SEC);
    if !(1..=31_536_000).contains(&expires_in_sec) {
        return Err(invalid("expiresInSec", "an integer between 1 and 31536000"));
    }
    let now_sec = validate_now_sec(options.now_sec)?;
    if let Some(not_before) = options.not_before_sec {
        if !(0..=MAX_SAFE_INTEGER).contains(&not_before) {
            return Err(invalid("notBeforeSec", "a non-negative integer"));
        }
    }
    let expires_at = now_sec as i128 + expires_in_sec as i128;
    if now_sec > MAX_SAFE_INTEGER || expires_at > MAX_SAFE_INTEGER as i128 {
        return Err(invalid("nowSec", "a non-negative integer"));
    }

    let mut payload = String::new();
    payload.push_str("{\"sub\":\"");
    payload.push_str(&json_escape(&options.subject));
    payload.push_str("\",\"roles\":[");
    for (i, role) in options.roles.iter().enumerate() {
        if i > 0 {
            payload.push(',');
        }
        payload.push('"');
        payload.push_str(&json_escape(role));
        payload.push('"');
    }
    payload.push(']');
    if let Some(issuer) = &options.issuer {
        payload.push_str(",\"iss\":\"");
        payload.push_str(&json_escape(issuer));
        payload.push('"');
    }
    if let Some(audience) = &options.audience {
        payload.push_str(",\"aud\":\"");
        payload.push_str(&json_escape(audience));
        payload.push('"');
    }
    payload.push_str(&format!(",\"iat\":{now_sec}"));
    if let Some(not_before) = options.not_before_sec {
        payload.push_str(&format!(",\"nbf\":{not_before}"));
    }
    payload.push_str(&format!(",\"exp\":{expires_at}"));
    for (key, value) in &claims {
        payload.push_str(",\"");
        payload.push_str(&json_escape(key));
        payload.push_str("\":\"");
        payload.push_str(&json_escape(value));
        payload.push('"');
    }
    payload.push('}');

    let signing_input = format!(
        "{}.{}",
        base64url_encode(TOKEN_HEADER_JSON.as_bytes()),
        base64url_encode(payload.as_bytes())
    );
    let signature = hmac_sha256(secret, signing_input.as_bytes());
    let token = format!("{signing_input}.{}", base64url_encode(&signature));
    if token.len() > MAX_TOKEN_CHARS {
        return Err(invalid("token", "at most 8192 characters"));
    }
    Ok(token)
}

/// Strict JSON object parser for token payloads: duplicate keys are
/// rejected, strings follow JSON escape rules (lone surrogates
/// rejected), and only the value shapes a token payload may carry
/// (string, array of strings, number) are accepted at all.
struct PayloadParser<'a> {
    text: &'a str,
    pos: usize,
}

enum PayloadValue {
    Str(String),
    StrArray(Vec<String>),
    Number(String),
}

impl<'a> PayloadParser<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, pos: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Option<()> {
        self.skip_ws();
        if self.peek() == Some(byte) {
            self.pos += 1;
            Some(())
        } else {
            None
        }
    }

    fn parse_hex4(&mut self) -> Option<u32> {
        let digits = self.text.get(self.pos..self.pos + 4)?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        self.pos += 4;
        u32::from_str_radix(digits, 16).ok()
    }

    fn parse_string(&mut self) -> Option<String> {
        self.skip_ws();
        if self.peek() != Some(b'"') {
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
                    let escape = self.peek()?;
                    self.pos += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let first = self.parse_hex4()?;
                            if (0xd800..0xdc00).contains(&first) {
                                // High surrogate: a low surrogate must follow.
                                if self.text.get(self.pos..self.pos + 2) != Some("\\u") {
                                    return None;
                                }
                                self.pos += 2;
                                let second = self.parse_hex4()?;
                                if !(0xdc00..0xe000).contains(&second) {
                                    return None;
                                }
                                let code = 0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                                out.push(char::from_u32(code)?);
                            } else if (0xdc00..0xe000).contains(&first) {
                                return None;
                            } else {
                                out.push(char::from_u32(first)?);
                            }
                        }
                        _ => return None,
                    }
                }
                0x00..=0x1f => return None,
                _ => {
                    let rest = self.text.get(self.pos..)?;
                    let c = rest.chars().next()?;
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }

    fn parse_number(&mut self) -> Option<String> {
        self.skip_ws();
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
        Some(self.text[start..self.pos].to_string())
    }

    fn parse_value(&mut self) -> Option<PayloadValue> {
        self.skip_ws();
        match self.peek()? {
            b'"' => self.parse_string().map(PayloadValue::Str),
            b'[' => {
                self.pos += 1;
                let mut items = Vec::new();
                if self.expect(b']').is_some() {
                    return Some(PayloadValue::StrArray(items));
                }
                loop {
                    items.push(self.parse_string()?);
                    if self.expect(b',').is_some() {
                        continue;
                    }
                    self.expect(b']')?;
                    return Some(PayloadValue::StrArray(items));
                }
            }
            b'-' | b'0'..=b'9' => self.parse_number().map(PayloadValue::Number),
            _ => None,
        }
    }

    fn parse_object(&mut self) -> Option<Vec<(String, PayloadValue)>> {
        self.expect(b'{')?;
        let mut entries: Vec<(String, PayloadValue)> = Vec::new();
        if self.expect(b'}').is_some() {
            self.finish()?;
            return Some(entries);
        }
        loop {
            let key = self.parse_string()?;
            if entries.iter().any(|(existing, _)| *existing == key) {
                return None;
            }
            self.expect(b':')?;
            let value = self.parse_value()?;
            entries.push((key, value));
            if self.expect(b',').is_some() {
                continue;
            }
            self.expect(b'}')?;
            self.finish()?;
            return Some(entries);
        }
    }

    fn finish(&mut self) -> Option<()> {
        self.skip_ws();
        if self.pos == self.text.len() {
            Some(())
        } else {
            None
        }
    }
}

/// A payload time field: plain decimal digits only (`0` or
/// `[1-9][0-9]*`, no sign/fraction/exponent), at most 2^53 - 1 —
/// identical to the TypeScript edition, so `1e3` and `1000.0` are
/// invalid tokens, not the integer 1000.
fn payload_time(value: &PayloadValue) -> Option<i64> {
    let PayloadValue::Number(raw) = value else {
        return None;
    };
    let bytes = raw.as_bytes();
    let plain = !bytes.is_empty()
        && bytes.iter().all(|b| b.is_ascii_digit())
        && (bytes.len() == 1 || bytes[0] != b'0');
    if !plain || raw.len() > 16 {
        return None;
    }
    let parsed: i64 = raw.parse().ok()?;
    if parsed <= MAX_SAFE_INTEGER {
        Some(parsed)
    } else {
        None
    }
}

fn claims_from_payload(payload: &str) -> Option<TokenClaims> {
    let entries = PayloadParser::new(payload).parse_object()?;
    let mut subject: Option<String> = None;
    let mut roles: Option<Vec<String>> = None;
    let mut issuer: Option<String> = None;
    let mut audience: Option<String> = None;
    let mut issued_at: Option<i64> = None;
    let mut not_before: Option<i64> = None;
    let mut expires_at: Option<i64> = None;
    let mut claims: Vec<(String, String)> = Vec::new();

    for (key, value) in entries {
        match (key.as_str(), value) {
            ("sub", PayloadValue::Str(value)) => {
                if !is_valid_subject_like(&value) {
                    return None;
                }
                subject = Some(value);
            }
            ("roles", PayloadValue::StrArray(values)) => {
                if !roles_are_valid(&values) {
                    return None;
                }
                roles = Some(values);
            }
            ("iss", PayloadValue::Str(value)) => {
                if !is_valid_subject_like(&value) {
                    return None;
                }
                issuer = Some(value);
            }
            ("aud", PayloadValue::Str(value)) => {
                if !is_valid_subject_like(&value) {
                    return None;
                }
                audience = Some(value);
            }
            ("iat", value) => issued_at = Some(payload_time(&value)?),
            ("nbf", value) => not_before = Some(payload_time(&value)?),
            ("exp", value) => expires_at = Some(payload_time(&value)?),
            (_, PayloadValue::Str(value)) => {
                if !is_valid_claim_key(&key) || !is_valid_claim_value(&value) {
                    return None;
                }
                claims.push((key, value));
            }
            _ => return None,
        }
    }

    let issued_at = issued_at?;
    let expires_at = expires_at?;
    if expires_at <= issued_at {
        return None;
    }
    claims.sort_by(|a, b| a.0.cmp(&b.0));
    Some(TokenClaims {
        subject: subject?,
        roles: roles?,
        issuer,
        audience,
        issued_at,
        not_before,
        expires_at,
        claims,
    })
}

/// Verify a signed token. The secret is validated first
/// (`auth.invalid`); then structure/header/signature/payload-shape
/// defects are `auth.unauthenticated` "Invalid token.", followed in
/// order by expiry (`auth.expired`), not-before, issued-in-the-future
/// and expected issuer/audience checks.
pub fn verify_token(
    token: &str,
    secret: &[u8],
    options: VerifyTokenOptions,
) -> Result<TokenClaims> {
    validate_secret(secret)?;
    let now_sec = validate_now_sec(options.now_sec)?;
    if let Some(issuer) = &options.issuer {
        validate_subject_like(issuer, "issuer")?;
    }
    if let Some(audience) = &options.audience {
        validate_subject_like(audience, "audience")?;
    }
    let clock_skew_sec = validate_clock_skew(options.clock_skew_sec)?;

    if token.chars().count() > MAX_TOKEN_CHARS {
        return Err(invalid_token());
    }
    let segments: Vec<&str> = token.split('.').collect();
    if segments.len() != 3 || segments.iter().any(|segment| segment.is_empty()) {
        return Err(invalid_token());
    }
    let header = base64url_decode(segments[0]).ok_or_else(invalid_token)?;
    if header != TOKEN_HEADER_JSON.as_bytes() {
        return Err(invalid_token());
    }
    let payload_bytes = base64url_decode(segments[1]).ok_or_else(invalid_token)?;
    let signature = base64url_decode(segments[2]).ok_or_else(invalid_token)?;
    if signature.len() != 32 {
        return Err(invalid_token());
    }
    let signing_input = format!("{}.{}", segments[0], segments[1]);
    let expected = hmac_sha256(secret, signing_input.as_bytes());
    if !constant_time_eq(&signature, &expected) {
        return Err(invalid_token());
    }
    let payload = String::from_utf8(payload_bytes).map_err(|_| invalid_token())?;
    let claims = claims_from_payload(&payload).ok_or_else(invalid_token)?;

    let now = now_sec as i128;
    let skew = clock_skew_sec as i128;
    if now >= claims.expires_at as i128 + skew {
        return Err(KianError::new(ErrorCode::AuthExpired, "Token expired."));
    }
    if let Some(not_before) = claims.not_before {
        if now + skew < not_before as i128 {
            return Err(unauthenticated("Token not yet valid."));
        }
    }
    if claims.issued_at as i128 > now + skew {
        return Err(unauthenticated("Token issued in the future."));
    }
    if let Some(issuer) = &options.issuer {
        if claims.issuer.as_deref() != Some(issuer.as_str()) {
            return Err(unauthenticated("Invalid token issuer."));
        }
    }
    if let Some(audience) = &options.audience {
        if claims.audience.as_deref() != Some(audience.as_str()) {
            return Err(unauthenticated("Invalid token audience."));
        }
    }
    Ok(claims)
}

// ---------------------------------------------------------------------
// 3. Sessions
// ---------------------------------------------------------------------

/// Session store configuration. Defaults: `ttl_sec` 86,400 (sliding),
/// `absolute_ttl_sec` 604,800.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionStoreOptions {
    pub ttl_sec: i64,
    pub absolute_ttl_sec: i64,
}

impl Default for SessionStoreOptions {
    fn default() -> Self {
        Self {
            ttl_sec: DEFAULT_SESSION_TTL_SEC,
            absolute_ttl_sec: DEFAULT_SESSION_ABSOLUTE_TTL_SEC,
        }
    }
}

impl SessionStoreOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_ttl_sec(mut self, ttl_sec: i64) -> Self {
        self.ttl_sec = ttl_sec;
        self
    }

    pub fn with_absolute_ttl_sec(mut self, absolute_ttl_sec: i64) -> Self {
        self.absolute_ttl_sec = absolute_ttl_sec;
        self
    }
}

/// A session snapshot. Returned values are copies; mutating them
/// changes nothing in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub subject: String,
    pub roles: Vec<String>,
    pub created_at: i64,
    pub expires_at: i64,
    pub last_seen_at: i64,
}

struct SessionRecord {
    subject: String,
    roles: Vec<String>,
    created_at: i64,
    expires_at: i64,
    last_seen_at: i64,
}

impl SessionRecord {
    fn snapshot(&self, id: &str) -> Session {
        Session {
            id: id.to_string(),
            subject: self.subject.clone(),
            roles: self.roles.clone(),
            created_at: self.created_at,
            expires_at: self.expires_at,
            last_seen_at: self.last_seen_at,
        }
    }
}

/// In-memory session store. Only SHA-256(id) is kept as the store
/// key; the raw id (`ses_` + 64 lowercase hex) is never stored.
/// Interior-mutable: every method takes `&self`. `now_sec` parameters
/// default to the system time when `None`.
pub struct SessionStore {
    ttl_sec: i64,
    absolute_ttl_sec: i64,
    sessions: Mutex<HashMap<[u8; 32], SessionRecord>>,
}

impl std::fmt::Debug for SessionStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionStore")
            .field("ttl_sec", &self.ttl_sec)
            .field("absolute_ttl_sec", &self.absolute_ttl_sec)
            .field("sessions", &lock(&self.sessions).len())
            .finish()
    }
}

impl Default for SessionStore {
    fn default() -> Self {
        Self::new(SessionStoreOptions::default()).expect("default session options are valid")
    }
}

fn is_valid_session_id(id: &str) -> bool {
    let Some(hex) = id.strip_prefix("ses_") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl SessionStore {
    pub fn new(options: SessionStoreOptions) -> Result<Self> {
        if !(1..=31_536_000).contains(&options.ttl_sec) {
            return Err(invalid("ttlSec", "an integer between 1 and 31536000"));
        }
        if !(1..=31_536_000).contains(&options.absolute_ttl_sec) {
            return Err(invalid(
                "absoluteTtlSec",
                "an integer between 1 and 31536000",
            ));
        }
        if options.absolute_ttl_sec < options.ttl_sec {
            return Err(invalid("absoluteTtlSec", "at least ttlSec"));
        }
        Ok(Self {
            ttl_sec: options.ttl_sec,
            absolute_ttl_sec: options.absolute_ttl_sec,
            sessions: Mutex::new(HashMap::new()),
        })
    }

    fn is_expired(&self, record: &SessionRecord, now_sec: i64) -> bool {
        let now = now_sec as i128;
        now >= record.expires_at as i128
            || now >= record.created_at as i128 + self.absolute_ttl_sec as i128
    }

    fn clamp_time(value: i128) -> i64 {
        value.clamp(i64::MIN as i128, i64::MAX as i128) as i64
    }

    /// Create a session for `subject` with `roles`; the snapshot's
    /// `expires_at` is `created_at + ttl_sec` and `last_seen_at`
    /// equals `created_at`.
    pub fn create(&self, subject: &str, roles: &[&str], now_sec: Option<i64>) -> Result<Session> {
        validate_subject_like(subject, "subject")?;
        validate_roles(roles)?;
        let created_at = now_sec.unwrap_or_else(system_now_sec);
        let expires_at = Self::clamp_time(created_at as i128 + self.ttl_sec as i128);
        let record = SessionRecord {
            subject: subject.to_string(),
            roles: roles.iter().map(|role| role.to_string()).collect(),
            created_at,
            expires_at,
            last_seen_at: created_at,
        };
        let mut sessions = lock(&self.sessions);
        loop {
            let id = format!("ses_{}", hex_lower(&random_bytes(32)?));
            let key = sha256(id.as_bytes());
            if let std::collections::hash_map::Entry::Vacant(entry) = sessions.entry(key) {
                let snapshot = record.snapshot(&id);
                entry.insert(record);
                return Ok(snapshot);
            }
        }
    }

    /// Look a session up by id. Unknown, malformed or expired ids
    /// read as `None` (an expired entry is removed). With
    /// `touch = true` on a live session, `last_seen_at` becomes now
    /// and `expires_at` slides to
    /// `min(now + ttl_sec, created_at + absolute_ttl_sec)`.
    pub fn get(&self, id: &str, now_sec: Option<i64>, touch: bool) -> Option<Session> {
        if !is_valid_session_id(id) {
            return None;
        }
        let now_sec = now_sec.unwrap_or_else(system_now_sec);
        let key = sha256(id.as_bytes());
        let mut sessions = lock(&self.sessions);
        let expired = sessions
            .get(&key)
            .map(|record| self.is_expired(record, now_sec))?;
        if expired {
            sessions.remove(&key);
            return None;
        }
        let record = sessions.get_mut(&key)?;
        if touch {
            record.last_seen_at = now_sec;
            record.expires_at = Self::clamp_time(
                (now_sec as i128 + self.ttl_sec as i128)
                    .min(record.created_at as i128 + self.absolute_ttl_sec as i128),
            );
        }
        Some(record.snapshot(id))
    }

    /// Remove one session; `true` when a live-or-expired entry
    /// existed. A malformed id is `false`.
    pub fn revoke(&self, id: &str) -> bool {
        if !is_valid_session_id(id) {
            return false;
        }
        lock(&self.sessions)
            .remove(&sha256(id.as_bytes()))
            .is_some()
    }

    /// Remove every session for `subject` (expired entries still
    /// stored count too); returns how many were removed.
    pub fn revoke_all(&self, subject: &str) -> usize {
        let mut sessions = lock(&self.sessions);
        let before = sessions.len();
        sessions.retain(|_, record| record.subject != subject);
        before - sessions.len()
    }

    /// Remove every expired session; returns how many were removed.
    pub fn prune(&self, now_sec: Option<i64>) -> usize {
        let now_sec = now_sec.unwrap_or_else(system_now_sec);
        let mut sessions = lock(&self.sessions);
        let before = sessions.len();
        sessions.retain(|_, record| !self.is_expired(record, now_sec));
        before - sessions.len()
    }

    /// Prune expired sessions, then report how many remain stored.
    pub fn count(&self, now_sec: Option<i64>) -> usize {
        self.prune(now_sec);
        lock(&self.sessions).len()
    }
}

// ---------------------------------------------------------------------
// 4. Bearer middleware + role guard
// ---------------------------------------------------------------------

/// Options for [`auth_middleware`]. Defaults: no expected
/// issuer/audience, `clock_skew_sec` 0, `now_sec` the system time at
/// each request (a supplied `now_sec` pins verification time).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthMiddlewareOptions {
    pub issuer: Option<String>,
    pub audience: Option<String>,
    pub clock_skew_sec: Option<i64>,
    pub now_sec: Option<i64>,
}

impl AuthMiddlewareOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.issuer = Some(issuer.into());
        self
    }

    pub fn with_audience(mut self, audience: impl Into<String>) -> Self {
        self.audience = Some(audience.into());
        self
    }

    pub fn with_clock_skew_sec(mut self, clock_skew_sec: i64) -> Self {
        self.clock_skew_sec = Some(clock_skew_sec);
        self
    }

    pub fn with_now_sec(mut self, now_sec: i64) -> Self {
        self.now_sec = Some(now_sec);
        self
    }
}

/// Bearer-token middleware. The secret and options are validated at
/// construction (`auth.invalid`). Per request, the first
/// `authorization` header must be exactly `Bearer <token>` (scheme
/// case-insensitive, exactly one space, token non-empty without
/// spaces); missing or malformed is `auth.unauthenticated`
/// "Authentication required." with details `{scheme: "Bearer"}`.
/// Token verification errors propagate unchanged. On success the
/// context gains `auth.subject`, `auth.roles` (comma-joined, empty
/// when none) and `auth.expires_at` (decimal string), then `next`
/// runs.
pub fn auth_middleware(secret: &[u8], options: AuthMiddlewareOptions) -> Result<Middleware> {
    validate_secret(secret)?;
    if let Some(issuer) = &options.issuer {
        validate_subject_like(issuer, "issuer")?;
    }
    if let Some(audience) = &options.audience {
        validate_subject_like(audience, "audience")?;
    }
    validate_clock_skew(options.clock_skew_sec)?;
    if let Some(now_sec) = options.now_sec {
        if now_sec < 0 {
            return Err(invalid("nowSec", "a non-negative integer"));
        }
    }
    let secret = secret.to_vec();
    Ok(Box::new(move |request, next| {
        let header = request
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
            .map(|(_, value)| value.as_str());
        let token = header.and_then(|value| {
            let (scheme, token) = value.split_once(' ')?;
            if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() && !token.contains(' ') {
                Some(token)
            } else {
                None
            }
        });
        let Some(token) = token else {
            return Err(authentication_required());
        };
        let claims = verify_token(
            token,
            &secret,
            VerifyTokenOptions {
                now_sec: options.now_sec,
                issuer: options.issuer.clone(),
                audience: options.audience.clone(),
                clock_skew_sec: options.clock_skew_sec,
            },
        )?;
        request.context_set("auth.subject", claims.subject);
        request.context_set("auth.roles", claims.roles.join(","));
        request.context_set("auth.expires_at", claims.expires_at.to_string());
        next()
    }))
}

/// Role guard middleware: at least one role, each valid, no
/// duplicates (else `auth.invalid` key `roles`, at construction).
/// Per request, no `auth.subject` in context is
/// `auth.unauthenticated` "Authentication required."; a subject with
/// none of the required roles is `auth.forbidden`
/// "Insufficient role." with details
/// `{required: "<comma-joined required roles>"}`.
pub fn require_roles(roles: &[&str]) -> Result<Middleware> {
    if roles.is_empty() || !roles_are_valid(roles) {
        return Err(invalid(
            "roles",
            "unique roles matching ^[a-z][a-z0-9_-]{0,63}$",
        ));
    }
    let required: Vec<String> = roles.iter().map(|role| role.to_string()).collect();
    Ok(Box::new(move |request, next| {
        if request.context_get("auth.subject").is_none() {
            return Err(authentication_required());
        }
        let held = current_roles(request);
        if required.iter().any(|role| held.contains(role)) {
            next()
        } else {
            Err(
                KianError::new(ErrorCode::AuthForbidden, "Insufficient role.")
                    .with_detail("required", required.join(",")),
            )
        }
    }))
}

/// The authenticated subject in the request context, if any.
pub fn current_subject(request: &Request) -> Option<String> {
    request.context_get("auth.subject")
}

/// The authenticated roles in the request context (empty when none
/// were set or the subject holds no roles).
pub fn current_roles(request: &Request) -> Vec<String> {
    match request.context_get("auth.roles") {
        Some(roles) if !roles.is_empty() => roles.split(',').map(|role| role.to_string()).collect(),
        _ => Vec::new(),
    }
}
