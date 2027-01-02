import { KianError } from "./error.ts";

/**
 * Slice 6: capability registry. What the host/runtime supports is
 * queryable; an unsupported capability is a clear structured error,
 * never a silent fallback. Observable behavior matches the Rust edition.
 */

export interface Capability {
  readonly name: string;
  readonly supported: boolean;
}

const NAME_PATTERN = /^[a-z][a-z0-9_-]*(\.[a-z][a-z0-9_-]*)*$/;

export function isValidCapabilityName(name: unknown): name is string {
  return typeof name === "string" && name.length <= 128 && NAME_PATTERN.test(name);
}

/** Capabilities every App reports as supported from birth. */
export const BUILTIN_CAPABILITIES: readonly string[] = [
  "config.profiles",
  "error.problem",
  "http.server",
  "schema.validation",
  "jobs.queue",
  "auth.core",
  "cache.memory",
  "rate.limit",
  "events.bus",
  "metrics.registry",
  "http.cors",
  "http.security_headers",
  "docs.openapi",
  "upload.multipart",
  "realtime.sse",
  "http.client",
  "http.static",
  "i18n.translator",
  "config.file",
  "cli.parser",
];

export class CapabilityRegistry {
  readonly #capabilities = new Map<string, boolean>();

  register(name: string, supported: boolean): void {
    if (!isValidCapabilityName(name)) {
      throw new KianError(
        "capability.invalid",
        `Invalid capability name: "${String(name)}".`,
        {
          remediation:
            'Use a lowercase dotted name like "http.server" (segments of [a-z0-9_-] starting with a letter, max 128 chars).',
          details: { capability: String(name) },
        },
      );
    }
    if (this.#capabilities.has(name)) {
      throw new KianError("capability.duplicate", `Capability "${name}" is already registered.`, {
        remediation: `Register "${name}" only once; check has("${name}") first.`,
        details: { capability: name },
      });
    }
    this.#capabilities.set(name, supported);
  }

  /** Unknown or invalid names read as unsupported; never throws. */
  has(name: string): boolean {
    return this.#capabilities.get(name) === true;
  }

  /** Unknown and registered-unsupported fail identically: no silent fallback. */
  require(name: string): void {
    if (!this.has(name)) {
      throw new KianError("capability.unsupported", `Capability "${name}" is not supported.`, {
        remediation: `Enable or install "${name}", or check has("${name}") before using it.`,
        details: { capability: name },
      });
    }
  }

  list(): Capability[] {
    return [...this.#capabilities.entries()]
      .map(([name, supported]) => ({ name, supported }))
      .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  }
}

export function builtinRegistry(): CapabilityRegistry {
  const registry = new CapabilityRegistry();
  for (const name of BUILTIN_CAPABILITIES) registry.register(name, true);
  return registry;
}
