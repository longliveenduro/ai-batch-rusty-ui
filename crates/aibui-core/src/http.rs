//! Gemeinsame HTTP-Schicht auf `reqwest` mit festen Timeouts und IPv4-first-DNS.
//!
//! Alle drei Batch-Provider (Gemini, OpenAI, Claude) sowie künftige Live-Chat-Clients
//! beziehen ihren HTTP-Client über [`build_http_client`]. Damit ist sichergestellt,
//! dass kein Aufruf ohne Zeitlimit hängen bleibt und fehlerhafte IPv6-Routen zu den
//! Anbieter-Domains nicht zu minutenlangen Verzögerungen führen (analog
//! `ai-batch-ui/src/aibui/network.py`).

use std::error::Error as StdError;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use crate::CoreError;
use crate::logging::mask_secrets;
use crate::provider::Provider;

/// Standard-Zeitlimit für den Verbindungsaufbau.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Standard-Zeitlimit beim Warten auf Antwortdaten (Lese-Pause).
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(120);

/// Standard-Gesamtzeitlimit je HTTP-Aufruf.
pub const DEFAULT_OVERALL_TIMEOUT: Duration = Duration::from_secs(300);

/// Großzügiges Gesamtzeitlimit für laufende SSE-Streams im Live-Chat (30 Minuten).
pub const STREAMING_OVERALL_TIMEOUT: Duration = Duration::from_secs(1800);

/// Verkürztes Connect-Zeitlimit für schnelle Hilfsaufrufe (z. B. Auto-Naming).
pub const QUICK_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Verkürztes Lese-/Gesamtzeitlimit für schnelle Hilfsaufrufe (z. B. Auto-Naming).
pub const QUICK_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Standard-Domain-Suffixe mit IPv4-first-Verbindungsaufbau.
pub const DEFAULT_IPV4_FIRST_HOSTS: &[&str] = &[".googleapis.com", ".openai.com", ".anthropic.com"];

/// Konfiguration für den gemeinsamen `reqwest`-Client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpClientConfig {
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub overall_timeout: Duration,
    pub ipv4_first_hosts: Vec<String>,
    pub user_agent: String,
}

impl Default for HttpClientConfig {
    fn default() -> Self {
        Self {
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            read_timeout: DEFAULT_READ_TIMEOUT,
            overall_timeout: DEFAULT_OVERALL_TIMEOUT,
            ipv4_first_hosts: DEFAULT_IPV4_FIRST_HOSTS
                .iter()
                .map(|host| (*host).to_string())
                .collect(),
            user_agent: format!("ai-batch-rusty-ui/{}", crate::APP_VERSION),
        }
    }
}

impl HttpClientConfig {
    /// Kompaktes Preset für schnelle Hilfsaufrufe (z. B. automatische Namensvergabe).
    pub fn quick() -> Self {
        Self {
            connect_timeout: QUICK_CONNECT_TIMEOUT,
            read_timeout: QUICK_CALL_TIMEOUT,
            overall_timeout: QUICK_CALL_TIMEOUT,
            ..Self::default()
        }
    }

    /// Preset für SSE-Streaming im Live-Chat (normales Read-Timeout, langes Gesamtlimit).
    pub fn streaming() -> Self {
        Self {
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            read_timeout: DEFAULT_READ_TIMEOUT,
            overall_timeout: STREAMING_OVERALL_TIMEOUT,
            ..Self::default()
        }
    }

    /// Deaktiviert die IPv4-first-Priorisierung vollständig.
    pub fn without_ipv4_first(mut self) -> Self {
        self.ipv4_first_hosts.clear();
        self
    }

    /// Prüft, dass alle drei Timeouts echt größer als 0 sind.
    pub fn validate(&self) -> Result<(), CoreError> {
        let checks = [
            ("connect_timeout", self.connect_timeout),
            ("read_timeout", self.read_timeout),
            ("overall_timeout", self.overall_timeout),
        ];
        for (name, duration) in checks {
            if duration.is_zero() {
                return Err(CoreError::Validation(format!(
                    "HTTP-Zeitlimit „{name}“ muss größer als 0 sein."
                )));
            }
        }
        Ok(())
    }
}

/// Prüft, ob ein Hostname auf eines der konfigurierten Suffixe endet.
///
/// Groß-/Kleinschreibung und abschließende Punkte (FQDN) werden ignoriert.
pub fn is_ipv4_first_host(host: &str, suffixes: &[String]) -> bool {
    let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    suffixes.iter().any(|suffix| {
        let s = suffix.trim().to_ascii_lowercase();
        !s.is_empty() && normalized.ends_with(&s)
    })
}

/// Sortiert Socket-Adressen stabil so, dass IPv4 vor IPv6 steht.
///
/// Keine Adresse geht verloren: Enthält die Liste nur IPv6-Adressen, bleibt sie
/// als Rückfall unverändert.
pub fn order_ipv4_first(mut addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    addrs.sort_by_key(|addr| addr.is_ipv6());
    addrs
}

/// Abstraktion der Namensauflösung für offline testbare Resolver-Unit-Tests.
pub trait DnsLookup: Send + Sync {
    fn lookup_host(&self, host: &str) -> Result<Vec<SocketAddr>, io::Error>;
}

/// Produktiver DNS-Lookup über die Systemfunktion (`getaddrinfo`).
#[derive(Debug, Default)]
pub struct SystemDnsLookup;

impl DnsLookup for SystemDnsLookup {
    fn lookup_host(&self, host: &str) -> Result<Vec<SocketAddr>, io::Error> {
        Ok((host, 0).to_socket_addrs()?.collect())
    }
}

/// `reqwest`-DNS-Resolver, der für gelistete Anbieter-Domains IPv4 vor IPv6 reiht.
pub struct Ipv4FirstResolver<L: DnsLookup = SystemDnsLookup> {
    ipv4_first_hosts: Vec<String>,
    lookup: Arc<L>,
}

impl Ipv4FirstResolver<SystemDnsLookup> {
    pub fn new(ipv4_first_hosts: Vec<String>) -> Self {
        Self::with_lookup(ipv4_first_hosts, Arc::new(SystemDnsLookup))
    }
}

impl<L: DnsLookup> Ipv4FirstResolver<L> {
    pub fn with_lookup(ipv4_first_hosts: Vec<String>, lookup: Arc<L>) -> Self {
        Self {
            ipv4_first_hosts,
            lookup,
        }
    }

    /// Löst einen Host synchron auf und wendet bei Treffer IPv4-first an.
    pub fn resolve_sync(&self, host: &str) -> Result<Vec<SocketAddr>, io::Error> {
        let addrs = self.lookup.lookup_host(host)?;
        if is_ipv4_first_host(host, &self.ipv4_first_hosts) {
            Ok(order_ipv4_first(addrs))
        } else {
            Ok(addrs)
        }
    }
}

impl<L: DnsLookup + 'static> Resolve for Ipv4FirstResolver<L> {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        let hosts = self.ipv4_first_hosts.clone();
        let lookup = self.lookup.clone();
        Box::pin(async move {
            let host_for_log = host.clone();
            let addrs = tokio::task::spawn_blocking(move || {
                let resolved = lookup.lookup_host(&host)?;
                if is_ipv4_first_host(&host, &hosts) {
                    Ok::<_, io::Error>(order_ipv4_first(resolved))
                } else {
                    Ok::<_, io::Error>(resolved)
                }
            })
            .await
            .map_err(|err| -> Box<dyn StdError + Send + Sync> { Box::new(err) })??;

            let v4_count = addrs.iter().filter(|addr| addr.is_ipv4()).count();
            let v6_count = addrs.len().saturating_sub(v4_count);
            tracing::debug!(
                host = %host_for_log,
                ipv4 = v4_count,
                ipv6 = v6_count,
                "DNS-Auflösung abgeschlossen"
            );

            let iter: Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

/// Baut den konfigurierten `reqwest::Client` mit TLS (`rustls`), festen Timeouts
/// und optionalem IPv4-first-Resolver.
pub fn build_http_client(config: &HttpClientConfig) -> Result<reqwest::Client, CoreError> {
    config.validate()?;

    let mut builder = reqwest::Client::builder()
        .connect_timeout(config.connect_timeout)
        .read_timeout(config.read_timeout)
        .timeout(config.overall_timeout)
        .user_agent(config.user_agent.clone());

    if !config.ipv4_first_hosts.is_empty() {
        let resolver = Ipv4FirstResolver::new(config.ipv4_first_hosts.clone());
        builder = builder.dns_resolver(Arc::new(resolver));
        tracing::debug!(
            hosts = %config.ipv4_first_hosts.join(", "),
            "HTTP-Client nutzt IPv4-first für Anbieter-Domains"
        );
    }

    builder
        .build()
        .map_err(|err| CoreError::Http(mask_secrets(&err.to_string())))
}

/// Prüft, ob ein `reqwest`-Fehler (oder eine seiner Ursachen) ein Timeout ist.
pub fn is_timeout_error(err: &reqwest::Error) -> bool {
    if err.is_timeout() {
        return true;
    }
    let mut source: Option<&(dyn StdError + 'static)> = err.source();
    while let Some(current) = source {
        if let Some(io_err) = current.downcast_ref::<io::Error>()
            && io_err.kind() == io::ErrorKind::TimedOut
        {
            return true;
        }
        source = current.source();
    }
    false
}

/// Prüft, ob eine Zeitüberschreitung bereits beim Verbindungsaufbau auftrat.
pub fn is_connect_timeout_error(err: &reqwest::Error) -> bool {
    is_timeout_error(err) && err.is_connect()
}

/// Wandelt einen `reqwest::Error` in einen verständlichen deutschen [`CoreError`] um.
///
/// Etwaige API-Keys oder Tokens in Fehlertexten/URLs werden vorher maskiert.
pub fn format_reqwest_error(provider: Provider, err: &reqwest::Error) -> CoreError {
    let message = if is_timeout_error(err) {
        let mut text = String::from(
            "Zeitüberschreitung: Der Anbieter hat nicht rechtzeitig geantwortet. \
             Das liegt meist an der Verbindung oder an einer Störung beim Anbieter. \
             Später noch einmal versuchen.",
        );
        if is_connect_timeout_error(err) {
            text.push_str(" Beim Verbinden hilft oft ein Blick auf IPv6 und IPv4 des Netzes.");
        }
        text
    } else {
        mask_secrets(&err.to_string())
    };

    CoreError::Provider {
        provider: provider.display_name().to_string(),
        message,
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::sync::Mutex;

    use tokio::net::TcpListener;

    use super::*;

    struct FakeDnsLookup {
        result: Vec<SocketAddr>,
        fail: bool,
        calls: Mutex<Vec<String>>,
    }

    impl FakeDnsLookup {
        fn returning(result: Vec<SocketAddr>) -> Self {
            Self {
                result,
                fail: false,
                calls: Mutex::new(Vec::new()),
            }
        }

        fn failing() -> Self {
            Self {
                result: Vec::new(),
                fail: true,
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl DnsLookup for FakeDnsLookup {
        fn lookup_host(&self, host: &str) -> Result<Vec<SocketAddr>, io::Error> {
            self.calls.lock().unwrap().push(host.to_string());
            if self.fail {
                return Err(io::Error::other("dns kaputt"));
            }
            Ok(self.result.clone())
        }
    }

    fn v4(last: u8) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, last)), 443)
    }

    fn v6(last: u16) -> SocketAddr {
        SocketAddr::new(
            IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, last)),
            443,
        )
    }

    fn default_suffixes() -> Vec<String> {
        DEFAULT_IPV4_FIRST_HOSTS
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    }

    #[test]
    fn matches_provider_hosts_case_insensitively_and_rejects_others() {
        let suffixes = default_suffixes();
        for host in [
            "generativelanguage.googleapis.com",
            "www.googleapis.com",
            "api.openai.com",
            "API.OpenAI.com",
            "api.anthropic.com",
            "generativelanguage.googleapis.com.",
        ] {
            assert!(is_ipv4_first_host(host, &suffixes), "{host} muss treffen");
        }

        for host in [
            "example.com",
            "localhost",
            "googleapis.com",
            "evilgoogleapis.com",
            "googleapis.com.evil.test",
            "openai.com.example.org",
            "",
        ] {
            assert!(
                !is_ipv4_first_host(host, &suffixes),
                "{host} darf nicht treffen"
            );
        }
    }

    #[test]
    fn orders_ipv4_first_stably_without_dropping_ipv6() {
        let mixed = vec![v6(1), v4(10), v6(2), v4(20), v6(3)];
        assert_eq!(
            order_ipv4_first(mixed),
            vec![v4(10), v4(20), v6(1), v6(2), v6(3)]
        );

        let only_v6 = vec![v6(1), v6(2)];
        assert_eq!(order_ipv4_first(only_v6.clone()), only_v6);
        assert!(order_ipv4_first(Vec::new()).is_empty());
    }

    #[test]
    fn resolver_applies_ipv4_first_only_to_configured_hosts() {
        let addrs = vec![v6(1), v6(2), v4(1), v4(2)];
        let lookup = Arc::new(FakeDnsLookup::returning(addrs.clone()));
        let resolver = Ipv4FirstResolver::with_lookup(default_suffixes(), lookup.clone());

        assert_eq!(
            resolver.resolve_sync("api.openai.com").unwrap(),
            vec![v4(1), v4(2), v6(1), v6(2)]
        );
        assert_eq!(resolver.resolve_sync("example.org").unwrap(), addrs);

        let disabled = Ipv4FirstResolver::with_lookup(Vec::new(), lookup.clone());
        assert_eq!(disabled.resolve_sync("api.openai.com").unwrap(), addrs);

        let failing =
            Ipv4FirstResolver::with_lookup(default_suffixes(), Arc::new(FakeDnsLookup::failing()));
        assert!(failing.resolve_sync("api.openai.com").is_err());
    }

    #[test]
    fn config_validation_rejects_zero_timeouts() {
        assert!(HttpClientConfig::default().validate().is_ok());
        assert!(HttpClientConfig::quick().validate().is_ok());

        let bad = HttpClientConfig {
            connect_timeout: Duration::ZERO,
            ..Default::default()
        };
        assert!(build_http_client(&bad).is_err());

        let bad_read = HttpClientConfig {
            read_timeout: Duration::ZERO,
            ..Default::default()
        };
        assert!(bad_read.validate().is_err());

        let bad_overall = HttpClientConfig {
            overall_timeout: Duration::ZERO,
            ..Default::default()
        };
        assert!(bad_overall.validate().is_err());
    }

    #[tokio::test]
    async fn silent_server_triggers_read_timeout_with_german_message() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });

        let config = HttpClientConfig {
            connect_timeout: Duration::from_millis(200),
            read_timeout: Duration::from_millis(150),
            overall_timeout: Duration::from_millis(500),
            ..HttpClientConfig::default().without_ipv4_first()
        };
        let client = build_http_client(&config).unwrap();

        let started = std::time::Instant::now();
        let err = client
            .get(format!("http://{addr}/wait"))
            .send()
            .await
            .expect_err("stummer Server muss im Timeout enden");
        let elapsed = started.elapsed();
        server.abort();

        assert!(
            elapsed < Duration::from_secs(3),
            "Timeout dauerte zu lange: {elapsed:?}"
        );
        assert!(
            is_timeout_error(&err),
            "erwartet Timeout-Fehler, bekam: {err}"
        );
        let formatted = format_reqwest_error(Provider::Gemini, &err).to_string();
        assert!(
            formatted.contains("Zeitüberschreitung"),
            "unerwarteter Text: {formatted}"
        );
    }

    #[tokio::test]
    async fn format_reqwest_error_masks_api_key_in_url() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let fake_key = "AIzaSySecretUrlKey1234567890abcdef";
        let client = build_http_client(&HttpClientConfig::quick().without_ipv4_first()).unwrap();
        let err = client
            .get(format!("http://{addr}/v1?key={fake_key}"))
            .send()
            .await
            .expect_err("geschlossener Port muss fehlschlagen");

        let formatted = format_reqwest_error(Provider::Gemini, &err).to_string();
        assert!(
            !formatted.contains(fake_key),
            "Key darf nicht im Fehler stehen: {formatted}"
        );
    }

    #[test]
    fn default_config_uses_unified_app_version_in_user_agent() {
        assert_eq!(
            HttpClientConfig::default().user_agent,
            format!("ai-batch-rusty-ui/{}", crate::APP_VERSION)
        );
    }
}
