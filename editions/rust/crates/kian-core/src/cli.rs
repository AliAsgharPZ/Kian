//! Slice 22: CLI parser — declarative option/positional specs,
//! argument parsing, and deterministic help text. Observable
//! behavior matches the TypeScript edition; zero external
//! dependencies.

use crate::error::{ErrorCode, KianError, Result};

fn invalid(message: String) -> KianError {
    KianError::new(ErrorCode::CliInvalid, message)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CliOptionKind {
    #[default]
    Boolean,
    Text,
    Number,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CliValue {
    Bool(bool),
    Text(String),
    Number(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CliOption {
    pub name: String,
    pub short: Option<char>,
    pub kind: CliOptionKind,
    pub default: Option<CliValue>,
    pub required: bool,
    pub choices: Vec<String>,
    pub description: Option<String>,
}

impl CliOption {
    pub fn new(name: impl Into<String>, kind: CliOptionKind) -> Self {
        Self {
            name: name.into(),
            short: None,
            kind,
            default: None,
            required: false,
            choices: Vec::new(),
            description: None,
        }
    }

    pub fn boolean(name: impl Into<String>) -> Self {
        Self::new(name, CliOptionKind::Boolean)
    }

    pub fn text(name: impl Into<String>) -> Self {
        Self::new(name, CliOptionKind::Text)
    }

    pub fn number(name: impl Into<String>) -> Self {
        Self::new(name, CliOptionKind::Number)
    }

    pub fn short(mut self, short: char) -> Self {
        self.short = Some(short);
        self
    }

    pub fn default_value(mut self, default: CliValue) -> Self {
        self.default = Some(default);
        self
    }

    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    pub fn choices(mut self, choices: &[&str]) -> Self {
        self.choices = choices.iter().map(|choice| choice.to_string()).collect();
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliPositional {
    pub name: String,
    pub required: bool,
    pub variadic: bool,
    pub description: Option<String>,
}

impl CliPositional {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            required: false,
            variadic: false,
            description: None,
        }
    }

    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }

    pub fn variadic(mut self) -> Self {
        self.variadic = true;
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// `<name>`, `[name]`, `[name...]` or `<name...>`.
    fn placeholder(&self) -> String {
        match (self.required, self.variadic) {
            (true, true) => format!("<{}...>", self.name),
            (true, false) => format!("<{}>", self.name),
            (false, true) => format!("[{}...]", self.name),
            (false, false) => format!("[{}]", self.name),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CliSpec {
    pub name: String,
    pub description: Option<String>,
    pub version: Option<String>,
    pub options: Vec<CliOption>,
    pub positionals: Vec<CliPositional>,
}

impl CliSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: None,
            version: None,
            options: Vec::new(),
            positionals: Vec::new(),
        }
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }

    pub fn option(mut self, option: CliOption) -> Self {
        self.options.push(option);
        self
    }

    pub fn positional(mut self, positional: CliPositional) -> Self {
        self.positionals.push(positional);
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CliResult {
    /// Every spec option that has a value or default, in spec order;
    /// boolean options without either appear as `false`.
    pub options: Vec<(String, CliValue)>,
    pub positionals: Vec<String>,
    pub help: bool,
    pub version: bool,
}

impl CliResult {
    pub fn get(&self, name: &str) -> Option<&CliValue> {
        self.options
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| value)
    }
}

/// Spec validation, checked in order: program name, then options in
/// order, then positionals in order.
fn validate_spec(spec: &CliSpec) -> Result<()> {
    let name = &spec.name;
    let mut name_chars = name.chars();
    let valid_name = matches!(name_chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && name_chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !valid_name {
        return Err(invalid(format!("Invalid CLI program name: \"{name}\".")));
    }

    let mut seen_names: Vec<&str> = Vec::new();
    let mut seen_shorts: Vec<char> = Vec::new();
    for option in &spec.options {
        let option_name = &option.name;
        let mut chars = option_name.chars();
        let valid_option_name = matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !valid_option_name {
            return Err(invalid(format!(
                "Invalid CLI option name: \"{option_name}\"."
            )));
        }
        if seen_names.contains(&option_name.as_str())
            || option_name == "help"
            || (option_name == "version" && spec.version.is_some())
        {
            return Err(invalid(format!(
                "Duplicate CLI option: \"--{option_name}\"."
            )));
        }
        seen_names.push(option_name);
        if let Some(short) = option.short {
            if !short.is_ascii_alphanumeric()
                || seen_shorts.contains(&short)
                || short == 'h'
                || (short == 'V' && spec.version.is_some())
            {
                return Err(invalid(format!(
                    "Duplicate CLI short option: \"-{short}\"."
                )));
            }
            seen_shorts.push(short);
        }
        if !option.choices.is_empty() && option.kind != CliOptionKind::Text {
            return Err(invalid(format!(
                "CLI choices require a string option: \"--{option_name}\"."
            )));
        }
        if let Some(default) = &option.default {
            let type_matches = matches!(
                (option.kind, default),
                (CliOptionKind::Boolean, CliValue::Bool(_))
                    | (CliOptionKind::Text, CliValue::Text(_))
                    | (CliOptionKind::Number, CliValue::Number(_))
            );
            let finite = !matches!(default, CliValue::Number(n) if !n.is_finite());
            let in_choices = match default {
                CliValue::Text(text) if !option.choices.is_empty() => option.choices.contains(text),
                _ => true,
            };
            if !type_matches || !finite || !in_choices {
                return Err(invalid(format!(
                    "Invalid CLI default for \"--{option_name}\"."
                )));
            }
        }
        if option.required && option.default.is_some() {
            return Err(invalid(format!(
                "CLI option \"--{option_name}\" cannot be both required and have a default."
            )));
        }
    }

    let mut seen_optional = false;
    for (index, positional) in spec.positionals.iter().enumerate() {
        let positional_name = &positional.name;
        let mut chars = positional_name.chars();
        let valid_positional_name = matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
        if !valid_positional_name {
            return Err(invalid(format!(
                "Invalid CLI argument name: \"{positional_name}\"."
            )));
        }
        if positional.variadic && index + 1 != spec.positionals.len() {
            return Err(invalid(format!(
                "CLI variadic argument \"{positional_name}\" must be last."
            )));
        }
        if positional.required && seen_optional {
            return Err(invalid(format!(
                "CLI required argument \"{positional_name}\" cannot follow an optional argument."
            )));
        }
        if !positional.required {
            seen_optional = true;
        }
    }
    Ok(())
}

/// Finite decimal shape:
/// `-?(0|[0-9]+)(\.[0-9]+)?([eE][+-]?[0-9]+)?`, no hex/Infinity/NaN.
fn parse_number(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let mut i = 0;
    if bytes.get(i) == Some(&b'-') {
        i += 1;
    }
    let integer_start = i;
    while matches!(bytes.get(i), Some(b) if b.is_ascii_digit()) {
        i += 1;
    }
    if i == integer_start {
        return None;
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        let fraction_start = i;
        while matches!(bytes.get(i), Some(b) if b.is_ascii_digit()) {
            i += 1;
        }
        if i == fraction_start {
            return None;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exponent_start = i;
        while matches!(bytes.get(i), Some(b) if b.is_ascii_digit()) {
            i += 1;
        }
        if i == exponent_start {
            return None;
        }
    }
    if i != bytes.len() {
        return None;
    }
    text.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// Validate and store one option value (last occurrence wins).
fn assign(
    values: &mut [Option<CliValue>],
    index: usize,
    option: &CliOption,
    raw: &str,
) -> Result<()> {
    let value = match option.kind {
        CliOptionKind::Boolean => unreachable!("booleans take no value"),
        CliOptionKind::Text => {
            if !option.choices.is_empty() && !option.choices.iter().any(|c| c == raw) {
                return Err(invalid(format!(
                    "Option \"--{}\" must be one of: {}.",
                    option.name,
                    option.choices.join(", ")
                )));
            }
            CliValue::Text(raw.to_string())
        }
        CliOptionKind::Number => match parse_number(raw) {
            Some(number) => CliValue::Number(number),
            None => {
                return Err(invalid(format!(
                    "Option \"--{}\" must be a number.",
                    option.name
                )));
            }
        },
    };
    values[index] = Some(value);
    Ok(())
}

pub fn parse_cli(spec: &CliSpec, argv: &[&str]) -> Result<CliResult> {
    validate_spec(spec)?;
    let mut values: Vec<Option<CliValue>> = vec![None; spec.options.len()];
    let mut positionals: Vec<String> = Vec::new();
    let mut help = false;
    let mut version = false;
    let mut options_ended = false;
    let mut i = 0;

    // The next token as an option value: consumed even when it starts
    // with `-` (including a bare `--`); only end of argv is missing.
    macro_rules! take_value {
        ($option:expr) => {
            match argv.get(i + 1) {
                Some(next) => {
                    i += 1;
                    *next
                }
                None => {
                    return Err(invalid(format!(
                        "Option \"--{}\" requires a value.",
                        $option.name
                    )));
                }
            }
        };
    }

    while i < argv.len() {
        let token = argv[i];
        if options_ended || token == "-" || !token.starts_with('-') {
            positionals.push(token.to_string());
            i += 1;
            continue;
        }
        if token == "--" {
            options_ended = true;
            i += 1;
            continue;
        }
        if let Some(body) = token.strip_prefix("--") {
            let (name, inline) = match body.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (body, None),
            };
            if name == "help" || (name == "version" && spec.version.is_some()) {
                if inline.is_some() {
                    return Err(invalid(format!(
                        "Option \"--{name}\" does not take a value."
                    )));
                }
                if name == "help" {
                    help = true;
                } else {
                    version = true;
                }
                i += 1;
                continue;
            }
            if let Some(index) = spec.options.iter().position(|o| o.name == name) {
                let option = &spec.options[index];
                if option.kind == CliOptionKind::Boolean {
                    if inline.is_some() {
                        return Err(invalid(format!(
                            "Option \"--{name}\" does not take a value."
                        )));
                    }
                    values[index] = Some(CliValue::Bool(true));
                } else {
                    let raw = match inline {
                        Some(value) => value,
                        None => take_value!(option),
                    };
                    assign(&mut values, index, option, raw)?;
                }
                i += 1;
                continue;
            }
            // `--no-<name>` negates a boolean option, unless an option
            // literally named `no-<name>` exists (handled above).
            if let Some(target) = name.strip_prefix("no-") {
                if let Some(index) = spec
                    .options
                    .iter()
                    .position(|o| o.name == target && o.kind == CliOptionKind::Boolean)
                {
                    if inline.is_some() {
                        return Err(invalid(format!(
                            "Option \"--{target}\" does not take a value."
                        )));
                    }
                    values[index] = Some(CliValue::Bool(false));
                    i += 1;
                    continue;
                }
            }
            return Err(invalid(format!("Unknown option: \"--{name}\".")));
        }

        // Short cluster. A negative-number token is positional when
        // no short option matches its second char.
        let cluster = &token[1..];
        let first = cluster.chars().next().unwrap_or('\0');
        if first.is_ascii_digit() && !spec.options.iter().any(|o| o.short == Some(first)) {
            positionals.push(token.to_string());
            i += 1;
            continue;
        }
        let mut offset = 0;
        while offset < cluster.len() {
            let short = cluster[offset..].chars().next().unwrap_or('\0');
            offset += short.len_utf8();
            if short == 'h' {
                help = true;
                continue;
            }
            if short == 'V' && spec.version.is_some() {
                version = true;
                continue;
            }
            let index = match spec.options.iter().position(|o| o.short == Some(short)) {
                Some(index) => index,
                None => return Err(invalid(format!("Unknown option: \"-{short}\"."))),
            };
            let option = &spec.options[index];
            if option.kind == CliOptionKind::Boolean {
                values[index] = Some(CliValue::Bool(true));
                continue;
            }
            // A non-boolean short takes the rest of the token as its
            // value, or the next argv, and ends the cluster.
            let raw = if offset < cluster.len() {
                &cluster[offset..]
            } else {
                take_value!(option)
            };
            assign(&mut values, index, option, raw)?;
            offset = cluster.len();
        }
        i += 1;
    }

    if !help && !version {
        for (index, option) in spec.options.iter().enumerate() {
            if option.required && values[index].is_none() && option.default.is_none() {
                return Err(invalid(format!(
                    "Missing required option: \"--{}\".",
                    option.name
                )));
            }
        }
        let mut assigned = 0;
        for positional in &spec.positionals {
            if positional.variadic {
                if positional.required && assigned >= positionals.len() {
                    return Err(invalid(format!(
                        "Missing required argument: \"{}\".",
                        positional.name
                    )));
                }
                assigned = positionals.len();
            } else if assigned < positionals.len() {
                assigned += 1;
            } else if positional.required {
                return Err(invalid(format!(
                    "Missing required argument: \"{}\".",
                    positional.name
                )));
            }
        }
        if assigned < positionals.len() {
            return Err(invalid(format!(
                "Unexpected argument: \"{}\".",
                positionals[assigned]
            )));
        }
    }

    let mut options = Vec::new();
    for (index, option) in spec.options.iter().enumerate() {
        match &values[index] {
            Some(value) => options.push((option.name.clone(), value.clone())),
            None => match &option.default {
                Some(default) => options.push((option.name.clone(), default.clone())),
                None if option.kind == CliOptionKind::Boolean => {
                    options.push((option.name.clone(), CliValue::Bool(false)));
                }
                None => {}
            },
        }
    }
    Ok(CliResult {
        options,
        positionals,
        help,
        version,
    })
}

/// Plain number formatting matching the TypeScript edition's
/// `String(number)`: shortest round-trip digits, decimal notation
/// inside the ECMAScript range, exponential outside it.
fn format_number(number: f64) -> String {
    if number == 0.0 {
        return "0".to_string();
    }
    let sign = if number < 0.0 { "-" } else { "" };
    // Rust's LowerExp is shortest round-trip: `8.08e3`, `1e-7`.
    let scientific = format!("{:e}", number.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let mut digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    let k = digits.len() as i32;
    // value = digits * 10^(n-k)
    let n = exponent + 1;
    if k <= n && n <= 21 {
        format!("{sign}{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{sign}{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let mantissa = if k == 1 {
            digits.clone()
        } else {
            format!("{}.{}", &digits[..1], &digits[1..])
        };
        let exponent = n - 1;
        let exponent_sign = if exponent >= 0 { "+" } else { "-" };
        format!("{sign}{mantissa}e{exponent_sign}{}", exponent.abs())
    }
}

fn format_default(default: &CliValue) -> String {
    match default {
        CliValue::Bool(value) => value.to_string(),
        CliValue::Text(text) => text.clone(),
        CliValue::Number(number) => format_number(*number),
    }
}

/// Render `(left, text)` rows: left parts padded to the widest,
/// two spaces, then text. An empty text leaves no trailing padding.
fn render_rows(rows: &[(String, String)]) -> String {
    let widest = rows.iter().map(|(left, _)| left.len()).max().unwrap_or(0);
    let mut out = String::new();
    for (left, text) in rows {
        if text.is_empty() {
            out.push_str(left);
        } else {
            out.push_str(left);
            out.push_str(&" ".repeat(widest - left.len() + 2));
            out.push_str(text);
        }
        out.push('\n');
    }
    out
}

pub fn format_cli_help(spec: &CliSpec) -> Result<String> {
    validate_spec(spec)?;
    let mut out = format!("Usage: {} [options]", spec.name);
    for positional in &spec.positionals {
        out.push(' ');
        out.push_str(&positional.placeholder());
    }
    out.push('\n');
    if let Some(description) = &spec.description {
        out.push('\n');
        out.push_str(description);
        out.push('\n');
    }
    out.push_str("\nOptions:\n");
    let mut rows: Vec<(String, String)> = Vec::new();
    for option in &spec.options {
        let mut left = match option.short {
            Some(short) => format!("  -{short}, --{}", option.name),
            None => format!("      --{}", option.name),
        };
        match option.kind {
            CliOptionKind::Boolean => {}
            CliOptionKind::Text => left.push_str(" <string>"),
            CliOptionKind::Number => left.push_str(" <number>"),
        }
        let mut suffixes: Vec<String> = Vec::new();
        if let Some(default) = &option.default {
            suffixes.push(format!("(default: {})", format_default(default)));
        }
        if option.required {
            suffixes.push("(required)".to_string());
        }
        if !option.choices.is_empty() {
            suffixes.push(format!("(choices: {})", option.choices.join(", ")));
        }
        let description = option.description.as_deref().unwrap_or("");
        let text = if description.is_empty() {
            suffixes.join(" ")
        } else if suffixes.is_empty() {
            description.to_string()
        } else {
            format!("{description} {}", suffixes.join(" "))
        };
        rows.push((left, text));
    }
    rows.push(("  -h, --help".to_string(), "Show this help".to_string()));
    if spec.version.is_some() {
        rows.push(("  -V, --version".to_string(), "Show version".to_string()));
    }
    out.push_str(&render_rows(&rows));
    if !spec.positionals.is_empty() {
        out.push_str("\nArguments:\n");
        let rows: Vec<(String, String)> = spec
            .positionals
            .iter()
            .map(|positional| {
                (
                    format!("  {}", positional.placeholder()),
                    positional.description.clone().unwrap_or_default(),
                )
            })
            .collect();
        out.push_str(&render_rows(&rows));
    }
    Ok(out)
}
