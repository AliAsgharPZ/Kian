import {
  createServer,
  type IncomingMessage,
  type Server,
  type ServerResponse,
} from "node:http";
import type { Socket } from "node:net";
import type { App } from "./app.ts";
import { KianError, type ErrorCode } from "./error.ts";
import type { KianResponse } from "./router.ts";

export interface ServeOptions {
  host?: string;
  port?: number;
  maxBodyBytes?: number;
  requestTimeoutMs?: number;
}

export type HttpServerOptions = ServeOptions;

export type HttpServerState = "listening" | "stopping" | "stopped";

/** A listening HTTP server adapter; stopping it does not stop the app. */
export interface HttpServer {
  readonly host: string;
  readonly port: number;
  readonly state: HttpServerState;
  stop(): Promise<void>;
}

interface ResolvedOptions {
  host: string;
  port: number;
  maxBodyBytes: number;
  requestTimeoutMs: number;
}

const MAX_HEADER_BYTES = 16384;
const MAX_HEADERS = 100;
/** Caps for maxBodyBytes / requestTimeoutMs (2^31 - 1, both editions). */
const MAX_OPTION_VALUE = 2147483647;
const SUPPORTED_METHODS: ReadonlySet<string> = new Set(["GET", "POST", "PUT", "DELETE"]);
const KNOWN_OPTION_KEYS: readonly string[] = [
  "host",
  "port",
  "maxBodyBytes",
  "requestTimeoutMs",
];
const HEADER_NAME_TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;

function invalidOption(key: string, expected: string): KianError {
  return new KianError("config.invalid", `Invalid config: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key, expected },
  });
}

/**
 * Validate serve options. Unknown keys, a non-string host and a port
 * above 65535 are TS-only rejections (the Rust edition's typed
 * ServerConfig cannot express them); every other rule is identical.
 * Validation order in serve(): config.invalid, then app.invalid_state,
 * then http.bind_failed.
 */
function validateOptions(input: unknown): ResolvedOptions {
  if (input === undefined) input = {};
  if (typeof input !== "object" || input === null || Array.isArray(input)) {
    throw invalidOption("options", "an object");
  }
  const raw = input as Record<string, unknown>;
  for (const key of Object.keys(raw)) {
    if (!KNOWN_OPTION_KEYS.includes(key)) {
      throw invalidOption(key, "a known serve option");
    }
  }
  const host = raw.host ?? "127.0.0.1";
  if (typeof host !== "string" || host.trim() === "") {
    throw invalidOption("host", "a non-empty string");
  }
  const port = raw.port ?? 0;
  if (typeof port !== "number" || !Number.isInteger(port) || port < 0 || port > 65535) {
    throw invalidOption("port", "an integer between 0 and 65535");
  }
  const maxBodyBytes = raw.maxBodyBytes ?? 1048576;
  if (
    typeof maxBodyBytes !== "number" ||
    !Number.isInteger(maxBodyBytes) ||
    maxBodyBytes <= 0 ||
    maxBodyBytes > MAX_OPTION_VALUE
  ) {
    throw invalidOption("maxBodyBytes", "an integer between 1 and 2147483647");
  }
  const requestTimeoutMs = raw.requestTimeoutMs ?? 30000;
  if (
    typeof requestTimeoutMs !== "number" ||
    !Number.isInteger(requestTimeoutMs) ||
    requestTimeoutMs <= 0 ||
    requestTimeoutMs > MAX_OPTION_VALUE
  ) {
    throw invalidOption(
      "requestTimeoutMs",
      "an integer between 1 and 2147483647",
    );
  }
  return { host, port, maxBodyBytes, requestTimeoutMs };
}

interface ErrorSpec {
  status: number;
  code: ErrorCode;
  message: string;
  allow?: string;
}

const STATUS_BY_CODE: Partial<Record<ErrorCode, number>> = {
  "route.not_found": 404,
  "route.method_not_allowed": 405,
  "validation.failed": 422,
  "app.invalid_state": 503,
  "handler.error": 500,
  "config.invalid": 500,
  "schema.invalid": 500,
  "http.bad_request": 400,
  "http.method_not_supported": 501,
  "http.payload_too_large": 413,
  "http.headers_too_large": 431,
  "http.request_timeout": 408,
};

const BAD_REQUEST_MESSAGES: ReadonlySet<string> = new Set([
  "Malformed HTTP request.",
  "Chunked transfer-encoding is not supported.",
  "Transfer-encoding is not supported.",
  "Invalid Content-Length.",
  "Request body is not valid UTF-8.",
  'Request target must start with "/".',
  // Extractor errors (slice 4): code + message on the wire, details never.
  "Invalid query string.",
  "Request body must be valid JSON.",
]);

/**
 * Wire messages are normative: handler.error never leaks its cause and
 * http.* messages are the exact contract strings; `details` never goes
 * on the wire. Other codes (config/schema/unknown included) keep their
 * own code and message at status 500 unless mapped above.
 */
function wireMessage(err: KianError): string {
  switch (err.code) {
    case "handler.error":
      return "Handler failed.";
    case "http.payload_too_large":
      return "Request body is too large.";
    case "http.headers_too_large":
      return "Request headers are too large.";
    case "http.request_timeout":
      return "Request timed out.";
    case "http.bad_request":
      return BAD_REQUEST_MESSAGES.has(err.message)
        ? err.message
        : "Malformed HTTP request.";
    default:
      return err.message;
  }
}

function specFromError(err: unknown): ErrorSpec {
  if (err instanceof KianError) {
    const spec: ErrorSpec = {
      status: STATUS_BY_CODE[err.code] ?? 500,
      code: err.code,
      message: wireMessage(err),
    };
    if (err.code === "route.method_not_allowed") {
      const allowed = err.details.allowedMethods;
      if (allowed !== undefined && allowed !== "") {
        spec.allow = allowed
          .split(",")
          .map((m) => m.trim())
          .filter((m) => m !== "")
          .join(", ");
      }
    }
    return spec;
  }
  return { status: 500, code: "handler.error", message: "Handler failed." };
}

function badRequest(message = "Malformed HTTP request."): ErrorSpec {
  return { status: 400, code: "http.bad_request", message };
}

interface RequestHead {
  method: string;
  target: string;
  httpVersion: string;
  rawHeaders: string[];
}

/**
 * Size of the header block (request line + header lines + blank line),
 * reconstructed from the parsed request. Node's own maxHeaderSize counts
 * header names/values only, so this check catches blocks that exceed the
 * limit through line overhead; node still rejects very large blocks first
 * via clientError (HPE_HEADER_OVERFLOW).
 */
function headerBlockBytes(head: RequestHead): number {
  let total =
    head.method.length + 1 + head.target.length + 1 + "HTTP/".length +
    head.httpVersion.length + 2 + 2;
  for (let i = 0; i + 1 < head.rawHeaders.length; i += 2) {
    const name = head.rawHeaders[i] as string;
    const value = head.rawHeaders[i + 1] as string;
    total += name.length + 2 + value.length + 2;
  }
  return total;
}

/** Standard reason-phrase table (identical in both editions); a status
 * outside the table reads "Unknown". */
const REASON_PHRASES: Readonly<Record<number, string>> = {
  200: "OK",
  201: "Created",
  202: "Accepted",
  203: "Non-Authoritative Information",
  204: "No Content",
  205: "Reset Content",
  206: "Partial Content",
  207: "Multi-Status",
  208: "Already Reported",
  226: "IM Used",
  300: "Multiple Choices",
  301: "Moved Permanently",
  302: "Found",
  303: "See Other",
  304: "Not Modified",
  305: "Use Proxy",
  307: "Temporary Redirect",
  308: "Permanent Redirect",
  400: "Bad Request",
  401: "Unauthorized",
  402: "Payment Required",
  403: "Forbidden",
  404: "Not Found",
  405: "Method Not Allowed",
  406: "Not Acceptable",
  407: "Proxy Authentication Required",
  408: "Request Timeout",
  409: "Conflict",
  410: "Gone",
  411: "Length Required",
  412: "Precondition Failed",
  413: "Payload Too Large",
  414: "URI Too Long",
  415: "Unsupported Media Type",
  416: "Range Not Satisfiable",
  417: "Expectation Failed",
  418: "I'm a Teapot",
  421: "Misdirected Request",
  422: "Unprocessable Entity",
  423: "Locked",
  424: "Failed Dependency",
  425: "Too Early",
  426: "Upgrade Required",
  428: "Precondition Required",
  429: "Too Many Requests",
  431: "Request Header Fields Too Large",
  451: "Unavailable For Legal Reasons",
  500: "Internal Server Error",
  501: "Not Implemented",
  502: "Bad Gateway",
  503: "Service Unavailable",
  504: "Gateway Timeout",
  505: "HTTP Version Not Supported",
  506: "Variant Also Negotiates",
  507: "Insufficient Storage",
  508: "Loop Detected",
  509: "Bandwidth Limit Exceeded",
  510: "Not Extended",
  511: "Network Authentication Required",
};

interface ConnectionState {
  socket: Socket;
  timer: NodeJS.Timeout | null;
  reapTimer: NodeJS.Timeout | null;
  requestSeen: boolean;
  complete: boolean;
  responded: boolean;
  inFlight: boolean;
  headerChunks: Buffer[];
  headerBuffered: number;
  headerDone: boolean;
  headerTooLarge: boolean;
  /** Raw header block (latin1, incl. final CRLFCRLF) for strict checks. */
  headerRaw: string | null;
}

/**
 * Strict parser rules node:http does not enforce for us, checked against
 * the raw header block: HTTP/1.1 only, CRLF only, no space before the
 * colon, Host required, at most 100 headers, ASCII header values.
 * Returns the error to send, or null when the head is acceptable.
 */
function headersTooLarge(): ErrorSpec {
  return {
    status: 431,
    code: "http.headers_too_large",
    message: "Request headers are too large.",
  };
}

/** Request line: token method, ASCII origin-form target (a raw byte of
 * 0x80 or above or a control in the target is malformed — lock 10;
 * percent-encoded targets are unaffected), HTTP/1.1 only. */
function validateRequestLine(line: string): ErrorSpec | null {
  const parts = line.split(" ");
  if (parts.length !== 3 || parts.some((part) => part === "")) {
    return badRequest();
  }
  if (!HEADER_NAME_TOKEN.test(parts[0] as string)) return badRequest();
  const target = parts[1] as string;
  for (let i = 0; i < target.length; i++) {
    const code = target.charCodeAt(i);
    if (code > 127 || code === 127 || code < 32) return badRequest();
  }
  if (parts[2] !== "HTTP/1.1") return badRequest();
  return null;
}

/** One header line; returns lowercased name + trimmed value, or null. */
function headerLine(line: string): { name: string; value: string } | null {
  if (line === "" || line.startsWith(" ") || line.startsWith("\t")) {
    return null;
  }
  const colon = line.indexOf(":");
  if (colon < 0) return null;
  const name = line.slice(0, colon);
  if (!HEADER_NAME_TOKEN.test(name)) return null;
  const value = line.slice(colon + 1).replace(/^[ \t]+|[ \t]+$/g, "");
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    if (code > 127 || code === 127 || (code < 32 && code !== 9)) {
      return null;
    }
  }
  return { name: name.toLowerCase(), value };
}

/** Content-Length digit string (leading zeros OK) above the cap? String
 * comparison, so absurdly long digit strings read as too large, never
 * as a wrapped or infinite number. */
function contentLengthTooLarge(digits: string, maxBodyBytes: number): boolean {
  const normalized = digits.replace(/^0+/, "") || "0";
  const cap = String(maxBodyBytes);
  return (
    normalized.length > cap.length ||
    (normalized.length === cap.length && normalized > cap)
  );
}

/**
 * Amendment 3 wire-order judgment, identical in both editions and applied
 * to complete heads and to the complete lines of a partial head alike:
 * request-line syntax -> target -> method, then header lines in wire
 * order (101st line -> 431 before its syntax; each of the first 100:
 * syntax, then that line's TE/CL semantics). Missing Host is judged only
 * on a complete head. Bare CR/LF and byte overflow are judged by the
 * caller before this, in that order (overflow first).
 */
function judgeHeadLines(
  lines: string[],
  complete: boolean,
  maxBodyBytes: number,
): ErrorSpec | null {
  if (lines.length === 0) return complete ? badRequest() : null;
  const requestLine = lines[0] as string;
  const requestError = validateRequestLine(requestLine);
  if (requestError !== null) return requestError;
  const [method, target] = requestLine.split(" ") as [string, string, string];
  if (!target.startsWith("/")) {
    return badRequest('Request target must start with "/".');
  }
  if (!SUPPORTED_METHODS.has(method)) {
    return {
      status: 501,
      code: "http.method_not_supported",
      message: `Method ${method} is not supported.`,
    };
  }
  let hostSeen = false;
  let contentLengthSeen = false;
  const headerLines = lines.slice(1);
  for (let i = 0; i < headerLines.length; i++) {
    if (i >= MAX_HEADERS) return headersTooLarge();
    const header = headerLine(headerLines[i] as string);
    if (header === null) return badRequest();
    if (header.name === "host") hostSeen = true;
    if (header.name === "transfer-encoding") {
      const tokens = header.value.split(",").map((t) => t.trim().toLowerCase());
      return badRequest(
        tokens.includes("chunked")
          ? "Chunked transfer-encoding is not supported."
          : "Transfer-encoding is not supported.",
      );
    }
    if (header.name === "content-length") {
      if (contentLengthSeen || !/^\d+$/.test(header.value)) {
        return badRequest("Invalid Content-Length.");
      }
      contentLengthSeen = true;
      if (contentLengthTooLarge(header.value, maxBodyBytes)) {
        return {
          status: 413,
          code: "http.payload_too_large",
          message: "Request body is too large.",
        };
      }
    }
  }
  if (complete && !hostSeen) return badRequest();
  return null;
}

function hasBareCrLf(raw: string, allowTrailingCr: boolean): boolean {
  const stripped = raw.replaceAll("\r\n", "");
  if (stripped.includes("\n")) return true;
  const cr = stripped.indexOf("\r");
  if (cr < 0) return false;
  // A CR as the very last buffered byte may pair with LF in the next chunk.
  return !(allowTrailingCr && cr === stripped.length - 1);
}

function validateRawHead(
  state: ConnectionState,
  maxBodyBytes: number,
): ErrorSpec | null {
  const raw = state.headerRaw;
  if (raw === null) return badRequest();
  if (hasBareCrLf(raw, false)) return badRequest();
  const lines = raw.slice(0, -4).split("\r\n");
  return judgeHeadLines(lines, true, maxBodyBytes);
}

/**
 * Locks 9 + Amendment 3: before the header block completes, complete
 * lines are judged in wire order (syntax, target/method, count, TE/CL
 * semantics), so a stalled client gets the locked error for the defect
 * already visible, not the request timeout. Only complete
 * CRLF-terminated lines are judged; a partial last line is not (bare
 * CR/LF inside it is, except a trailing CR awaiting its LF).
 */
function validatePartialHead(
  buffered: Buffer,
  maxBodyBytes: number,
): ErrorSpec | null {
  const raw = buffered.toString("latin1");
  if (hasBareCrLf(raw, true)) return badRequest();
  const lines = raw.split("\r\n");
  const complete = lines.slice(0, -1);
  if (complete.length === 0) return null;
  return judgeHeadLines(complete, false, maxBodyBytes);
}

class KianHttpServer implements HttpServer {
  readonly #app: App;
  readonly #options: ResolvedOptions;
  readonly #server: Server;
  readonly #connections = new Map<Socket, ConnectionState>();
  #host: string;
  #port: number;
  #state: HttpServerState = "stopped";
  #inFlight = 0;
  #stopPromise: Promise<void> | null = null;
  readonly #drainWaiters = new Set<() => void>();

  constructor(app: App, options: ResolvedOptions) {
    this.#app = app;
    this.#options = options;
    this.#host = options.host;
    this.#port = options.port;
    this.#server = createServer(
      { maxHeaderSize: MAX_HEADER_BYTES, requireHostHeader: false },
      (req, res) => {
        void this.#handleRequest(req, res, false);
      },
    );
    // Our own per-connection deadline replaces node's header/request
    // timeouts: the complete request must arrive within requestTimeoutMs
    // of accept, but handler execution is not bounded by it.
    this.#server.headersTimeout = 0;
    this.#server.requestTimeout = 0;
    this.#server.timeout = 0;
    this.#server.on("connection", (socket) => this.#onConnection(socket));
    this.#server.on("checkContinue", (req, res) => {
      void this.#handleRequest(req, res, true);
    });
    this.#server.on("checkExpectation", (req, res) => {
      void this.#handleRequest(req, res, false);
    });
    this.#server.on("connect", (req, socket) => {
      this.#handleConnect(req, socket as Socket);
    });
    this.#server.on("upgrade", (req, socket, head) => {
      void this.#handleUpgrade(req, socket as Socket, head);
    });
    this.#server.on("clientError", (err, socket) => {
      this.#handleClientError(err, socket as Socket);
    });
  }

  get host(): string {
    return this.#host;
  }

  get port(): number {
    return this.#port;
  }

  get state(): HttpServerState {
    return this.#state;
  }

  async listen(): Promise<void> {
    const { host, port } = this.#options;
    try {
      await new Promise<void>((resolve, reject) => {
        const onError = (err: Error): void => reject(err);
        this.#server.once("error", onError);
        try {
          this.#server.listen(port, host, () => {
            this.#server.removeListener("error", onError);
            resolve();
          });
        } catch (err) {
          this.#server.removeListener("error", onError);
          reject(err instanceof Error ? err : new Error(String(err)));
        }
      });
    } catch (err) {
      throw new KianError("http.bind_failed", `Failed to bind ${host}:${port}.`, {
        cause: err,
        remediation: "Choose a free host and port.",
        details: { host, port: String(port) },
      });
    }
    // After a successful bind, server errors must never crash the app.
    this.#server.on("error", (err) => {
      this.#app.logger.error("http server error", { message: err.message });
    });
    const address = this.#server.address();
    if (address !== null && typeof address === "object") {
      this.#port = address.port;
    }
    this.#state = "listening";
    this.#app.logger.info("http listening", { host: this.#host, port: this.#port });
  }

  stop(): Promise<void> {
    if (this.#stopPromise !== null) return this.#stopPromise;
    this.#state = "stopping";
    this.#stopPromise = this.#doStop();
    return this.#stopPromise;
  }

  async #doStop(): Promise<void> {
    const closed = new Promise<void>((resolve) => {
      try {
        this.#server.close(() => resolve());
      } catch {
        resolve();
      }
    });
    if (this.#inFlight > 0) {
      let timer: NodeJS.Timeout | undefined;
      const timedOut = new Promise<void>((resolve) => {
        timer = setTimeout(resolve, this.#app.config.shutdownTimeoutMs);
      });
      await Promise.race([this.#waitForDrain(), timedOut]);
      if (timer !== undefined) clearTimeout(timer);
    }
    // Idle/partial connections are not in-flight; anything still open after
    // the drain window is force-closed.
    for (const state of [...this.#connections.values()]) {
      this.#clearTimers(state);
      state.socket.destroy();
    }
    await closed;
    this.#state = "stopped";
    this.#app.logger.info("http stopped", { host: this.#host, port: this.#port });
  }

  #waitForDrain(): Promise<void> {
    if (this.#inFlight === 0) return Promise.resolve();
    return new Promise((resolve) => {
      this.#drainWaiters.add(resolve);
    });
  }

  #finishRequest(state: ConnectionState): void {
    if (!state.inFlight) return;
    state.inFlight = false;
    this.#inFlight--;
    if (this.#inFlight === 0) {
      const waiters = [...this.#drainWaiters];
      this.#drainWaiters.clear();
      for (const resolve of waiters) resolve();
    }
  }

  #clearTimers(state: ConnectionState): void {
    if (state.timer !== null) {
      clearTimeout(state.timer);
      state.timer = null;
    }
    if (state.reapTimer !== null) {
      clearTimeout(state.reapTimer);
      state.reapTimer = null;
    }
  }

  #onConnection(socket: Socket): ConnectionState {
    const state: ConnectionState = {
      socket,
      timer: null,
      reapTimer: null,
      requestSeen: false,
      complete: false,
      responded: false,
      inFlight: false,
      headerChunks: [],
      headerBuffered: 0,
      headerDone: false,
      headerTooLarge: false,
      headerRaw: null,
    };
    this.#connections.set(socket, state);
    // Count the raw header block ourselves: node's maxHeaderSize counts
    // header names/values only, so whitespace padding would slip past it.
    // prependListener runs before the HTTP parser sees the chunk.
    socket.prependListener("data", (chunk: Buffer) => {
      this.#onSocketData(state, chunk);
    });
    state.timer = setTimeout(() => {
      state.timer = null;
      if (state.complete || state.responded) return;
      this.#writeError(state, {
        status: 408,
        code: "http.request_timeout",
        message: "Request timed out.",
      });
    }, this.#options.requestTimeoutMs);
    socket.on("error", () => {
      // Socket errors are followed by close; nothing to report per request.
    });
    socket.on("close", () => {
      this.#clearTimers(state);
      this.#connections.delete(socket);
      this.#finishRequest(state);
    });
    return state;
  }

  #onSocketData(state: ConnectionState, chunk: Buffer): void {
    if (state.headerDone) return;
    const needed = MAX_HEADER_BYTES + 4 - state.headerBuffered;
    if (needed > 0) {
      const slice = chunk.subarray(0, needed);
      state.headerChunks.push(slice);
      state.headerBuffered += slice.length;
    }
    const buffered = Buffer.concat(state.headerChunks);
    const terminator = buffered.indexOf("\r\n\r\n");
    if (terminator >= 0) {
      state.headerDone = true;
      state.headerTooLarge = terminator + 4 > MAX_HEADER_BYTES;
      state.headerRaw = buffered
        .subarray(0, terminator + 4)
        .toString("latin1");
      // Judge the complete head on the raw bytes before node's parser
      // can pre-empt the Amendment 3 wire order (e.g. its invalid
      // Content-Length rejection vs an unsupported method). Byte
      // overflow outranks content judgment in the same chunk.
      if (!state.headerTooLarge && !state.requestSeen && !state.responded) {
        const headError = validateRawHead(state, this.#options.maxBodyBytes);
        if (headError !== null) {
          state.headerChunks = [];
          this.#writeError(state, headError);
          return;
        }
      }
    } else if (state.headerBuffered > MAX_HEADER_BYTES) {
      state.headerDone = true;
      state.headerTooLarge = true;
    } else {
      // Header block incomplete: judge complete lines now (lock 9), so
      // a broken request line or the 101st header gets its locked error
      // immediately, not the request timeout.
      const partialError = validatePartialHead(buffered, this.#options.maxBodyBytes);
      if (partialError !== null && !state.requestSeen && !state.responded) {
        state.headerDone = true;
        state.headerChunks = [];
        this.#writeError(state, partialError);
      }
      return;
    }
    state.headerChunks = [];
    if (state.headerTooLarge && !state.requestSeen && !state.responded) {
      this.#writeError(state, {
        status: 431,
        code: "http.headers_too_large",
        message: "Request headers are too large.",
      });
    }
  }

  #stateFor(socket: Socket): ConnectionState {
    return this.#connections.get(socket) ?? this.#onConnection(socket);
  }

  /** Mark the first (and only) request on this connection as in-flight. */
  #beginRequest(state: ConnectionState): boolean {
    if (state.requestSeen) return false;
    state.requestSeen = true;
    // A response may already have been sent before the parser handed us
    // the request (oversized headers, request timeout); that request is
    // not in-flight and must not be dispatched.
    if (!state.responded) {
      state.inFlight = true;
      this.#inFlight++;
    }
    return true;
  }

  /**
   * Write the final response directly to the socket. This keeps the wire
   * format exact (content-length, connection: close, no implicit Date,
   * body present for HEAD/1xx error and handler responses alike) instead
   * of depending on node:http response quirks.
   */
  #writeResponse(
    state: ConnectionState,
    status: number,
    headers: Array<[string, string]>,
    body: Buffer,
  ): void {
    if (state.responded) return;
    state.responded = true;
    if (state.timer !== null) {
      clearTimeout(state.timer);
      state.timer = null;
    }
    const { socket } = state;
    if (socket.destroyed || !socket.writable) {
      this.#finishRequest(state);
      return;
    }
    const reason = REASON_PHRASES[status] ?? "Unknown";
    let head = `HTTP/1.1 ${status} ${reason}\r\n`;
    for (const [name, value] of headers) {
      head += `${name}: ${value}\r\n`;
    }
    head += `content-length: ${body.length}\r\nconnection: close\r\n\r\n`;
    socket.end(Buffer.concat([Buffer.from(head, "utf8"), body]), () => {
      this.#finishRequest(state);
      // Reap half-open sockets whose peer never closes its side.
      state.reapTimer = setTimeout(() => socket.destroy(), 5000);
      state.reapTimer.unref();
    });
  }

  #writeError(state: ConnectionState, spec: ErrorSpec): void {
    const headers: Array<[string, string]> = [["content-type", "application/json"]];
    if (spec.allow !== undefined && spec.allow !== "") {
      headers.push(["allow", spec.allow]);
    }
    const body = Buffer.from(
      JSON.stringify({ error: { code: spec.code, message: spec.message } }),
      "utf8",
    );
    this.#writeResponse(state, spec.status, headers, body);
  }

  async #handleRequest(
    req: IncomingMessage,
    res: ServerResponse,
    isContinue: boolean,
  ): Promise<void> {
    const state = this.#stateFor(req.socket);
    req.on("error", () => {});
    res.on("error", () => {});
    if (!this.#beginRequest(state)) {
      // One request per connection: pipelined requests get no response;
      // the socket closes after the first response.
      return;
    }
    const head: RequestHead = {
      method: req.method ?? "",
      target: req.url ?? "",
      httpVersion: req.httpVersion,
      rawHeaders: req.rawHeaders,
    };
    await this.#process(
      state,
      head,
      (expected) => readRequestBody(req, expected),
      isContinue
        ? () => {
            try {
              res.writeContinue();
            } catch {
              // Peer went away; body read will settle via close/error.
            }
          }
        : undefined,
    );
  }

  #handleConnect(req: IncomingMessage, socket: Socket): void {
    const state = this.#stateFor(socket);
    if (!this.#beginRequest(state)) {
      socket.destroy();
      return;
    }
    const head: RequestHead = {
      method: req.method ?? "CONNECT",
      target: req.url ?? "",
      httpVersion: req.httpVersion,
      rawHeaders: req.rawHeaders,
    };
    if (state.headerTooLarge || headerBlockBytes(head) > MAX_HEADER_BYTES) {
      this.#writeError(state, {
        status: 431,
        code: "http.headers_too_large",
        message: "Request headers are too large.",
      });
      return;
    }
    const rawError = validateRawHead(state, this.#options.maxBodyBytes);
    if (rawError !== null) {
      this.#writeError(state, rawError);
      return;
    }
    if (!head.target.startsWith("/")) {
      this.#writeError(state, badRequest('Request target must start with "/".'));
      return;
    }
    this.#writeError(state, {
      status: 501,
      code: "http.method_not_supported",
      message: `Method ${head.method} is not supported.`,
    });
  }

  async #handleUpgrade(
    req: IncomingMessage,
    socket: Socket,
    headBuffer: Buffer,
  ): Promise<void> {
    const state = this.#stateFor(socket);
    if (!this.#beginRequest(state)) {
      socket.destroy();
      return;
    }
    const head: RequestHead = {
      method: req.method ?? "",
      target: req.url ?? "",
      httpVersion: req.httpVersion,
      rawHeaders: req.rawHeaders,
    };
    await this.#process(
      state,
      head,
      (expected) => readSocketBody(socket, headBuffer, expected),
      () => {
        if (!socket.destroyed && socket.writable) {
          socket.write("HTTP/1.1 100 Continue\r\n\r\n");
        }
      },
    );
  }

  #handleClientError(err: Error, socket: Socket): void {
    const state = this.#stateFor(socket);
    // If a request was already handed to us, that path owns the response;
    // parse errors from pipelined garbage must not steal it.
    if (state.requestSeen || state.responded) return;
    if (socket.destroyed || !socket.writable) {
      socket.destroy();
      return;
    }
    if (state.headerTooLarge) {
      this.#writeError(state, {
        status: 431,
        code: "http.headers_too_large",
        message: "Request headers are too large.",
      });
      return;
    }
    // Strict-head violations keep their contract error even when node's
    // parser rejected the request before handing it to us.
    const rawError =
      state.headerRaw !== null
        ? validateRawHead(state, this.#options.maxBodyBytes)
        : null;
    this.#writeError(state, rawError ?? specFromClientError(err));
  }

  async #process(
    state: ConnectionState,
    head: RequestHead,
    readBody: (expected: number) => Promise<Buffer>,
    writeContinue: (() => void) | undefined,
  ): Promise<void> {
    try {
      if (state.responded) return;
      if (state.headerTooLarge || headerBlockBytes(head) > MAX_HEADER_BYTES) {
        this.#writeError(state, {
          status: 431,
          code: "http.headers_too_large",
          message: "Request headers are too large.",
        });
        return;
      }
      const rawError = validateRawHead(state, this.#options.maxBodyBytes);
      if (rawError !== null) {
        this.#writeError(state, rawError);
        return;
      }
      // Origin-form target only: absolute-form and `OPTIONS *` are 400,
      // checked before the method (lowercase `get /` is still 501).
      if (!head.target.startsWith("/")) {
        this.#writeError(state, badRequest('Request target must start with "/".'));
        return;
      }
      if (!SUPPORTED_METHODS.has(head.method)) {
        this.#writeError(state, {
          status: 501,
          code: "http.method_not_supported",
          message: `Method ${head.method} is not supported.`,
        });
        return;
      }

      const headers = new Map<string, string[]>();
      const contentLengths: string[] = [];
      const transferEncodings: string[] = [];
      for (let i = 0; i + 1 < head.rawHeaders.length; i += 2) {
        const name = (head.rawHeaders[i] as string).toLowerCase();
        const value = head.rawHeaders[i + 1] as string;
        const existing = headers.get(name);
        if (existing === undefined) headers.set(name, [value]);
        else existing.push(value);
        if (name === "content-length") contentLengths.push(value);
        if (name === "transfer-encoding") transferEncodings.push(value);
      }

      if (transferEncodings.length > 0) {
        const tokens = transferEncodings
          .join(",")
          .split(",")
          .map((t) => t.trim().toLowerCase());
        this.#writeError(
          state,
          badRequest(
            tokens.includes("chunked")
              ? "Chunked transfer-encoding is not supported."
              : "Transfer-encoding is not supported.",
          ),
        );
        return;
      }

      let contentLength = 0;
      if (contentLengths.length > 1) {
        this.#writeError(state, badRequest("Invalid Content-Length."));
        return;
      }
      if (contentLengths.length === 1) {
        const rawLength = contentLengths[0] as string;
        if (!/^\d+$/.test(rawLength)) {
          this.#writeError(state, badRequest("Invalid Content-Length."));
          return;
        }
        contentLength = Number(rawLength);
        if (contentLength > this.#options.maxBodyBytes) {
          this.#writeError(state, {
            status: 413,
            code: "http.payload_too_large",
            message: "Request body is too large.",
          });
          return;
        }
      }

      const expect = headers.get("expect")?.join(", ").trim().toLowerCase();
      if (expect === "100-continue" && writeContinue !== undefined) {
        writeContinue();
      }

      let body: string | undefined;
      if (contentLength > 0) {
        let bytes: Buffer;
        try {
          bytes = await readBody(contentLength);
        } catch {
          // Timeout already responded, or the peer went away mid-body.
          if (!state.responded && !state.socket.destroyed && state.socket.writable) {
            this.#writeError(state, badRequest());
          } else {
            this.#finishRequest(state);
          }
          return;
        }
        if (state.responded) return;
        state.complete = true;
        if (state.timer !== null) {
          clearTimeout(state.timer);
          state.timer = null;
        }
        try {
          // ignoreBOM: a leading U+FEFF is data, never stripped, so the
          // JSON extractor rejects it exactly like Rust (Cue, msg 368).
          body = new TextDecoder("utf-8", {
            fatal: true,
            ignoreBOM: true,
          }).decode(bytes);
        } catch {
          this.#writeError(state, badRequest("Request body is not valid UTF-8."));
          return;
        }
      } else {
        state.complete = true;
        if (state.timer !== null) {
          clearTimeout(state.timer);
          state.timer = null;
        }
      }

      const headerRecord: Record<string, string> = Object.fromEntries(
        [...headers.entries()].map(([name, values]) => [name, values.join(", ")]),
      );

      let response: KianResponse;
      try {
        response = await this.#app.dispatch({
          method: head.method,
          path: head.target,
          headers: headerRecord,
          body,
        });
      } catch (err) {
        this.#writeError(state, specFromError(err));
        return;
      }
      if (state.responded) return;

      const validated = validateHandlerResponse(response);
      if (validated === null) {
        this.#writeError(state, {
          status: 500,
          code: "handler.error",
          message: "Handler failed.",
        });
        return;
      }
      this.#writeResponse(state, validated.status, validated.headers, validated.body);
    } catch {
      if (!state.responded) {
        this.#writeError(state, {
          status: 500,
          code: "handler.error",
          message: "Handler failed.",
        });
      }
    }
  }
}

function readRequestBody(req: IncomingMessage, expected: number): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    let total = 0;
    let settled = false;
    const fail = (): void => {
      if (settled) return;
      settled = true;
      reject(new Error("request body aborted"));
    };
    req.on("data", (chunk: Buffer) => {
      chunks.push(chunk);
      total += chunk.length;
      if (total >= expected && !settled) {
        settled = true;
        resolve(Buffer.concat(chunks).subarray(0, expected));
      }
    });
    req.on("end", () => {
      if (settled) return;
      settled = true;
      if (total >= expected) resolve(Buffer.concat(chunks).subarray(0, expected));
      else reject(new Error("request body ended early"));
    });
    req.on("aborted", fail);
    req.on("error", fail);
    req.on("close", () => {
      if (total < expected) fail();
    });
  });
}

function readSocketBody(
  socket: Socket,
  headBuffer: Buffer,
  expected: number,
): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [headBuffer];
    let total = headBuffer.length;
    let settled = false;
    const cleanup = (): void => {
      socket.removeListener("data", onData);
      socket.removeListener("error", fail);
      socket.removeListener("close", fail);
    };
    const succeed = (): void => {
      if (settled) return;
      settled = true;
      cleanup();
      resolve(Buffer.concat(chunks).subarray(0, expected));
    };
    const fail = (): void => {
      if (settled) return;
      settled = true;
      cleanup();
      reject(new Error("request body aborted"));
    };
    const onData = (chunk: Buffer): void => {
      chunks.push(chunk);
      total += chunk.length;
      if (total >= expected) succeed();
    };
    if (total >= expected) {
      succeed();
      return;
    }
    socket.on("data", onData);
    socket.on("error", fail);
    socket.on("close", fail);
    socket.resume();
  });
}

interface ValidatedResponse {
  status: number;
  headers: Array<[string, string]>;
  body: Buffer;
}

function validateHandlerResponse(response: KianResponse): ValidatedResponse | null {
  if (typeof response !== "object" || response === null || Array.isArray(response)) {
    return null;
  }
  const { status, headers, body } = response as {
    status: unknown;
    headers: unknown;
    body: unknown;
  };
  // Handler status range is 200..599; 1xx is a handler error.
  if (typeof status !== "number" || !Number.isInteger(status) || status < 200 || status > 599) {
    return null;
  }
  if (typeof headers !== "object" || headers === null || Array.isArray(headers)) {
    return null;
  }
  if (typeof body !== "string") return null;
  const entries: Array<[string, string]> = [];
  for (const [name, value] of Object.entries(headers as Record<string, unknown>)) {
    if (!HEADER_NAME_TOKEN.test(name)) return null;
    if (
      typeof value !== "string" ||
      [...value].some((c) => {
        const code = c.codePointAt(0) as number;
        return code === 127 || (code < 32 && code !== 9);
      })
    ) {
      return null;
    }
    const lower = name.toLowerCase();
    // content-length/connection are always ours; transfer-encoding would
    // contradict the fixed content-length framing.
    if (lower === "content-length" || lower === "connection" || lower === "transfer-encoding") {
      continue;
    }
    entries.push([name, value]);
  }
  const bodyBytes =
    status === 204 || status === 304 ? Buffer.alloc(0) : Buffer.from(body, "utf8");
  return { status, headers: entries, body: bodyBytes };
}

/**
 * Lock 9 mapping for rejections before the header block completes:
 * diagnosable parser causes keep their own locked code/message (header
 * overflow -> 431, unknown method -> 501, transfer-encoding and
 * Content-Length defects -> their exact 400 messages); only a genuinely
 * undiagnosable rejection falls through to generic http.bad_request,
 * the same generic result the Rust edition gives in that case.
 */
function specFromClientError(err: Error): ErrorSpec {
  const code = (err as { code?: unknown }).code;
  const rawPacket = (err as { rawPacket?: unknown }).rawPacket;
  const raw = Buffer.isBuffer(rawPacket) ? rawPacket.toString("latin1") : "";

  if (code === "HPE_HEADER_OVERFLOW") {
    return {
      status: 431,
      code: "http.headers_too_large",
      message: "Request headers are too large.",
    };
  }
  if (code === "HPE_INVALID_METHOD") {
    // Node's parser only knows a fixed method list; a well-formed request
    // line with any other method is "not supported", not malformed.
    const firstLine = raw.split("\r\n")[0] ?? "";
    const match =
      /^([!#$%&'*+\-.^_`|~0-9A-Za-z]+) ([^ ]+) HTTP\/1\.1$/.exec(firstLine);
    if (match !== null && !SUPPORTED_METHODS.has(match[1] as string)) {
      // Lock 10 outranks the method/target checks: a raw non-ASCII or
      // control byte in the target is generic malformed.
      if (validateRequestLine(firstLine) !== null) return badRequest();
      if (!(match[2] as string).startsWith("/")) {
        return badRequest('Request target must start with "/".');
      }
      return {
        status: 501,
        code: "http.method_not_supported",
        message: `Method ${match[1]} is not supported.`,
      };
    }
    return badRequest();
  }
  const transferEncodings: string[] = [];
  const headerBlock = raw.split("\r\n\r\n")[0] ?? "";
  for (const line of headerBlock.split("\r\n").slice(1)) {
    const match = /^transfer-encoding[ \t]*:[ \t]*(.*)$/i.exec(line);
    if (match !== null) transferEncodings.push(match[1] as string);
  }
  if (transferEncodings.length > 0) {
    const tokens = transferEncodings
      .join(",")
      .split(",")
      .map((t) => t.trim().toLowerCase());
    return badRequest(
      tokens.includes("chunked")
        ? "Chunked transfer-encoding is not supported."
        : "Transfer-encoding is not supported.",
    );
  }
  if (code === "HPE_INVALID_CONTENT_LENGTH" || code === "HPE_UNEXPECTED_CONTENT_LENGTH") {
    return badRequest("Invalid Content-Length.");
  }
  return badRequest();
}

/**
 * Serve a running app over HTTP/1.1 (one request per connection).
 * The app must be `running`; stopping the server does not stop the app.
 */
export async function serve(app: App, options?: ServeOptions): Promise<HttpServer> {
  const resolved = validateOptions(options);
  const state = (app as { state?: unknown } | null | undefined)?.state;
  if (state !== "running") {
    throw new KianError(
      "app.invalid_state",
      `Cannot serve while app is "${String(state ?? "unknown")}".`,
      { details: { action: "serve", state: String(state ?? "unknown") } },
    );
  }
  const server = new KianHttpServer(app, resolved);
  await server.listen();
  return server;
}
