import { KianError } from "./error.ts";
import { errorStatus } from "./problem.ts";
import type { Middleware } from "./router.ts";

/**
 * Slice 13: metrics registry (counter/gauge/histogram) with a
 * deterministic snapshot and Prometheus text exposition, plus HTTP
 * metrics middleware. Observable behavior is identical in the Rust
 * edition; no code is shared.
 */

export type MetricType = "counter" | "gauge" | "histogram";
export type MetricLabels = Readonly<Record<string, string>>;

export interface HistogramOptions {
  help?: string;
  buckets?: readonly number[];
}

export interface MetricSeriesSnapshot {
  labels: Record<string, string>;
  value?: number;
  buckets?: { le: number | "+Inf"; count: number }[];
  sum?: number;
  count?: number;
}

export interface MetricSnapshot {
  name: string;
  type: MetricType;
  help: string | null;
  series: MetricSeriesSnapshot[];
}

export interface MetricsMiddlewareOptions {
  /** Millisecond clock (tests inject a fake); default performance.now. */
  nowMs?: () => number;
}

export const DEFAULT_HISTOGRAM_BUCKETS: readonly number[] = [
  0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10,
];

const NAME_PATTERN = /^[a-zA-Z_:][a-zA-Z0-9_:]{0,127}$/;
const NAME_EXPECTED = "a metric name matching ^[a-zA-Z_:][a-zA-Z0-9_:]{0,127}$";
const LABELS_EXPECTED =
  "at most 10 labels with names matching ^[a-zA-Z_:][a-zA-Z0-9_:]{0,127}$ and string values up to 256 characters without control characters";
const HELP_EXPECTED =
  "a string of at most 256 characters without control characters";
const CONFLICT_EXPECTED =
  "a name not already registered with a different type, help, or buckets";
const BUCKETS_EXPECTED =
  "1 to 64 strictly increasing finite numbers greater than 0";

function invalid(key: string, expected: string): KianError {
  return new KianError("metric.invalid", `Invalid metric: "${key}" must be ${expected}.`, {
    remediation: `Set "${key}" to ${expected}.`,
    details: { key },
  });
}

function hasControl(value: string): boolean {
  return [...value].some((c) => {
    const cp = c.codePointAt(0) as number;
    return cp <= 0x1f || cp === 0x7f;
  });
}

function validateName(name: unknown): string {
  if (typeof name !== "string" || !NAME_PATTERN.test(name)) {
    throw invalid("name", NAME_EXPECTED);
  }
  return name;
}

function validateHelp(help: unknown): string | undefined {
  if (help === undefined) return undefined;
  if (typeof help !== "string" || [...help].length > 256 || hasControl(help)) {
    throw invalid("help", HELP_EXPECTED);
  }
  return help;
}

function validateBuckets(buckets: unknown): number[] {
  if (
    !Array.isArray(buckets) ||
    buckets.length < 1 ||
    buckets.length > 64 ||
    buckets.some(
      (b, i) =>
        typeof b !== "number" ||
        !Number.isFinite(b) ||
        b <= 0 ||
        (i > 0 && b <= (buckets[i - 1] as number)),
    )
  ) {
    throw invalid("buckets", BUCKETS_EXPECTED);
  }
  return [...buckets];
}

/** Sorted [name, value] pairs; validates the label set. */
function validateLabels(labels: MetricLabels | undefined): [string, string][] {
  if (labels === undefined) return [];
  if (typeof labels !== "object" || labels === null || Array.isArray(labels)) {
    throw invalid("labels", LABELS_EXPECTED);
  }
  const entries = Object.entries(labels);
  if (entries.length > 10) throw invalid("labels", LABELS_EXPECTED);
  for (const [name, value] of entries) {
    if (
      !NAME_PATTERN.test(name) ||
      typeof value !== "string" ||
      [...value].length > 256 ||
      hasControl(value)
    ) {
      throw invalid("labels", LABELS_EXPECTED);
    }
  }
  return entries.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)) as [
    string,
    string,
  ][];
}

function escapeLabelValue(value: string): string {
  return value.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
}

function labelString(pairs: readonly [string, string][]): string {
  return pairs.map(([k, v]) => `${k}="${escapeLabelValue(v)}"`).join(",");
}

export function formatMetricNumber(value: number): string {
  if (Object.is(value, -0)) return "0";
  return String(value);
}

interface Series {
  labels: [string, string][];
  value: number;
  bucketCounts: number[];
  sum: number;
  count: number;
}

interface Metric {
  name: string;
  type: MetricType;
  help: string | undefined;
  buckets: number[];
  series: Map<string, Series>;
}

export class MetricsRegistry {
  readonly #metrics = new Map<string, Metric>();

  #register(
    name: string,
    type: MetricType,
    help: string | undefined,
    buckets: number[] | undefined,
  ): Metric {
    validateName(name);
    const existing = this.#metrics.get(name);
    if (existing === undefined) {
      const metric: Metric = {
        name,
        type,
        help,
        buckets: buckets ?? [...DEFAULT_HISTOGRAM_BUCKETS],
        series: new Map(),
      };
      this.#metrics.set(name, metric);
      return metric;
    }
    if (existing.type !== type) throw invalid("name", CONFLICT_EXPECTED);
    if (help !== undefined) {
      if (existing.help !== undefined && existing.help !== help) {
        throw invalid("name", CONFLICT_EXPECTED);
      }
      existing.help = help;
    }
    if (buckets !== undefined) {
      const same =
        existing.buckets.length === buckets.length &&
        existing.buckets.every((b, i) => b === buckets[i]);
      // Buckets may only be chosen at first registration; an
      // auto-registered histogram already carries the defaults, so a
      // later different bucket set conflicts unless it equals them.
      if (!same) throw invalid("name", CONFLICT_EXPECTED);
    }
    return existing;
  }

  counter(name: string, help?: string): void {
    validateName(name);
    this.#register(name, "counter", validateHelp(help), undefined);
  }

  gauge(name: string, help?: string): void {
    validateName(name);
    this.#register(name, "gauge", validateHelp(help), undefined);
  }

  histogram(name: string, options: HistogramOptions = {}): void {
    validateName(name);
    const help = validateHelp(options.help);
    const buckets =
      options.buckets === undefined ? undefined : validateBuckets(options.buckets);
    this.#register(name, "histogram", help, buckets);
  }

  #series(metric: Metric, pairs: [string, string][]): Series {
    const key = labelString(pairs);
    let series = metric.series.get(key);
    if (series === undefined) {
      series = {
        labels: pairs,
        value: 0,
        bucketCounts: metric.buckets.map(() => 0),
        sum: 0,
        count: 0,
      };
      metric.series.set(key, series);
    }
    return series;
  }

  increment(name: string, amount = 1, labels?: MetricLabels): void {
    validateName(name);
    if (typeof amount !== "number" || !Number.isFinite(amount) || amount < 0) {
      throw invalid("amount", "a finite number greater than or equal to 0");
    }
    const pairs = validateLabels(labels);
    const metric = this.#register(name, "counter", undefined, undefined);
    this.#series(metric, pairs).value += amount;
  }

  set(name: string, value: number, labels?: MetricLabels): void {
    validateName(name);
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw invalid("value", "a finite number");
    }
    const pairs = validateLabels(labels);
    const metric = this.#register(name, "gauge", undefined, undefined);
    this.#series(metric, pairs).value = value;
  }

  add(name: string, amount: number, labels?: MetricLabels): void {
    validateName(name);
    if (typeof amount !== "number" || !Number.isFinite(amount)) {
      throw invalid("amount", "a finite number");
    }
    const pairs = validateLabels(labels);
    const metric = this.#register(name, "gauge", undefined, undefined);
    this.#series(metric, pairs).value += amount;
  }

  observe(name: string, value: number, labels?: MetricLabels): void {
    validateName(name);
    if (typeof value !== "number" || !Number.isFinite(value) || value < 0) {
      throw invalid("value", "a finite number greater than or equal to 0");
    }
    const pairs = validateLabels(labels);
    const metric = this.#register(name, "histogram", undefined, undefined);
    const series = this.#series(metric, pairs);
    metric.buckets.forEach((le, i) => {
      if (value <= le) series.bucketCounts[i] = (series.bucketCounts[i] as number) + 1;
    });
    series.sum += value;
    series.count++;
  }

  snapshot(): MetricSnapshot[] {
    return [...this.#metrics.values()]
      .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
      .map((metric) => ({
        name: metric.name,
        type: metric.type,
        help: metric.help ?? null,
        series: [...metric.series.entries()]
          .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
          .map(([, series]) => {
            const labels: Record<string, string> = {};
            for (const [k, v] of series.labels) labels[k] = v;
            if (metric.type === "histogram") {
              return {
                labels,
                buckets: [
                  ...metric.buckets.map((le, i) => ({
                    le,
                    count: series.bucketCounts[i] as number,
                  })),
                  { le: "+Inf" as const, count: series.count },
                ],
                sum: series.sum,
                count: series.count,
              };
            }
            return { labels, value: series.value };
          }),
      }));
  }

  prometheus(): string {
    let out = "";
    for (const metric of this.snapshot()) {
      if (metric.help !== null) {
        out += `# HELP ${metric.name} ${metric.help.replace(/\\/g, "\\\\")}\n`;
      }
      out += `# TYPE ${metric.name} ${metric.type}\n`;
      for (const series of metric.series) {
        const pairs = Object.entries(series.labels).sort(([a], [b]) =>
          a < b ? -1 : a > b ? 1 : 0,
        ) as [string, string][];
        const braces = (extra?: [string, string]): string => {
          const all = extra === undefined ? pairs : [...pairs, extra].sort(
            ([a], [b]) => (a < b ? -1 : a > b ? 1 : 0),
          );
          return all.length === 0 ? "" : `{${labelString(all)}}`;
        };
        if (metric.type === "histogram") {
          for (const bucket of series.buckets ?? []) {
            const le =
              bucket.le === "+Inf" ? "+Inf" : formatMetricNumber(bucket.le);
            out += `${metric.name}_bucket${braces(["le", le])} ${formatMetricNumber(bucket.count)}\n`;
          }
          out += `${metric.name}_sum${braces()} ${formatMetricNumber(series.sum ?? 0)}\n`;
          out += `${metric.name}_count${braces()} ${formatMetricNumber(series.count ?? 0)}\n`;
        } else {
          out += `${metric.name}${braces()} ${formatMetricNumber(series.value ?? 0)}\n`;
        }
      }
    }
    return out;
  }

  reset(): void {
    for (const metric of this.#metrics.values()) {
      for (const series of metric.series.values()) {
        series.value = 0;
        series.bucketCounts = metric.buckets.map(() => 0);
        series.sum = 0;
        series.count = 0;
      }
    }
  }

  clear(): void {
    this.#metrics.clear();
  }
}

export function metricsMiddleware(
  registry: MetricsRegistry,
  options: MetricsMiddlewareOptions = {},
): Middleware {
  const nowMs = options.nowMs ?? (() => performance.now());
  return async (req, next) => {
    const started = nowMs();
    let status: number;
    try {
      const response = await next();
      status = response.status;
      registry.increment("http_requests_total", 1, {
        method: req.method,
        status: String(status),
      });
      registry.observe(
        "http_request_duration_seconds",
        Math.max(0, nowMs() - started) / 1000,
        { method: req.method },
      );
      return response;
    } catch (err) {
      status = err instanceof KianError ? errorStatus(err.code) : 500;
      registry.increment("http_requests_total", 1, {
        method: req.method,
        status: String(status),
      });
      registry.observe(
        "http_request_duration_seconds",
        Math.max(0, nowMs() - started) / 1000,
        { method: req.method },
      );
      throw err;
    }
  };
}
