//! `telemetry:` in ductus.yaml: the engine's metrics pushed to an observability tool (OTLP).
//!
//! ```yaml
//! telemetry:
//!   otlp:
//!     endpoint: https://otel-collector.hospital.org:4318
//!     interval: 60s
//!     headers: { authorization: "Bearer ${secret:OTLP_TOKEN}" }
//! ```

use anyhow::{Result, bail};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::time::Duration;

/// Where the engine sends its metrics besides `GET /api/v1/metrics` (which Prometheus scrapes).
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TelemetrySettings {
    /// Push the metrics to an OpenTelemetry collector or an observability service that takes
    /// OTLP over HTTP (Datadog, Dynatrace, Splunk, New Relic, Honeycomb, Grafana Cloud, Azure
    /// Monitor through a collector...), every `interval`. The same families and labels as
    /// `/metrics`, so dashboards and alerts read alike from either.
    ///
    /// Use it where your tool takes pushes and can't scrape the engine (a cloud service that
    /// can't reach the server, a site whose monitoring is OpenTelemetry). Where Prometheus or an
    /// agent already scrapes `/metrics`, there's nothing to add. Off unless set: without it the
    /// engine runs no timer for it. Default: none. Example: `otlp: { endpoint:
    /// http://localhost:4318 }`.
    #[serde(default)]
    pub otlp: Option<Otlp>,
}

/// `telemetry.otlp`: OTLP over HTTP with protobuf.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Otlp {
    /// The collector's address, as `http://` or `https://`. Metrics go to its `/v1/metrics`,
    /// added unless the address already ends with it: give the base address your tool's docs
    /// give (`https://otlp.example.com/otlp` posts to `https://otlp.example.com/otlp/v1/metrics`).
    /// A local OpenTelemetry Collector listens on `http://localhost:4318`. Required. Example:
    /// `endpoint: https://otel-collector.hospital.org:4318`.
    pub endpoint: String,
    /// How often the metrics are pushed, at least `1s`. Each push reads the queue sizes (one
    /// query, as a scrape does) and sends every series; most tools keep one point a minute or
    /// less. A push that fails isn't sent again: counters and histograms are totals since the
    /// engine started, so the next push carries what the failed one would have. Default: `60s`.
    /// Example: `interval: 15s`.
    #[serde(default = "default_interval", deserialize_with = "crate::config::duration")]
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::Duration"))]
    pub interval: Duration,
    /// Also send traces: a share of messages followed from receipt to each destination, so a slow
    /// one shows where its time went (the queue, the code, the receiver). To the same collector,
    /// at `/v1/traces`. No span holds a payload, an ordering key or a control id.
    ///
    /// Use it when your tool shows traces and "why was this one slow" is a question you have; the
    /// metrics already say what's slow in general. Default: none (off). Example: `traces: {
    /// sample: 0.05 }`.
    #[serde(default)]
    pub traces: Option<TraceSettings>,
    /// HTTP headers sent with each push: how most services take their key. Keep the key in a
    /// secret (`${secret:NAME}`), read for the environment the engine runs in. Default: none.
    /// Example: `headers: { dd-api-key: "${secret:DD_API_KEY}" }`.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// A CA to trust for the collector besides the ones this server trusts (a `certificates:`
    /// entry in resources.yaml), for an internal collector with a private CA's certificate.
    /// Default: the system's trusted CAs only. Example: `ca: hospital-ca`.
    #[serde(default)]
    pub ca: Option<String>,
    /// A client certificate to present to the collector (a `certificates:` entry with its key),
    /// for collectors that admit senders by certificate. Default: none. Example: `certificate:
    /// ductus-client`.
    #[serde(default)]
    pub certificate: Option<String>,
}

/// `telemetry.otlp.traces`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TraceSettings {
    /// The share of messages traced, over 0 and up to 1 (all of them). Each traced message is
    /// three or four spans, plus two or three per further destination, and most tools bill by the
    /// span: a feed of 100,000 messages a day at `0.01` is about 4,000 spans a day. `1` suits a test
    /// environment, or a feed of a few thousand a day. Default: `0.01`. Example: `sample: 0.05`.
    #[serde(default = "default_sample")]
    pub sample: f64,
}

fn default_sample() -> f64 {
    0.01
}

fn default_interval() -> Duration {
    Duration::from_secs(60)
}

/// The paths OTLP/HTTP takes metrics and traces at.
const METRICS_PATH: &str = "/v1/metrics";
const TRACES_PATH: &str = "/v1/traces";

impl Otlp {
    /// Where pushes are posted: the endpoint with `/v1/metrics` after it, unless it ends with that.
    pub fn url(&self) -> String {
        let base = self.endpoint.trim().trim_end_matches('/');
        if base.ends_with(METRICS_PATH) { base.to_string() } else { format!("{base}{METRICS_PATH}") }
    }

    /// Where traces are posted: beside the metrics.
    pub fn traces_url(&self) -> String {
        let metrics = self.url();
        format!("{}{TRACES_PATH}", metrics.strip_suffix(METRICS_PATH).unwrap_or(&metrics))
    }

    /// The endpoint for logs and messages: scheme, host and port only (a path or query may hold
    /// a key).
    pub fn shown(&self) -> String {
        match url::Url::parse(self.endpoint.trim()) {
            Ok(u) => format!("{}://{}", u.scheme(), u.authority().rsplit('@').next().unwrap_or_default()),
            Err(_) => "(not a URL)".into(),
        }
    }

    fn check(&self) -> Result<()> {
        let url = url::Url::parse(self.endpoint.trim())
            .map_err(|e| anyhow::anyhow!("otlp.endpoint: {e}: write it like http://localhost:4318"))?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            bail!("otlp.endpoint must be an http:// or https:// address, like http://localhost:4318");
        }
        if self.interval < Duration::from_secs(1) {
            bail!("otlp.interval must be at least 1s (default 60s)");
        }
        if let Some(t) = self.traces
            && !(t.sample > 0.0 && t.sample <= 1.0)
        {
            bail!("otlp.traces.sample is a share of messages, over 0 and up to 1 (0.01 is one in a hundred)");
        }
        for (name, value) in &self.headers {
            let token = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
            if name.is_empty() || !name.chars().all(token) {
                bail!("otlp.headers: `{name}` isn't a valid header name (letters, digits and `-`)");
            }
            if value.chars().any(|c| c.is_control() && c != '\t') {
                bail!("otlp.headers.{name}: a header's value can't hold a line break");
            }
        }
        Ok(())
    }
}

impl TelemetrySettings {
    pub(crate) fn check(&self) -> Result<()> {
        if let Some(otlp) = &self.otlp {
            otlp.check()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn otlp(endpoint: &str) -> Otlp {
        Otlp {
            endpoint: endpoint.into(),
            interval: default_interval(),
            traces: None,
            headers: BTreeMap::new(),
            ca: None,
            certificate: None,
        }
    }

    #[test]
    fn metrics_go_to_v1_metrics_under_the_endpoint() {
        assert_eq!(otlp("http://localhost:4318").url(), "http://localhost:4318/v1/metrics");
        assert_eq!(otlp("http://localhost:4318/").url(), "http://localhost:4318/v1/metrics");
        assert_eq!(otlp("https://o.example.com/otlp").url(), "https://o.example.com/otlp/v1/metrics");
        assert_eq!(otlp("https://o.example.com/v1/metrics").url(), "https://o.example.com/v1/metrics", "as given");
        assert_eq!(otlp("https://o.example.com/otlp/").traces_url(), "https://o.example.com/otlp/v1/traces");
        assert_eq!(otlp("https://o.example.com/v1/metrics").traces_url(), "https://o.example.com/v1/traces");
        assert_eq!(otlp("https://user:pw@o.example.com:4318/k/abc?key=1").shown(), "https://o.example.com:4318");
    }

    #[test]
    fn a_wrong_endpoint_interval_or_header_is_refused() {
        assert!(otlp("http://localhost:4318").check().is_ok());
        for (bad, says) in [("localhost:4318", "http:// or https://"), ("not a url", "write it like")] {
            let err = format!("{:#}", otlp(bad).check().unwrap_err());
            assert!(err.contains(says), "{bad}: {err}");
        }
        let mut o = otlp("http://localhost:4318");
        o.interval = Duration::from_millis(500);
        assert!(format!("{:#}", o.check().unwrap_err()).contains("at least 1s"));
        for (sample, ok) in [(0.0, false), (-1.0, false), (1.5, false), (f64::NAN, false), (1.0, true), (0.001, true)] {
            let mut o = otlp("http://localhost:4318");
            o.traces = Some(TraceSettings { sample });
            assert_eq!(o.check().is_ok(), ok, "{sample}");
        }
        let mut o = otlp("http://localhost:4318");
        o.headers.insert("api key".into(), "x".into());
        assert!(format!("{:#}", o.check().unwrap_err()).contains("valid header name"));
        let mut o = otlp("http://localhost:4318");
        o.headers.insert("x-key".into(), "a\nb".into());
        assert!(format!("{:#}", o.check().unwrap_err()).contains("line break"));
    }
}
