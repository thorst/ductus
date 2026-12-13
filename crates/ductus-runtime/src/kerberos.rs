//! Kerberos from Linux, for SQL Server's Windows logins: a ticket for the server's SPN, asked of
//! the domain's controllers with the account's own password. Pure Rust (sspi): no GSSAPI library,
//! no keytab, no joined machine. On Windows the system does all of this (SSPI's Negotiate).
//!
//! Each new connection asks for its own ticket: up to four small exchanges with a domain
//! controller (about 40 ms, 10 ms of it our CPU: `measure_a_kerberos_login`), which a pool does
//! rarely (nothing is asked while its connections are reused).

use futures_util::future::select_ok;
use sspi::generator::GeneratorState;
use sspi::{
    AuthIdentity, BufferType, ClientRequestFlags, CredentialUse, DataRepresentation, KdcResolution, KerberosConfig,
    NetworkRequest, SecurityBuffer, Sspi, SspiImpl, Username,
};
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Every exchange of one ticket together: a pool's caller waits 10 s for a connection, and NTLM
/// may still have to be tried within that.
const TICKET_TIMEOUT: Duration = Duration::from_secs(5);
/// Finding a controller that answers. A domain's name lists all of them, at every site.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// The next address is tried beside the ones before it after this long: a controller behind a
/// firewall that drops us costs this, not a whole timeout.
const NEXT_ADDRESS: Duration = Duration::from_millis(250);
/// How long a connection goes straight to NTLM after Kerberos couldn't be had.
const TRY_AGAIN: Duration = Duration::from_secs(300);
/// A KDC's answer is a few KB (a ticket lists the account's groups); more isn't one.
const MAX_ANSWER: usize = 1 << 20;
/// Stands for "this login's domain controllers" in sspi's requests: `Tickets::exchange` knows them.
/// Any other name in a request is another realm's, from krb5.conf.
const OURS: &str = "kdc.ductus.invalid";

/// Why there's no ticket.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoTicket {
    /// The domain refused the account: NTLM would be refused too, and a wrong password would be
    /// counted twice against it.
    Refused(String),
    /// Kerberos can't be had here (no controller answers, no SPN, an account the domain doesn't
    /// know): NTLM may work.
    Unavailable(String),
}

/// Gets tickets for one SQL Server's named Windows account.
pub(crate) struct Tickets {
    user: String,
    password: String,
    /// `kdc:`: these controllers only, and no NTLM.
    named: Vec<String>,
    /// DNS names the account's domain may have, when `kdc:` doesn't say.
    domains: Vec<String>,
    /// The controller that answered last: asked first next time.
    good: Mutex<Option<SocketAddr>>,
    /// Kerberos couldn't be had, since when and why.
    without: Mutex<Option<(Instant, String)>>,
}

impl Tickets {
    /// None when nothing says where the account's domain is (`kerberos_domains`).
    pub fn new(c: &ductus_core::resources::SqlServerConnection) -> Option<Self> {
        let domains = c.kerberos_domains();
        if c.kdc.is_empty() && domains.is_empty() {
            return None;
        }
        Some(Self {
            user: c.user.clone(),
            password: c.password.clone(),
            named: c.kdc.clone(),
            domains,
            good: Mutex::new(None),
            without: Mutex::new(None),
        })
    }

    /// NTLM is never tried: the project names the domain controllers.
    pub fn only_kerberos(&self) -> bool {
        !self.named.is_empty()
    }

    /// Why the last login went without Kerberos, if it did.
    pub fn why_not(&self) -> Option<String> {
        self.without.lock().expect("kerberos lock").as_ref().map(|(_, why)| why.clone())
    }

    /// Kerberos isn't tried for a while (`TRY_AGAIN`): `why` it couldn't be had.
    pub fn give_up(&self, why: String) {
        *self.without.lock().expect("kerberos lock") = Some((Instant::now(), why));
    }

    /// A ticket for `spn`, as the token SQL Server's login message carries.
    pub async fn token(&self, spn: &str) -> Result<Vec<u8>, NoTicket> {
        if !self.only_kerberos()
            && let Some((since, why)) = &*self.without.lock().expect("kerberos lock")
            && since.elapsed() < TRY_AGAIN
        {
            return Err(NoTicket::Unavailable(why.clone()));
        }
        let mut refusal = None;
        let result = match tokio::time::timeout(TICKET_TIMEOUT, self.ask(spn, &mut refusal)).await {
            Ok(Ok(token)) => {
                *self.without.lock().expect("kerberos lock") = None;
                return Ok(token);
            }
            Ok(Err(e)) => match refusal {
                Some(code) => refused(code, spn, &self.user).unwrap_or_else(|| NoTicket::Unavailable(said(&e))),
                None => NoTicket::Unavailable(said(&e)),
            },
            Err(_) => NoTicket::Unavailable(format!("the domain controller gave no ticket within {TICKET_TIMEOUT:?}")),
        };
        if let NoTicket::Unavailable(why) = &result {
            self.give_up(why.clone());
        }
        Err(result)
    }

    /// `refusal`: the error code of the controller's last answer, when that was an error.
    async fn ask(&self, spn: &str, refusal: &mut Option<u32>) -> sspi::Result<Vec<u8>> {
        let identity = AuthIdentity {
            username: Username::parse(&self.user)
                .map_err(|e| sspi::Error::new(sspi::ErrorKind::InvalidParameter, e.to_string()))?,
            password: self.password.clone().into(),
        };
        let ours = KerberosConfig::new(
            KdcResolution::KdcUrl(Some(format!("tcp://{OURS}:88").parse().expect("a URL"))),
            "ductus".into(),
        );
        let mut kerberos = sspi::Kerberos::new_client_from_config(ours)?;
        let mut credentials = kerberos
            .acquire_credentials_handle()
            .with_credential_use(CredentialUse::Outbound)
            .with_auth_data(&identity.into())
            .execute(&mut kerberos)?;
        let mut input = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
        let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
        {
            // No mutual authentication: the server has proved itself by its certificate, and
            // without it the login is complete in one message.
            let mut builder = kerberos
                .initialize_security_context()
                .with_credentials_handle(&mut credentials.credentials_handle)
                .with_context_requirements(ClientRequestFlags::INTEGRITY)
                .with_target_data_representation(DataRepresentation::Native)
                .with_target_name(spn)
                .with_input(&mut input)
                .with_output(&mut output);
            let mut steps = kerberos.initialize_security_context_impl(&mut builder)?;
            let mut state = steps.start();
            loop {
                match state {
                    GeneratorState::Suspended(request) => {
                        let answer = self.exchange(&request).await;
                        if let Ok(answer) = &answer {
                            *refusal = error_code(answer);
                        }
                        state = steps.resume(answer);
                    }
                    GeneratorState::Completed(done) => {
                        done?;
                        break;
                    }
                }
            }
        }
        Ok(std::mem::take(&mut output[0].buffer))
    }

    /// One message to a domain controller and its answer, both with their 4-byte length.
    async fn exchange(&self, request: &NetworkRequest) -> sspi::Result<Vec<u8>> {
        let unreachable = |why: String| sspi::Error::new(sspi::ErrorKind::NoAuthenticatingAuthority, why);
        let host = request.url.host_str().unwrap_or_default();
        let ours = host == OURS;
        let mut tcp = if ours {
            self.connect().await.map_err(unreachable)?
        } else {
            let address = format!("{host}:{}", request.url.port().unwrap_or(88));
            connect_first(lookup(&address).await).await.ok_or_else(|| unreachable(nobody(&[address])))?
        };
        let failed = |e: std::io::Error| unreachable(format!("the domain controller broke the exchange off ({e})"));
        tcp.write_all(&request.data).await.map_err(failed)?;
        let length = tcp.read_u32().await.map_err(failed)?;
        let size = usize::try_from(length).unwrap_or(usize::MAX);
        if size > MAX_ANSWER {
            return Err(unreachable(format!("what answers on {host} isn't a domain controller")));
        }
        let mut answer = vec![0; size + 4];
        answer[..4].copy_from_slice(&length.to_be_bytes());
        tcp.read_exact(&mut answer[4..]).await.map_err(failed)?;
        if ours {
            *self.good.lock().expect("kerberos lock") = tcp.peer_addr().ok();
        }
        Ok(answer)
    }

    /// A connection to one of the domain's controllers: the one that answered last, else whichever
    /// of `kdc:`, krb5.conf's or the domain's own addresses accepts first.
    async fn connect(&self) -> Result<TcpStream, String> {
        let good = *self.good.lock().expect("kerberos lock");
        if let Some(address) = good {
            if let Some(tcp) = connect_first(vec![address]).await {
                return Ok(tcp);
            }
            *self.good.lock().expect("kerberos lock") = None;
        }
        if !self.named.is_empty() {
            let mut addresses = Vec::new();
            for kdc in &self.named {
                addresses.extend(lookup(&with_port(kdc)).await);
            }
            return connect_first(addresses).await.ok_or_else(|| nobody(&self.named));
        }
        for domain in &self.domains {
            // krb5.conf (a machine joined to the domain has one) before the domain's name, whose
            // addresses are its controllers' in Active Directory's DNS.
            let mut addresses = Vec::new();
            for url in sspi::detect_kdc_urls(&domain.to_uppercase()) {
                if let Some(host) = url.host_str() {
                    addresses.extend(lookup(&format!("{host}:{}", url.port().unwrap_or(88))).await);
                }
            }
            addresses.extend(lookup(&format!("{domain}:88")).await);
            if let Some(tcp) = connect_first(addresses).await {
                return Ok(tcp);
            }
        }
        Err(nobody(&self.domains))
    }
}

/// `dc1.hospital.org` → `dc1.hospital.org:88`; a port given is kept.
fn with_port(kdc: &str) -> String {
    let has_port = kdc.parse::<std::net::Ipv6Addr>().is_err() && kdc.rsplit_once(':').is_some();
    if has_port {
        kdc.to_string()
    } else if kdc.contains(':') {
        format!("[{kdc}]:88")
    } else {
        format!("{kdc}:88")
    }
}

fn nobody(asked: &[String]) -> String {
    format!("no domain controller answers at {} (TCP 88)", asked.join(", "))
}

async fn lookup(address: &str) -> Vec<SocketAddr> {
    tokio::net::lookup_host(address).await.map(Iterator::collect).unwrap_or_default()
}

/// Whichever accepts first, each tried a little after the one before it.
async fn connect_first(addresses: Vec<SocketAddr>) -> Option<TcpStream> {
    if addresses.is_empty() {
        return None;
    }
    let tries = addresses.into_iter().zip(0u32..).map(|(address, nth)| {
        Box::pin(async move {
            tokio::time::sleep(NEXT_ADDRESS * nth).await;
            ductus_mllp::net::connect(address).await
        })
    });
    let (tcp, _) = tokio::time::timeout(CONNECT_TIMEOUT, select_ok(tries)).await.ok()?.ok()?;
    tcp.set_nodelay(true).ok()?;
    Some(tcp)
}

/// The error code of a KRB-ERROR (RFC 4120 5.9.1), None for any other answer. sspi's own errors
/// put a refused account and an unknown server under one kind.
fn error_code(answer: &[u8]) -> Option<u32> {
    /// A DER element's tag, contents and what follows it.
    fn element(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let (&tag, rest) = der.split_first()?;
        let (&first, rest) = rest.split_first()?;
        let (length, rest) = if first < 0x80 {
            (usize::from(first), rest)
        } else {
            let (bytes, rest) = rest.split_at_checked(usize::from(first & 0x7f))?;
            if bytes.len() > 4 {
                return None;
            }
            (bytes.iter().fold(0, |n, b| n << 8 | usize::from(*b)), rest)
        };
        let (contents, rest) = rest.split_at_checked(length)?;
        Some((tag, contents, rest))
    }
    let (0x7e, error, _) = element(answer.get(4..)?)? else { return None };
    let (0x30, mut fields, _) = element(error)? else { return None };
    while let Some((tag, contents, rest)) = element(fields) {
        if tag == 0xa6 {
            let (0x02, code, _) = element(contents)? else { return None };
            return (code.len() <= 4).then(|| code.iter().fold(0, |n, b| n << 8 | u32::from(*b)));
        }
        fields = rest;
    }
    None
}

/// A controller's refusal in words, with whether NTLM is worth trying; None for a code that says
/// nothing to the people reading it.
fn refused(code: u32, spn: &str, user: &str) -> Option<NoTicket> {
    use NoTicket::{Refused, Unavailable};
    Some(match code {
        6 => Unavailable(format!("the domain doesn't know the account `{user}`")),
        7 => Unavailable(format!("no SPN {spn} in the domain (ask the DBA to register it: setspn -S)")),
        14 => Unavailable(
            "the domain and the account share no encryption type (the account needs AES: reset its password)".into(),
        ),
        18 => Refused("the domain refused the account: it's disabled, locked out or expired".into()),
        23 => Refused("the domain refused the account: its password has expired".into()),
        24 => Refused("the domain refused the account: wrong password".into()),
        37 => Unavailable("this server's clock and the domain controller's are more than 5 minutes apart".into()),
        68 => Unavailable(format!("the account `{user}` belongs to another domain than the controller asked")),
        _ => return None,
    })
}

/// sspi's error without its kind and code.
fn said(e: &sspi::Error) -> String {
    // It looks realms other than the account's own up in krb5.conf only.
    match e.description.strip_prefix("no KDC server found for realm ") {
        Some(realm) => format!(
            "the SQL Server is in another domain, {realm}, and nothing says where its controllers are (list them as \
             `kdc` under `[realms]` in /etc/krb5.conf)"
        ),
        None => e.description.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_controller_s_error_code() {
        // KRB-ERROR with pvno [0], msg-type [1], error-code [6].
        let error = [0x7e, 17, 0x30, 15, 0xa0, 3, 2, 1, 5, 0xa1, 3, 2, 1, 30, 0xa6, 3, 2, 1, 24];
        let framed = |message: &[u8]| [&(message.len() as u32).to_be_bytes()[..], message].concat();
        assert_eq!(error_code(&framed(&error)), Some(24));
        // An AS-REP isn't one, nor is anything cut short.
        assert_eq!(error_code(&framed(&[0x6b, 2, 0x30, 0])), None);
        for end in 0..error.len() {
            assert_eq!(error_code(&framed(&error[..end])), None, "{end}");
        }
        assert_eq!(error_code(&[]), None);
        assert_eq!(error_code(&framed(&[0x7e, 0x84, 0xff, 0xff, 0xff, 0xff])), None);
    }

    #[test]
    fn only_a_refused_account_stops_before_ntlm() {
        let spn = "MSSQLSvc/sql1.hospital.org:1433";
        for code in [18, 23, 24] {
            assert!(matches!(refused(code, spn, "u"), Some(NoTicket::Refused(_))), "{code}");
        }
        for code in [6, 7, 14, 37, 68] {
            assert!(matches!(refused(code, spn, "u"), Some(NoTicket::Unavailable(_))), "{code}");
        }
        assert_eq!(refused(60, spn, "u"), None);
        assert_eq!(
            refused(7, spn, "u"),
            Some(NoTicket::Unavailable(format!("no SPN {spn} in the domain (ask the DBA to register it: setspn -S)")))
        );
    }

    #[test]
    fn a_kdc_s_port_is_88_unless_given() {
        assert_eq!(with_port("dc1.hospital.org"), "dc1.hospital.org:88");
        assert_eq!(with_port("dc1.hospital.org:10088"), "dc1.hospital.org:10088");
        assert_eq!(with_port("10.0.0.5"), "10.0.0.5:88");
        assert_eq!(with_port("fd00::5"), "[fd00::5]:88");
        assert_eq!(with_port("[fd00::5]:10088"), "[fd00::5]:10088");
    }
}
