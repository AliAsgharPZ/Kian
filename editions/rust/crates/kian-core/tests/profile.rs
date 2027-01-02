use kian_core::{
    error_status, is_valid_capability_name, App, AppConfig, CapabilityRegistry, ErrorCode,
    LogLevel, Profile,
};

fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn profile_1_defaults_per_profile_development_unchanged() {
    let dev = AppConfig::new("x");
    assert_eq!(dev.profile, Profile::Development);
    assert_eq!(dev.log_level, LogLevel::Info);
    assert_eq!(dev.shutdown_timeout_ms, 5000);
    let test = AppConfig::new("x").with_profile(Profile::Test);
    assert_eq!(test.log_level, LogLevel::Warn);
    assert_eq!(test.shutdown_timeout_ms, 1000);
    let prod = AppConfig::new("x").with_profile(Profile::Production);
    assert_eq!(prod.log_level, LogLevel::Info);
    assert_eq!(prod.shutdown_timeout_ms, 10000);
    assert!(prod.profile.is_production());
    assert!(!dev.profile.is_production());
    assert_eq!(Profile::Production.as_str(), "production");
}

#[test]
fn profile_2_explicit_values_win_over_profile_defaults() {
    let cfg = AppConfig::new("x")
        .with_log_level(LogLevel::Debug)
        .with_shutdown_timeout_ms(42)
        .with_profile(Profile::Test);
    assert_eq!(cfg.log_level, LogLevel::Debug);
    assert_eq!(cfg.shutdown_timeout_ms, 42);
    // Order does not matter: profile first, explicit after.
    let cfg = AppConfig::new("x")
        .with_profile(Profile::Test)
        .with_log_level(LogLevel::Debug);
    assert_eq!(cfg.log_level, LogLevel::Debug);
    assert_eq!(cfg.shutdown_timeout_ms, 1000);
}

#[test]
fn profile_3_invalid_profile_fails_fast_exact() {
    for bad in ["prod", "Production", ""] {
        let err = Profile::parse(bad).unwrap_err();
        assert_eq!(err.code, ErrorCode::ConfigInvalid);
        assert_eq!(err.detail("key"), Some("profile"));
        assert_eq!(
            err.detail("expected"),
            Some("one of development|test|production")
        );
        assert_eq!(
            err.message,
            "Invalid config: \"profile\" must be one of development|test|production."
        );
    }
}

#[test]
fn profile_4_shutdown_timeout_capped() {
    assert!(AppConfig::new("x")
        .with_shutdown_timeout_ms(2_147_483_647)
        .validate()
        .is_ok());
    let err = AppConfig::new("x")
        .with_shutdown_timeout_ms(2_147_483_648)
        .validate()
        .unwrap_err();
    assert_eq!(err.detail("key"), Some("shutdownTimeoutMs"));
}

#[test]
fn env_1_overrides_win_non_kian_ignored() {
    let cfg = AppConfig::new("x")
        .with_log_level(LogLevel::Debug)
        .with_shutdown_timeout_ms(42)
        .apply_env(&env(&[
            ("PATH", "/usr/bin"),
            ("KIAN_NAME", "y"),
            ("KIAN_LOG_LEVEL", "error"),
            ("KIAN_SHUTDOWN_TIMEOUT_MS", "250"),
        ]))
        .unwrap();
    assert_eq!(cfg.name, "y");
    assert_eq!(cfg.profile, Profile::Development);
    assert_eq!(cfg.log_level, LogLevel::Error);
    assert_eq!(cfg.shutdown_timeout_ms, 250);
}

#[test]
fn env_2_env_profile_redefaults_unset_explicit_survives() {
    let cfg = AppConfig::new("x")
        .with_log_level(LogLevel::Debug)
        .apply_env(&env(&[("KIAN_PROFILE", "test")]))
        .unwrap();
    assert_eq!(cfg.profile, Profile::Test);
    assert_eq!(cfg.log_level, LogLevel::Debug);
    assert_eq!(cfg.shutdown_timeout_ms, 1000);
    let cfg = AppConfig::new("x")
        .with_profile(Profile::Test)
        .apply_env(&env(&[("KIAN_PROFILE", "production")]))
        .unwrap();
    assert_eq!(cfg.log_level, LogLevel::Info);
    assert_eq!(cfg.shutdown_timeout_ms, 10000);
    // Duplicate env keys: last wins.
    let cfg = AppConfig::new("x")
        .apply_env(&env(&[("KIAN_NAME", "a"), ("KIAN_NAME", "b")]))
        .unwrap();
    assert_eq!(cfg.name, "b");
}

#[test]
fn env_3_unknown_kian_fails_fast_alphabetical_first() {
    let err = AppConfig::new("x")
        .apply_env(&env(&[
            ("KIAN_ZZZ", "1"),
            ("KIAN_AAA", "2"),
            ("KIAN_PROFILE", "bogus"),
        ]))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ConfigInvalid);
    assert_eq!(err.detail("key"), Some("KIAN_AAA"));
    assert_eq!(
        err.detail("expected"),
        Some("a known KIAN_* environment variable")
    );
}

#[test]
fn env_4_invalid_values_key_and_order() {
    let cases: &[(&[(&str, &str)], &str)] = &[
        (&[("KIAN_PROFILE", "prod"), ("KIAN_NAME", "")], "profile"),
        (&[("KIAN_NAME", "  "), ("KIAN_LOG_LEVEL", "loud")], "name"),
        (
            &[
                ("KIAN_LOG_LEVEL", "loud"),
                ("KIAN_SHUTDOWN_TIMEOUT_MS", "x"),
            ],
            "logLevel",
        ),
        (&[("KIAN_SHUTDOWN_TIMEOUT_MS", "")], "shutdownTimeoutMs"),
        (&[("KIAN_SHUTDOWN_TIMEOUT_MS", "0")], "shutdownTimeoutMs"),
        (&[("KIAN_SHUTDOWN_TIMEOUT_MS", "-5")], "shutdownTimeoutMs"),
        (&[("KIAN_SHUTDOWN_TIMEOUT_MS", "1.5")], "shutdownTimeoutMs"),
        (&[("KIAN_SHUTDOWN_TIMEOUT_MS", " 5")], "shutdownTimeoutMs"),
        (
            &[("KIAN_SHUTDOWN_TIMEOUT_MS", "2147483648")],
            "shutdownTimeoutMs",
        ),
        (
            &[("KIAN_SHUTDOWN_TIMEOUT_MS", "99999999999999999999")],
            "shutdownTimeoutMs",
        ),
    ];
    for (pairs, key) in cases {
        let err = AppConfig::new("x").apply_env(&env(pairs)).unwrap_err();
        assert_eq!(err.code, ErrorCode::ConfigInvalid, "{pairs:?}");
        assert_eq!(err.detail("key"), Some(*key), "{pairs:?}");
    }
    let cfg = AppConfig::new("x")
        .apply_env(&env(&[("KIAN_SHUTDOWN_TIMEOUT_MS", "007")]))
        .unwrap();
    assert_eq!(cfg.shutdown_timeout_ms, 7);
}

#[test]
fn env_5_env_override_rescues_invalid_explicit_value() {
    let cfg = AppConfig::new("")
        .with_shutdown_timeout_ms(0)
        .apply_env(&env(&[
            ("KIAN_NAME", "y"),
            ("KIAN_SHUTDOWN_TIMEOUT_MS", "100"),
        ]))
        .unwrap();
    assert_eq!(cfg.name, "y");
    assert_eq!(cfg.shutdown_timeout_ms, 100);
    // Without an env replacement the invalid explicit value still fails.
    let err = AppConfig::new("x")
        .with_shutdown_timeout_ms(0)
        .apply_env(&env(&[]))
        .unwrap_err();
    assert_eq!(err.detail("key"), Some("shutdownTimeoutMs"));
}

#[test]
fn env_6_empty_base_name_beats_invalid_env_log_level_and_timeout() {
    for pairs in [
        &[("KIAN_LOG_LEVEL", "loud")][..],
        &[("KIAN_SHUTDOWN_TIMEOUT_MS", "0")][..],
        &[("KIAN_SHUTDOWN_TIMEOUT_MS", "x")][..],
    ] {
        let err = AppConfig::new("").apply_env(&env(pairs)).unwrap_err();
        assert_eq!(err.code, ErrorCode::ConfigInvalid, "{pairs:?}");
        assert_eq!(err.detail("key"), Some("name"), "{pairs:?}");
    }
}

#[test]
fn capability_1_name_grammar() {
    for good in ["a", "http.server", "a-b_c.d2"] {
        assert!(is_valid_capability_name(good), "{good}");
    }
    assert!(is_valid_capability_name(&"x".repeat(128)));
    for bad in [
        "",
        "Http",
        "1http",
        ".http",
        "http.",
        "http..server",
        "http server",
    ] {
        assert!(!is_valid_capability_name(bad), "{bad}");
    }
    assert!(!is_valid_capability_name(&"x".repeat(129)));
}

#[test]
fn capability_2_register_has_require_list_sorted() {
    let reg = CapabilityRegistry::new();
    reg.register("zeta", true).unwrap();
    reg.register("alpha.beta", false).unwrap();
    assert!(reg.has("zeta"));
    assert!(!reg.has("alpha.beta"));
    assert!(!reg.has("unknown"));
    assert!(!reg.has("Not Valid"));
    reg.require("zeta").unwrap();
    for name in ["alpha.beta", "unknown"] {
        let err = reg.require(name).unwrap_err();
        assert_eq!(err.code, ErrorCode::CapabilityUnsupported);
        assert_eq!(err.detail("capability"), Some(name));
        assert_eq!(
            err.message,
            format!("Capability \"{name}\" is not supported.")
        );
        assert!(err.remediation.as_deref().unwrap().contains(name));
    }
    let list = reg.list();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].name, "alpha.beta");
    assert!(!list[0].supported);
    assert_eq!(list[1].name, "zeta");
    assert!(list[1].supported);
}

#[test]
fn capability_3_duplicate_and_invalid() {
    let reg = CapabilityRegistry::new();
    reg.register("http.server", true).unwrap();
    let dup = reg.register("http.server", false).unwrap_err();
    assert_eq!(dup.code, ErrorCode::CapabilityDuplicate);
    assert_eq!(dup.detail("capability"), Some("http.server"));
    let inv = reg.register("HTTP", true).unwrap_err();
    assert_eq!(inv.code, ErrorCode::CapabilityInvalid);
    assert_eq!(inv.detail("capability"), Some("HTTP"));
}

#[test]
fn capability_4_app_builtins_shortcut_status() {
    let app = App::new(AppConfig::new("x").with_profile(Profile::Production)).unwrap();
    let names: Vec<String> = app
        .capabilities()
        .list()
        .iter()
        .map(|c| {
            assert!(c.supported);
            c.name.clone()
        })
        .collect();
    assert_eq!(
        names,
        [
            "auth.core",
            "cache.memory",
            "cli.parser",
            "config.file",
            "config.profiles",
            "docs.openapi",
            "error.problem",
            "events.bus",
            "http.client",
            "http.cors",
            "http.security_headers",
            "http.server",
            "http.static",
            "i18n.translator",
            "jobs.queue",
            "metrics.registry",
            "rate.limit",
            "realtime.sse",
            "schema.validation",
            "upload.multipart"
        ]
    );
    app.require_capability("http.server").unwrap();
    assert_eq!(
        app.require_capability("data.sql").unwrap_err().code,
        ErrorCode::CapabilityUnsupported
    );
    app.capabilities().register("data.sql", true).unwrap();
    app.require_capability("data.sql").unwrap();
    assert_eq!(error_status(ErrorCode::CapabilityUnsupported), 501);
    assert_eq!(error_status(ErrorCode::CapabilityDuplicate), 500);
    assert_eq!(error_status(ErrorCode::CapabilityInvalid), 500);
}

#[cfg(unix)]
#[test]
fn from_env_tolerates_non_utf8_environment() {
    // Kiwi review: std::env::vars() panics on any non-UTF8 pair.
    // Contract: non-UTF8 keys and unrelated non-UTF8 pairs are
    // skipped without panic, but a valid-UTF8 KIAN_* key with a
    // non-UTF8 value fails fast with config.invalid (never silently
    // dropped). One test, sequential phases: env mutation is global.
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let key = OsString::from_vec(b"KIAN_TEST_NON_UTF8_\xff".to_vec());
    let value = OsString::from_vec(vec![0xff, 0xfe]);
    std::env::set_var(&key, &value);
    std::env::set_var("OTHER_NON_UTF8_VALUE", &value);
    let result = AppConfig::from_env("env-test");
    std::env::remove_var(&key);
    std::env::remove_var("OTHER_NON_UTF8_VALUE");
    assert_eq!(result.expect("from_env must not panic").name, "env-test");

    std::env::set_var("KIAN_NON_UTF8_VALUE", &value);
    let result = AppConfig::from_env("env-test");
    std::env::remove_var("KIAN_NON_UTF8_VALUE");
    let err = result.expect_err("KIAN_* non-UTF8 value must fail fast");
    assert_eq!(err.code, ErrorCode::ConfigInvalid);
    assert_eq!(err.detail("key"), Some("KIAN_NON_UTF8_VALUE"));
    assert_eq!(err.detail("expected"), Some("a UTF-8 value"));
}
