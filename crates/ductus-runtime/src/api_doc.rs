//! The OpenAPI 3.1 document of a project's HTTP sources (1.1.6): what a partner needs to call
//! them. `ductus api doc` writes it; the console's interface page downloads one interface's.
//!
//! Made from the configuration alone: each source's path, method and `{params}`, its body's
//! media type from `format` (and its JSON Schema from `schema:`), how callers authenticate
//! (`auth:`), and the answers the engine itself gives (202, 400, 401, 413, 429, 503). What a
//! respond-mode interface's code returns isn't known here: its 200 is described, not typed.

use anyhow::{Context, Result};
use ductus_core::config::{HttpMode, InterfaceConfig, Source};
use ductus_core::format::Format;
use serde_json::{Map, Value, json};

/// The document for `configs` (their HTTP sources; others are left out), titled `title`.
pub fn document(title: &str, version: &str, configs: &[&InterfaceConfig]) -> Result<Value> {
    let mut paths = Map::new();
    let (mut keys, mut bearer) = (false, false);
    let mut sorted: Vec<&&InterfaceConfig> =
        configs.iter().filter(|c| matches!(c.source, Source::Http { .. })).collect();
    sorted.sort_by_key(|c| &c.name);
    for config in sorted {
        let Source::Http { port, path, method, mode, tls, auth, schema, .. } = &config.source else { continue };
        let scheme = if tls.is_some() { "https" } else { "http" };
        let mut operation = Map::new();
        operation.insert("operationId".into(), config.name.clone().into());
        operation.insert("tags".into(), json!([config.name]));
        let summary = config.about.description.clone().unwrap_or_else(|| format!("The `{}` interface", config.name));
        operation.insert("summary".into(), summary.into());
        operation.insert(
            "servers".into(),
            json!([{
                "url": format!("{scheme}://{{host}}:{port}"),
                "variables": { "host": { "default": "ductus.example.org", "description": "The engine's address" } },
            }]),
        );
        let params: Vec<Value> = path_params(path)
            .into_iter()
            .map(|p| json!({ "name": p, "in": "path", "required": true, "schema": { "type": "string" } }))
            .collect();
        if !params.is_empty() {
            operation.insert("parameters".into(), params.into());
        }
        let method = method.to_ascii_lowercase();
        if method != "get" && method != "delete" {
            let body_schema = match schema {
                Some(file) => {
                    let text = std::fs::read_to_string(config.dir.join(file))
                        .with_context(|| format!("interface `{}`: reading `schema: {file}`", config.name))?;
                    let mut s: Value = serde_json::from_str(&text)
                        .with_context(|| format!("interface `{}`: `schema: {file}` isn't JSON", config.name))?;
                    // OpenAPI 3.1 takes JSON Schema 2020-12 as it is; `$schema` and `$id` belong to the file.
                    if let Some(o) = s.as_object_mut() {
                        o.remove("$schema");
                        o.remove("$id");
                    }
                    s
                }
                None => json!({}),
            };
            operation.insert(
                "requestBody".into(),
                json!({ "required": true, "content": { media_type(&config.format): { "schema": body_schema } } }),
            );
        }
        let mut security = Vec::new();
        if let Some(a) = auth {
            if !a.keys.is_empty() {
                keys = true;
                security.push(json!({ "apiKey": [] }));
            }
            if a.jwt.is_some() {
                bearer = true;
                security.push(json!({ "bearer": [] }));
            }
        }
        if !security.is_empty() {
            operation.insert("security".into(), security.into());
        }
        operation.insert("responses".into(), responses(*mode, config, auth.is_some(), schema.is_some()));
        let item = paths.entry(path.clone()).or_insert_with(|| json!({}));
        item.as_object_mut().expect("a path item").insert(method, operation.into());
    }
    let mut schemes = Map::new();
    if keys {
        schemes.insert(
            "apiKey".into(),
            json!({ "type": "apiKey", "in": "header", "name": "X-API-Key", "description": "The key you were given (`Authorization: ApiKey <key>` works too)." }),
        );
    }
    if bearer {
        schemes.insert(
            "bearer".into(),
            json!({ "type": "http", "scheme": "bearer", "bearerFormat": "JWT", "description": "A token from the identity provider this API names." }),
        );
    }
    let mut doc = json!({
        "openapi": "3.1.0",
        "info": { "title": title, "version": version },
        "paths": paths,
    });
    if !schemes.is_empty() {
        doc["components"] = json!({ "securitySchemes": schemes });
    }
    Ok(doc)
}

/// `{mrn}` and the like in a path, in order.
fn path_params(path: &str) -> Vec<String> {
    path.split('/').filter_map(|s| s.strip_prefix('{')?.strip_suffix('}')).map(str::to_string).collect()
}

fn media_type(format: &Format) -> &'static str {
    match format {
        Format::Json => "application/json",
        Format::Xml(_) => "application/xml",
        Format::Csv(_) => "text/csv",
        Format::Hl7 => "x-application/hl7-v2+er7",
        Format::Text | Format::Fixed(_) => "text/plain",
    }
}

fn error(description: &str) -> Value {
    json!({
        "description": description,
        "content": { "application/json": { "schema": { "type": "object", "properties": { "error": { "type": "string" } } } } },
    })
}

fn responses(mode: HttpMode, config: &InterfaceConfig, auth: bool, schema: bool) -> Value {
    let mut r = Map::new();
    match mode {
        HttpMode::Queue => {
            r.insert(
                "202".into(),
                json!({
                    "description": "Stored: it will be delivered. `quarantined: true` when it was stored but can't be delivered as it is.",
                    "content": { "application/json": { "schema": { "type": "object", "properties": {
                        "id": { "type": "integer" }, "quarantined": { "type": "boolean" } } } } },
                }),
            );
            if config.dedupe.is_some() {
                r.insert(
                    "200".into(),
                    json!({ "description": "A duplicate of one already stored: not stored again." }),
                );
            }
        }
        HttpMode::Respond => {
            r.insert("200".into(), json!({ "description": "What the interface's code answers." }));
            r.insert("422".into(), error("The code refused this request (`quarantine()`), with why."));
            r.insert("500".into(), error("The code failed."));
            r.insert("504".into(), error("The code took longer than 30 s."));
        }
    }
    if schema {
        r.insert(
            "400".into(),
            error("The body doesn't match the schema (`errors` lists the first five), or isn't JSON."),
        );
    }
    if auth {
        r.insert("401".into(), error("No key or token, or one this API doesn't take."));
    }
    r.insert("413".into(), error("The body is over this endpoint's size limit."));
    if matches!(&config.source, Source::Http { limit: Some(_), .. }) {
        r.insert("429".into(), error("Over this caller's limit: try again after `Retry-After` seconds."));
    }
    r.insert(
        "503".into(),
        error("Temporarily unavailable (the engine is stopping, or can't store now): try again after `Retry-After`."),
    );
    Value::Object(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_names_each_source_its_body_and_how_to_call_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("order.schema.json"),
            r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","required":["mrn"]}"#,
        )
        .unwrap();
        let load = |yaml: &str| {
            let mut c: InterfaceConfig = serde_yaml_ng::from_str(yaml).unwrap();
            c.dir = dir.path().to_path_buf();
            c
        };
        let orders = load(
            "name: orders\nabout: { description: New lab orders from clinics }\nsource: { http: { port: 8443, tls: { certificate: api }, path: /orders, auth: { keys: { a: aaaaaaaaaaaaaaaa } }, limit: { per_minute: 60 }, schema: order.schema.json } }\nformat: json\ndestinations: { r: { mllp: { host: h, port: 1 } } }\n",
        );
        let lookup = load(
            "name: lookup\nsource: { http: { port: 8081, path: '/patients/{mrn}', method: GET, mode: respond, auth: { jwt: { jwks: 'https://idp/jwks', issuer: i, audience: a } } } }\nformat: json\n",
        );
        let adt =
            load("name: adt\nsource: { mllp: { port: 2575 } }\ndestinations: { r: { mllp: { host: h, port: 1 } } }\n");
        let doc = document("Hospital APIs", "prod", &[&orders, &lookup, &adt]).unwrap();
        assert_eq!(doc["openapi"], "3.1.0");
        let post = &doc["paths"]["/orders"]["post"];
        assert_eq!(post["summary"], "New lab orders from clinics");
        assert_eq!(post["servers"][0]["url"], "https://{host}:8443");
        let body = &post["requestBody"]["content"]["application/json"]["schema"];
        assert_eq!(body["required"], json!(["mrn"]));
        assert!(body.get("$schema").is_none());
        assert_eq!(post["security"], json!([{ "apiKey": [] }]));
        let codes: Vec<&String> = post["responses"].as_object().unwrap().keys().collect();
        assert_eq!(codes, ["202", "400", "401", "413", "429", "503"]);
        let get = &doc["paths"]["/patients/{mrn}"]["get"];
        assert_eq!(get["parameters"][0]["name"], "mrn");
        assert!(get.get("requestBody").is_none());
        assert_eq!(get["security"], json!([{ "bearer": [] }]));
        assert!(get["responses"].get("422").is_some() && get["responses"].get("429").is_none());
        assert_eq!(doc["components"]["securitySchemes"]["apiKey"]["name"], "X-API-Key");
        assert_eq!(doc["paths"].as_object().unwrap().len(), 2, "the MLLP interface is left out");
    }
}
