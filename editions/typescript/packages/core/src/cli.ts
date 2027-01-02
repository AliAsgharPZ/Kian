import { KianError } from "./error.ts";

/**
 * Slice 22: CLI argument parser. Declarative options/positionals,
 * deterministic help text, structured errors. Observable behavior
 * matches the Rust edition.
 */

export type CliOptionType = "boolean" | "string" | "number";

export interface CliOptionSpec {
  name: string;
  short?: string;
  type?: CliOptionType;
  default?: boolean | string | number;
  required?: boolean;
  choices?: readonly string[];
  description?: string;
}

export interface CliPositionalSpec {
  name: string;
  required?: boolean;
  variadic?: boolean;
  description?: string;
}

export interface CliSpec {
  name: string;
  description?: string;
  version?: string;
  options?: readonly CliOptionSpec[];
  positionals?: readonly CliPositionalSpec[];
}

export interface CliResult {
  options: Record<string, boolean | string | number>;
  positionals: string[];
  help: boolean;
  version: boolean;
}

function invalid(message: string): KianError {
  return new KianError("cli.invalid", message);
}

function validateSpec(spec: CliSpec): void {
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(spec.name ?? "")) {
    throw invalid(`Invalid CLI program name: "${String(spec.name)}".`);
  }
  const longNames = new Set<string>();
  const shortNames = new Set<string>();
  for (const option of spec.options ?? []) {
    if (!/^[a-z][a-z0-9-]*$/.test(option.name ?? "")) {
      throw invalid(`Invalid CLI option name: "${String(option.name)}".`);
    }
    if (
      longNames.has(option.name) ||
      option.name === "help" ||
      (spec.version !== undefined && option.name === "version")
    ) {
      throw invalid(`Duplicate CLI option: "--${option.name}".`);
    }
    longNames.add(option.name);
    if (option.short !== undefined) {
      if (
        !/^[A-Za-z0-9]$/.test(option.short) ||
        shortNames.has(option.short) ||
        option.short === "h" ||
        (spec.version !== undefined && option.short === "V")
      ) {
        throw invalid(`Duplicate CLI short option: "-${option.short}".`);
      }
      shortNames.add(option.short);
    }
    const type = option.type ?? "boolean";
    if (option.choices !== undefined && type !== "string") {
      throw invalid(`CLI choices require a string option: "--${option.name}".`);
    }
    if (option.default !== undefined) {
      const defaultType =
        typeof option.default === "boolean"
          ? "boolean"
          : typeof option.default === "number"
            ? "number"
            : "string";
      if (
        defaultType !== type ||
        (type === "number" && !Number.isFinite(option.default as number)) ||
        (option.choices !== undefined &&
          !option.choices.includes(option.default as string))
      ) {
        throw invalid(`Invalid CLI default for "--${option.name}".`);
      }
    }
    if (option.required === true && option.default !== undefined) {
      throw invalid(
        `CLI option "--${option.name}" cannot be both required and have a default.`,
      );
    }
  }
  const positionals = spec.positionals ?? [];
  let seenOptional = false;
  positionals.forEach((positional, index) => {
    if (!/^[a-z][a-z0-9_-]*$/.test(positional.name ?? "")) {
      throw invalid(`Invalid CLI argument name: "${String(positional.name)}".`);
    }
    if (positional.variadic === true && index !== positionals.length - 1) {
      throw invalid(`CLI variadic argument "${positional.name}" must be last.`);
    }
    if (positional.required === true && seenOptional) {
      throw invalid(
        `CLI required argument "${positional.name}" cannot follow an optional argument.`,
      );
    }
    if (positional.required !== true) seenOptional = true;
  });
}

const NUMBER_PATTERN = /^-?(0|[0-9]+)(\.[0-9]+)?([eE][+-]?[0-9]+)?$/;

export function parseCli(spec: CliSpec, argv: readonly string[]): CliResult {
  validateSpec(spec);
  const options = spec.options ?? [];
  const byLong = new Map(options.map((option) => [option.name, option]));
  const byShort = new Map(
    options.filter((o) => o.short !== undefined).map((o) => [o.short!, o]),
  );
  const values = new Map<string, boolean | string | number>();
  const positionals: string[] = [];
  let help = false;
  let version = false;
  let optionsEnded = false;

  const setValue = (option: CliOptionSpec, raw: string): void => {
    const type = option.type ?? "boolean";
    if (type === "number") {
      if (!NUMBER_PATTERN.test(raw) || !Number.isFinite(Number(raw))) {
        throw invalid(`Option "--${option.name}" must be a number.`);
      }
      values.set(option.name, Number(raw));
    } else {
      if (option.choices !== undefined && !option.choices.includes(raw)) {
        throw invalid(
          `Option "--${option.name}" must be one of: ${option.choices.join(", ")}.`,
        );
      }
      values.set(option.name, raw);
    }
  };

  let i = 0;
  while (i < argv.length) {
    const token = argv[i]!;
    i += 1;
    if (optionsEnded || token === "-" || !token.startsWith("-")) {
      positionals.push(token);
      continue;
    }
    if (token === "--") {
      optionsEnded = true;
      continue;
    }
    if (token.startsWith("--")) {
      const body = token.slice(2);
      const eq = body.indexOf("=");
      const name = eq === -1 ? body : body.slice(0, eq);
      const inlineValue = eq === -1 ? undefined : body.slice(eq + 1);
      if (name === "help") {
        if (inlineValue !== undefined) throw invalid('Option "--help" does not take a value.');
        help = true;
        continue;
      }
      if (spec.version !== undefined && name === "version") {
        if (inlineValue !== undefined) {
          throw invalid('Option "--version" does not take a value.');
        }
        version = true;
        continue;
      }
      let option = byLong.get(name);
      let negated = false;
      if (option === undefined && name.startsWith("no-")) {
        const candidate = byLong.get(name.slice(3));
        if (candidate !== undefined && (candidate.type ?? "boolean") === "boolean") {
          option = candidate;
          negated = true;
        }
      }
      if (option === undefined) throw invalid(`Unknown option: "--${name}".`);
      const type = option.type ?? "boolean";
      if (type === "boolean") {
        if (inlineValue !== undefined) {
          throw invalid(`Option "--${option.name}" does not take a value.`);
        }
        values.set(option.name, !negated);
      } else if (inlineValue !== undefined) {
        setValue(option, inlineValue);
      } else {
        const next = argv[i];
        if (next === undefined) throw invalid(`Option "--${option.name}" requires a value.`);
        i += 1;
        setValue(option, next);
      }
      continue;
    }
    // Short cluster.
    const cluster = token.slice(1);
    const first = cluster[0]!;
    if (/[0-9]/.test(first) && !byShort.has(first) && first !== "h") {
      positionals.push(token);
      continue;
    }
    let j = 0;
    while (j < cluster.length) {
      const char = cluster[j]!;
      if (char === "h") {
        help = true;
        j += 1;
        continue;
      }
      if (spec.version !== undefined && char === "V") {
        version = true;
        j += 1;
        continue;
      }
      const option = byShort.get(char);
      if (option === undefined) throw invalid(`Unknown option: "-${char}".`);
      const type = option.type ?? "boolean";
      if (type === "boolean") {
        values.set(option.name, true);
        j += 1;
      } else {
        const rest = cluster.slice(j + 1);
        if (rest !== "") {
          setValue(option, rest);
        } else {
          const next = argv[i];
          if (next === undefined) {
            throw invalid(`Option "--${option.name}" requires a value.`);
          }
          i += 1;
          setValue(option, next);
        }
        j = cluster.length;
      }
    }
  }

  if (!help && !version) {
    for (const option of options) {
      if (option.required === true && !values.has(option.name)) {
        throw invalid(`Missing required option: "--${option.name}".`);
      }
    }
    const positionalSpecs = spec.positionals ?? [];
    let cursor = 0;
    for (const positional of positionalSpecs) {
      if (positional.variadic === true) {
        const remaining = positionals.length - cursor;
        if (positional.required === true && remaining === 0) {
          throw invalid(`Missing required argument: "${positional.name}".`);
        }
        cursor = positionals.length;
      } else if (cursor < positionals.length) {
        cursor += 1;
      } else if (positional.required === true) {
        throw invalid(`Missing required argument: "${positional.name}".`);
      }
    }
    if (cursor < positionals.length) {
      throw invalid(`Unexpected argument: "${positionals[cursor]}".`);
    }
  }

  const resultOptions: Record<string, boolean | string | number> = {};
  for (const option of options) {
    if (values.has(option.name)) {
      resultOptions[option.name] = values.get(option.name)!;
    } else if (option.default !== undefined) {
      resultOptions[option.name] = option.default;
    } else if ((option.type ?? "boolean") === "boolean") {
      resultOptions[option.name] = false;
    }
  }
  return { options: resultOptions, positionals, help, version };
}

function positionalPlaceholder(positional: CliPositionalSpec): string {
  const inner = positional.variadic === true ? `${positional.name}...` : positional.name;
  return positional.required === true ? `<${inner}>` : `[${inner}]`;
}

function formatDefault(value: boolean | string | number): string {
  return String(value);
}

export function formatCliHelp(spec: CliSpec): string {
  validateSpec(spec);
  const options = spec.options ?? [];
  const positionals = spec.positionals ?? [];
  const usageParts = [`Usage: ${spec.name}`, "[options]"];
  for (const positional of positionals) usageParts.push(positionalPlaceholder(positional));
  const lines: string[] = [usageParts.join(" ")];
  if (spec.description !== undefined) {
    lines.push("", spec.description);
  }
  const rows: Array<[string, string]> = [];
  for (const option of options) {
    const type = option.type ?? "boolean";
    const placeholder = type === "boolean" ? "" : ` <${type}>`;
    const left =
      option.short !== undefined
        ? `  -${option.short}, --${option.name}${placeholder}`
        : `      --${option.name}${placeholder}`;
    const suffixes: string[] = [];
    if (option.default !== undefined) suffixes.push(`(default: ${formatDefault(option.default)})`);
    if (option.required === true) suffixes.push("(required)");
    if (option.choices !== undefined) suffixes.push(`(choices: ${option.choices.join(", ")})`);
    const description = option.description ?? "";
    const text =
      description !== "" && suffixes.length > 0
        ? `${description} ${suffixes.join(" ")}`
        : description + suffixes.join(" ");
    rows.push([left, text]);
  }
  rows.push(["  -h, --help", "Show this help"]);
  if (spec.version !== undefined) rows.push(["  -V, --version", "Show version"]);
  lines.push("", "Options:", ...renderRows(rows));
  if (positionals.length > 0) {
    const argumentRows: Array<[string, string]> = positionals.map((positional) => [
      `  ${positionalPlaceholder(positional)}`,
      positional.description ?? "",
    ]);
    lines.push("", "Arguments:", ...renderRows(argumentRows));
  }
  return lines.join("\n") + "\n";
}

function renderRows(rows: Array<[string, string]>): string[] {
  const width = Math.max(...rows.map(([left]) => left.length));
  return rows.map(([left, text]) => (text === "" ? left : `${left.padEnd(width)}  ${text}`));
}
