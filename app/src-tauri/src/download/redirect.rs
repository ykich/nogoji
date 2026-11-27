//! Following redirects one hop at a time (ureq is set to follow none).
//!
//! - Cancel is checked before every request, so a job can always stop
//!   between hops.
//! - A redirect's body is never read: a server that trickles a 3xx body
//!   cannot hold the job (ureq would read it to the end).
//! - Every hop must be HTTPS. Hosts are not allowlisted: Hugging Face and
//!   GitHub redirect to CDN hosts, and the SHA-256 is the trust anchor.
//! - `Location` values are never logged (signed query strings).

use ureq::http::uri::Scheme;
use ureq::http::Uri;

use super::error::{DownloadError, NetworkCause};
use super::progress::JobControl;
use super::transport::{Body, Hop, Transport};

/// Redirects followed after the first request.
pub const MAX_REDIRECTS: u32 = 10;

const PROTOCOL: DownloadError = DownloadError::Network {
    cause: NetworkCause::Protocol,
};

/// GETs `url`, following up to [`MAX_REDIRECTS`] redirects, and returns the
/// 200 body.
pub(super) fn get(
    transport: &dyn Transport,
    url: &str,
    control: &JobControl,
) -> Result<Body, DownloadError> {
    let mut current = url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        if control.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        match transport.request(&current)? {
            Hop::Body(body) => return Ok(body),
            Hop::Status(status) => return Err(DownloadError::HttpStatus { status }),
            Hop::Redirect { location } => {
                current = next_url(&current, &location.ok_or(PROTOCOL)?)?;
            }
        }
    }
    Err(DownloadError::Network {
        cause: NetworkCause::TooManyRedirects,
    })
}

/// Resolves a `Location` against the URL that answered with it (absolute,
/// scheme-relative `//host/…`, absolute-path `/…`, query-only `?…` or a
/// relative path; a `#fragment` is dropped). The result must be HTTPS.
/// Dot segments (`../`) are passed on as sent.
pub(super) fn next_url(base: &str, location: &str) -> Result<String, DownloadError> {
    let location = location.split('#').next().unwrap_or_default();
    let base_uri: Uri = base.parse().map_err(|_| PROTOCOL)?;
    let (Some(scheme), Some(authority)) = (base_uri.scheme_str(), base_uri.authority()) else {
        return Err(PROTOCOL);
    };
    let path = base_uri.path();
    let joined = if has_scheme(location) {
        location.to_owned()
    } else if let Some(rest) = location.strip_prefix("//") {
        format!("{scheme}://{rest}")
    } else if location.starts_with('/') {
        format!("{scheme}://{authority}{location}")
    } else if location.starts_with('?') {
        format!("{scheme}://{authority}{path}{location}")
    } else {
        let folder = &path[..path.rfind('/').map_or(0, |slash| slash + 1)];
        format!("{scheme}://{authority}{folder}{location}")
    };
    let next: Uri = joined.parse().map_err(|_| PROTOCOL)?;
    if next.scheme() != Some(&Scheme::HTTPS) {
        // A parsed reference without a scheme cannot happen here; any other
        // scheme (http, ftp, …) is refused alike.
        return Err(DownloadError::Network {
            cause: NetworkCause::NotHttps,
        });
    }
    if next.host().is_none_or(str::is_empty) {
        return Err(PROTOCOL);
    }
    Ok(joined)
}

/// RFC 3986: `ALPHA *( ALPHA / DIGIT / "+" / "-" / "." ) ":"`, before any
/// `/`, `?` or `#`.
fn has_scheme(reference: &str) -> bool {
    let Some(colon) = reference.find(':') else {
        return false;
    };
    let scheme = &reference[..colon];
    let mut chars = scheme.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}
