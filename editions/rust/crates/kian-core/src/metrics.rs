//! Slice 13 (part 2): metrics registry (counter/gauge/histogram)
//! with snapshot and Prometheus text exposition, plus HTTP metrics
//! middleware. Observable behavior matches the TypeScript edition;
//! zero external dependencies.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use crate::error::{ErrorCode, KianError, Result};
use crate::problem::error_status;
use crate::router::Middleware;

const NAME_EXPECTED: &str = "a metric name matching ^[a-zA-Z_:][a-zA-Z0-9_:]{0,127}$";
const LABELS_EXPECTED: &str = "at most 10 labels with names matching ^[a-zA-Z_:][a-zA-Z0-9_:]{0,127}$ and string values up to 256 characters without control characters";
const HELP_EXPECTED: &str = "a string of at most 256 characters without control characters";
const CONFLICT_EXPECTED: &str =
    "a name not already registered with a different type, help, or buckets";
const BUCKETS_EXPECTED: &str = "1 to 64 strictly increasing finite numbers greater than 0";
const NON_NEGATIVE_EXPECTED: &str = "a finite number greater than or equal to 0";
const FINITE_EXPECTED: &str = "a finite number";

/// Histogram buckets used when none are given at registration.
pub const DEFAULT_HISTOGRAM_BUCKETS: [f64; 11] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];

fn invalid(key: &str, expected: &str) -> KianError {
    KianError::new(
        ErrorCode::MetricInvalid,
        format!("Invalid metric: \"{key}\" must be {expected}."),
    )
    .with_remediation(format!("Set \"{key}\" to {expected}."))
    .with_detail("key", key)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricType {
    Counter,
    Gauge,
    Histogram,
}

impl MetricType {
    pub fn as_str(&self) -> &'static str {
        match self {
            MetricType::Counter => "counter",
            MetricType::Gauge => "gauge",
            MetricType::Histogram => "histogram",
        }
    }
}

/// Histogram bucket upper bound: a finite `le`, or the final `+Inf`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BucketBound {
    Finite(f64),
    PositiveInfinity,
}

/// Cumulative count for one bucket bound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BucketSnapshot {
    pub le: BucketBound,
    pub count: u64,
}

/// One label series. Labels are sorted by name.
#[derive(Debug, Clone, PartialEq)]
pub enum SeriesSnapshot {
    Value {
        labels: Vec<(String, String)>,
        value: f64,
    },
    Histogram {
        labels: Vec<(String, String)>,
        buckets: Vec<BucketSnapshot>,
        sum: f64,
        count: u64,
    },
}

/// One metric in a snapshot: series sorted by canonical label
/// string (empty labels first).
#[derive(Debug, Clone, PartialEq)]
pub struct MetricSnapshot {
    pub name: String,
    pub metric_type: MetricType,
    pub help: Option<String>,
    pub series: Vec<SeriesSnapshot>,
}

fn is_valid_metric_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_' || c == ':')
        && name.chars().count() <= 128
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':')
}

fn has_control(text: &str) -> bool {
    text.chars().any(|c| (c as u32) <= 0x1f || c == '\u{7f}')
}

fn validate_name(name: &str) -> Result<()> {
    if is_valid_metric_name(name) {
        Ok(())
    } else {
        Err(invalid("name", NAME_EXPECTED))
    }
}

fn validate_help(help: Option<&str>) -> Result<()> {
    match help {
        Some(help) if help.chars().count() > 256 || has_control(help) => {
            Err(invalid("help", HELP_EXPECTED))
        }
        _ => Ok(()),
    }
}

fn validate_buckets(buckets: Option<&[f64]>) -> Result<()> {
    let Some(buckets) = buckets else {
        return Ok(());
    };
    let valid = (1..=64).contains(&buckets.len())
        && buckets.iter().all(|b| b.is_finite() && *b > 0.0)
        && buckets.windows(2).all(|pair| pair[0] < pair[1]);
    if valid {
        Ok(())
    } else {
        Err(invalid("buckets", BUCKETS_EXPECTED))
    }
}

/// Validate and sort labels by name; the sorted pairs are the series
/// identity.
fn validate_labels(labels: &[(&str, &str)]) -> Result<Vec<(String, String)>> {
    let valid = labels.len() <= 10
        && labels.iter().all(|(name, value)| {
            is_valid_metric_name(name) && value.chars().count() <= 256 && !has_control(value)
        });
    let mut sorted: Vec<(String, String)> = labels
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    sorted.sort();
    let duplicated = sorted.windows(2).any(|pair| pair[0].0 == pair[1].0);
    if valid && !duplicated {
        Ok(sorted)
    } else {
        Err(invalid("labels", LABELS_EXPECTED))
    }
}

struct Series {
    labels: Vec<(String, String)>,
    /// Counter/gauge value.
    value: f64,
    /// Histogram per-bucket counts (non-cumulative), one slot per
    /// finite bucket plus a final +Inf slot.
    bucket_counts: Vec<u64>,
    sum: f64,
    count: u64,
}

struct Metric {
    metric_type: MetricType,
    help: Option<String>,
    /// Histogram bounds; empty for counter/gauge.
    buckets: Vec<f64>,
    series: Vec<Series>,
}

impl Metric {
    fn series_mut(&mut self, labels: Vec<(String, String)>) -> &mut Series {
        if let Some(index) = self.series.iter().position(|s| s.labels == labels) {
            return &mut self.series[index];
        }
        self.series.push(Series {
            labels,
            value: 0.0,
            bucket_counts: vec![0; self.buckets.len() + 1],
            sum: 0.0,
            count: 0,
        });
        self.series.last_mut().expect("just pushed")
    }
}

/// Thread-safe metrics registry: interior Mutex, shareable via
/// `Arc`. First use auto-registers a metric (no help, default
/// histogram buckets); explicit registration may set help once if
/// absent, and any conflicting type/help/buckets is an error.
#[derive(Default)]
pub struct MetricsRegistry {
    metrics: Mutex<BTreeMap<String, Metric>>,
}

impl MetricsRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register or reconcile one metric. `explicit` distinguishes a
    /// register_* call (may set help once) from auto-registration on
    /// first use (never changes an existing registration).
    fn ensure(
        metrics: &mut BTreeMap<String, Metric>,
        name: &str,
        metric_type: MetricType,
        help: Option<&str>,
        buckets: Option<&[f64]>,
        explicit: bool,
    ) -> Result<()> {
        match metrics.get_mut(name) {
            None => {
                metrics.insert(
                    name.to_string(),
                    Metric {
                        metric_type,
                        help: help.map(str::to_string),
                        buckets: match (metric_type, buckets) {
                            (MetricType::Histogram, Some(buckets)) => buckets.to_vec(),
                            (MetricType::Histogram, None) => DEFAULT_HISTOGRAM_BUCKETS.to_vec(),
                            _ => Vec::new(),
                        },
                        series: Vec::new(),
                    },
                );
                Ok(())
            }
            Some(metric) => {
                if metric.metric_type != metric_type {
                    return Err(invalid("name", CONFLICT_EXPECTED));
                }
                if explicit {
                    match (&metric.help, help) {
                        (None, Some(help)) => metric.help = Some(help.to_string()),
                        (Some(existing), Some(help)) if existing != help => {
                            return Err(invalid("name", CONFLICT_EXPECTED));
                        }
                        _ => {}
                    }
                    if let Some(buckets) = buckets {
                        if metric.buckets != buckets {
                            return Err(invalid("name", CONFLICT_EXPECTED));
                        }
                    }
                }
                Ok(())
            }
        }
    }

    pub fn register_counter(&self, name: &str, help: Option<&str>) -> Result<()> {
        validate_name(name)?;
        validate_help(help)?;
        Self::ensure(
            &mut lock(&self.metrics),
            name,
            MetricType::Counter,
            help,
            None,
            true,
        )
    }

    pub fn register_gauge(&self, name: &str, help: Option<&str>) -> Result<()> {
        validate_name(name)?;
        validate_help(help)?;
        Self::ensure(
            &mut lock(&self.metrics),
            name,
            MetricType::Gauge,
            help,
            None,
            true,
        )
    }

    pub fn register_histogram(
        &self,
        name: &str,
        help: Option<&str>,
        buckets: Option<&[f64]>,
    ) -> Result<()> {
        validate_name(name)?;
        validate_help(help)?;
        validate_buckets(buckets)?;
        Self::ensure(
            &mut lock(&self.metrics),
            name,
            MetricType::Histogram,
            help,
            buckets,
            true,
        )
    }

    /// Add `amount` (finite, >= 0) to a counter series,
    /// auto-registering the counter on first use.
    pub fn increment(&self, name: &str, amount: f64, labels: &[(&str, &str)]) -> Result<()> {
        validate_name(name)?;
        if !amount.is_finite() || amount < 0.0 {
            return Err(invalid("amount", NON_NEGATIVE_EXPECTED));
        }
        let labels = validate_labels(labels)?;
        let mut metrics = lock(&self.metrics);
        Self::ensure(&mut metrics, name, MetricType::Counter, None, None, false)?;
        metrics
            .get_mut(name)
            .expect("ensured")
            .series_mut(labels)
            .value += amount;
        Ok(())
    }

    /// Set a gauge series to `value` (finite, any sign),
    /// auto-registering the gauge on first use.
    pub fn set_gauge(&self, name: &str, value: f64, labels: &[(&str, &str)]) -> Result<()> {
        validate_name(name)?;
        if !value.is_finite() {
            return Err(invalid("value", FINITE_EXPECTED));
        }
        let labels = validate_labels(labels)?;
        let mut metrics = lock(&self.metrics);
        Self::ensure(&mut metrics, name, MetricType::Gauge, None, None, false)?;
        metrics
            .get_mut(name)
            .expect("ensured")
            .series_mut(labels)
            .value = value;
        Ok(())
    }

    /// Add `amount` (finite, any sign) to a gauge series.
    pub fn add_gauge(&self, name: &str, amount: f64, labels: &[(&str, &str)]) -> Result<()> {
        validate_name(name)?;
        if !amount.is_finite() {
            return Err(invalid("amount", FINITE_EXPECTED));
        }
        let labels = validate_labels(labels)?;
        let mut metrics = lock(&self.metrics);
        Self::ensure(&mut metrics, name, MetricType::Gauge, None, None, false)?;
        metrics
            .get_mut(name)
            .expect("ensured")
            .series_mut(labels)
            .value += amount;
        Ok(())
    }

    /// Record one histogram observation (finite, >= 0),
    /// auto-registering with default buckets on first use.
    pub fn observe(&self, name: &str, value: f64, labels: &[(&str, &str)]) -> Result<()> {
        validate_name(name)?;
        if !value.is_finite() || value < 0.0 {
            return Err(invalid("value", NON_NEGATIVE_EXPECTED));
        }
        let labels = validate_labels(labels)?;
        let mut metrics = lock(&self.metrics);
        Self::ensure(&mut metrics, name, MetricType::Histogram, None, None, false)?;
        let metric = metrics.get_mut(name).expect("ensured");
        let slot = metric
            .buckets
            .iter()
            .position(|bound| value <= *bound)
            .unwrap_or(metric.buckets.len());
        let series = metric.series_mut(labels);
        series.bucket_counts[slot] += 1;
        series.sum += value;
        series.count += 1;
        Ok(())
    }

    /// All metrics sorted by name, series sorted by canonical label
    /// string (empty labels first).
    pub fn snapshot(&self) -> Vec<MetricSnapshot> {
        let metrics = lock(&self.metrics);
        metrics
            .iter()
            .map(|(name, metric)| {
                let mut series: Vec<&Series> = metric.series.iter().collect();
                series.sort_by_key(|s| canonical_labels(&s.labels));
                MetricSnapshot {
                    name: name.clone(),
                    metric_type: metric.metric_type,
                    help: metric.help.clone(),
                    series: series
                        .into_iter()
                        .map(|s| match metric.metric_type {
                            MetricType::Histogram => {
                                let mut cumulative = 0u64;
                                let mut buckets: Vec<BucketSnapshot> = metric
                                    .buckets
                                    .iter()
                                    .enumerate()
                                    .map(|(index, bound)| {
                                        cumulative += s.bucket_counts[index];
                                        BucketSnapshot {
                                            le: BucketBound::Finite(*bound),
                                            count: cumulative,
                                        }
                                    })
                                    .collect();
                                cumulative += s.bucket_counts[metric.buckets.len()];
                                buckets.push(BucketSnapshot {
                                    le: BucketBound::PositiveInfinity,
                                    count: cumulative,
                                });
                                SeriesSnapshot::Histogram {
                                    labels: s.labels.clone(),
                                    buckets,
                                    sum: s.sum,
                                    count: s.count,
                                }
                            }
                            _ => SeriesSnapshot::Value {
                                labels: s.labels.clone(),
                                value: s.value,
                            },
                        })
                        .collect(),
                }
            })
            .collect()
    }

    /// Prometheus text exposition. Empty registry = empty string;
    /// otherwise the output ends with a newline.
    pub fn prometheus(&self) -> String {
        let mut out = String::new();
        for metric in self.snapshot() {
            if let Some(help) = &metric.help {
                out.push_str(&format!(
                    "# HELP {} {}\n",
                    metric.name,
                    help.replace('\\', "\\\\")
                ));
            }
            out.push_str(&format!(
                "# TYPE {} {}\n",
                metric.name,
                metric.metric_type.as_str()
            ));
            for series in &metric.series {
                match series {
                    SeriesSnapshot::Value { labels, value } => {
                        out.push_str(&format!(
                            "{}{} {}\n",
                            metric.name,
                            render_labels(labels),
                            format_number(*value)
                        ));
                    }
                    SeriesSnapshot::Histogram {
                        labels,
                        buckets,
                        sum,
                        count,
                    } => {
                        for bucket in buckets {
                            let le = match bucket.le {
                                BucketBound::Finite(bound) => format_number(bound),
                                BucketBound::PositiveInfinity => "+Inf".to_string(),
                            };
                            // `le` merged into the labels in sorted order.
                            let mut merged = labels.clone();
                            merged.push(("le".to_string(), le));
                            merged.sort_by(|a, b| a.0.cmp(&b.0));
                            out.push_str(&format!(
                                "{}_bucket{} {}\n",
                                metric.name,
                                render_labels(&merged),
                                bucket.count
                            ));
                        }
                        out.push_str(&format!(
                            "{}_sum{} {}\n",
                            metric.name,
                            render_labels(labels),
                            format_number(*sum)
                        ));
                        out.push_str(&format!(
                            "{}_count{} {}\n",
                            metric.name,
                            render_labels(labels),
                            count
                        ));
                    }
                }
            }
        }
        out
    }

    /// Zero every series value; registrations and series are kept.
    pub fn reset(&self) {
        for metric in lock(&self.metrics).values_mut() {
            for series in &mut metric.series {
                series.value = 0.0;
                series.bucket_counts.iter_mut().for_each(|count| *count = 0);
                series.sum = 0.0;
                series.count = 0;
            }
        }
    }

    /// Remove all metrics.
    pub fn clear(&self) {
        lock(&self.metrics).clear();
    }
}

/// Canonical label string used for series ordering: `k="v",k2="v2"`,
/// empty for no labels.
fn canonical_labels(labels: &[(String, String)]) -> String {
    labels
        .iter()
        .map(|(name, value)| format!("{name}=\"{value}\""))
        .collect::<Vec<_>>()
        .join(",")
}

/// `{k="v",...}` with Prometheus escaping, or empty when no labels.
fn render_labels(labels: &[(String, String)]) -> String {
    if labels.is_empty() {
        return String::new();
    }
    let inner = labels
        .iter()
        .map(|(name, value)| {
            format!(
                "{name}=\"{}\"",
                value.replace('\\', "\\\\").replace('"', "\\\"")
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("{{{inner}}}")
}

/// Integers without a decimal point; otherwise the shortest
/// round-trip decimal (f64 Display). -0 prints as 0.
fn format_number(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0 {
        return format!("{}", value as i64);
    }
    format!("{value}")
}

/// HTTP metrics middleware. After the rest of the chain settles it
/// records `http_requests_total{method,status}` and
/// `http_request_duration_seconds{method}`; a thrown error is
/// rethrown unchanged (its status is error_status of its code).
/// Registration conflicts on those names propagate as
/// `metric.invalid`.
pub fn metrics_middleware(registry: Arc<MetricsRegistry>) -> Middleware {
    Box::new(move |request, next| {
        let started = Instant::now();
        let result = next();
        let elapsed_seconds = started.elapsed().as_secs_f64();
        let status = match &result {
            Ok(response) => response.status,
            Err(error) => error_status(error.code),
        };
        let method = request.method.as_str();
        let status_label = status.to_string();
        registry.increment(
            "http_requests_total",
            1.0,
            &[("method", method), ("status", &status_label)],
        )?;
        registry.observe(
            "http_request_duration_seconds",
            elapsed_seconds,
            &[("method", method)],
        )?;
        result
    })
}
