import { KianError } from "./error.ts";

/**
 * Slice 20: internationalization. Locale normalization, fallback chains,
 * Accept-Language negotiation and a message translator with plural forms
 * and interpolation. Observable behavior matches the Rust edition.
 */

const LOCALE_PATTERN = /^[A-Za-z]{2,3}(-[A-Za-z0-9]{2,8})*$/;

export function normalizeLocale(input: string): string {
  const cleaned = typeof input === "string" ? input.trim().replace(/_/g, "-") : "";
  if (!LOCALE_PATTERN.test(cleaned)) {
    throw new KianError("i18n.invalid", `Invalid locale: "${String(input)}".`, {
      remediation: 'Use a locale like "en", "fa-IR" or "zh-Hans-CN".',
      details: { locale: String(input) },
    });
  }
  return cleaned
    .split("-")
    .map((part, index) => {
      if (index === 0) return part.toLowerCase();
      if (part.length === 2) return part.toUpperCase();
      if (part.length === 4) return part[0]!.toUpperCase() + part.slice(1).toLowerCase();
      return part.toLowerCase();
    })
    .join("-");
}

export function localeFallbackChain(locale: string): string[] {
  const parts = normalizeLocale(locale).split("-");
  const chain: string[] = [];
  for (let length = parts.length; length >= 1; length--) {
    chain.push(parts.slice(0, length).join("-"));
  }
  return chain;
}

export function negotiateLocale(
  header: string | null | undefined,
  available: readonly string[],
  defaultLocale: string,
): string {
  if (!Array.isArray(available) || available.length === 0) {
    throw new KianError("i18n.invalid", "Available locales must not be empty.");
  }
  const normalizedAvailable = available.map((entry) => normalizeLocale(entry));
  const normalizedDefault = normalizeLocale(defaultLocale);
  if (header === null || header === undefined || header.trim() === "") {
    return normalizedDefault;
  }
  interface Entry {
    tag: string;
    q: number;
    order: number;
  }
  const entries: Entry[] = [];
  header.split(",").forEach((raw, order) => {
    const segments = raw.split(";");
    const tag = (segments[0] ?? "").trim();
    if (tag === "") return;
    let q = 1;
    for (const segment of segments.slice(1)) {
      const eq = segment.indexOf("=");
      if (eq === -1) continue;
      const name = segment.slice(0, eq).trim().toLowerCase();
      if (name !== "q") continue;
      const value = segment.slice(eq + 1).trim();
      if (!/^(0(\.[0-9]+)?|1(\.0+)?)$/.test(value)) {
        q = -1;
        break;
      }
      q = Number(value);
    }
    if (q <= 0) return;
    if (tag !== "*") {
      try {
        normalizeLocale(tag);
      } catch {
        return;
      }
    }
    entries.push({ tag, q, order });
  });
  entries.sort((a, b) => b.q - a.q || a.order - b.order);
  for (const entry of entries) {
    if (entry.tag === "*") return normalizedDefault;
    for (const candidate of localeFallbackChain(entry.tag)) {
      if (normalizedAvailable.includes(candidate)) return candidate;
    }
    const language = normalizeLocale(entry.tag).split("-")[0];
    const prefixMatch = normalizedAvailable.find(
      (candidate) => candidate.split("-")[0] === language,
    );
    if (prefixMatch !== undefined) return prefixMatch;
  }
  return normalizedDefault;
}

export type MissingPolicy = "key" | "throw";

export interface TranslatorOptions {
  defaultLocale: string;
  catalogs: Readonly<Record<string, Readonly<Record<string, string>>>>;
  missing?: MissingPolicy;
}

export type TranslateParams = Readonly<Record<string, string | number>>;

export class Translator {
  readonly defaultLocale: string;
  readonly #catalogs = new Map<string, Map<string, string>>();
  readonly #missing: MissingPolicy;

  constructor(options: TranslatorOptions) {
    this.defaultLocale = normalizeLocale(options.defaultLocale);
    const missing = options.missing ?? "key";
    if (missing !== "key" && missing !== "throw") {
      throw new KianError("i18n.invalid", 'Missing policy must be "key" or "throw".');
    }
    this.#missing = missing;
    for (const [locale, messages] of Object.entries(options.catalogs ?? {})) {
      const normalized = normalizeLocale(locale);
      if (this.#catalogs.has(normalized)) {
        throw new KianError("i18n.invalid", `Duplicate locale catalog: "${normalized}".`, {
          details: { locale: normalized },
        });
      }
      const catalog = new Map<string, string>();
      for (const [key, message] of Object.entries(messages)) {
        if (key === "") {
          throw new KianError("i18n.invalid", "Message key must not be empty.");
        }
        if (typeof message !== "string") {
          throw new KianError("i18n.invalid", `Message "${key}" must be a string.`, {
            details: { key },
          });
        }
        catalog.set(key, message);
      }
      this.#catalogs.set(normalized, catalog);
    }
  }

  #lookupLocales(locale: string | undefined): { requested: string; locales: string[] } {
    const requested = locale === undefined ? this.defaultLocale : normalizeLocale(locale);
    const seen = new Set<string>();
    const locales: string[] = [];
    for (const candidate of [
      ...localeFallbackChain(requested),
      ...localeFallbackChain(this.defaultLocale),
    ]) {
      if (!seen.has(candidate)) {
        seen.add(candidate);
        locales.push(candidate);
      }
    }
    return { requested, locales };
  }

  t(key: string, params?: TranslateParams, locale?: string): string {
    const { requested, locales } = this.#lookupLocales(locale);
    const countValue = params?.["count"];
    const count =
      countValue === undefined
        ? undefined
        : typeof countValue === "number"
          ? countValue
          : Number(countValue);
    const hasCount = count !== undefined && Number.isFinite(count) && String(countValue).trim() !== "";
    for (const candidate of locales) {
      const catalog = this.#catalogs.get(candidate);
      if (catalog === undefined) continue;
      if (hasCount) {
        const pluralKey = count === 1 ? `${key}.one` : `${key}.other`;
        const plural = catalog.get(pluralKey);
        if (plural !== undefined) return interpolate(plural, params);
      }
      const message = catalog.get(key);
      if (message !== undefined) return interpolate(message, params);
    }
    if (this.#missing === "throw") {
      throw new KianError(
        "i18n.missing",
        `Missing translation: "${key}" for locale "${requested}".`,
        { details: { key, locale: requested } },
      );
    }
    return key;
  }

  has(key: string, locale?: string): boolean {
    const { locales } = this.#lookupLocales(locale);
    return locales.some((candidate) => this.#catalogs.get(candidate)?.has(key) === true);
  }

  locales(): string[] {
    return [...this.#catalogs.keys()].sort();
  }

  keys(): string[] {
    const all = new Set<string>();
    for (const catalog of this.#catalogs.values()) {
      for (const key of catalog.keys()) all.add(key);
    }
    return [...all].sort();
  }
}

function interpolate(message: string, params: TranslateParams | undefined): string {
  let result = "";
  let i = 0;
  while (i < message.length) {
    const char = message[i]!;
    if (char === "{" && message[i + 1] === "{") {
      result += "{";
      i += 2;
    } else if (char === "}" && message[i + 1] === "}") {
      result += "}";
      i += 2;
    } else if (char === "{") {
      const match = /^\{([A-Za-z0-9_]+)\}/.exec(message.slice(i));
      if (match === null) {
        result += char;
        i += 1;
      } else {
        const value = params?.[match[1]!];
        result += value === undefined ? match[0] : String(value);
        i += match[0].length;
      }
    } else {
      result += char;
      i += 1;
    }
  }
  return result;
}
