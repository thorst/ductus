//! OTLP export (`telemetry.otlp` in ductus.yaml): every `interval`, the families `/metrics`
//! serves, pushed to an OpenTelemetry collector over HTTP as protobuf.
//!
//! The metrics are read by the same pass as a scrape (`api::metrics::collect`, into this
//! module's `Sink`), so the two can't drift: same names, same labels (as attributes). Counters
//! are cumulative monotonic sums from the engine's start, gauges are gauges, histograms carry
//! `stats::BUCKETS` as their explicit bounds. A push that fails isn't sent again: the next one
//! carries the totals. One task while it's set; none, and no timer, when it isn't.
//!
//! The messages are written here with prost (`proto`): 16 of opentelemetry-proto's, with its
//! field numbers. The SDK (opentelemetry-otlp) would add ~1 MB and 30 crates to the binary and
//! want instruments of its own beside `stats.rs`; this whole module adds 172 KB (measured).

use crate::control::Engine;
use crate::stats::{self, Labels, Sink, Value};
use anyhow::{Context, Result, bail};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// OpenTelemetry's messages for a metrics export (opentelemetry-proto 1.x, `metrics/v1`,
/// `common/v1`, `resource/v1`, `collector/metrics/v1`), with only the fields the engine sends.
/// A `oneof` with one member sent at a time is written as optional fields with the members' tags:
/// the same bytes on the wire.
pub mod proto {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ExportMetricsServiceRequest {
        #[prost(message, repeated, tag = "1")]
        pub resource_metrics: Vec<ResourceMetrics>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ExportMetricsServiceResponse {
        #[prost(message, optional, tag = "1")]
        pub partial_success: Option<ExportMetricsPartialSuccess>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ExportMetricsPartialSuccess {
        #[prost(int64, tag = "1")]
        pub rejected_data_points: i64,
        #[prost(string, tag = "2")]
        pub error_message: String,
    }

    /// What a collector answers a refused push with (`google.rpc.Status`).
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Status {
        #[prost(int32, tag = "1")]
        pub code: i32,
        #[prost(string, tag = "2")]
        pub message: String,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ResourceMetrics {
        #[prost(message, optional, tag = "1")]
        pub resource: Option<Resource>,
        #[prost(message, repeated, tag = "2")]
        pub scope_metrics: Vec<ScopeMetrics>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Resource {
        #[prost(message, repeated, tag = "1")]
        pub attributes: Vec<KeyValue>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ScopeMetrics {
        #[prost(message, optional, tag = "1")]
        pub scope: Option<InstrumentationScope>,
        #[prost(message, repeated, tag = "2")]
        pub metrics: Vec<Metric>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct InstrumentationScope {
        #[prost(string, tag = "1")]
        pub name: String,
        #[prost(string, tag = "2")]
        pub version: String,
    }

    /// `data` is a oneof: gauge 5, sum 7, histogram 9.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Metric {
        #[prost(string, tag = "1")]
        pub name: String,
        #[prost(string, tag = "2")]
        pub description: String,
        #[prost(string, tag = "3")]
        pub unit: String,
        #[prost(message, optional, tag = "5")]
        pub gauge: Option<Gauge>,
        #[prost(message, optional, tag = "7")]
        pub sum: Option<Sum>,
        #[prost(message, optional, tag = "9")]
        pub histogram: Option<Histogram>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Gauge {
        #[prost(message, repeated, tag = "1")]
        pub data_points: Vec<NumberDataPoint>,
    }

    /// `aggregation_temporality`: 2 is cumulative.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Sum {
        #[prost(message, repeated, tag = "1")]
        pub data_points: Vec<NumberDataPoint>,
        #[prost(int32, tag = "2")]
        pub aggregation_temporality: i32,
        #[prost(bool, tag = "3")]
        pub is_monotonic: bool,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Histogram {
        #[prost(message, repeated, tag = "1")]
        pub data_points: Vec<HistogramDataPoint>,
        #[prost(int32, tag = "2")]
        pub aggregation_temporality: i32,
    }

    /// `value` is a oneof: as_double 4, as_int 6.
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct NumberDataPoint {
        #[prost(message, repeated, tag = "7")]
        pub attributes: Vec<KeyValue>,
        #[prost(fixed64, tag = "2")]
        pub start_time_unix_nano: u64,
        #[prost(fixed64, tag = "3")]
        pub time_unix_nano: u64,
        #[prost(double, optional, tag = "4")]
        pub as_double: Option<f64>,
        #[prost(sfixed64, optional, tag = "6")]
        pub as_int: Option<i64>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct HistogramDataPoint {
        #[prost(message, repeated, tag = "9")]
        pub attributes: Vec<KeyValue>,
        #[prost(fixed64, tag = "2")]
        pub start_time_unix_nano: u64,
        #[prost(fixed64, tag = "3")]
        pub time_unix_nano: u64,
        #[prost(fixed64, tag = "4")]
        pub count: u64,
        #[prost(double, optional, tag = "5")]
        pub sum: Option<f64>,
        /// One count per bucket (not cumulative), one more than `explicit_bounds`.
        #[prost(fixed64, repeated, tag = "6")]
        pub bucket_counts: Vec<u64>,
        #[prost(double, repeated, tag = "7")]
        pub explicit_bounds: Vec<f64>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct KeyValue {
        #[prost(string, tag = "1")]
        pub key: String,
        #[prost(message, optional, tag = "2")]
        pub value: Option<AnyValue>,
    }

    /// `value` is a oneof; the engine's attributes are all strings (string_value 1).
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct AnyValue {
        #[prost(string, optional, tag = "1")]
        pub string_value: Option<String>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ExportTraceServiceRequest {
        #[prost(message, repeated, tag = "1")]
        pub resource_spans: Vec<ResourceSpans>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ResourceSpans {
        #[prost(message, optional, tag = "1")]
        pub resource: Option<Resource>,
        #[prost(message, repeated, tag = "2")]
        pub scope_spans: Vec<ScopeSpans>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ScopeSpans {
        #[prost(message, optional, tag = "1")]
        pub scope: Option<InstrumentationScope>,
        #[prost(message, repeated, tag = "2")]
        pub spans: Vec<Span>,
    }

    pub const KIND_INTERNAL: i32 = 1;
    pub const KIND_SERVER: i32 = 2;
    pub const KIND_CLIENT: i32 = 3;
    pub const KIND_CONSUMER: i32 = 5;
    pub const STATUS_ERROR: i32 = 2;

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Span {
        #[prost(bytes = "vec", tag = "1")]
        pub trace_id: Vec<u8>,
        #[prost(bytes = "vec", tag = "2")]
        pub span_id: Vec<u8>,
        #[prost(bytes = "vec", tag = "4")]
        pub parent_span_id: Vec<u8>,
        #[prost(string, tag = "5")]
        pub name: String,
        #[prost(int32, tag = "6")]
        pub kind: i32,
        #[prost(fixed64, tag = "7")]
        pub start_time_unix_nano: u64,
        #[prost(fixed64, tag = "8")]
        pub end_time_unix_nano: u64,
        #[prost(message, repeated, tag = "9")]
        pub attributes: Vec<KeyValue>,
        #[prost(message, repeated, tag = "13")]
        pub links: Vec<SpanLink>,
        #[prost(message, optional, tag = "15")]
        pub status: Option<SpanStatus>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SpanLink {
        #[prost(bytes = "vec", tag = "1")]
        pub trace_id: Vec<u8>,
        #[prost(bytes = "vec", tag = "2")]
        pub span_id: Vec<u8>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct SpanStatus {
        #[prost(string, tag = "2")]
        pub message: String,
        #[prost(int32, tag = "3")]
        pub code: i32,
    }

    impl KeyValue {
        pub fn new(key: &str, value: &str) -> Self {
            Self { key: key.into(), value: Some(AnyValue { string_value: Some(value.into()) }) }
        }
    }
}

const CUMULATIVE: i32 = 2;

/// OTLP's unit for a family, from its name's suffix (UCUM, as the spec's Prometheus mapping
/// reads them back).
fn unit(name: &str) -> &'static str {
    let name = name.strip_suffix("_total").unwrap_or(name);
    if name.ends_with("_seconds") {
        "s"
    } else if name.ends_with("_bytes") {
        "By"
    } else {
        ""
    }
}

/// The metrics as OTLP's: each family a `Metric`, each sample a data point.
pub struct Points {
    metrics: Vec<proto::Metric>,
    /// The engine's start (counters and histograms count from it) and now, in Unix nanoseconds.
    start: u64,
    now: u64,
}

fn unix_nanos(t: chrono::DateTime<chrono::Utc>) -> u64 {
    t.timestamp_nanos_opt().map_or(0, |n| n.max(0) as u64)
}

fn attributes(labels: Labels) -> Vec<proto::KeyValue> {
    labels.iter().map(|(k, v)| proto::KeyValue::new(k, v)).collect()
}

impl Points {
    pub fn new(started: chrono::DateTime<chrono::Utc>, now: chrono::DateTime<chrono::Utc>) -> Self {
        Self { metrics: Vec::new(), start: unix_nanos(started), now: unix_nanos(now) }
    }

    /// Every family that has a sample (an empty one isn't sent).
    pub fn finish(self) -> Vec<proto::Metric> {
        self.metrics
            .into_iter()
            .filter(|m| {
                m.gauge.as_ref().is_some_and(|g| !g.data_points.is_empty())
                    || m.sum.as_ref().is_some_and(|s| !s.data_points.is_empty())
                    || m.histogram.as_ref().is_some_and(|h| !h.data_points.is_empty())
            })
            .collect()
    }

    /// How many data points there are (a histogram's counts as one).
    pub fn count(metrics: &[proto::Metric]) -> usize {
        metrics
            .iter()
            .map(|m| {
                m.gauge.as_ref().map_or(0, |g| g.data_points.len())
                    + m.sum.as_ref().map_or(0, |s| s.data_points.len())
                    + m.histogram.as_ref().map_or(0, |h| h.data_points.len())
            })
            .sum()
    }
}

impl Sink for Points {
    fn family(&mut self, m: &'static crate::api::Metric) {
        let mut metric = proto::Metric {
            name: m.name.into(),
            description: m.help.into(),
            unit: unit(m.name).into(),
            ..Default::default()
        };
        match m.kind {
            "counter" => {
                metric.sum =
                    Some(proto::Sum { aggregation_temporality: CUMULATIVE, is_monotonic: true, ..Default::default() })
            }
            "histogram" => {
                metric.histogram = Some(proto::Histogram { aggregation_temporality: CUMULATIVE, ..Default::default() })
            }
            _ => metric.gauge = Some(proto::Gauge::default()),
        }
        self.metrics.push(metric);
    }

    fn sample(&mut self, labels: Labels, value: Value) {
        let Some(metric) = self.metrics.last_mut() else { return };
        let mut point =
            proto::NumberDataPoint { attributes: attributes(labels), time_unix_nano: self.now, ..Default::default() };
        match value {
            Value::Int(n) => point.as_int = Some(n),
            Value::Float(x) => point.as_double = Some(x),
        }
        if let Some(sum) = &mut metric.sum {
            point.start_time_unix_nano = self.start;
            sum.data_points.push(point);
        } else if let Some(gauge) = &mut metric.gauge {
            gauge.data_points.push(point);
        }
    }

    fn histogram(&mut self, labels: Labels, histogram: &stats::Histogram) {
        let Some(h) = self.metrics.last_mut().and_then(|m| m.histogram.as_mut()) else { return };
        let buckets = histogram.buckets();
        h.data_points.push(proto::HistogramDataPoint {
            attributes: attributes(labels),
            start_time_unix_nano: self.start,
            time_unix_nano: self.now,
            count: buckets.iter().sum(),
            sum: Some(histogram.sum().as_secs_f64()),
            bucket_counts: buckets.to_vec(),
            explicit_bounds: stats::BUCKETS.to_vec(),
        });
    }
}

/// The pushes: where, with what, and how they've gone.
pub struct Otlp {
    pub settings: ductus_core::telemetry::Otlp,
    url: String,
    client: reqwest::Client,
    headers: reqwest::header::HeaderMap,
    /// Messages' traces, when `otlp.traces` is set.
    pub traces: Option<Arc<crate::traces::Traces>>,
    /// How each kind of push goes: a collector can take metrics and refuse traces.
    spans: Going,
    metrics: Going,
    /// The engine as the resource, for the spans' pushes (set by `start`).
    resource: std::sync::OnceLock<proto::Resource>,
}

/// How one kind of push goes.
#[derive(Default)]
struct Going {
    failures: AtomicU64,
    /// Since when pushes have failed, and when that was last logged; None while they work.
    failing: std::sync::Mutex<Option<(Instant, Instant)>>,
    /// Whether one has worked yet (the first is logged at info, the rest at debug).
    pushed: std::sync::atomic::AtomicBool,
}

/// How long one push may take: its interval, from 10 to 30 seconds (a slow collector delays
/// the next push, never overlaps it).
fn push_timeout(interval: Duration) -> Duration {
    interval.clamp(Duration::from_secs(10), Duration::from_secs(30))
}

/// While pushes keep failing, the warning again this often.
const REMIND: Duration = Duration::from_secs(3600);

/// What a push sent.
#[derive(Debug, Clone, Copy)]
pub struct Pushed {
    pub points: usize,
    /// The request's size, gzipped, and before.
    pub bytes: usize,
    pub raw_bytes: usize,
    pub took: Duration,
}

impl Otlp {
    /// Its client and headers (nothing connects yet).
    pub fn new(settings: ductus_core::telemetry::Otlp, tls: &crate::tls::Certificates) -> Result<Self> {
        let builder = reqwest::Client::builder()
            .user_agent(concat!("ductus/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(push_timeout(settings.interval));
        let client = tls
            .http(&ductus_core::tls::ConnectTls::new(&settings.ca, &settings.certificate), builder)
            .context("telemetry.otlp")?;
        let mut headers = reqwest::header::HeaderMap::new();
        for (name, value) in &settings.headers {
            let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .with_context(|| format!("telemetry.otlp.headers: `{name}`"))?;
            let mut value = reqwest::header::HeaderValue::from_str(value)
                .with_context(|| format!("telemetry.otlp.headers.{name}: not a valid header value"))?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        Ok(Self {
            url: settings.url(),
            traces: settings.traces.map(|t| crate::traces::Traces::new(t.sample)),
            settings,
            client,
            headers,
            spans: Going::default(),
            metrics: Going::default(),
            resource: Default::default(),
        })
    }

    /// Pushes that failed or were refused in part since the engine started.
    pub fn failures(&self) -> u64 {
        self.metrics.failures.load(Relaxed)
    }

    /// One push: the metrics read now, sent, and the collector's answer read.
    pub async fn push(&self, engine: &Arc<Engine>) -> Result<Pushed> {
        let began = Instant::now();
        let mut points = Points::new(engine.started_at, chrono::Utc::now());
        crate::api::metrics::collect(engine, &mut points).await.context("reading the metrics")?;
        let metrics = points.finish();
        let count = Points::count(&metrics);
        let raw = request(engine, metrics);
        let bytes = self.post(&self.url, &raw, count, "data point(s)").await?;
        Ok(Pushed { points: count, bytes, raw_bytes: raw.len(), took: began.elapsed() })
    }

    /// Push spans; whether the collector took them all. Not sent again when it didn't.
    pub async fn push_spans(&self, spans: Vec<proto::Span>) -> bool {
        use prost::Message;
        let (began, count) = (Instant::now(), spans.len());
        let request = proto::ExportTraceServiceRequest {
            resource_spans: vec![proto::ResourceSpans {
                resource: self.resource.get().cloned(),
                scope_spans: vec![proto::ScopeSpans { scope: Some(scope()), spans }],
            }],
        };
        let raw = request.encode_to_vec();
        let posted = self.post(&self.settings.traces_url(), &raw, count, "span(s)").await;
        let outcome = posted.map(|bytes| Pushed { points: count, bytes, raw_bytes: raw.len(), took: began.elapsed() });
        self.spans.record(&self.settings.shown(), "trace push", &outcome);
        outcome.is_ok()
    }

    /// Post a request of `count` things, gzipped, and read the collector's answer. The size sent.
    async fn post(&self, url: &str, raw: &[u8], count: usize, things: &str) -> Result<usize> {
        let body = gzip(raw);
        let bytes = body.len();
        let response = self
            .client
            .post(url)
            .headers(self.headers.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/x-protobuf")
            .header(reqwest::header::CONTENT_ENCODING, "gzip")
            .body(body)
            .send()
            .await
            // Without the URL: its path may hold a key.
            .map_err(|e| anyhow::anyhow!("{}", crate::alerts::without_url(e)))?;
        let status = response.status();
        let answer = response.bytes().await.unwrap_or_default();
        if !status.is_success() {
            use prost::Message;
            let said = proto::Status::decode(answer.as_ref())
                .ok()
                .map(|s| s.message)
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| String::from_utf8_lossy(&answer).chars().take(300).collect());
            bail!(
                "the collector answered {status}{}",
                if said.trim().is_empty() { String::new() } else { format!(": {}", said.trim()) }
            );
        }
        if let Some(partial) = refused(&answer) {
            bail!(
                "the collector refused {} of {count} {things}: {}",
                partial.rejected_data_points,
                partial.error_message
            );
        }
        Ok(bytes)
    }
}

impl Going {
    /// Log and count one push's outcome: a failure at once and then hourly while it lasts, the
    /// first success and a recovery at info.
    fn record(&self, endpoint: &str, push: &str, outcome: &Result<Pushed>) {
        let next = if push == "push" { "the next one carries the totals" } else { "its spans are lost" };
        let mut failing = self.failing.lock().expect("otlp lock");
        match outcome {
            Ok(p) => {
                if let Some((since, _)) = failing.take() {
                    tracing::info!(%endpoint, failed_for = ?since.elapsed(), "OTLP {push}es work again");
                } else if !self.pushed.swap(true, Relaxed) {
                    let (points, bytes, raw_bytes, took) = (p.points, p.bytes, p.raw_bytes, p.took);
                    tracing::info!(%endpoint, points, bytes, raw_bytes, ?took, "first OTLP {push} sent");
                } else {
                    let (points, bytes, raw_bytes, took) = (p.points, p.bytes, p.raw_bytes, p.took);
                    tracing::debug!(%endpoint, points, bytes, raw_bytes, ?took, "OTLP {push} sent");
                }
            }
            Err(e) => {
                self.failures.fetch_add(1, Relaxed);
                let now = Instant::now();
                match &mut *failing {
                    None => {
                        tracing::warn!(%endpoint, error = %format!("{e:#}"), "OTLP {push} failed ({next}; warned again hourly while it fails)");
                        *failing = Some((now, now));
                    }
                    Some((since, told)) if now.duration_since(*told) >= REMIND => {
                        tracing::warn!(%endpoint, failing_for = ?since.elapsed(), error = %format!("{e:#}"), "OTLP {push}es still fail");
                        *told = now;
                    }
                    Some(_) => tracing::debug!(%endpoint, error = %format!("{e:#}"), "OTLP {push} failed"),
                }
            }
        }
    }
}

/// The collector's partial success, when it refused any data points.
fn refused(answer: &[u8]) -> Option<proto::ExportMetricsPartialSuccess> {
    use prost::Message;
    let response = proto::ExportMetricsServiceResponse::decode(answer).ok()?;
    response.partial_success.filter(|p| p.rejected_data_points > 0)
}

/// The request: the engine as the resource (`service.*`, `host.name`, the environment), its
/// metrics under the `ductus` scope.
fn request(engine: &Engine, metrics: Vec<proto::Metric>) -> Vec<u8> {
    use prost::Message;
    proto::ExportMetricsServiceRequest {
        resource_metrics: vec![proto::ResourceMetrics {
            resource: Some(resource(engine)),
            scope_metrics: vec![proto::ScopeMetrics { scope: Some(scope()), metrics }],
        }],
    }
    .encode_to_vec()
}

fn resource(engine: &Engine) -> proto::Resource {
    proto::Resource {
        attributes: vec![
            proto::KeyValue::new("service.name", "ductus"),
            proto::KeyValue::new("service.version", env!("CARGO_PKG_VERSION")),
            proto::KeyValue::new("service.instance.id", &engine.instance),
            proto::KeyValue::new("host.name", &engine.host),
            proto::KeyValue::new("deployment.environment.name", &engine.environment),
        ],
    }
}

fn scope() -> proto::InstrumentationScope {
    proto::InstrumentationScope { name: "ductus".into(), version: env!("CARGO_PKG_VERSION").into() }
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut out = flate2::write::GzEncoder::new(Vec::with_capacity(bytes.len() / 4), flate2::Compression::fast());
    let _ = out.write_all(bytes);
    out.finish().unwrap_or_default()
}

/// Push every `interval` while the engine runs, when `telemetry.otlp` is set; nothing at all
/// when it isn't. The first push is one interval after the start.
pub fn start(engine: &Arc<Engine>) {
    let Some(otlp) = engine.otlp.clone() else { return };
    let every = otlp.settings.interval;
    tracing::info!(endpoint = %otlp.settings.shown(), every = ?every, "metrics pushed with OTLP");
    let _ = otlp.resource.set(resource(engine));
    crate::traces::start(&otlp, engine.store.clone(), engine.ended.clone());
    let weak = Arc::downgrade(engine);
    tokio::spawn(engine.ended.clone().run_until_cancelled_owned(async move {
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let Some(engine) = weak.upgrade() else { return };
            let outcome = otlp.push(&engine).await;
            drop(engine);
            otlp.metrics.record(&otlp.settings.shown(), "push", &outcome);
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;

    fn metric(name: &'static str) -> &'static crate::api::Metric {
        crate::api::METRICS.iter().find(|m| m.name == name).unwrap()
    }

    /// Each kind becomes OTLP's: a counter a cumulative monotonic sum from the start, a gauge a
    /// gauge, a histogram per-bucket counts with `BUCKETS` as bounds; integers stay `as_int`; an
    /// empty family isn't sent.
    #[test]
    fn samples_become_data_points_of_their_kind() {
        let started = chrono::Utc::now() - chrono::Duration::hours(1);
        let now = chrono::Utc::now();
        let mut p = Points::new(started, now);
        p.family(metric("ductus_messages_received_total"));
        p.sample(&[("interface", "adt")], 12u64.into());
        p.family(metric("ductus_queue_oldest_seconds"));
        p.sample(&[("interface", "adt"), ("destination", "lab")], 2.5.into());
        p.family(metric("ductus_alerts_open"));
        p.family(metric("ductus_send_seconds"));
        let h = stats::Histogram::default();
        h.observe(Duration::from_micros(400));
        h.observe(Duration::from_millis(3));
        h.observe(Duration::from_secs(4000));
        p.histogram(&[("interface", "adt"), ("destination", "lab")], &h);
        let metrics = p.finish();
        assert_eq!(
            metrics.iter().map(|m| (m.name.as_str(), m.unit.as_str())).collect::<Vec<_>>(),
            [
                ("ductus_messages_received_total", ""),
                ("ductus_queue_oldest_seconds", "s"),
                ("ductus_send_seconds", "s")
            ],
            "ductus_alerts_open had no sample"
        );
        assert_eq!(Points::count(&metrics), 3);

        let sum = metrics[0].sum.as_ref().unwrap();
        assert!(sum.is_monotonic && sum.aggregation_temporality == CUMULATIVE);
        let point = &sum.data_points[0];
        assert_eq!((point.as_int, point.as_double), (Some(12), None));
        assert_eq!(point.attributes, [proto::KeyValue::new("interface", "adt")]);
        assert_eq!((point.start_time_unix_nano, point.time_unix_nano), (unix_nanos(started), unix_nanos(now)));

        let gauge = &metrics[1].gauge.as_ref().unwrap().data_points[0];
        assert_eq!((gauge.as_double, gauge.start_time_unix_nano), (Some(2.5), 0));

        let h = &metrics[2].histogram.as_ref().unwrap().data_points[0];
        assert_eq!((h.count, h.explicit_bounds.len(), h.bucket_counts.len()), (3, 17, 18));
        assert_eq!(
            (h.bucket_counts[0], h.bucket_counts[3], h.bucket_counts[17]),
            (1, 1, 1),
            "per bucket, not cumulative"
        );
        assert!((h.sum.unwrap() - 4000.0034).abs() < 1e-9, "{:?}", h.sum);
    }

    /// The wire format, checked by hand against opentelemetry-proto's field numbers: what makes
    /// a real collector read it (our own decoding would agree with any numbering).
    #[test]
    fn the_bytes_are_opentelemetry_protos() {
        let point = proto::NumberDataPoint { as_int: Some(1), time_unix_nano: 2, ..Default::default() };
        // time_unix_nano: field 3, fixed64 (wire type 1) → 0x19; as_int: field 6, sfixed64 → 0x31.
        assert_eq!(point.encode_to_vec(), [0x19, 2, 0, 0, 0, 0, 0, 0, 0, 0x31, 1, 0, 0, 0, 0, 0, 0, 0]);
        let point = proto::NumberDataPoint { as_double: Some(0.0), ..Default::default() };
        assert_eq!(point.encode_to_vec(), [0x21, 0, 0, 0, 0, 0, 0, 0, 0], "as_double: field 4, double");
        let metric = proto::Metric {
            name: "m".into(),
            sum: Some(proto::Sum { aggregation_temporality: 2, is_monotonic: true, data_points: vec![] }),
            ..Default::default()
        };
        // name: field 1 → 0x0a; sum: field 7, length-delimited → 0x3a, its temporality (2) and
        // monotonic (3) as varints.
        assert_eq!(metric.encode_to_vec(), [0x0a, 1, b'm', 0x3a, 4, 0x10, 2, 0x18, 1]);
        let gauge = proto::Metric { gauge: Some(proto::Gauge::default()), ..Default::default() };
        assert_eq!(gauge.encode_to_vec(), [0x2a, 0], "gauge: field 5");
        let histogram = proto::Metric { histogram: Some(proto::Histogram::default()), ..Default::default() };
        assert_eq!(histogram.encode_to_vec(), [0x4a, 0], "histogram: field 9");
        let kv = proto::KeyValue::new("k", "v");
        assert_eq!(
            kv.encode_to_vec(),
            [0x0a, 1, b'k', 0x12, 3, 0x0a, 1, b'v'],
            "key 1, value 2 holding string_value 1"
        );
        let h = proto::HistogramDataPoint {
            count: 1,
            bucket_counts: vec![1],
            explicit_bounds: vec![],
            attributes: vec![kv],
            ..Default::default()
        };
        let bytes = h.encode_to_vec();
        // count: field 4 fixed64 (0x21); bucket_counts: field 6 packed (0x32, 8 bytes); attributes: field 9 (0x4a).
        assert_eq!(&bytes[..9], [0x21, 1, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&bytes[9..11], [0x32, 8]);
        assert_eq!(bytes[19], 0x4a);
        let partial = proto::ExportMetricsServiceResponse {
            partial_success: Some(proto::ExportMetricsPartialSuccess {
                rejected_data_points: 3,
                error_message: "x".into(),
            }),
        };
        assert_eq!(refused(&partial.encode_to_vec()).map(|p| p.rejected_data_points), Some(3));
        assert!(refused(&[]).is_none(), "an empty answer is a full success");
        let span = proto::Span {
            trace_id: vec![9],
            span_id: vec![8],
            parent_span_id: vec![7],
            name: "n".into(),
            kind: proto::KIND_CLIENT,
            start_time_unix_nano: 1,
            links: vec![proto::SpanLink::default()],
            status: Some(proto::SpanStatus { message: "e".into(), code: proto::STATUS_ERROR }),
            ..Default::default()
        };
        // trace_id 1, span_id 2, parent_span_id 4, name 5, kind 6, start 7 (fixed64), links 13,
        // status 15 (message 2, code 3).
        let expected = [
            &[0x0a, 1, 9, 0x12, 1, 8, 0x22, 1, 7, 0x2a, 1, b'n', 0x30, 3, 0x39, 1, 0, 0, 0, 0, 0, 0, 0][..],
            &[0x6a, 0, 0x7a, 5, 0x12, 1, b'e', 0x18, 2],
        ];
        assert_eq!(span.encode_to_vec(), expected.concat());
    }

    #[test]
    fn units_come_from_the_names() {
        assert_eq!(unit("ductus_gc_pause_seconds_total"), "s");
        assert_eq!(unit("ductus_heap_used_bytes"), "By");
        assert_eq!(unit("ductus_deliveries_total"), "");
        assert_eq!(push_timeout(Duration::from_secs(1)), Duration::from_secs(10));
        assert_eq!(push_timeout(Duration::from_secs(60)), Duration::from_secs(30));
    }
}
