//! The real transport, without the network: its settings, its refusal of a
//! plain-HTTP URL and of a SOCKS proxy (both before any connection) and its
//! error mapping.

use ureq::config::AutoHeaderValue;
use ureq::tls::{RootCerts, TlsProvider};
use ureq::Proxy;

use crate::download::error::{DownloadError, NetworkCause};
use crate::download::http::{
    error_of, HttpTransport, CONNECT_TIMEOUT, RESPONSE_TIMEOUT, STALL_TIMEOUT, USER_AGENT,
};
use crate::download::transport::Transport;

#[test]
fn the_agent_is_https_only_with_system_tls_and_no_total_timeout() {
    let transport = HttpTransport::with_proxy(None);
    let config = transport.agent().config();
    assert!(config.https_only());
    assert!(config.proxy().is_none());
    // Redirects come back to the job (`redirect`), never followed in ureq.
    assert_eq!(config.max_redirects(), 0);
    assert!(!config.max_redirects_will_error());
    assert_eq!(config.tls_config().provider(), TlsProvider::NativeTls);
    assert!(matches!(
        config.tls_config().root_certs(),
        RootCerts::PlatformVerifier
    ));
    assert!(!config.tls_config().disable_verification());
    assert_eq!(USER_AGENT, format!("nogoji/{}", env!("CARGO_PKG_VERSION")));
    assert!(
        matches!(config.user_agent(), AutoHeaderValue::Provided(value) if value.as_str() == USER_AGENT)
    );
    assert!(
        matches!(config.accept_encoding(), AutoHeaderValue::Provided(value) if value.as_str() == "identity")
    );
    let timeouts = config.timeouts();
    assert_eq!(timeouts.connect, Some(CONNECT_TIMEOUT));
    assert_eq!(config.timeout_per_read(), Some(STALL_TIMEOUT));
    assert_eq!(timeouts.global, None);
    assert_eq!(timeouts.per_call, None);
    assert_eq!(timeouts.recv_response, Some(RESPONSE_TIMEOUT));
    assert_eq!(timeouts.recv_body, None);
}

#[test]
fn an_http_proxy_is_used_but_a_socks_proxy_is_refused_before_connecting() {
    let http = Proxy::new("http://127.0.0.1:3128").expect("proxy");
    let transport = HttpTransport::with_proxy(Some(http));
    assert!(transport.agent().config().proxy().is_some());

    let socks = Proxy::new("socks5://127.0.0.1:1080").expect("proxy");
    let error = HttpTransport::with_proxy(Some(socks))
        .request("https://example.test/model.gguf")
        .err()
        .expect("refused");
    assert_eq!(
        error,
        DownloadError::Network {
            cause: NetworkCause::Proxy
        }
    );
}

#[test]
fn a_plain_http_url_is_refused_before_connecting() {
    let transport = HttpTransport::with_proxy(None);
    // Port 9 (discard) on loopback: nothing is sent, the scheme check is first.
    let error = transport
        .request("http://127.0.0.1:9/model.gguf?X-Amz-Signature=secret")
        .err()
        .expect("refused");
    assert_eq!(
        error,
        DownloadError::Network {
            cause: NetworkCause::NotHttps
        }
    );
}

#[test]
fn errors_keep_kinds_and_numbers_but_never_the_url() {
    let signed = "https://cdn.example.test/x?X-Amz-Signature=secret".to_owned();
    let cases = [
        (
            ureq::Error::StatusCode(403),
            DownloadError::HttpStatus { status: 403 },
        ),
        (
            ureq::Error::RequireHttpsOnly(signed.clone()),
            DownloadError::Network {
                cause: NetworkCause::NotHttps,
            },
        ),
        (
            ureq::Error::BadUri(signed.clone()),
            DownloadError::Network {
                cause: NetworkCause::Other,
            },
        ),
        (
            ureq::Error::ConnectProxyFailed(signed),
            DownloadError::Network {
                cause: NetworkCause::Proxy,
            },
        ),
        (
            ureq::Error::TooManyRedirects,
            DownloadError::Network {
                cause: NetworkCause::TooManyRedirects,
            },
        ),
        (
            ureq::Error::HostNotFound,
            DownloadError::Network {
                cause: NetworkCause::Dns,
            },
        ),
        (
            ureq::Error::ConnectionFailed,
            DownloadError::Network {
                cause: NetworkCause::Connect,
            },
        ),
        (
            ureq::Error::Timeout(ureq::Timeout::Connect),
            DownloadError::Network {
                cause: NetworkCause::Timeout,
            },
        ),
    ];
    for (error, expected) in cases {
        let mapped = error_of(error);
        assert_eq!(mapped, expected);
        let json = serde_json::to_string(&mapped).expect("json");
        let logged = mapped.to_string();
        for text in [&json, &logged] {
            assert!(!text.contains("://") && !text.contains("secret"), "{text}");
        }
    }
}
