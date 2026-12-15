//! `ductus api key` and `ductus api jwks`: the private key an `oauth2:` API entry signs its token
//! requests with (SMART Backend Services), and the public half to register with the server.

use anyhow::{Context, Result, anyhow, bail};
use ductus_core::{Environment, resources::Resources};
use std::io::IsTerminal;
use std::path::Path;

/// A new P-384 private key on stdout, for `ductus secret set` to read.
pub fn key() -> Result<()> {
    let pem = ductus_runtime::oauth::new_key_pem()?;
    if std::io::stdout().is_terminal() {
        eprintln!(
            "A new private key (P-384, for ES384). Don't keep it in a file: store it as a secret instead,\n  \
             ductus api key | ductus secret set EPIC_JWT_KEY --env prod\n\
             then name it in resources.yaml (`oauth2: {{ private_key: \"${{secret:EPIC_JWT_KEY}}\" }}`) and\n\
             register what `ductus api jwks <api> --env prod` prints with the server.\n"
        );
    }
    print!("{pem}");
    Ok(())
}

/// The JWK Set of an API entry's `oauth2.private_key`, in an environment.
pub fn jwks(api: &str, root: &Path, env: &str) -> Result<()> {
    let environment = Environment::load(root, env)?;
    let resources = Resources::load(root, &environment).context("resources.yaml")?;
    let set = jwks_of(&resources, api)?;
    println!("{}", serde_json::to_string_pretty(&set)?);
    Ok(())
}

/// The OpenAPI document of the project's HTTP sources (one port's, with `port`), to `out` or
/// stdout.
pub fn doc(root: &Path, env: &str, port: Option<u16>, out: Option<&Path>) -> Result<()> {
    let environment = Environment::load(root, env)?;
    let interfaces = crate::project::interface_dirs(root, &environment)?;
    for i in &interfaces {
        if let Err(e) = &i.config {
            bail!("{}: its config doesn't load: {e:#}", i.label());
        }
    }
    let configs: Vec<_> = interfaces
        .iter()
        .filter_map(|i| i.config.as_ref().ok())
        .filter(|c| match (&c.source, port) {
            (ductus_core::config::Source::Http { port: p, .. }, Some(want)) => *p == want,
            (ductus_core::config::Source::Http { .. }, None) => true,
            _ => false,
        })
        .collect();
    if configs.is_empty() {
        match port {
            Some(p) => bail!("no interface has an HTTP source on port {p}"),
            None => bail!("no interface has an HTTP source"),
        }
    }
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let title = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Ductus".into());
    let document = ductus_runtime::api_doc::document(&title, env, &configs)?;
    let text = serde_json::to_string_pretty(&document)? + "\n";
    match out {
        Some(file) => {
            std::fs::write(file, text).with_context(|| format!("writing {}", file.display()))?;
            eprintln!("wrote {} ({} paths)", file.display(), document["paths"].as_object().map_or(0, |p| p.len()));
        }
        None => print!("{text}"),
    }
    Ok(())
}

fn jwks_of(resources: &Resources, api: &str) -> Result<serde_json::Value> {
    let entry = resources.apis.get(api).ok_or_else(|| {
        let known: Vec<_> = resources.apis.keys().map(String::as_str).collect();
        anyhow!(
            "no api named `{api}` in resources.yaml (defined: {})",
            if known.is_empty() { "none".into() } else { known.join(", ") }
        )
    })?;
    let Some(oauth2) = &entry.oauth2 else { bail!("api `{api}` has no `oauth2:`: there's no key to register") };
    let Some(pem) = &oauth2.private_key else {
        bail!("api `{api}` signs in with a `client_secret`: there's no public key to register")
    };
    ductus_runtime::oauth::jwks(pem, oauth2.key_id.as_deref())
        .with_context(|| format!("api `{api}`: oauth2.private_key"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_jwks_is_the_entry_s_key_and_the_others_are_said() {
        let dir = tempfile::tempdir().unwrap();
        let pem = ductus_runtime::oauth::new_key_pem().unwrap();
        let yaml = format!(
            "apis:\n  epic:\n    url: https://fhir.example\n    oauth2:\n      token_url: https://fhir.example/token\n      client_id: c\n      key_id: prod-1\n      private_key: |\n{}\n  payer: {{ url: 'https://p', oauth2: {{ token_url: 'https://p/t', client_id: c, client_secret: s }} }}\n  plain: {{ url: 'https://q' }}\n",
            pem.lines().map(|l| format!("        {l}")).collect::<Vec<_>>().join("\n")
        );
        std::fs::write(dir.path().join("resources.yaml"), yaml).unwrap();
        let resources = Resources::load(dir.path(), &Environment::with_variables("dev", &[])).unwrap();
        let set = jwks_of(&resources, "epic").unwrap();
        assert_eq!(set["keys"][0]["kid"], "prod-1");
        assert_eq!(set["keys"][0]["kty"], "EC");
        assert!(set["keys"][0].get("d").is_none(), "never the private part");
        let said = |api: &str| jwks_of(&resources, api).unwrap_err().to_string();
        assert!(said("payer").contains("signs in with a `client_secret`"));
        assert!(said("plain").contains("has no `oauth2:`"));
        assert_eq!(said("nope"), "no api named `nope` in resources.yaml (defined: epic, payer, plain)");
    }
}
