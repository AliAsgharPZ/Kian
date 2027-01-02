//! Slices 20-22 vectors: i18n, config files, CLI parser. Vectors
//! mirror the TS suite; strings and error messages are exact.

use kian_core::{
    builtin_registry, config_get, error_status, flatten_config, format_cli_help,
    locale_fallback_chain, merge_config, negotiate_locale, normalize_locale, parse_cli,
    parse_dotenv, parse_json_config, CliOption, CliPositional, CliSpec, CliValue, ErrorCode,
    KianError, MissingPolicy, Translator, Value, BUILTIN_CAPABILITIES,
};

fn assert_error(err: &KianError, code: ErrorCode, message: &str) {
    assert_eq!(err.code, code, "{err:?}");
    assert_eq!(err.message, message, "{err:?}");
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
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

fn num(value: f64) -> Value {
    Value::Number(value)
}

// ---------------------------------------------------------------------
// Slice 20: locale normalization + fallback chain
// ---------------------------------------------------------------------

#[test]
fn normalize_locale_table() {
    for (input, expected) in [
        ("FA-ir", "fa-IR"),
        ("zh-hans-cn", "zh-Hans-CN"),
        ("es-419", "es-419"),
        ("EN", "en"),
        (" en_US ", "en-US"),
        ("de-CH-1901", "de-CH-1901"),
        ("sr-latn-rs", "sr-Latn-RS"),
        ("en-abcdef", "en-abcdef"),
        ("fil", "fil"),
    ] {
        assert_eq!(normalize_locale(input).unwrap(), expected, "{input}");
    }
}

#[test]
fn normalize_locale_invalid() {
    for input in [
        "",
        "e",
        "en-",
        "-en",
        "en--US",
        "123",
        "english",
        "en-abcdefghi",
        "en_US!",
        "en US",
    ] {
        let err = normalize_locale(input).unwrap_err();
        assert_error(
            &err,
            ErrorCode::I18nInvalid,
            &format!("Invalid locale: \"{input}\"."),
        );
    }
    // The message carries the input as given, untrimmed.
    let err = normalize_locale(" EN! ").unwrap_err();
    assert_error(&err, ErrorCode::I18nInvalid, "Invalid locale: \" EN! \".");
}

#[test]
fn fallback_chain_strips_subtags() {
    assert_eq!(
        locale_fallback_chain("zh-Hans-CN").unwrap(),
        ["zh-Hans-CN", "zh-Hans", "zh"]
    );
    assert_eq!(locale_fallback_chain("EN").unwrap(), ["en"]);
    assert_eq!(locale_fallback_chain("fa_ir").unwrap(), ["fa-IR", "fa"]);
    let err = locale_fallback_chain("!").unwrap_err();
    assert_error(&err, ErrorCode::I18nInvalid, "Invalid locale: \"!\".");
}

// ---------------------------------------------------------------------
// Slice 20: negotiation
// ---------------------------------------------------------------------

#[test]
fn negotiate_by_quality_then_header_order() {
    let available = ["fa-IR", "en-US", "de"];
    // Higher q wins; `fa` prefix-matches fa-IR.
    assert_eq!(
        negotiate_locale(Some("de;q=0.5, fa;q=0.9"), &available, "en-US").unwrap(),
        "fa-IR"
    );
    // Ties keep header order.
    assert_eq!(
        negotiate_locale(Some("de;q=0.8, fa-IR;q=0.8"), &available, "en-US").unwrap(),
        "de"
    );
    // Spaces around ; and = tolerated, other parameters ignored.
    assert_eq!(
        negotiate_locale(
            Some(" fa-IR ; q = 0.7 , de ; level=1 ; q=0.9"),
            &available,
            "en-US"
        )
        .unwrap(),
        "de"
    );
}

#[test]
fn negotiate_chain_prefix_and_default() {
    // Fallback chain exact match.
    assert_eq!(
        negotiate_locale(Some("zh-Hans-CN"), &["zh-Hans", "zh"], "en").unwrap(),
        "zh-Hans"
    );
    assert_eq!(
        negotiate_locale(Some("zh-Hans-CN"), &["zh"], "en").unwrap(),
        "zh"
    );
    // Language prefix: en-GB -> first available en-*.
    assert_eq!(
        negotiate_locale(Some("en-GB"), &["fa-IR", "en-US"], "fa-IR").unwrap(),
        "en-US"
    );
    // No match anywhere -> normalized default, even if unavailable.
    assert_eq!(
        negotiate_locale(Some("fr"), &["de"], "EN-us").unwrap(),
        "en-US"
    );
    // Null / empty / whitespace header -> default.
    for header in [None, Some(""), Some("   ")] {
        assert_eq!(
            negotiate_locale(header, &["de"], "EN").unwrap(),
            "en",
            "{header:?}"
        );
    }
}

#[test]
fn negotiate_wildcard_zero_and_invalid_entries() {
    let available = ["fa-IR", "de"];
    assert_eq!(negotiate_locale(Some("*"), &available, "de").unwrap(), "de");
    assert_eq!(
        negotiate_locale(Some("fr;q=0.9, *;q=0.1"), &available, "fa-IR").unwrap(),
        "fa-IR"
    );
    // q=0 never matches.
    assert_eq!(
        negotiate_locale(Some("fa-IR;q=0, de"), &available, "fa-IR").unwrap(),
        "de"
    );
    assert_eq!(
        negotiate_locale(Some("*;q=0"), &available, "fa-IR").unwrap(),
        "fa-IR"
    );
    // Invalid tag / unparseable q / out-of-range q entries are ignored.
    assert_eq!(
        negotiate_locale(
            Some("!!;q=0.9, fa-IR;q=abc, fa;q=2, de;q=0.5"),
            &available,
            "fa-IR"
        )
        .unwrap(),
        "de"
    );
    assert_eq!(
        negotiate_locale(Some("de;q=1.0"), &available, "fa-IR").unwrap(),
        "de"
    );
    assert_eq!(
        negotiate_locale(Some("de;q=1"), &available, "fa-IR").unwrap(),
        "de"
    );
}

#[test]
fn negotiate_validation_errors() {
    let err = negotiate_locale(Some("en"), &[], "en").unwrap_err();
    assert_error(
        &err,
        ErrorCode::I18nInvalid,
        "Available locales must not be empty.",
    );
    let err = negotiate_locale(Some("en"), &["en", "!"], "en").unwrap_err();
    assert_error(&err, ErrorCode::I18nInvalid, "Invalid locale: \"!\".");
    let err = negotiate_locale(Some("en"), &["en"], "!").unwrap_err();
    assert_error(&err, ErrorCode::I18nInvalid, "Invalid locale: \"!\".");
    // Available entries are returned normalized.
    assert_eq!(
        negotiate_locale(Some("FA-ir"), &["FA-ir"], "en").unwrap(),
        "fa-IR"
    );
}

// ---------------------------------------------------------------------
// Slice 20: translator
// ---------------------------------------------------------------------

fn catalogs() -> Vec<(String, Vec<(String, String)>)> {
    let messages = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(key, message)| (key.to_string(), message.to_string()))
            .collect::<Vec<_>>()
    };
    vec![
        (
            "en".to_string(),
            messages(&[
                ("hello", "Hello {name}!"),
                ("bye", "Bye"),
                ("items.one", "{count} item"),
                ("items.other", "{count} items"),
                ("only-en", "Only English"),
                ("esc", "{{literal}} {name} {missing} end } {"),
            ]),
        ),
        (
            "fa".to_string(),
            messages(&[("hello", "سلام {name}!"), ("items.other", "{count} مورد")]),
        ),
        ("fa-IR".to_string(), messages(&[("hello", "درود {name}!")])),
    ]
}

fn translator(missing: MissingPolicy) -> Translator {
    Translator::new("EN", catalogs(), missing).unwrap()
}

#[test]
fn translator_lookup_falls_back_to_language_and_default() {
    let tr = translator(MissingPolicy::Key);
    assert_eq!(tr.default_locale(), "en");
    assert_eq!(
        tr.t("hello", &[("name", "Ali")], Some("fa-IR")).unwrap(),
        "درود Ali!"
    );
    assert_eq!(
        tr.t("hello", &[("name", "Ali")], Some("fa")).unwrap(),
        "سلام Ali!"
    );
    // fa has no "bye": default catalog answers.
    assert_eq!(tr.t("bye", &[], Some("fa")).unwrap(), "Bye");
    // fa-IR -> fa -> en chain.
    assert_eq!(tr.t("only-en", &[], Some("fa-IR")).unwrap(), "Only English");
    // No locale: default locale.
    assert_eq!(
        tr.t("hello", &[("name", "Ali")], None).unwrap(),
        "Hello Ali!"
    );
    // Unknown locale still falls back to the default catalog.
    assert_eq!(tr.t("bye", &[], Some("de")).unwrap(), "Bye");
    let err = tr.t("bye", &[], Some("!")).unwrap_err();
    assert_error(&err, ErrorCode::I18nInvalid, "Invalid locale: \"!\".");
}

#[test]
fn translator_plural_one_other() {
    let tr = translator(MissingPolicy::Key);
    assert_eq!(
        tr.t("items", &[("count", "1")], Some("en")).unwrap(),
        "1 item"
    );
    assert_eq!(
        tr.t("items", &[("count", "2")], Some("en")).unwrap(),
        "2 items"
    );
    assert_eq!(
        tr.t("items", &[("count", "0")], Some("en")).unwrap(),
        "0 items"
    );
    // Numeric value selects .one; interpolation inserts verbatim.
    assert_eq!(
        tr.t("items", &[("count", "1.0")], Some("en")).unwrap(),
        "1.0 item"
    );
    assert_eq!(
        tr.t("items", &[("count", "5")], Some("fa")).unwrap(),
        "5 مورد"
    );
    // fa has no items.one and no plain items: en items.one answers.
    assert_eq!(
        tr.t("items", &[("count", "1")], Some("fa")).unwrap(),
        "1 item"
    );
    // Non-numeric or absent count: plain key only (missing here).
    assert_eq!(
        tr.t("items", &[("count", "many")], Some("en")).unwrap(),
        "items"
    );
    assert_eq!(tr.t("items", &[], Some("en")).unwrap(), "items");
}

#[test]
fn translator_interpolation_and_escapes() {
    let tr = translator(MissingPolicy::Key);
    assert_eq!(
        tr.t("esc", &[("name", "X"), ("extra", "ignored")], Some("en"))
            .unwrap(),
        "{literal} X {missing} end } {"
    );
    // Placeholder with no param stays literal.
    assert_eq!(tr.t("hello", &[], Some("en")).unwrap(), "Hello {name}!");
}

#[test]
fn translator_missing_key_policies() {
    let key_policy = translator(MissingPolicy::Key);
    assert_eq!(key_policy.t("nope", &[], Some("fa")).unwrap(), "nope");
    // Returned unchanged, no interpolation.
    assert_eq!(
        key_policy
            .t("hi {name}", &[("name", "Ali")], Some("en"))
            .unwrap(),
        "hi {name}"
    );

    let throw_policy = translator(MissingPolicy::Throw);
    let err = throw_policy.t("nope", &[], Some("fa-ir")).unwrap_err();
    assert_error(
        &err,
        ErrorCode::I18nMissing,
        "Missing translation: \"nope\" for locale \"fa-IR\".",
    );
    assert_eq!(err.detail("key"), Some("nope"));
    assert_eq!(err.detail("locale"), Some("fa-IR"));
    // Default locale is named when none is requested.
    let err = throw_policy.t("nope", &[], None).unwrap_err();
    assert_error(
        &err,
        ErrorCode::I18nMissing,
        "Missing translation: \"nope\" for locale \"en\".",
    );
}

#[test]
fn translator_catalog_validation() {
    let duplicate = Translator::new(
        "en",
        vec![
            ("fa".to_string(), Vec::new()),
            ("FA".to_string(), Vec::new()),
        ],
        MissingPolicy::Key,
    )
    .unwrap_err();
    assert_error(
        &duplicate,
        ErrorCode::I18nInvalid,
        "Duplicate locale catalog: \"fa\".",
    );
    let empty_key = Translator::new(
        "en",
        vec![("en".to_string(), vec![(String::new(), "x".to_string())])],
        MissingPolicy::Key,
    )
    .unwrap_err();
    assert_error(
        &empty_key,
        ErrorCode::I18nInvalid,
        "Message key must not be empty.",
    );
    let bad_default = Translator::new("!", Vec::new(), MissingPolicy::Key).unwrap_err();
    assert_error(
        &bad_default,
        ErrorCode::I18nInvalid,
        "Invalid locale: \"!\".",
    );
}

#[test]
fn translator_has_locales_keys() {
    let tr = translator(MissingPolicy::Key);
    assert!(tr.has("hello", Some("fa")).unwrap());
    // Resolves through the default catalog.
    assert!(tr.has("bye", Some("fa")).unwrap());
    // Plain key only: plural variants do not count.
    assert!(!tr.has("items", Some("en")).unwrap());
    assert!(tr.has("items.one", Some("en")).unwrap());
    assert!(!tr.has("nope", Some("en")).unwrap());
    assert_eq!(tr.locales(), ["en", "fa", "fa-IR"]);
    assert_eq!(
        tr.keys(),
        ["bye", "esc", "hello", "items.one", "items.other", "only-en"]
    );
}

// ---------------------------------------------------------------------
// Slice 21: dotenv
// ---------------------------------------------------------------------

#[test]
fn dotenv_basics_quotes_and_escapes() {
    let source = concat!(
        "# comment\n",
        "export HOST=localhost\n",
        "PORT = 8080\n",
        "EMPTY=\n",
        "QUOTED='literal $HOME # not comment'\n",
        "DOUBLE=\"line\\nnext\\t\\\"q\\\" \\\\ \\$ \\q\"\n",
        "INLINE=value # comment\n",
        "HASH=value#kept\n",
        "SPACED=  padded value  \n",
        "export=not-a-prefix\n",
        "DUP=first\n",
        "DUP=second\n",
    );
    let entries = parse_dotenv(source).unwrap();
    assert_eq!(
        entries,
        [
            ("HOST".to_string(), "localhost".to_string()),
            ("PORT".to_string(), "8080".to_string()),
            ("EMPTY".to_string(), String::new()),
            (
                "QUOTED".to_string(),
                "literal $HOME # not comment".to_string()
            ),
            (
                "DOUBLE".to_string(),
                "line\nnext\t\"q\" \\ $ \\q".to_string()
            ),
            ("INLINE".to_string(), "value".to_string()),
            ("HASH".to_string(), "value#kept".to_string()),
            ("SPACED".to_string(), "padded value".to_string()),
            ("export".to_string(), "not-a-prefix".to_string()),
            // Duplicate: first position, last value.
            ("DUP".to_string(), "second".to_string()),
        ]
    );
}

#[test]
fn dotenv_bom_crlf_and_whitespace() {
    let entries = parse_dotenv("\u{feff}A=1\r\nB=2\r\n").unwrap();
    assert_eq!(
        entries,
        [
            ("A".to_string(), "1".to_string()),
            ("B".to_string(), "2".to_string()),
        ]
    );
    let entries = parse_dotenv("   # indented comment\n\n  export  A.B-C_d = x \n").unwrap();
    assert_eq!(entries, [("A.B-C_d".to_string(), "x".to_string())]);
    // Empty input parses to no entries.
    assert_eq!(parse_dotenv("").unwrap(), Vec::new());
    assert_eq!(parse_dotenv("\n# only a comment\n").unwrap(), Vec::new());
}

#[test]
fn dotenv_value_edge_cases() {
    let entries = parse_dotenv(concat!(
        "A='x' # ok\n",
        "B=\"y\"#ok\n",
        "C=''\n",
        "D=\"\"\n",
        "E= # comment\n",
        "F=#kept\n",
        "G='a\\nb'\n",
        "H=\"a\\rb\"\n",
    ))
    .unwrap();
    assert_eq!(
        entries,
        [
            ("A".to_string(), "x".to_string()),
            ("B".to_string(), "y".to_string()),
            ("C".to_string(), String::new()),
            ("D".to_string(), String::new()),
            // Spaces after `=` are consumed first, so this is a value.
            ("E".to_string(), "# comment".to_string()),
            ("F".to_string(), "#kept".to_string()),
            // Single quotes are literal: backslash kept.
            ("G".to_string(), "a\\nb".to_string()),
            ("H".to_string(), "a\rb".to_string()),
        ]
    );
}

#[test]
fn dotenv_invalid_lines_carry_line_number() {
    for (source, line) in [
        ("1BAD=1\n", 1),
        ("NOEQUALS\n", 1),
        ("A B=1\n", 1),
        ("=1\n", 1),
        ("A='unterminated\n", 1),
        ("A=\"unterminated\n", 1),
        ("A='x' junk\n", 1),
        ("A=\"x\" junk\n", 1),
        ("A=1\n\n# comment\nBAD LINE\n", 4),
    ] {
        let err = parse_dotenv(source).unwrap_err();
        assert_error(
            &err,
            ErrorCode::ConfigFileInvalid,
            &format!("Invalid dotenv line {line}."),
        );
        assert_eq!(err.detail("line"), Some(line.to_string().as_str()));
    }
}

// ---------------------------------------------------------------------
// Slice 21: JSON config, merge, get, flatten
// ---------------------------------------------------------------------

#[test]
fn json_config_parses_object() {
    let config = parse_json_config("{\"a\":1,\"b\":[true,null,\"x\"],\"c\":{\"d\":2.5}}").unwrap();
    assert_eq!(
        config,
        obj(vec![
            ("a", num(1.0)),
            (
                "b",
                Value::Array(vec![Value::Bool(true), Value::Null, text("x")])
            ),
            ("c", obj(vec![("d", num(2.5))])),
        ])
    );
    // Duplicate keys: last wins.
    assert_eq!(
        parse_json_config("{\"a\":1,\"a\":2}").unwrap(),
        obj(vec![("a", num(2.0))])
    );
    // Escapes, unicode, exponent numbers.
    assert_eq!(
        parse_json_config("{\"a\":\"\\u00e9\\ud83d\\ude00\",\"b\":-0.5e2}").unwrap(),
        obj(vec![("a", text("é\u{1f600}")), ("b", num(-50.0))])
    );
    assert_eq!(parse_json_config(" { } ").unwrap(), obj(vec![]));
}

#[test]
fn json_config_invalid_and_non_object() {
    for source in ["{", "", "{\"a\":}", "{} x", "{'a':1}", "{\"a\":01}"] {
        let err = parse_json_config(source).unwrap_err();
        assert_error(&err, ErrorCode::ConfigFileInvalid, "Invalid JSON config.");
    }
    for source in ["[1]", "\"x\"", "42", "null", "true"] {
        let err = parse_json_config(source).unwrap_err();
        assert_error(
            &err,
            ErrorCode::ConfigFileInvalid,
            "JSON config must be an object.",
        );
    }
}

#[test]
fn merge_config_deep_replace_and_order() {
    let base = obj(vec![
        ("a", num(1.0)),
        ("db", obj(vec![("host", text("x")), ("port", num(1.0))])),
        ("arr", Value::Array(vec![num(1.0), num(2.0)])),
        ("n", obj(vec![("x", num(1.0))])),
        ("keep", Value::Bool(true)),
    ]);
    let override_value = obj(vec![
        ("db", obj(vec![("port", num(2.0)), ("user", text("u"))])),
        ("arr", Value::Array(vec![num(3.0)])),
        ("n", Value::Null),
        ("extra", text("e")),
    ]);
    let base_before = base.clone();
    let override_before = override_value.clone();
    let merged = merge_config(&base, &override_value);
    assert_eq!(
        merged,
        obj(vec![
            ("a", num(1.0)),
            (
                "db",
                obj(vec![
                    ("host", text("x")),
                    ("port", num(2.0)),
                    ("user", text("u")),
                ]),
            ),
            // Arrays replace, never concatenate; null replaces.
            ("arr", Value::Array(vec![num(3.0)])),
            ("n", Value::Null),
            ("keep", Value::Bool(true)),
            // Override-only keys appended in override order.
            ("extra", text("e")),
        ])
    );
    // Inputs unmutated.
    assert_eq!(base, base_before);
    assert_eq!(override_value, override_before);
    // Non-object sides replace wholesale.
    assert_eq!(
        merge_config(
            &obj(vec![("a", obj(vec![("x", num(1.0))]))]),
            &obj(vec![("a", num(5.0))])
        ),
        obj(vec![("a", num(5.0))])
    );
    assert_eq!(
        merge_config(&num(5.0), &obj(vec![("a", num(1.0))])),
        obj(vec![("a", num(1.0))])
    );
    assert_eq!(
        merge_config(&obj(vec![("a", num(1.0))]), &Value::Null),
        Value::Null
    );
}

#[test]
fn config_get_paths() {
    let config = obj(vec![
        (
            "db",
            obj(vec![
                ("host", text("x")),
                ("ports", Value::Array(vec![num(80.0), num(443.0)])),
            ]),
        ),
        ("a", Value::Array(vec![obj(vec![("b", num(1.0))])])),
    ]);
    assert_eq!(config_get(&config, "db.host").unwrap(), Some(&text("x")));
    assert_eq!(
        config_get(&config, "db.ports.1").unwrap(),
        Some(&num(443.0))
    );
    assert_eq!(config_get(&config, "a.0.b").unwrap(), Some(&num(1.0)));
    for path in [
        "db.missing",
        "db.ports.5",
        "db.ports.x",
        "db.host.name",
        "db.ports.-1",
    ] {
        assert_eq!(config_get(&config, path).unwrap(), None, "{path}");
    }
    let err = config_get(&config, "").unwrap_err();
    assert_error(
        &err,
        ErrorCode::ConfigFileInvalid,
        "Config path must not be empty.",
    );
    for path in ["db..host", ".db", "db."] {
        let err = config_get(&config, path).unwrap_err();
        assert_error(
            &err,
            ErrorCode::ConfigFileInvalid,
            "Config path must not contain empty segments.",
        );
    }
}

#[test]
fn flatten_config_leaves_and_order() {
    let config = obj(vec![
        ("a", num(1.0)),
        ("db", obj(vec![("host", text("x")), ("opts", obj(vec![]))])),
        (
            "arr",
            Value::Array(vec![num(1.0), obj(vec![("z", num(2.0))])]),
        ),
        ("n", Value::Null),
    ]);
    assert_eq!(
        flatten_config(&config).unwrap(),
        [
            ("a".to_string(), num(1.0)),
            ("db.host".to_string(), text("x")),
            // Empty objects and arrays are leaves.
            ("db.opts".to_string(), obj(vec![])),
            (
                "arr".to_string(),
                Value::Array(vec![num(1.0), obj(vec![("z", num(2.0))])])
            ),
            ("n".to_string(), Value::Null),
        ]
    );
    assert_eq!(flatten_config(&obj(vec![])).unwrap(), Vec::new());
    let err = flatten_config(&Value::Array(vec![])).unwrap_err();
    assert_error(
        &err,
        ErrorCode::ConfigFileInvalid,
        "JSON config must be an object.",
    );
}

// ---------------------------------------------------------------------
// Slice 22: CLI parsing
// ---------------------------------------------------------------------

fn cli_spec() -> CliSpec {
    CliSpec::new("tool")
        .version("1.0.0")
        .option(
            CliOption::number("port")
                .short('p')
                .default_value(CliValue::Number(8080.0))
                .description("Port"),
        )
        .option(CliOption::boolean("verbose").short('v'))
        .option(CliOption::boolean("quiet").short('q'))
        .option(CliOption::text("env").short('e').choices(&["dev", "prod"]))
        .option(CliOption::text("name"))
        .option(CliOption::boolean("force").default_value(CliValue::Bool(true)))
        .positional(CliPositional::new("input").required())
        .positional(CliPositional::new("rest").variadic())
}

#[test]
fn cli_long_short_cluster_and_equals() {
    let spec = cli_spec();
    for argv in [
        vec!["in", "--port", "9090"],
        vec!["in", "--port=9090"],
        vec!["in", "-p9090"],
        vec!["in", "-p", "9090"],
        vec!["--port=9090", "in"],
    ] {
        let result = parse_cli(&spec, &argv).unwrap();
        assert_eq!(
            result.get("port"),
            Some(&CliValue::Number(9090.0)),
            "{argv:?}"
        );
        assert_eq!(result.positionals, ["in"]);
    }
    // Boolean shorts combine; a non-boolean short ends the cluster.
    let result = parse_cli(&spec, &["in", "-vq"]).unwrap();
    assert_eq!(result.get("verbose"), Some(&CliValue::Bool(true)));
    assert_eq!(result.get("quiet"), Some(&CliValue::Bool(true)));
    let result = parse_cli(&spec, &["in", "-vp9090"]).unwrap();
    assert_eq!(result.get("verbose"), Some(&CliValue::Bool(true)));
    assert_eq!(result.get("port"), Some(&CliValue::Number(9090.0)));
    let result = parse_cli(&spec, &["in", "-eprod"]).unwrap();
    assert_eq!(result.get("env"), Some(&CliValue::Text("prod".to_string())));
    // Repeated option: last wins.
    let result = parse_cli(&spec, &["in", "--port", "1", "--port", "2"]).unwrap();
    assert_eq!(result.get("port"), Some(&CliValue::Number(2.0)));
}

#[test]
fn cli_defaults_and_result_shape() {
    let result = parse_cli(&cli_spec(), &["in"]).unwrap();
    assert_eq!(
        result.options,
        [
            ("port".to_string(), CliValue::Number(8080.0)),
            ("verbose".to_string(), CliValue::Bool(false)),
            ("quiet".to_string(), CliValue::Bool(false)),
            // env and name have neither value nor default: absent.
            ("force".to_string(), CliValue::Bool(true)),
        ]
    );
    assert!(!result.help);
    assert!(!result.version);
}

#[test]
fn cli_no_prefix_and_literal_option_wins() {
    let result = parse_cli(&cli_spec(), &["in", "--no-force"]).unwrap();
    assert_eq!(result.get("force"), Some(&CliValue::Bool(false)));
    let result = parse_cli(&cli_spec(), &["in", "--no-verbose"]).unwrap();
    assert_eq!(result.get("verbose"), Some(&CliValue::Bool(false)));
    // A literal `no-cache` option wins over negating `cache`.
    let spec = CliSpec::new("tool")
        .option(CliOption::boolean("cache"))
        .option(CliOption::boolean("no-cache"));
    let result = parse_cli(&spec, &["--no-cache"]).unwrap();
    assert_eq!(result.get("cache"), Some(&CliValue::Bool(false)));
    assert_eq!(result.get("no-cache"), Some(&CliValue::Bool(true)));
    // Negating a non-boolean or unknown option is unknown.
    let err = parse_cli(&cli_spec(), &["in", "--no-port"]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Unknown option: \"--no-port\".",
    );
    let err = parse_cli(&cli_spec(), &["in", "--no-nope"]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Unknown option: \"--no-nope\".",
    );
}

#[test]
fn cli_terminator_negative_and_dash_positionals() {
    let spec = cli_spec();
    let result = parse_cli(&spec, &["--", "--verbose", "-x"]).unwrap();
    assert_eq!(result.positionals, ["--verbose", "-x"]);
    assert_eq!(result.get("verbose"), Some(&CliValue::Bool(false)));
    // Negative-number token with no matching digit short is positional.
    let result = parse_cli(&spec, &["-5"]).unwrap();
    assert_eq!(result.positionals, ["-5"]);
    let result = parse_cli(&spec, &["-"]).unwrap();
    assert_eq!(result.positionals, ["-"]);
    // With a digit short registered, the cluster parses as options.
    let spec = CliSpec::new("tool")
        .option(CliOption::boolean("five").short('5'))
        .positional(CliPositional::new("input").required());
    let result = parse_cli(&spec, &["-5", "in"]).unwrap();
    assert_eq!(result.get("five"), Some(&CliValue::Bool(true)));
    assert_eq!(result.positionals, ["in"]);
}

#[test]
fn cli_values_consumed_verbatim() {
    let spec = cli_spec();
    // Value options consume the next token even if it starts with -.
    let result = parse_cli(&spec, &["in", "--name", "--x"]).unwrap();
    assert_eq!(result.get("name"), Some(&CliValue::Text("--x".to_string())));
    let result = parse_cli(&spec, &["in", "--port", "-5"]).unwrap();
    assert_eq!(result.get("port"), Some(&CliValue::Number(-5.0)));
    // --name= is an empty-string value.
    let result = parse_cli(&spec, &["in", "--name="]).unwrap();
    assert_eq!(result.get("name"), Some(&CliValue::Text(String::new())));
    // Even a bare -- is consumed as the value.
    let result = parse_cli(&spec, &["in", "--name", "--"]).unwrap();
    assert_eq!(result.get("name"), Some(&CliValue::Text("--".to_string())));
    // Missing value only at end of argv.
    for argv in [vec!["in", "--port"], vec!["in", "-p"]] {
        let err = parse_cli(&spec, &argv).unwrap_err();
        assert_error(
            &err,
            ErrorCode::CliInvalid,
            "Option \"--port\" requires a value.",
        );
    }
}

#[test]
fn cli_number_and_choices_validation() {
    let spec = cli_spec();
    for argv in [
        vec!["in", "--port", "abc"],
        vec!["in", "--port="],
        vec!["in", "--port", "1e999"],
        vec!["in", "--port", "0x10"],
        vec!["in", "--port", ".5"],
        vec!["in", "--port", "5."],
        vec!["in", "--port", "NaN"],
    ] {
        let err = parse_cli(&spec, &argv).unwrap_err();
        assert_error(
            &err,
            ErrorCode::CliInvalid,
            "Option \"--port\" must be a number.",
        );
    }
    let result = parse_cli(&spec, &["in", "--port=1.5e3"]).unwrap();
    assert_eq!(result.get("port"), Some(&CliValue::Number(1500.0)));
    let err = parse_cli(&spec, &["in", "--env", "stage"]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Option \"--env\" must be one of: dev, prod.",
    );
}

#[test]
fn cli_unknown_and_boolean_value_errors() {
    let spec = cli_spec();
    let err = parse_cli(&spec, &["in", "--nope"]).unwrap_err();
    assert_error(&err, ErrorCode::CliInvalid, "Unknown option: \"--nope\".");
    let err = parse_cli(&spec, &["in", "--nope=1"]).unwrap_err();
    assert_error(&err, ErrorCode::CliInvalid, "Unknown option: \"--nope\".");
    let err = parse_cli(&spec, &["in", "-z"]).unwrap_err();
    assert_error(&err, ErrorCode::CliInvalid, "Unknown option: \"-z\".");
    let err = parse_cli(&spec, &["in", "--verbose=true"]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Option \"--verbose\" does not take a value.",
    );
}

#[test]
fn cli_help_and_version_skip_required() {
    let spec = CliSpec::new("tool")
        .version("1.0.0")
        .option(CliOption::text("env").required())
        .option(CliOption::number("port"))
        .positional(CliPositional::new("input").required());
    for argv in [vec!["--help"], vec!["-h"]] {
        let result = parse_cli(&spec, &argv).unwrap();
        assert!(result.help, "{argv:?}");
        assert!(!result.version);
    }
    for argv in [vec!["--version"], vec!["-V"]] {
        let result = parse_cli(&spec, &argv).unwrap();
        assert!(result.version, "{argv:?}");
        assert!(!result.help);
    }
    // Unknown options and malformed values still error with help.
    let err = parse_cli(&spec, &["--help", "--nope"]).unwrap_err();
    assert_error(&err, ErrorCode::CliInvalid, "Unknown option: \"--nope\".");
    let err = parse_cli(&spec, &["--help", "--port", "abc"]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Option \"--port\" must be a number.",
    );
    // Without a spec version, --version / -V are unknown.
    let spec = CliSpec::new("tool");
    let err = parse_cli(&spec, &["--version"]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Unknown option: \"--version\".",
    );
    let err = parse_cli(&spec, &["-V"]).unwrap_err();
    assert_error(&err, ErrorCode::CliInvalid, "Unknown option: \"-V\".");
}

#[test]
fn cli_required_options_and_positionals() {
    let spec = CliSpec::new("tool")
        .option(CliOption::text("env").required())
        .option(CliOption::text("region").required())
        .positional(CliPositional::new("input").required());
    // First missing required option in spec order.
    let err = parse_cli(&spec, &["in"]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Missing required option: \"--env\".",
    );
    let err = parse_cli(&spec, &["--env", "dev"]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Missing required option: \"--region\".",
    );
    let err = parse_cli(&spec, &["--env", "dev", "--region", "eu"]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Missing required argument: \"input\".",
    );
    // A required boolean must be set explicitly; --no- counts.
    let spec = CliSpec::new("tool").option(CliOption::boolean("accept").required());
    let err = parse_cli(&spec, &[]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Missing required option: \"--accept\".",
    );
    let result = parse_cli(&spec, &["--no-accept"]).unwrap();
    assert_eq!(result.get("accept"), Some(&CliValue::Bool(false)));
}

#[test]
fn cli_positional_variadic_optional_unexpected() {
    let result = parse_cli(&cli_spec(), &["a", "b", "c"]).unwrap();
    assert_eq!(result.positionals, ["a", "b", "c"]);
    // Required variadic needs at least one value.
    let spec = CliSpec::new("tool").positional(CliPositional::new("files").required().variadic());
    let err = parse_cli(&spec, &[]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Missing required argument: \"files\".",
    );
    assert_eq!(parse_cli(&spec, &["a"]).unwrap().positionals, ["a"]);
    // Optional positional may be omitted.
    let spec = CliSpec::new("tool").positional(CliPositional::new("maybe"));
    assert_eq!(
        parse_cli(&spec, &[]).unwrap().positionals,
        Vec::<String>::new()
    );
    // Extra positional beyond the spec.
    let err = parse_cli(&spec, &["a", "b"]).unwrap_err();
    assert_error(&err, ErrorCode::CliInvalid, "Unexpected argument: \"b\".");
}

// ---------------------------------------------------------------------
// Slice 22: spec validation
// ---------------------------------------------------------------------

#[test]
fn cli_spec_validation_messages() {
    let cases: Vec<(CliSpec, &str)> = vec![
        (CliSpec::new(""), "Invalid CLI program name: \"\"."),
        (CliSpec::new("-bad"), "Invalid CLI program name: \"-bad\"."),
        (
            CliSpec::new("bad name"),
            "Invalid CLI program name: \"bad name\".",
        ),
        (
            CliSpec::new("tool").option(CliOption::boolean("Port")),
            "Invalid CLI option name: \"Port\".",
        ),
        (
            CliSpec::new("tool").option(CliOption::boolean("1port")),
            "Invalid CLI option name: \"1port\".",
        ),
        (
            CliSpec::new("tool")
                .option(CliOption::boolean("port"))
                .option(CliOption::boolean("port")),
            "Duplicate CLI option: \"--port\".",
        ),
        (
            CliSpec::new("tool").option(CliOption::boolean("help")),
            "Duplicate CLI option: \"--help\".",
        ),
        (
            CliSpec::new("tool")
                .version("1.0.0")
                .option(CliOption::boolean("version")),
            "Duplicate CLI option: \"--version\".",
        ),
        (
            CliSpec::new("tool")
                .option(CliOption::boolean("alpha").short('a'))
                .option(CliOption::boolean("beta").short('a')),
            "Duplicate CLI short option: \"-a\".",
        ),
        (
            CliSpec::new("tool").option(CliOption::boolean("host").short('h')),
            "Duplicate CLI short option: \"-h\".",
        ),
        (
            CliSpec::new("tool")
                .version("1.0.0")
                .option(CliOption::boolean("verbose").short('V')),
            "Duplicate CLI short option: \"-V\".",
        ),
        (
            CliSpec::new("tool").option(CliOption::boolean("dash").short('-')),
            "Duplicate CLI short option: \"--\".",
        ),
        (
            CliSpec::new("tool").option(CliOption::number("port").choices(&["a"])),
            "CLI choices require a string option: \"--port\".",
        ),
        (
            CliSpec::new("tool").option(
                CliOption::text("env")
                    .choices(&["dev", "prod"])
                    .default_value(CliValue::Text("stage".to_string())),
            ),
            "Invalid CLI default for \"--env\".",
        ),
        (
            CliSpec::new("tool").option(
                CliOption::number("port").default_value(CliValue::Text("8080".to_string())),
            ),
            "Invalid CLI default for \"--port\".",
        ),
        (
            CliSpec::new("tool").option(
                CliOption::number("port")
                    .required()
                    .default_value(CliValue::Number(8080.0)),
            ),
            "CLI option \"--port\" cannot be both required and have a default.",
        ),
        (
            CliSpec::new("tool").positional(CliPositional::new("Input")),
            "Invalid CLI argument name: \"Input\".",
        ),
        (
            CliSpec::new("tool")
                .positional(CliPositional::new("files").variadic())
                .positional(CliPositional::new("last")),
            "CLI variadic argument \"files\" must be last.",
        ),
        (
            CliSpec::new("tool")
                .positional(CliPositional::new("maybe"))
                .positional(CliPositional::new("must").required()),
            "CLI required argument \"must\" cannot follow an optional argument.",
        ),
    ];
    for (spec, message) in cases {
        let err = parse_cli(&spec, &[]).unwrap_err();
        assert_error(&err, ErrorCode::CliInvalid, message);
        // Help validates the spec the same way.
        let err = format_cli_help(&spec).unwrap_err();
        assert_error(&err, ErrorCode::CliInvalid, message);
    }
    // `version` as an option name / `V` as a short is fine without a
    // spec version.
    let spec = CliSpec::new("tool").option(CliOption::boolean("version").short('V'));
    let result = parse_cli(&spec, &["-V"]).unwrap();
    assert_eq!(result.get("version"), Some(&CliValue::Bool(true)));
    assert!(!result.version);
}

#[test]
fn cli_spec_validation_order() {
    // Program name before options.
    let spec = CliSpec::new("!bad").option(CliOption::boolean("Port"));
    let err = parse_cli(&spec, &[]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Invalid CLI program name: \"!bad\".",
    );
    // Options in order: the first option's error wins.
    let spec = CliSpec::new("tool")
        .option(CliOption::number("port").choices(&["a"]))
        .option(CliOption::boolean("port"));
    let err = parse_cli(&spec, &[]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "CLI choices require a string option: \"--port\".",
    );
    // Options before positionals.
    let spec = CliSpec::new("tool")
        .option(CliOption::boolean("Port"))
        .positional(CliPositional::new("Input"));
    let err = parse_cli(&spec, &[]).unwrap_err();
    assert_error(
        &err,
        ErrorCode::CliInvalid,
        "Invalid CLI option name: \"Port\".",
    );
}

// ---------------------------------------------------------------------
// Slice 22: help text
// ---------------------------------------------------------------------

#[test]
fn cli_help_exact_vector() {
    let spec = CliSpec::new("deploy")
        .description("Deploy the app.")
        .version("1.2.3")
        .option(
            CliOption::number("port")
                .short('p')
                .default_value(CliValue::Number(8080.0))
                .description("Port to listen on"),
        )
        .option(CliOption::boolean("verbose").description("Verbose output"))
        .option(
            CliOption::text("env")
                .required()
                .choices(&["dev", "prod"])
                .description("Target environment"),
        )
        .positional(
            CliPositional::new("target")
                .required()
                .description("Deploy target"),
        )
        .positional(
            CliPositional::new("files")
                .required()
                .variadic()
                .description("Files to deploy"),
        );
    let expected = concat!(
        "Usage: deploy [options] <target> <files...>\n",
        "\n",
        "Deploy the app.\n",
        "\n",
        "Options:\n",
        "  -p, --port <number>  Port to listen on (default: 8080)\n",
        "      --verbose        Verbose output\n",
        "      --env <string>   Target environment (required) (choices: dev, prod)\n",
        "  -h, --help           Show this help\n",
        "  -V, --version        Show version\n",
        "\n",
        "Arguments:\n",
        "  <target>    Deploy target\n",
        "  <files...>  Files to deploy\n",
    );
    assert_eq!(format_cli_help(&spec).unwrap(), expected);
}

#[test]
fn cli_help_minimal_and_suffixes() {
    assert_eq!(
        format_cli_help(&CliSpec::new("tool")).unwrap(),
        "Usage: tool [options]\n\nOptions:\n  -h, --help  Show this help\n"
    );
    // Empty description with suffixes: no leading space.
    let spec = CliSpec::new("tool")
        .option(CliOption::number("port").default_value(CliValue::Number(8080.0)))
        .option(CliOption::boolean("force").default_value(CliValue::Bool(true)))
        .option(CliOption::text("host").default_value(CliValue::Text("localhost".to_string())))
        .positional(CliPositional::new("maybe"))
        .positional(CliPositional::new("rest").variadic());
    let help = format_cli_help(&spec).unwrap();
    assert!(
        help.starts_with("Usage: tool [options] [maybe] [rest...]\n"),
        "{help}"
    );
    assert!(
        help.contains("      --port <number>  (default: 8080)\n"),
        "{help}"
    );
    assert!(help.contains("(default: true)"), "{help}");
    assert!(help.contains("(default: localhost)"), "{help}");
    // No trailing spaces anywhere, final newline present.
    assert!(help.ends_with('\n'));
    for line in help.lines() {
        assert_eq!(line, line.trim_end(), "{line:?}");
    }
    // Plain number defaults, including exponential range.
    let spec = CliSpec::new("tool")
        .option(CliOption::number("ratio").default_value(CliValue::Number(1.5)))
        .option(CliOption::number("big").default_value(CliValue::Number(1e21)))
        .option(CliOption::number("small").default_value(CliValue::Number(1e-7)));
    let help = format_cli_help(&spec).unwrap();
    assert!(help.contains("(default: 1.5)"), "{help}");
    assert!(help.contains("(default: 1e+21)"), "{help}");
    assert!(help.contains("(default: 1e-7)"), "{help}");
}

// ---------------------------------------------------------------------
// Capabilities + error statuses (slices 20-22)
// ---------------------------------------------------------------------

#[test]
fn slices_20_22_capabilities_and_error_statuses() {
    assert_eq!(BUILTIN_CAPABILITIES.len(), 20);
    assert_eq!(
        &BUILTIN_CAPABILITIES[17..],
        ["i18n.translator", "config.file", "cli.parser"]
    );
    let registry = builtin_registry();
    for name in ["i18n.translator", "config.file", "cli.parser"] {
        assert!(registry.has(name), "{name}");
    }
    for (code, status, text) in [
        (ErrorCode::I18nInvalid, 400, "i18n.invalid"),
        (ErrorCode::I18nMissing, 404, "i18n.missing"),
        (ErrorCode::ConfigFileInvalid, 400, "config.file_invalid"),
        (ErrorCode::CliInvalid, 400, "cli.invalid"),
    ] {
        assert_eq!(error_status(code), status);
        assert_eq!(code.as_str(), text);
    }
}
