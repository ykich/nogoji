//! The real transport: ureq over the system TLS (native-tls, which is
//! Security.framework on macOS, with the system trust store).
//!
//! - One request per call, redirects not followed: ureq would read each
//!   3xx body to the end. [`super::redirect`] follows them, HTTPS only, at
//!   most `MAX_REDIRECTS`. `https_only` stays on here as a second check.
//! - Redirect hosts are not allowlisted (Hugging Face and GitHub redirect to
//!   CDN hosts); the SHA-256 of the bytes is the trust anchor.
//! - No content decoding: ureq is built without gzip/brotli, and the request
//!   asks for `identity`, so the hashed bytes are the bytes sent.
//! - A connect timeout, a time-to-headers timeout and a per-read stall
//!   timeout, never a total one: the proofreading model is 1.5 GB and may
//!   take long on a slow line. A body that trickles is caught by the
//!   throughput watchdog in `fetch`.
//! - No cookies (the feature is off) and only a generic User-Agent.
//! - A proxy from the environment is used as ureq finds it (the first of
//!   `ALL_PROXY`, `HTTPS_PROXY`, `HTTP_PROXY`, lowercase too, minus
//!   `NO_PROXY`); TLS still ends at the real host. ureq is built without
//!   SOCKS, and would then connect directly, so a SOCKS proxy is refused.
//!
//! Accepted risks and notes for maintainers:
//! - TLS is native-tls, which is Secure Transport on macOS (TLS 1.2 at
//!   most). Integrity rests on the SHA-256 of every file, not on the channel.
//!   The plan is to move to rustls + rustls-platform-verifier once the
//!   notices tool accepts AND licenses.
//! - ureq logs requests through the `log` crate, and at trace level that
//!   includes the signed redirect URLs. The app installs no logger today. If
//!   one is ever added, filter `ureq` to warn.

use std::time::Duration;

use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Proxy, ProxyProtocol};

use super::error::{DownloadError, NetworkCause};
use super::transport::{Body, Hop, Transport};
/// For the DNS lookup and for the connection with its TLS handshake.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// A read or write that makes no progress for this long fails.
pub const STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// From the request sent to the response headers received.
pub const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);
pub const USER_AGENT: &str = concat!("nogoji/", env!("CARGO_PKG_VERSION"));
const IDENTITY_ENCODING: &str = "identity";
const STATUS_OK: u16 = 200;
const REDIRECT_STATUSES: [u16; 5] = [301, 302, 303, 307, 308];

pub struct HttpTransport {
    agent: Agent,
    /// Set when the environment's proxy cannot be used; every get fails.
    refused: Option<DownloadError>,
}

impl HttpTransport {
    /// With the proxy from the environment, if any.
    pub fn new() -> Self {
        Self::with_proxy(Proxy::try_from_env())
    }

    pub fn with_proxy(proxy: Option<Proxy>) -> Self {
        let refused = proxy
            .as_ref()
            .filter(|proxy| is_unusable(proxy.protocol()))
            .map(|_| DownloadError::Network {
                cause: NetworkCause::Proxy,
            });
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let config = Agent::config_builder()
            .https_only(true)
            // Hand every 3xx back unread; `redirect` follows it.
            .max_redirects(0)
            .max_redirects_will_error(false)
            // Statuses are checked in `get`, so every non-200 is one error.
            .http_status_as_error(false)
            .tls_config(tls)
            .user_agent(USER_AGENT)
            .accept_encoding(IDENTITY_ENCODING)
            .timeout_resolve(Some(CONNECT_TIMEOUT))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(RESPONSE_TIMEOUT))
            .timeout_per_read(Some(STALL_TIMEOUT))
            .timeout_per_write(Some(STALL_TIMEOUT))
            .proxy(proxy)
            .build();
        Self {
            agent: Agent::new_with_config(config),
            refused,
        }
    }

    /// Tests only: the agent's configuration.
    #[cfg(test)]
    pub fn agent(&self) -> &Agent {
        &self.agent
    }
}

impl Default for HttpTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for HttpTransport {
    fn request(&self, url: &str) -> Result<Hop, DownloadError> {
        if let Some(error) = self.refused {
            return Err(error);
        }
        let response = self.agent.get(url).call().map_err(error_of)?;
        let status = response.status().as_u16();
        if REDIRECT_STATUSES.contains(&status) {
            let location = response
                .headers()
                .get(ureq::http::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            // `response` is dropped here with its body unread.
            return Ok(Hop::Redirect { location });
        }
        if status != STATUS_OK {
            return Ok(Hop::Status(status));
        }
        let content_length = response.body().content_length();
        Ok(Hop::Body(Body {
            content_length,
            reader: Box::new(response.into_body().into_reader()),
        }))
    }
}

/// Only HTTP(S) CONNECT proxies are usable: SOCKS (and any kind a later
/// ureq adds) would be bypassed by this build.
fn is_unusable(protocol: ProxyProtocol) -> bool {
    !matches!(protocol, ProxyProtocol::Http | ProxyProtocol::Https)
}

/// Kinds and status codes only: several ureq errors carry the URL (with a
/// redirect's signed query string), and none of that is kept.
pub fn error_of(error: ureq::Error) -> DownloadError {
    let cause = match error {
        ureq::Error::StatusCode(status) => return DownloadError::HttpStatus { status },
        ureq::Error::Timeout(_) => NetworkCause::Timeout,
        ureq::Error::HostNotFound => NetworkCause::Dns,
        ureq::Error::ConnectionFailed => NetworkCause::Connect,
        ureq::Error::TooManyRedirects => NetworkCause::TooManyRedirects,
        ureq::Error::RequireHttpsOnly(_) => NetworkCause::NotHttps,
        ureq::Error::Tls(_)
        | ureq::Error::TlsRequired
        | ureq::Error::NativeTls(_)
        | ureq::Error::Der(_)
        | ureq::Error::Pem(_) => NetworkCause::Tls,
        ureq::Error::InvalidProxyUrl | ureq::Error::ConnectProxyFailed(_) => NetworkCause::Proxy,
        ureq::Error::Protocol(_)
        | ureq::Error::Http(_)
        | ureq::Error::LargeResponseHeader(..)
        | ureq::Error::RedirectFailed => NetworkCause::Protocol,
        ureq::Error::Io(io) => NetworkCause::of_io(&io),
        _ => NetworkCause::Other,
    };
    DownloadError::Network { cause }
}
