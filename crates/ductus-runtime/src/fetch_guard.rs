//! Where interface code's HTTP requests may go (0.9.3, the sandbox review): every `fetch()` and
//! `api()` client is built with a guard, checked at three places so no path around it is left.
//!
//! - **The URL**, before the request (`Guard::url`): an address in it is checked as written.
//! - **The name's addresses** (the client's resolver, `Resolver`): a name that resolves only to
//!   refused addresses fails, so `http://metadata.internal/` can't stand in for
//!   `169.254.169.254`. (Behind an HTTP proxy, the proxy resolves names: only the URL is checked.)
//! - **Each redirect** (`redirects`): the next URL is checked as the first was, and a redirect
//!   that would send an `api()`'s headers (its token) to another origin, or a `fetch()` from
//!   `https` to plain `http`, is not followed: the code gets the 3xx answer and decides.
//!   reqwest drops `Authorization` and cookies on a redirect to another host, but not a header of
//!   the API's own (`x-api-key`): security finding F13.
//!
//! Always refused: link-local addresses (`169.254.0.0/16`, `fe80::/10`, a cloud's metadata
//! service). With `fetch.allow` in ductus.yaml, `fetch()` reaches only what it lists; `api()`
//! goes to its resources.yaml URL, which the list doesn't cover.

use ductus_core::allow::{Destinations, is_link_local};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

/// A request the guard refused: found in a reqwest error's chain, it makes the failure permanent
/// (the message is quarantined with the reason), not a network error to retry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

impl Refused {
    /// The refusal somewhere in `e`'s chain.
    pub fn in_chain<'e>(e: &'e (dyn std::error::Error + 'static)) -> Option<&'e Refused> {
        let mut next = Some(e);
        while let Some(e) = next {
            if let Some(refused) = e.downcast_ref::<Refused>() {
                return Some(refused);
            }
            next = e.source();
        }
        None
    }
}

/// What a client's requests may reach.
#[derive(Debug, Default)]
pub struct Guard {
    /// `fetch.allow`, for `fetch()`'s client; None for `api()`'s (and when there's no list).
    allow: Option<Destinations>,
}

impl Guard {
    /// Link-local addresses refused, nothing else (`api()`'s).
    pub const LINK_LOCAL: Guard = Guard { allow: None };

    /// For `fetch()`: link-local refused, and what `allow` doesn't list.
    pub fn fetch(allow: Option<Destinations>) -> Arc<Self> {
        Arc::new(Self { allow })
    }

    /// For `api()` (and the engine's own checks of an API): link-local refused.
    pub fn api() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Whether `url` may be requested: refused, why (for the code's error).
    pub fn url(&self, url: &reqwest::Url) -> Result<(), String> {
        let host = match url.host() {
            Some(url::Host::Ipv4(v4)) => Host::Address(IpAddr::V4(v4)),
            Some(url::Host::Ipv6(v6)) => Host::Address(IpAddr::V6(v6)),
            Some(url::Host::Domain(name)) => Host::Name(name),
            None => return Err("the URL has no host".into()),
        };
        match (host, &self.allow) {
            (Host::Address(ip), _) if is_link_local(ip) => Err(link_local(ip)),
            (Host::Address(ip), Some(allow)) if !allow.has_address(ip) => Err(not_listed(&ip.to_string())),
            // A name that isn't listed may still resolve into a listed subnet: the resolver says.
            (Host::Name(name), Some(allow)) if !allow.names_host(name) && allow.networks.is_empty() => {
                Err(not_listed(name))
            }
            _ => Ok(()),
        }
    }

    /// The addresses of `name` a connection may use: link-local ones never, and with a list, a
    /// name it doesn't list only into its subnets.
    fn addresses(&self, name: &str, found: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, String> {
        let by_name = self.allow.as_ref().is_none_or(|a| a.names_host(name));
        let kept: Vec<SocketAddr> = found
            .iter()
            .copied()
            .filter(|a| !is_link_local(a.ip()))
            .filter(|a| by_name || self.allow.as_ref().is_some_and(|l| l.has_address(a.ip())))
            .collect();
        match (kept.is_empty(), found.first()) {
            (false, _) => Ok(kept),
            (true, Some(a)) if is_link_local(a.ip()) => {
                Err(format!("`{name}` resolves to {}: {}", a.ip(), link_local(a.ip())))
            }
            (true, Some(_)) => Err(not_listed(name)),
            (true, None) => Err(format!("`{name}` has no address")),
        }
    }
}

enum Host<'a> {
    Address(IpAddr),
    Name(&'a str),
}

fn link_local(ip: IpAddr) -> String {
    format!(
        "{ip} is a link-local address (a cloud's metadata service answers there with the server's own credentials): fetch() never reaches it"
    )
}

fn not_listed(host: &str) -> String {
    format!("`{host}` isn't on `fetch.allow` in ductus.yaml")
}

/// The system's resolver, keeping only the addresses the guard allows.
pub struct Resolver(pub Arc<Guard>);

impl reqwest::dns::Resolve for Resolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let guard = self.0.clone();
        Box::pin(async move {
            let name = name.as_str().to_string();
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            let kept = guard.addresses(&name, found).map_err(Refused)?;
            Ok(Box::new(kept.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// How a guarded client follows redirects: at most 10, each checked by `guard`; with
/// `same_origin` (an `api()`'s client) only to the same scheme, host and port, else (`fetch()`)
/// never from `https` to `http`. One not followed is the answer the code gets.
pub fn redirects(guard: Arc<Guard>, same_origin: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects (10)");
        }
        if let Err(why) = guard.url(attempt.url()) {
            let to = attempt.url().host_str().unwrap_or("a URL with no host").to_string();
            return attempt.error(Refused(format!("redirected to {to}: {why}")));
        }
        let Some(previous) = attempt.previous().last() else { return attempt.follow() };
        let next = attempt.url();
        let followed = if same_origin {
            next.scheme() == previous.scheme()
                && next.host_str() == previous.host_str()
                && next.port_or_known_default() == previous.port_or_known_default()
        } else {
            !(previous.scheme() == "https" && next.scheme() == "http")
        };
        if followed { attempt.follow() } else { attempt.stop() }
    })
}

/// `builder` with `guard`'s resolver and redirect rules.
pub fn guarded(builder: reqwest::ClientBuilder, guard: &Arc<Guard>, same_origin: bool) -> reqwest::ClientBuilder {
    builder.dns_resolver(Arc::new(Resolver(guard.clone()))).redirect(redirects(guard.clone(), same_origin))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> reqwest::Url {
        reqwest::Url::parse(text).unwrap()
    }

    fn listed(entries: &[&str]) -> Arc<Guard> {
        let entries: Vec<String> = entries.iter().map(|e| e.to_string()).collect();
        Guard::fetch(Some(Destinations::parse(&entries).unwrap()))
    }

    #[test]
    fn link_local_addresses_are_refused_with_or_without_a_list() {
        for guard in [Guard::fetch(None), Guard::api(), listed(&["169.254.0.0/16"])] {
            let err = guard.url(&url("http://169.254.169.254/latest/meta-data/")).unwrap_err();
            assert!(err.contains("link-local"), "{err}");
            assert!(guard.url(&url("http://[fe80::1]/")).is_err());
        }
        assert!(Guard::fetch(None).url(&url("https://lab.example.org/x")).is_ok(), "no list: any other host");
    }

    #[test]
    fn a_list_lets_through_its_names_domains_and_subnets_only() {
        let guard = listed(&["lab.example.org", "*.hie.org", "10.20.0.0/16"]);
        assert!(guard.url(&url("https://LAB.example.org/x")).is_ok());
        assert!(guard.url(&url("https://a.hie.org/x")).is_ok());
        assert!(guard.url(&url("http://10.20.1.2:8080/x")).is_ok());
        assert!(guard.url(&url("http://10.21.1.2/")).unwrap_err().contains("isn't on `fetch.allow`"));
        // A name not listed may resolve into the subnet: the resolver decides.
        assert!(guard.url(&url("https://other.example.org/")).is_ok());
        let ip = |a: &str| SocketAddr::new(a.parse().unwrap(), 443);
        assert_eq!(
            guard.addresses("other.example.org", vec![ip("10.20.0.5"), ip("8.8.8.8")]),
            Ok(vec![ip("10.20.0.5")])
        );
        assert!(guard.addresses("other.example.org", vec![ip("8.8.8.8")]).unwrap_err().contains("isn't on"));
        // Names only: one not listed is refused at once.
        assert!(listed(&["lab.example.org"]).url(&url("https://evil.org/")).unwrap_err().contains("evil.org"));
    }

    #[test]
    fn a_name_resolving_to_a_link_local_address_is_refused() {
        let ip = |a: &str| SocketAddr::new(a.parse().unwrap(), 80);
        let err = Guard::fetch(None).addresses("metadata.internal", vec![ip("169.254.169.254")]).unwrap_err();
        assert!(err.contains("link-local"), "{err}");
        assert_eq!(Guard::api().addresses("both", vec![ip("169.254.1.1"), ip("10.0.0.1")]), Ok(vec![ip("10.0.0.1")]));
    }
}
