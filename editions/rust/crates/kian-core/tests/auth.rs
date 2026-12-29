//! Slice 11 vectors: authentication core. Deterministic password and
//! token vectors are shared with the TypeScript edition; crafted
//! payload tokens below are HMAC-signed with the vector secret so
//! payload-shape defects are reached past signature verification.

use kian_core::{
    auth_middleware, builtin_registry, current_roles, current_subject, error_status, hash_password,
    password_needs_rehash, require_roles, sign_token, verify_password, verify_token,
    AuthMiddlewareOptions, ErrorCode, KianError, Method, Request, Response, Router, SessionStore,
    SessionStoreOptions, SignTokenOptions, VerifyTokenOptions, BUILTIN_CAPABILITIES,
};

const NOW: i64 = 1_700_000_000;
const PASSWORD_VECTOR: &str = "kian-pbkdf2-sha256$v1$1000$AAECAwQFBgcICQoLDA0ODw$\
ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4";
const TOKEN_VECTOR: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.\
eyJzdWIiOiJ1c2VyLTQyIiwicm9sZXMiOlsiYWRtaW4iLCJlZGl0b3IiXSwiaXNzIjoia2lhbiIsImF1ZCI6ImFwaSIsImlhdCI6MTcwMDAwMDAwMCwiZXhwIjoxNzAwMDAzNjAwLCJ0ZW5hbnQiOiJhY21lIn0.\
mi_r0KlnkmSjN78hk3L25zuF8JToL_r_NMnC06-sIt0";

fn secret() -> [u8; 32] {
    [b'k'; 32]
}

fn assert_invalid(err: &KianError, key: &str) {
    assert_eq!(err.code, ErrorCode::AuthInvalid, "{err:?}");
    assert_eq!(err.detail("key"), Some(key), "{err:?}");
    assert!(
        err.message
            .starts_with(&format!("Invalid auth: \"{key}\" must be ")),
        "{err:?}"
    );
    assert!(err
        .remediation
        .as_deref()
        .is_some_and(|r| r.starts_with(&format!("Set \"{key}\" to "))));
}

fn sign_vector_options() -> SignTokenOptions {
    SignTokenOptions::new("user-42")
        .with_roles(vec!["admin".to_string(), "editor".to_string()])
        .with_claims(vec![("tenant".to_string(), "acme".to_string())])
        .with_issuer("kian")
        .with_audience("api")
        .with_now_sec(NOW)
        .with_expires_in_sec(3_600)
}

// ---------------------------------------------------------------------
// Password hashing
// ---------------------------------------------------------------------

#[test]
fn password_deterministic_vector_and_verify() {
    let salt: Vec<u8> = (0u8..16).collect();
    let encoded = hash_password("correct horse battery staple", Some(1_000), Some(&salt)).unwrap();
    assert_eq!(encoded, PASSWORD_VECTOR);
    assert!(verify_password("correct horse battery staple", &encoded));
    assert!(!verify_password("correct horse battery staple!", &encoded));
    assert!(!verify_password("", &encoded));
    assert!(!verify_password(&"x".repeat(1_025), &encoded));
}

#[test]
fn password_malformed_encodings_never_verify() {
    let malformed = [
        "",
        "not-a-hash",
        // Wrong prefix / version.
        "pbkdf2-sha256$v1$1000$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4",
        "kian-pbkdf2-sha256$v2$1000$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4",
        // Iterations: zero, leading zeros, too large, non-digits, empty.
        "kian-pbkdf2-sha256$v1$0$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4",
        "kian-pbkdf2-sha256$v1$01000$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4",
        "kian-pbkdf2-sha256$v1$2000001$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4",
        "kian-pbkdf2-sha256$v1$10x0$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4",
        "kian-pbkdf2-sha256$v1$$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4",
        // Salt: padded, non-canonical trailing bits, too short.
        "kian-pbkdf2-sha256$v1$1000$AAECAwQFBgcICQoLDA0ODw==$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4",
        "kian-pbkdf2-sha256$v1$1000$AAECAwQFBgcICQoLDA0ODx$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4",
        "kian-pbkdf2-sha256$v1$1000$AAECAw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4",
        // Hash: padded, truncated, standard-base64 alphabet.
        "kian-pbkdf2-sha256$v1$1000$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4=",
        "kian-pbkdf2-sha256$v1$1000$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8c",
        "kian-pbkdf2-sha256$v1$1000$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ+",
        // Extra / missing segments.
        "kian-pbkdf2-sha256$v1$1000$AAECAwQFBgcICQoLDA0ODw$ppsXnjrdPB4KryJ6DrOqKqhkWrhv7PbKAMF1Eml8cZ4$extra",
        "kian-pbkdf2-sha256$v1$1000$AAECAwQFBgcICQoLDA0ODw",
    ];
    assert!(malformed.len() >= 10);
    for encoded in malformed {
        assert!(
            !verify_password("correct horse battery staple", encoded),
            "{encoded}"
        );
        assert!(
            password_needs_rehash(encoded, Some(1_000)).unwrap(),
            "{encoded}"
        );
    }
}

#[test]
fn password_needs_rehash_thresholds_and_target_validation() {
    assert!(!password_needs_rehash(PASSWORD_VECTOR, Some(1_000)).unwrap());
    assert!(password_needs_rehash(PASSWORD_VECTOR, Some(1_001)).unwrap());
    assert!(password_needs_rehash(PASSWORD_VECTOR, None).unwrap());
    assert_invalid(
        &password_needs_rehash(PASSWORD_VECTOR, Some(0))
            .err()
            .unwrap(),
        "iterations",
    );
    assert_invalid(
        &password_needs_rehash(PASSWORD_VECTOR, Some(2_000_001))
            .err()
            .unwrap(),
        "iterations",
    );
}

#[test]
fn password_hash_defaults_shape_and_random_salt() {
    let encoded = hash_password("hunter2", None, None).unwrap();
    let segments: Vec<&str> = encoded.split('$').collect();
    assert_eq!(segments.len(), 5);
    assert_eq!(segments[0], "kian-pbkdf2-sha256");
    assert_eq!(segments[1], "v1");
    assert_eq!(segments[2], "600000");
    assert_eq!(segments[3].len(), 22); // 16 random salt bytes
    assert_eq!(segments[4].len(), 43); // 32 hash bytes
    assert!(!password_needs_rehash(&encoded, None).unwrap());

    let first = hash_password("hunter2", Some(1_000), None).unwrap();
    let second = hash_password("hunter2", Some(1_000), None).unwrap();
    assert_ne!(first, second);
    assert!(verify_password("hunter2", &first));
    assert!(verify_password("hunter2", &second));
}

#[test]
fn password_hash_validation_keys() {
    assert_invalid(
        &hash_password("", Some(1_000), None).err().unwrap(),
        "password",
    );
    assert_invalid(
        &hash_password(&"x".repeat(1_025), Some(1_000), None)
            .err()
            .unwrap(),
        "password",
    );
    assert_invalid(
        &hash_password("hunter2", Some(0), None).err().unwrap(),
        "iterations",
    );
    assert_invalid(
        &hash_password("hunter2", Some(2_000_001), None)
            .err()
            .unwrap(),
        "iterations",
    );
    assert_invalid(
        &hash_password("hunter2", Some(1_000), Some(&[0u8; 7]))
            .err()
            .unwrap(),
        "salt",
    );
    assert_invalid(
        &hash_password("hunter2", Some(1_000), Some(&[0u8; 65]))
            .err()
            .unwrap(),
        "salt",
    );
}

// ---------------------------------------------------------------------
// Signed tokens
// ---------------------------------------------------------------------

#[test]
fn token_deterministic_vector_and_claims() {
    let token = sign_token(&secret(), sign_vector_options()).unwrap();
    assert_eq!(token, TOKEN_VECTOR);
    let claims = verify_token(
        &token,
        &secret(),
        VerifyTokenOptions::new()
            .with_now_sec(NOW)
            .with_issuer("kian")
            .with_audience("api"),
    )
    .unwrap();
    assert_eq!(claims.subject, "user-42");
    assert_eq!(claims.roles, ["admin", "editor"]);
    assert_eq!(claims.issuer.as_deref(), Some("kian"));
    assert_eq!(claims.audience.as_deref(), Some("api"));
    assert_eq!(claims.issued_at, NOW);
    assert_eq!(claims.not_before, None);
    assert_eq!(claims.expires_at, NOW + 3_600);
    assert_eq!(claims.claims, [("tenant".to_string(), "acme".to_string())]);
}

#[test]
fn token_round_trip_defaults_claim_sorting_and_unicode() {
    let token = sign_token(
        &secret(),
        SignTokenOptions::new("کاربر \"۴۲\"")
            .with_claims(vec![
                ("zone".to_string(), "eu".to_string()),
                ("tenant".to_string(), "acme".to_string()),
            ])
            .with_now_sec(NOW),
    )
    .unwrap();
    let claims = verify_token(
        &token,
        &secret(),
        VerifyTokenOptions::new().with_now_sec(NOW + 10),
    )
    .unwrap();
    assert_eq!(claims.subject, "کاربر \"۴۲\"");
    assert!(claims.roles.is_empty());
    assert_eq!(claims.issuer, None);
    assert_eq!(claims.audience, None);
    assert_eq!(claims.expires_at, NOW + 3_600);
    assert_eq!(
        claims.claims,
        [
            ("tenant".to_string(), "acme".to_string()),
            ("zone".to_string(), "eu".to_string()),
        ]
    );
}

#[test]
fn token_tampering_is_invalid_token() {
    let mut segments: Vec<String> = TOKEN_VECTOR.split('.').map(str::to_string).collect();
    // Flip one payload character.
    segments[1].replace_range(10..11, "A");
    let tampered_payload = segments.join(".");
    // Flip one signature character.
    let mut segments: Vec<String> = TOKEN_VECTOR.split('.').map(str::to_string).collect();
    let last = segments[2].len() - 1;
    segments[2].replace_range(last..last + 1, "A");
    let tampered_signature = segments.join(".");

    for token in [
        tampered_payload.as_str(),
        tampered_signature.as_str(),
        // Header alg "none", validly signed over that header.
        "eyJhbGciOiJub25lIiwidHlwIjoiS0lBTiJ9.eyJzdWIiOiJ1c2VyLTQyIiwicm9sZXMiOltdLCJpYXQiOjE3MDAwMDAwMDAsImV4cCI6MTcwMDAwMzYwMH0.ruz9s7scoJVrsBEEHg8ttSwepynq3fQiIqv8BFh9hIU",
        "not-a-token",
        "a.b",
        "a.b.c.d",
        "..",
        "",
    ] {
        let err = verify_token(
            token,
            &secret(),
            VerifyTokenOptions::new().with_now_sec(NOW),
        )
        .err().unwrap();
        assert_eq!(err.code, ErrorCode::AuthUnauthenticated, "{token}");
        assert_eq!(err.message, "Invalid token.", "{token}");
        assert!(err.details.is_empty(), "{token}");
    }
    // Right token, wrong secret.
    let err = verify_token(
        TOKEN_VECTOR,
        &[b'x'; 32],
        VerifyTokenOptions::new().with_now_sec(NOW),
    )
    .err()
    .unwrap();
    assert_eq!(err.message, "Invalid token.");
    // Overlong token.
    let err = verify_token(
        &"a".repeat(8_193),
        &secret(),
        VerifyTokenOptions::new().with_now_sec(NOW),
    )
    .err()
    .unwrap();
    assert_eq!(err.message, "Invalid token.");
}

#[test]
fn token_payload_shape_defects_are_invalid_token() {
    // Each payload is validly signed with the vector secret; the
    // defect is in the payload shape alone.
    for token in [
        // Duplicate key.
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1c2VyLTQyIiwic3ViIjoidXNlci00MyIsInJvbGVzIjpbXSwiaWF0IjoxNzAwMDAwMDAwLCJleHAiOjE3MDAwMDM2MDB9.pQ-oKKWitW3EM7Oyh9VU81yrNtlG0dEc8NiBTQPOXco",
        // exp == iat.
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1c2VyLTQyIiwicm9sZXMiOltdLCJpYXQiOjE3MDAwMDM2MDAsImV4cCI6MTcwMDAwMzYwMH0.3TwPcUWtMZsK3DhdpDw8es_u52MnSGIVNdmg3yo_seM",
        // Custom claim key outside the grammar.
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1c2VyLTQyIiwicm9sZXMiOltdLCJpYXQiOjE3MDAwMDAwMDAsImV4cCI6MTcwMDAwMzYwMCwiVGVuYW50IjoiYWNtZSJ9.Zsocn0lPS7w9B4pFnZ0npnQElSXHvrlRP4sss1PMVto",
        // Duplicate roles.
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1c2VyLTQyIiwicm9sZXMiOlsiYWRtaW4iLCJhZG1pbiJdLCJpYXQiOjE3MDAwMDAwMDAsImV4cCI6MTcwMDAwMzYwMH0.gDNi9qk_DPWktuBOzsuV9DtUQnCJ2kR4haEl9D6Xk-E",
        // Lone surrogate in a JSON string.
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1c2VyLVx1ZDgwMCIsInJvbGVzIjpbXSwiaWF0IjoxNzAwMDAwMDAwLCJleHAiOjE3MDAwMDM2MDB9.CkLrXYPukYI9G4y6fr0sJsCSjPbmco_2oNZAq34SxQ0",
        // Trailing data after the object.
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1c2VyLTQyIiwicm9sZXMiOltdLCJpYXQiOjE3MDAwMDAwMDAsImV4cCI6MTcwMDAwMzYwMH0gZ2FyYmFnZQ.30zVSqohiDu2rZaMBzI5-LpZ4JIQtd1gsmWVtS4O_5g",
        // Missing required roles.
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1c2VyLTQyIiwiaWF0IjoxNzAwMDAwMDAwLCJleHAiOjE3MDAwMzYwMH0.VgfGB_QUIaWRGsvibIJJtGtdaCm5LDfnIoQa8ys0ajk",
        // Custom claim with a non-string value.
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1c2VyLTQyIiwicm9sZXMiOltdLCJpYXQiOjE3MDAwMDAwMDAsImV4cCI6MTcwMDAwMzYwMCwidGVuYW50Ijo0Mn0.844kRE8EKVxWbJNGApUPbkU0osnFDrkYYyxslODCiFo",
        // Fractional iat.
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1c2VyLTQyIiwicm9sZXMiOltdLCJpYXQiOjE3MDAwMDAwMDAuNSwiZXhwIjoxNzAwMDAzNjAwfQ.As76g0SHKijHsoukBFHWtbLPzwewhrESJ1WxA5r3zCc",
    ] {
        let err = verify_token(
            token,
            &secret(),
            VerifyTokenOptions::new().with_now_sec(NOW),
        )
        .err().unwrap();
        assert_eq!(err.code, ErrorCode::AuthUnauthenticated, "{token}");
        assert_eq!(err.message, "Invalid token.", "{token}");
    }
}

#[test]
fn token_expiry_boundary_and_clock_skew() {
    let verify_at = |now: i64, skew: i64| {
        verify_token(
            TOKEN_VECTOR,
            &secret(),
            VerifyTokenOptions::new()
                .with_now_sec(now)
                .with_clock_skew_sec(skew),
        )
    };
    assert!(verify_at(NOW + 3_599, 0).is_ok());
    let err = verify_at(NOW + 3_600, 0).err().unwrap();
    assert_eq!(err.code, ErrorCode::AuthExpired);
    assert_eq!(err.message, "Token expired.");
    assert!(verify_at(NOW + 3_630, 60).is_ok());
    let err = verify_at(NOW + 3_660, 60).err().unwrap();
    assert_eq!(err.code, ErrorCode::AuthExpired);
}

#[test]
fn token_not_before_and_issued_in_future() {
    let token = sign_token(
        &secret(),
        SignTokenOptions::new("user-42")
            .with_now_sec(NOW)
            .with_not_before_sec(NOW + 100),
    )
    .unwrap();
    let err = verify_token(
        &token,
        &secret(),
        VerifyTokenOptions::new().with_now_sec(NOW),
    )
    .err()
    .unwrap();
    assert_eq!(err.code, ErrorCode::AuthUnauthenticated);
    assert_eq!(err.message, "Token not yet valid.");
    assert!(verify_token(
        &token,
        &secret(),
        VerifyTokenOptions::new()
            .with_now_sec(NOW)
            .with_clock_skew_sec(100),
    )
    .is_ok());

    let future = sign_token(
        &secret(),
        SignTokenOptions::new("user-42").with_now_sec(NOW + 1_000),
    )
    .unwrap();
    let err = verify_token(
        &future,
        &secret(),
        VerifyTokenOptions::new().with_now_sec(NOW),
    )
    .err()
    .unwrap();
    assert_eq!(err.code, ErrorCode::AuthUnauthenticated);
    assert_eq!(err.message, "Token issued in the future.");
    assert!(verify_token(
        &future,
        &secret(),
        VerifyTokenOptions::new()
            .with_now_sec(NOW)
            .with_clock_skew_sec(1_000),
    )
    .is_ok());
}

#[test]
fn token_issuer_and_audience_mismatch() {
    let err = verify_token(
        TOKEN_VECTOR,
        &secret(),
        VerifyTokenOptions::new()
            .with_now_sec(NOW)
            .with_issuer("other"),
    )
    .err()
    .unwrap();
    assert_eq!(err.code, ErrorCode::AuthUnauthenticated);
    assert_eq!(err.message, "Invalid token issuer.");
    let err = verify_token(
        TOKEN_VECTOR,
        &secret(),
        VerifyTokenOptions::new()
            .with_now_sec(NOW)
            .with_audience("other"),
    )
    .err()
    .unwrap();
    assert_eq!(err.message, "Invalid token audience.");

    // Expected issuer/audience absent from the token.
    let bare = sign_token(
        &secret(),
        SignTokenOptions::new("user-42").with_now_sec(NOW),
    )
    .unwrap();
    let err = verify_token(
        &bare,
        &secret(),
        VerifyTokenOptions::new()
            .with_now_sec(NOW)
            .with_issuer("kian"),
    )
    .err()
    .unwrap();
    assert_eq!(err.message, "Invalid token issuer.");
    let err = verify_token(
        &bare,
        &secret(),
        VerifyTokenOptions::new()
            .with_now_sec(NOW)
            .with_audience("api"),
    )
    .err()
    .unwrap();
    assert_eq!(err.message, "Invalid token audience.");
}

#[test]
fn token_sign_validation_keys() {
    let base = || SignTokenOptions::new("user-42").with_now_sec(NOW);
    assert_invalid(&sign_token(&[b'k'; 31], base()).err().unwrap(), "secret");
    assert_invalid(&sign_token(&[b'k'; 1_025], base()).err().unwrap(), "secret");
    assert_invalid(
        &sign_token(&secret(), SignTokenOptions::new("").with_now_sec(NOW))
            .err()
            .unwrap(),
        "subject",
    );
    assert_invalid(
        &sign_token(
            &secret(),
            SignTokenOptions::new("user\u{7}42").with_now_sec(NOW),
        )
        .err()
        .unwrap(),
        "subject",
    );
    assert_invalid(
        &sign_token(
            &secret(),
            SignTokenOptions::new("x".repeat(257)).with_now_sec(NOW),
        )
        .err()
        .unwrap(),
        "subject",
    );
    assert_invalid(
        &sign_token(&secret(), base().with_roles(vec!["Admin".to_string()]))
            .err()
            .unwrap(),
        "roles",
    );
    assert_invalid(
        &sign_token(
            &secret(),
            base().with_roles(vec!["admin".to_string(), "admin".to_string()]),
        )
        .err()
        .unwrap(),
        "roles",
    );
    // Reserved claim key, bad claim key, duplicate claims, bad value.
    for claims in [
        vec![("sub".to_string(), "x".to_string())],
        vec![("Tenant".to_string(), "acme".to_string())],
        vec![
            ("tenant".to_string(), "a".to_string()),
            ("tenant".to_string(), "b".to_string()),
        ],
        vec![("tenant".to_string(), "a\nb".to_string())],
        vec![("tenant".to_string(), "x".repeat(1_025))],
    ] {
        assert_invalid(
            &sign_token(&secret(), base().with_claims(claims))
                .err()
                .unwrap(),
            "claims",
        );
    }
    assert_invalid(
        &sign_token(&secret(), base().with_issuer("")).err().unwrap(),
        "issuer",
    );
    assert_invalid(
        &sign_token(&secret(), base().with_audience("x".repeat(257)))
            .err()
            .unwrap(),
        "audience",
    );
    assert_invalid(
        &sign_token(&secret(), base().with_expires_in_sec(0))
            .err()
            .unwrap(),
        "expiresInSec",
    );
    assert_invalid(
        &sign_token(&secret(), base().with_expires_in_sec(31_536_001))
            .err()
            .unwrap(),
        "expiresInSec",
    );
    assert_invalid(
        &sign_token(&secret(), SignTokenOptions::new("user-42").with_now_sec(-1))
            .err()
            .unwrap(),
        "nowSec",
    );
    assert_invalid(
        &sign_token(&secret(), base().with_not_before_sec(-1))
            .err()
            .unwrap(),
        "notBeforeSec",
    );
}

#[test]
fn token_verify_validation_keys_and_secret_first() {
    // Secret is validated before the token is even looked at.
    assert_invalid(
        &verify_token("garbage", &[b'k'; 31], VerifyTokenOptions::new())
            .err()
            .unwrap(),
        "secret",
    );
    assert_invalid(
        &verify_token(
            TOKEN_VECTOR,
            &secret(),
            VerifyTokenOptions::new().with_now_sec(-1),
        )
        .err()
        .unwrap(),
        "nowSec",
    );
    assert_invalid(
        &verify_token(
            TOKEN_VECTOR,
            &secret(),
            VerifyTokenOptions::new().with_issuer(""),
        )
        .err()
        .unwrap(),
        "issuer",
    );
    assert_invalid(
        &verify_token(
            TOKEN_VECTOR,
            &secret(),
            VerifyTokenOptions::new().with_clock_skew_sec(3_601),
        )
        .err()
        .unwrap(),
        "clockSkewSec",
    );
    assert_invalid(
        &verify_token(
            TOKEN_VECTOR,
            &secret(),
            VerifyTokenOptions::new().with_clock_skew_sec(-1),
        )
        .err()
        .unwrap(),
        "clockSkewSec",
    );
}

// ---------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------

fn session_store() -> SessionStore {
    SessionStore::new(
        SessionStoreOptions::new()
            .with_ttl_sec(100)
            .with_absolute_ttl_sec(250),
    )
    .unwrap()
}

#[test]
fn session_create_get_and_id_shape() {
    let store = session_store();
    let session = store
        .create("user-42", &["admin", "editor"], Some(1_000))
        .unwrap();
    assert!(session.id.starts_with("ses_"));
    let hex = &session.id[4..];
    assert_eq!(hex.len(), 64);
    assert!(hex
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    assert_eq!(session.subject, "user-42");
    assert_eq!(session.roles, ["admin", "editor"]);
    assert_eq!(session.created_at, 1_000);
    assert_eq!(session.expires_at, 1_100);
    assert_eq!(session.last_seen_at, 1_000);

    let fetched = store.get(&session.id, Some(1_050), false).unwrap();
    assert_eq!(fetched, session);
    // Unknown and malformed ids read as None.
    assert!(store
        .get(&format!("ses_{}", "0".repeat(64)), Some(1_050), false)
        .is_none());
    for malformed in ["", "ses_", "ses_xyz", &session.id.to_uppercase(), "user-42"] {
        assert!(
            store.get(malformed, Some(1_050), false).is_none(),
            "{malformed}"
        );
    }
}

#[test]
fn session_touch_slides_and_absolute_cap_applies() {
    let store = session_store();
    let session = store.create("user-42", &[], Some(1_000)).unwrap();
    let touched = store.get(&session.id, Some(1_050), true).unwrap();
    assert_eq!(touched.last_seen_at, 1_050);
    assert_eq!(touched.expires_at, 1_150);
    // Sliding cannot pass created_at + absolute_ttl_sec (1_250).
    let touched = store.get(&session.id, Some(1_149), true).unwrap();
    assert_eq!(touched.expires_at, 1_249);
    let touched = store.get(&session.id, Some(1_200), true).unwrap();
    assert_eq!(touched.expires_at, 1_250);
    assert!(store.get(&session.id, Some(1_249), false).is_some());
    assert!(store.get(&session.id, Some(1_250), false).is_none());
    assert_eq!(store.count(Some(1_250)), 0);
}

#[test]
fn session_expiry_removes_entry() {
    let store = session_store();
    let session = store.create("user-42", &[], Some(1_000)).unwrap();
    assert!(store.get(&session.id, Some(1_099), false).is_some());
    assert!(store.get(&session.id, Some(1_100), false).is_none());
    // The expired entry was removed by the get above.
    assert!(!store.revoke(&session.id));
    assert_eq!(store.count(Some(1_100)), 0);
}

#[test]
fn session_revoke_revoke_all_prune_count() {
    let store = session_store();
    let first = store.create("user-42", &[], Some(1_000)).unwrap();
    let second = store.create("user-42", &[], Some(1_000)).unwrap();
    let other = store.create("user-7", &[], Some(1_000)).unwrap();
    let stale = store.create("user-9", &[], Some(0)).unwrap();

    assert!(store.revoke(&first.id));
    assert!(!store.revoke(&first.id));
    assert!(!store.revoke("malformed"));
    assert!(store.get(&first.id, Some(1_000), false).is_none());

    // Expired-but-stored entries count for revoke_all.
    assert_eq!(store.revoke_all("user-9"), 1);
    assert!(store.get(&stale.id, Some(1_000), false).is_none());

    assert_eq!(store.count(Some(1_000)), 2);
    assert_eq!(store.prune(Some(1_100)), 2);
    assert_eq!(store.count(Some(1_100)), 0);
    assert!(store.get(&second.id, Some(1_100), false).is_none());
    assert!(store.get(&other.id, Some(1_100), false).is_none());

    // revoke_all removes every session of the subject at once.
    store.create("user-42", &[], Some(2_000)).unwrap();
    store.create("user-42", &[], Some(2_000)).unwrap();
    store.create("user-7", &[], Some(2_000)).unwrap();
    assert_eq!(store.revoke_all("user-42"), 2);
    assert_eq!(store.revoke_all("nobody"), 0);
    assert_eq!(store.count(Some(2_000)), 1);
}

#[test]
fn session_snapshot_copy_isolation() {
    let store = session_store();
    let mut session = store.create("user-42", &["admin"], Some(1_000)).unwrap();
    session.roles.push("editor".to_string());
    session.subject = "mallory".to_string();
    session.expires_at = 9_999;
    let fetched = store.get(&session.id, Some(1_000), false).unwrap();
    assert_eq!(fetched.subject, "user-42");
    assert_eq!(fetched.roles, ["admin"]);
    assert_eq!(fetched.expires_at, 1_100);
}

#[test]
fn session_store_and_create_validation() {
    assert_invalid(
        &SessionStore::new(SessionStoreOptions::new().with_ttl_sec(0))
            .err()
            .unwrap(),
        "ttlSec",
    );
    assert_invalid(
        &SessionStore::new(
            SessionStoreOptions::new()
                .with_ttl_sec(100)
                .with_absolute_ttl_sec(31_536_001),
        )
        .err()
        .unwrap(),
        "absoluteTtlSec",
    );
    assert_invalid(
        &SessionStore::new(
            SessionStoreOptions::new()
                .with_ttl_sec(200)
                .with_absolute_ttl_sec(100),
        )
        .err()
        .unwrap(),
        "absoluteTtlSec",
    );

    let store = session_store();
    assert_invalid(
        &store.create("", &[], Some(1_000)).err().unwrap(),
        "subject",
    );
    assert_invalid(
        &store
            .create("user-42", &["Admin"], Some(1_000))
            .err()
            .unwrap(),
        "roles",
    );
    assert_invalid(
        &store
            .create("user-42", &["admin", "admin"], Some(1_000))
            .err()
            .unwrap(),
        "roles",
    );
}

// ---------------------------------------------------------------------
// Bearer middleware + role guard
// ---------------------------------------------------------------------

fn request_with_authorization(value: Option<&str>) -> Request {
    let mut request = Request::new(Method::Get, "/me");
    if let Some(value) = value {
        request
            .headers
            .push(("authorization".to_string(), value.to_string()));
    }
    request
}

fn ok_next() -> kian_core::Result<Response> {
    Ok(Response::new(200, "ok"))
}

#[test]
fn middleware_missing_and_malformed_authorization() {
    let middleware =
        auth_middleware(&secret(), AuthMiddlewareOptions::new().with_now_sec(NOW)).unwrap();
    for value in [
        None,
        Some(""),
        Some("Bearer"),
        Some("Bearer "),
        Some("Bearer  token"),
        Some("Bearer token extra"),
        Some("Basic dXNlcjpwYXNz"),
        Some("Bearer\ttoken"),
    ] {
        let request = request_with_authorization(value);
        let err = middleware(&request, &ok_next).err().unwrap();
        assert_eq!(err.code, ErrorCode::AuthUnauthenticated, "{value:?}");
        assert_eq!(err.message, "Authentication required.", "{value:?}");
        assert_eq!(err.detail("scheme"), Some("Bearer"), "{value:?}");
    }
}

#[test]
fn middleware_valid_token_sets_context() {
    let middleware = auth_middleware(
        &secret(),
        AuthMiddlewareOptions::new()
            .with_now_sec(NOW)
            .with_issuer("kian")
            .with_audience("api"),
    )
    .unwrap();
    for scheme in ["Bearer", "bearer", "BEARER"] {
        let request = request_with_authorization(Some(&format!("{scheme} {TOKEN_VECTOR}")));
        let response = middleware(&request, &ok_next).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(current_subject(&request).as_deref(), Some("user-42"));
        assert_eq!(current_roles(&request), ["admin", "editor"]);
        assert_eq!(
            request.context_get("auth.roles").as_deref(),
            Some("admin,editor")
        );
        assert_eq!(
            request.context_get("auth.expires_at").as_deref(),
            Some("1700003600")
        );
    }
    // The first authorization header wins, even when malformed.
    let mut request = request_with_authorization(Some("Basic abc"));
    request.headers.push((
        "Authorization".to_string(),
        format!("Bearer {TOKEN_VECTOR}"),
    ));
    assert_eq!(
        middleware(&request, &ok_next).err().unwrap().message,
        "Authentication required."
    );
}

#[test]
fn middleware_no_roles_context_is_empty_string() {
    let token = sign_token(
        &secret(),
        SignTokenOptions::new("user-42").with_now_sec(NOW),
    )
    .unwrap();
    let middleware =
        auth_middleware(&secret(), AuthMiddlewareOptions::new().with_now_sec(NOW)).unwrap();
    let request = request_with_authorization(Some(&format!("Bearer {token}")));
    middleware(&request, &ok_next).unwrap();
    assert_eq!(request.context_get("auth.roles").as_deref(), Some(""));
    assert!(current_roles(&request).is_empty());
    assert_eq!(current_subject(&Request::new(Method::Get, "/")), None);
    assert!(current_roles(&Request::new(Method::Get, "/")).is_empty());
}

#[test]
fn middleware_token_errors_propagate_unchanged() {
    let expired = auth_middleware(
        &secret(),
        AuthMiddlewareOptions::new().with_now_sec(NOW + 3_600),
    )
    .unwrap();
    let request = request_with_authorization(Some(&format!("Bearer {TOKEN_VECTOR}")));
    let err = expired(&request, &ok_next).err().unwrap();
    assert_eq!(err.code, ErrorCode::AuthExpired);
    assert_eq!(err.message, "Token expired.");

    let middleware =
        auth_middleware(&secret(), AuthMiddlewareOptions::new().with_now_sec(NOW)).unwrap();
    let request = request_with_authorization(Some("Bearer not.a.token"));
    let err = middleware(&request, &ok_next).err().unwrap();
    assert_eq!(err.code, ErrorCode::AuthUnauthenticated);
    assert_eq!(err.message, "Invalid token.");
}

#[test]
fn middleware_construction_validation() {
    assert_invalid(
        &auth_middleware(&[b'k'; 31], AuthMiddlewareOptions::new())
            .err()
            .unwrap(),
        "secret",
    );
    assert_invalid(
        &auth_middleware(&secret(), AuthMiddlewareOptions::new().with_issuer(""))
            .err()
            .unwrap(),
        "issuer",
    );
    assert_invalid(
        &auth_middleware(
            &secret(),
            AuthMiddlewareOptions::new().with_audience("x".repeat(257)),
        )
        .err()
        .unwrap(),
        "audience",
    );
    assert_invalid(
        &auth_middleware(
            &secret(),
            AuthMiddlewareOptions::new().with_clock_skew_sec(3_601),
        )
        .err()
        .unwrap(),
        "clockSkewSec",
    );
    assert_invalid(
        &auth_middleware(&secret(), AuthMiddlewareOptions::new().with_now_sec(-1))
            .err()
            .unwrap(),
        "nowSec",
    );
}

#[test]
fn require_roles_construction_validation() {
    assert_invalid(&require_roles(&[]).err().unwrap(), "roles");
    assert_invalid(&require_roles(&["Admin"]).err().unwrap(), "roles");
    assert_invalid(&require_roles(&["admin", "admin"]).err().unwrap(), "roles");
    assert!(require_roles(&["admin"]).is_ok());
}

#[test]
fn require_roles_unauthenticated_forbidden_and_ok() {
    let guard = require_roles(&["admin", "editor"]).unwrap();

    let request = Request::new(Method::Get, "/admin");
    let err = guard(&request, &ok_next).err().unwrap();
    assert_eq!(err.code, ErrorCode::AuthUnauthenticated);
    assert_eq!(err.message, "Authentication required.");
    assert_eq!(err.detail("scheme"), Some("Bearer"));

    let request = Request::new(Method::Get, "/admin");
    request.context_set("auth.subject", "user-42");
    request.context_set("auth.roles", "viewer");
    let err = guard(&request, &ok_next).err().unwrap();
    assert_eq!(err.code, ErrorCode::AuthForbidden);
    assert_eq!(err.message, "Insufficient role.");
    assert_eq!(err.detail("required"), Some("admin,editor"));

    for held in ["editor", "viewer,admin"] {
        let request = Request::new(Method::Get, "/admin");
        request.context_set("auth.subject", "user-42");
        request.context_set("auth.roles", held);
        assert_eq!(guard(&request, &ok_next).unwrap().status, 200, "{held}");
    }
}

#[test]
fn middleware_and_guard_compose_through_router() {
    let mut router = Router::new();
    router.use_middleware(
        auth_middleware(&secret(), AuthMiddlewareOptions::new().with_now_sec(NOW)).unwrap(),
    );
    router.use_middleware(require_roles(&["admin"]).unwrap());
    router
        .get("/me", |request| {
            Ok(Response::new(
                200,
                current_subject(request).unwrap_or_default(),
            ))
        })
        .unwrap();

    let response = router
        .dispatch(request_with_authorization(Some(&format!(
            "Bearer {TOKEN_VECTOR}"
        ))))
        .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, "user-42");

    let err = router
        .dispatch(request_with_authorization(None))
        .err()
        .unwrap();
    assert_eq!(err.code, ErrorCode::AuthUnauthenticated);

    let viewer = sign_token(
        &secret(),
        SignTokenOptions::new("user-7")
            .with_roles(vec!["viewer".to_string()])
            .with_now_sec(NOW),
    )
    .unwrap();
    let err = router
        .dispatch(request_with_authorization(Some(&format!(
            "Bearer {viewer}"
        ))))
        .err()
        .unwrap();
    assert_eq!(err.code, ErrorCode::AuthForbidden);
}

// ---------------------------------------------------------------------
// Capability + error statuses
// ---------------------------------------------------------------------

#[test]
fn auth_capability_last_and_error_statuses() {
    assert_eq!(BUILTIN_CAPABILITIES.last(), Some(&"auth.core"));
    assert!(builtin_registry().has("auth.core"));
    assert_eq!(error_status(ErrorCode::AuthInvalid), 400);
    assert_eq!(error_status(ErrorCode::AuthUnauthenticated), 401);
    assert_eq!(error_status(ErrorCode::AuthForbidden), 403);
    assert_eq!(error_status(ErrorCode::AuthExpired), 401);
    assert_eq!(ErrorCode::AuthInvalid.as_str(), "auth.invalid");
    assert_eq!(
        ErrorCode::AuthUnauthenticated.as_str(),
        "auth.unauthenticated"
    );
    assert_eq!(ErrorCode::AuthForbidden.as_str(), "auth.forbidden");
    assert_eq!(ErrorCode::AuthExpired.as_str(), "auth.expired");
}

#[test]
fn parity_non_plain_decimal_payload_times_and_overlong_sign_rejected() {
    // Correctly signed payloads whose iat is not plain decimal digits.
    for token in [
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1Iiwicm9sZXMiOltdLCJpYXQiOjFlMywiZXhwIjoyMDAwfQ.cOjBlzHerVp6fNFehD60YVKQXL2Jn70sX96XfXurXTQ",
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IktJQU4ifQ.eyJzdWIiOiJ1Iiwicm9sZXMiOltdLCJpYXQiOjEwMDAuMCwiZXhwIjoyMDAwfQ._o8ZnT6YK4Zy2Kw0KOypP_uk1dD7fA1g8JZwOXuM1G8",
    ] {
        let err = verify_token(
            token,
            &secret(),
            VerifyTokenOptions::default().with_now_sec(1_500),
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::AuthUnauthenticated);
        assert_eq!(err.message, "Invalid token.");
    }
    let claims: Vec<(String, String)> = (0..10)
        .map(|i| (format!("c{i}"), "x".repeat(1_024)))
        .collect();
    let err = sign_token(
        &secret(),
        SignTokenOptions::new("u")
            .with_claims(claims)
            .with_now_sec(NOW),
    )
    .unwrap_err();
    assert_invalid(&err, "token");
    assert_eq!(
        err.message,
        "Invalid auth: \"token\" must be at most 8192 characters."
    );
}
