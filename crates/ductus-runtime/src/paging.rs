//! Alert channels that page a person: PagerDuty (Events API v2) and text messages through Twilio
//! or AWS SNS (`alerts.sms`). Each is one HTTPS call; `alerts.rs` owns retries and the outbox.
//!
//! No vendor SDK: each API is a form or JSON body over the engine's own HTTP client, and SNS's
//! request signature (AWS Signature Version 4) is a few HMACs (`sigv4`), tested against AWS's
//! published example.

use anyhow::{Result, anyhow, bail};
use aws_lc_rs::hmac;
use chrono::{DateTime, Utc};
use ductus_core::alerts::{Notice, PagerDuty, Severity, Sms};
use sha2::{Digest, Sha256};

/// PagerDuty's Events API v2 (`url` overrides it: the EU service, a fake in tests).
const PAGERDUTY: &str = "https://events.pagerduty.com/v2/enqueue";
/// The most characters a text carries: phones get the headline, the console has the rest.
pub const SMS_MAX: usize = 300;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// An error from reqwest without the URL (it may hold an account id).
fn plain(e: reqwest::Error) -> String {
    crate::alerts::without_url(e)
}

async fn answered(response: reqwest::Response, what: &str) -> Result<()> {
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let text = response.text().await.unwrap_or_default();
    bail!("{what} answered {status}: {}", text.chars().take(200).collect::<String>())
}

// ---------------------------------------------------------------------------------------------
// PagerDuty

/// The event a notice is to PagerDuty: `trigger` when an alert fires or gets worse, `resolve` when
/// it recovers; nothing for a reminder (PagerDuty escalates on its own).
pub fn pagerduty_event(routing_key: &str, notice: &Notice<'_>) -> Option<serde_json::Value> {
    let action = match notice.kind {
        "fired" | "escalated" | "test" => "trigger",
        "recovered" => "resolve",
        _ => return None,
    };
    let dedup = if notice.kind == "test" {
        format!("ductus:{}:test", notice.environment)
    } else {
        format!("ductus:{}:{}", notice.environment, notice.id)
    };
    let mut event = serde_json::json!({
        "routing_key": routing_key,
        "event_action": action,
        "dedup_key": dedup,
    });
    if action == "trigger" {
        let severity = match notice.severity {
            Some(Severity::Critical) => "critical",
            Some(Severity::Warning) => "warning",
            None => "info",
        };
        event["payload"] = serde_json::json!({
            "summary": notice.title().chars().take(1024).collect::<String>(),
            "source": format!("ductus {}", notice.environment),
            "severity": severity,
            "timestamp": notice.at.to_rfc3339(),
            "component": notice.interface,
            "group": notice.destination,
            "class": notice.condition.map(|c| c.label()),
            "custom_details": notice.webhook_body(ductus_core::alerts::WebhookFormat::Json),
        });
    }
    Some(event)
}

/// Where a channel's PagerDuty events go.
pub fn pagerduty_url(pd: &PagerDuty) -> &str {
    pd.url.as_deref().unwrap_or(PAGERDUTY)
}

/// The text-message service's name and its API's URL.
pub fn sms_url(provider: &Sms) -> Option<(&'static str, String)> {
    if let Some(t) = &provider.twilio {
        return Some(("Twilio", t.url.clone().unwrap_or_else(|| "https://api.twilio.com".into())));
    }
    provider.sns.as_ref().map(|s| ("AWS SNS", sns_endpoint(s)))
}

fn sns_endpoint(s: &ductus_core::alerts::Sns) -> String {
    s.url.clone().unwrap_or_else(|| format!("https://sns.{}.amazonaws.com/", s.region))
}

async fn enqueue(client: &reqwest::Client, url: &str, event: &serde_json::Value) -> Result<()> {
    let response = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(event.to_string())
        .send()
        .await
        .map_err(|e| anyhow!("calling PagerDuty: {}", plain(e)))?;
    answered(response, "PagerDuty").await
}

/// Send a notice to PagerDuty. A test triggers and then resolves, so it opens no incident that
/// stays open.
pub async fn pagerduty(client: &reqwest::Client, pd: &PagerDuty, notice: &Notice<'_>) -> Result<()> {
    let url = pagerduty_url(pd);
    let Some(event) = pagerduty_event(&pd.routing_key, notice) else { return Ok(()) };
    enqueue(client, url, &event).await?;
    if notice.kind == "test" {
        let resolve = Notice { kind: "recovered", ..notice.clone() };
        let mut event = pagerduty_event(&pd.routing_key, &resolve).expect("a recovery is an event");
        event["dedup_key"] = serde_json::json!(format!("ductus:{}:test", notice.environment));
        enqueue(client, url, &event).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Text messages

/// A notice as a text: its title, at most `SMS_MAX` characters.
pub fn sms_text(notice: &Notice<'_>) -> String {
    let title = notice.title();
    if title.chars().count() <= SMS_MAX {
        return title;
    }
    let mut short: String = title.chars().take(SMS_MAX - 1).collect();
    short.push('…');
    short
}

fn form(pairs: &[(&str, &str)]) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish()
}

/// Send one text to one number through the provider `alerts.sms` names.
pub async fn sms(client: &reqwest::Client, provider: &Sms, to: &str, text: &str) -> Result<()> {
    if let Some(t) = &provider.twilio {
        let base = t.url.as_deref().unwrap_or("https://api.twilio.com").trim_end_matches('/');
        let url = format!("{base}/2010-04-01/Accounts/{}/Messages.json", t.account);
        let body = form(&[("To", to), ("From", &t.from), ("Body", text)]);
        let response = client
            .post(url)
            .basic_auth(&t.account, Some(&t.token))
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| anyhow!("calling Twilio: {}", plain(e)))?;
        return answered(response, "Twilio").await;
    }
    if let Some(s) = &provider.sns {
        let url = sns_endpoint(s);
        let parsed = url::Url::parse(&url)?;
        let host = match (parsed.host_str(), parsed.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_string(),
            _ => bail!("alerts.sms.sns.url has no host"),
        };
        let body = form(&[
            ("Action", "Publish"),
            ("Message", text),
            ("PhoneNumber", to),
            ("Version", "2010-03-31"),
            ("MessageAttributes.entry.1.Name", "AWS.SNS.SMS.SMSType"),
            ("MessageAttributes.entry.1.Value.DataType", "String"),
            ("MessageAttributes.entry.1.Value.StringValue", "Transactional"),
        ]);
        let request = Request {
            method: "POST",
            host: &host,
            path: parsed.path(),
            query: "",
            content_type: "application/x-www-form-urlencoded; charset=utf-8",
            body: body.as_bytes(),
        };
        let key = Key { access: &s.access_key, secret: &s.secret_key, token: s.session_token.as_deref() };
        let signed = sigv4(&request, &key, &s.region, "sns", Utc::now());
        let mut call = client
            .post(&url)
            .header(reqwest::header::CONTENT_TYPE, request.content_type)
            .header("x-amz-date", &signed.date)
            .header(reqwest::header::AUTHORIZATION, &signed.authorization);
        if let Some(token) = key.token {
            call = call.header("x-amz-security-token", token);
        }
        let response = call.body(body).send().await.map_err(|e| anyhow!("calling AWS SNS: {}", plain(e)))?;
        return answered(response, "AWS SNS").await;
    }
    bail!("no `sms:` provider in alerts (twilio or sns)")
}

// ---------------------------------------------------------------------------------------------
// AWS Signature Version 4

/// What's signed of a request.
pub struct Request<'a> {
    pub method: &'a str,
    /// With its port when it isn't the scheme's.
    pub host: &'a str,
    pub path: &'a str,
    /// Already in canonical form (sorted, encoded); empty for none.
    pub query: &'a str,
    pub content_type: &'a str,
    pub body: &'a [u8],
}

pub struct Key<'a> {
    pub access: &'a str,
    pub secret: &'a str,
    /// A temporary credential's session token (signed as `x-amz-security-token`).
    pub token: Option<&'a str>,
}

pub struct Signed {
    /// `x-amz-date`.
    pub date: String,
    pub authorization: String,
}

fn mac(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data).as_ref().to_vec()
}

/// The signing key for a day, region and service.
fn signing_key(secret: &str, day: &str, region: &str, service: &str) -> Vec<u8> {
    let k = mac(format!("AWS4{secret}").as_bytes(), day.as_bytes());
    let k = mac(&k, region.as_bytes());
    let k = mac(&k, service.as_bytes());
    mac(&k, b"aws4_request")
}

/// Sign a request (headers `content-type`, `host`, `x-amz-date`, and `x-amz-security-token` with
/// a session token).
pub fn sigv4(r: &Request<'_>, key: &Key<'_>, region: &str, service: &str, at: DateTime<Utc>) -> Signed {
    let date = at.format("%Y%m%dT%H%M%SZ").to_string();
    let day = &date[..8];
    let mut headers = vec![("content-type", r.content_type), ("host", r.host), ("x-amz-date", &date)];
    if let Some(token) = key.token {
        headers.push(("x-amz-security-token", token));
    }
    let canonical_headers: String = headers.iter().map(|(k, v)| format!("{k}:{}\n", v.trim())).collect();
    let signed_headers = headers.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(";");
    let path = if r.path.is_empty() { "/" } else { r.path };
    let canonical = format!(
        "{}\n{path}\n{}\n{canonical_headers}\n{signed_headers}\n{}",
        r.method,
        r.query,
        hex(&Sha256::digest(r.body))
    );
    let scope = format!("{day}/{region}/{service}/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{date}\n{scope}\n{}", hex(&Sha256::digest(canonical.as_bytes())));
    let signature = hex(&mac(&signing_key(key.secret, day, region, service), to_sign.as_bytes()));
    Signed {
        authorization: format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            key.access
        ),
        date,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn notice(kind: &'static str) -> Notice<'static> {
        Notice {
            kind,
            id: 41,
            key: "destination:adt/lab",
            interface: "adt",
            destination: Some("lab"),
            condition: Some(ductus_core::alerts::Condition::Stalled),
            severity: Some(Severity::Critical),
            since: Some(Utc.with_ymd_and_hms(2026, 12, 15, 10, 0, 0).unwrap()),
            at: Utc.with_ymd_and_hms(2026, 12, 15, 10, 12, 0).unwrap(),
            summary: "stalled: nothing sent for 12 min, 340 waiting",
            environment: "prod",
            zone: Default::default(),
        }
    }

    #[test]
    fn an_alert_is_one_pagerduty_incident_from_firing_to_recovery() {
        let fired = pagerduty_event("key", &notice("fired")).unwrap();
        assert_eq!(fired["event_action"], "trigger");
        assert_eq!(fired["dedup_key"], "ductus:prod:41");
        assert_eq!(fired["payload"]["severity"], "critical");
        assert_eq!(fired["payload"]["component"], "adt");
        assert_eq!(fired["payload"]["custom_details"]["summary"], "stalled: nothing sent for 12 min, 340 waiting");
        let escalated = pagerduty_event("key", &notice("escalated")).unwrap();
        assert_eq!(escalated["dedup_key"], fired["dedup_key"]);
        let resolved = pagerduty_event("key", &notice("recovered")).unwrap();
        assert_eq!((resolved["event_action"].as_str(), resolved.get("payload")), (Some("resolve"), None));
        assert_eq!(resolved["dedup_key"], fired["dedup_key"]);
        assert!(pagerduty_event("key", &notice("reminded")).is_none(), "PagerDuty escalates by itself");
    }

    #[test]
    fn a_text_is_the_title_cut_to_fit() {
        let n = notice("fired");
        assert_eq!(sms_text(&n), n.title());
        let long = "x".repeat(400);
        let n = Notice { interface: &long, ..notice("fired") };
        let text = sms_text(&n);
        assert_eq!((text.chars().count(), text.ends_with('…')), (SMS_MAX, true));
    }

    /// AWS's own example (the IAM ListUsers request in "Create a signed AWS API request"): the
    /// signing key and the signature must match what AWS published.
    #[test]
    fn signs_as_aws_published() {
        let secret = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY";
        assert_eq!(
            hex(&signing_key(secret, "20120215", "us-east-1", "iam")),
            "f4780e2d9f65fa895f9c67b32ce1baf0b0d8a43505a000a1a9e090d414db404d"
        );
        let request = Request {
            method: "GET",
            host: "iam.amazonaws.com",
            path: "/",
            query: "Action=ListUsers&Version=2010-05-08",
            content_type: "application/x-www-form-urlencoded; charset=utf-8",
            body: b"",
        };
        let key = Key { access: "AKIDEXAMPLE", secret, token: None };
        let at = Utc.with_ymd_and_hms(2015, 8, 30, 12, 36, 0).unwrap();
        let signed = sigv4(&request, &key, "us-east-1", "iam", at);
        assert_eq!(signed.date, "20150830T123600Z");
        assert_eq!(
            signed.authorization,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/iam/aws4_request, \
             SignedHeaders=content-type;host;x-amz-date, \
             Signature=5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7"
        );
    }
}
