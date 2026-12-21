import { builtinRegistry, CapabilityRegistry } from "./capability.ts";
import { validateConfig, type AppConfig, type AppConfigInput } from "./config.ts";
import { KianError } from "./error.ts";
import { Logger, type LogSink } from "./log.ts";
import { Router, type KianResponse } from "./router.ts";

export type AppState = "created" | "configured" | "running" | "stopping" | "stopped";

export interface CreateAppOptions {
  logSink?: LogSink;
}

/**
 * App lifecycle: created -> configured -> running -> stopping -> stopped.
 * Illegal transitions return `app.invalid_state`; stop() is idempotent
 * from `stopping` and `stopped` (concurrent stop calls all succeed,
 * exactly one stopping->stopped transition; Amendment 3).
 */
export class App {
  readonly config: AppConfig;
  readonly logger: Logger;
  readonly router = new Router();
  readonly capabilities: CapabilityRegistry = builtinRegistry();
  #state: AppState = "created";
  readonly #history: AppState[] = ["created"];

  constructor(input: AppConfigInput, options: CreateAppOptions = {}) {
    this.config = validateConfig(input);
    this.logger = new Logger(this.config.logLevel, options.logSink);
    this.#transition("configured");
  }

  requireCapability(name: string): void {
    this.capabilities.require(name);
  }

  get state(): AppState {
    return this.#state;
  }

  get stateHistory(): readonly AppState[] {
    return [...this.#history];
  }

  #transition(next: AppState): void {
    this.#state = next;
    this.#history.push(next);
  }

  #invalidState(action: string): KianError {
    return new KianError(
      "app.invalid_state",
      `Cannot ${action} while app is "${this.#state}".`,
      { details: { action, state: this.#state } },
    );
  }

  start(): void {
    if (this.#state !== "configured") throw this.#invalidState("start");
    this.#transition("running");
    this.logger.info("app started", { name: this.config.name });
  }

  stop(): void {
    if (this.#state === "stopping" || this.#state === "stopped") return;
    if (this.#state !== "running") throw this.#invalidState("stop");
    this.#transition("stopping");
    this.#transition("stopped");
    this.logger.info("app stopped", { name: this.config.name });
  }

  async dispatch(input: {
    method: string;
    path: string;
    headers?: Readonly<Record<string, string>>;
    body?: string;
    requestId?: string;
  }): Promise<KianResponse> {
    if (this.#state !== "running") throw this.#invalidState("dispatch");
    return this.router.dispatch(input);
  }
}

export function createApp(input: AppConfigInput, options?: CreateAppOptions): App {
  return new App(input, options);
}
