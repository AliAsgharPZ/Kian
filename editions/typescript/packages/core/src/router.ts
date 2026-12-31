import { KianError } from "./error.ts";
import { resolveRequestId } from "./problem.ts";

export interface KianRequest {
  method: string;
  path: string;
  headers?: Readonly<Record<string, string>>;
  body?: string;
  params: Readonly<Record<string, string>>;
  /** Resolved request id (slice 5): valid supplied id propagated,
   * otherwise generated `req_` + 32 hex. Echoed as x-request-id. */
  requestId: string;
  /** String state bag shared by middleware + handler for one dispatch.
   *  Null-prototype in dispatch, so `__proto__` is an ordinary key. */
  context: Record<string, string>;
}

export interface KianResponse {
  status: number;
  headers: Record<string, string>;
  body: string;
}

export type Handler = (req: KianRequest) => KianResponse | Promise<KianResponse>;

export type Next = () => Promise<KianResponse>;

/** Onion middleware: call `next()` to continue, or return to short-circuit. */
export type Middleware = (
  req: KianRequest,
  next: Next,
) => KianResponse | Promise<KianResponse>;

export function jsonResponse(status: number, value: unknown): KianResponse {
  return {
    status,
    headers: { "content-type": "application/json" },
    body: JSON.stringify(value),
  };
}

interface Route {
  method: string;
  pattern: string;
  segments: string[];
  handler: Handler;
}

function segmentsOf(path: string): string[] {
  // Normalization (identical in both editions): query string stripped,
  // repeated/trailing slashes collapsed, paths case-sensitive.
  const clean = path.split("?")[0] as string;
  return clean.split("/").filter((s) => s !== "");
}

function shapeOf(segments: string[]): string {
  // Parameter names do not distinguish routes: /users/:id == /users/:userId.
  return segments.map((s) => (s.startsWith(":") ? ":" : s)).join("/");
}

function decodeParam(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

/** In-memory router: method + path pattern (`/users/:id`), no sockets. */
export class Router {
  readonly #routes: Route[] = [];
  readonly #middleware: Middleware[] = [];

  /** Register middleware; runs in registration order around matched routes. */
  use(middleware: Middleware): this {
    this.#middleware.push(middleware);
    return this;
  }

  add(method: string, pattern: string, handler: Handler): this {
    const m = method.toUpperCase();
    if (!pattern.startsWith("/")) {
      throw new KianError("route.not_found", `Route pattern must start with "/": ${pattern}`, {
        details: { pattern },
      });
    }
    const shape = shapeOf(segmentsOf(pattern));
    if (
      this.#routes.some((r) => r.method === m && shapeOf(r.segments) === shape)
    ) {
      throw new KianError("route.duplicate", `Duplicate route: ${m} ${pattern}`, {
        remediation: "Register each method + path pattern once.",
        details: { method: m, pattern },
      });
    }
    this.#routes.push({ method: m, pattern, segments: segmentsOf(pattern), handler });
    return this;
  }

  get(pattern: string, handler: Handler): this {
    return this.add("GET", pattern, handler);
  }
  post(pattern: string, handler: Handler): this {
    return this.add("POST", pattern, handler);
  }
  put(pattern: string, handler: Handler): this {
    return this.add("PUT", pattern, handler);
  }
  delete(pattern: string, handler: Handler): this {
    return this.add("DELETE", pattern, handler);
  }
  patch(pattern: string, handler: Handler): this {
    return this.add("PATCH", pattern, handler);
  }
  options(pattern: string, handler: Handler): this {
    return this.add("OPTIONS", pattern, handler);
  }

  async dispatch(input: {
    method: string;
    path: string;
    headers?: Readonly<Record<string, string>>;
    body?: string;
    requestId?: string;
  }): Promise<KianResponse> {
    const method = input.method.toUpperCase();
    const pathSegments = segmentsOf(input.path);
    const allowed: string[] = [];
    let best: { route: Route; params: Record<string, string>; paramsCount: number } | null =
      null;

    for (const route of this.#routes) {
      if (route.segments.length !== pathSegments.length) continue;
      // Null-prototype: a param named __proto__/constructor is ordinary.
      const params: Record<string, string> = Object.create(null);
      let matched = true;
      let paramsCount = 0;
      for (let i = 0; i < route.segments.length; i++) {
        const seg = route.segments[i] as string;
        const actual = pathSegments[i] as string;
        if (seg.startsWith(":")) {
          params[seg.slice(1)] = decodeParam(actual);
          paramsCount++;
        } else if (seg !== actual) {
          matched = false;
          break;
        }
      }
      if (!matched) continue;
      if (route.method !== method) {
        if (!allowed.includes(route.method)) allowed.push(route.method);
        continue;
      }
      // Static segments beat parameters; ties keep registration order.
      if (best === null || paramsCount < best.paramsCount) {
        best = { route, params, paramsCount };
      }
    }
    allowed.sort();

    if (best !== null) {
      const headerId = Object.entries(input.headers ?? {}).find(
        ([name]) => name.toLowerCase() === "x-request-id",
      )?.[1];
      const req: KianRequest = {
        method,
        path: input.path,
        headers: input.headers ?? {},
        body: input.body,
        params: best.params,
        requestId: resolveRequestId(input.requestId ?? headerId),
        // Null-prototype state bag: __proto__ is an ordinary key.
        context: Object.create(null),
      };
      const handler = best.route.handler;
      const run = async (index: number): Promise<KianResponse> => {
        if (index >= this.#middleware.length) return handler(req);
        const middleware = this.#middleware[index] as Middleware;
        let nextCalled = false;
        return middleware(req, async () => {
          if (nextCalled) {
            throw new KianError(
              "handler.error",
              "next() called multiple times.",
            );
          }
          nextCalled = true;
          return run(index + 1);
        });
      };
      try {
        return await run(0);
      } catch (err) {
        if (err instanceof KianError) throw err;
        throw new KianError("handler.error", "Handler failed.", { cause: err });
      }
    }

    if (allowed.length > 0) {
      throw new KianError(
        "route.method_not_allowed",
        `Method ${method} not allowed for ${input.path}. Allowed: ${allowed.join(", ")}`,
        { details: { method, path: input.path, allowedMethods: allowed.join(",") } },
      );
    }
    throw new KianError("route.not_found", `No route for ${method} ${input.path}.`, {
      details: { method, path: input.path },
    });
  }
}
