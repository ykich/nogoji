//! Redirects are followed by the job, one hop at a time: HTTPS only, at most
//! `MAX_REDIRECTS`, cancel checked before every hop, and a redirect's body
//! never read.

use super::fake::FakeTransport;
use super::support::{one, plain_asset, plenty, run_with, FakeClock, TempDir};
use crate::download::assets::{Asset, AssetId};
use crate::download::error::{DownloadError, NetworkCause};
use crate::download::job::{run, JobEnv};
use crate::download::progress::JobControl;
use crate::download::redirect::{next_url, MAX_REDIRECTS};

const BODY: &[u8] = b"zenz model";

fn asset() -> Asset {
    plain_asset(AssetId::Zenz, BODY)
}

fn fetched(name: &str, transport: &FakeTransport) -> Result<Vec<u8>, DownloadError> {
    let dir = TempDir::new(name);
    let dest = dir.join("zenz");
    run_with(&one(asset(), &dest), transport).0?;
    Ok(std::fs::read(&dest).expect("read"))
}

#[test]
fn a_redirect_to_another_host_is_followed() {
    let cdn = "https://cdn.other.test/blob?X-Amz-Signature=abc";
    let transport = FakeTransport::new()
        .redirect(asset().url, cdn)
        .serve(cdn, BODY);
    assert_eq!(fetched("redirect-host", &transport).expect("fetched"), BODY);
    assert_eq!(transport.requests(), [asset().url, cdn]);
}

#[test]
fn relative_locations_are_resolved_against_the_current_url() {
    // asset().url is https://example.test/zenz?sig=secret
    let transport = FakeTransport::new()
        .redirect(asset().url, "/models/v2/file?sig=1")
        .redirect("https://example.test/models/v2/file?sig=1", "blob#part")
        .redirect("https://example.test/models/v2/blob", "//cdn.other.test/x")
        .serve("https://cdn.other.test/x", BODY);
    assert_eq!(
        fetched("redirect-relative", &transport).expect("fetched"),
        BODY
    );
    assert_eq!(transport.requests().len(), 4);
}

#[test]
fn a_redirect_to_plain_http_is_refused() {
    let transport = FakeTransport::new()
        .redirect(asset().url, "http://cdn.other.test/blob")
        .serve("http://cdn.other.test/blob", BODY);
    assert_eq!(
        fetched("redirect-http", &transport),
        Err(DownloadError::Network {
            cause: NetworkCause::NotHttps
        })
    );
    assert_eq!(transport.requests(), [asset().url]);
}

/// The asset URL, then `hops` redirects to hop-1, hop-2, …
fn chain(hops: u32) -> (FakeTransport, String) {
    let mut transport = FakeTransport::new();
    let mut from = asset().url.to_owned();
    for hop in 1..=hops {
        let to = format!("https://hop{hop}.test/file");
        transport = transport.redirect(&from, &to);
        from = to;
    }
    (transport, from)
}

#[test]
fn ten_redirects_are_followed_and_eleven_are_refused() {
    let (transport, last) = chain(MAX_REDIRECTS);
    let transport = transport.serve(&last, BODY);
    assert_eq!(fetched("redirect-ten", &transport).expect("fetched"), BODY);

    let (transport, last) = chain(MAX_REDIRECTS + 1);
    let transport = transport.serve(&last, BODY);
    assert_eq!(
        fetched("redirect-eleven", &transport),
        Err(DownloadError::Network {
            cause: NetworkCause::TooManyRedirects
        })
    );
    // The first request and ten redirects; the eleventh is not followed.
    assert_eq!(transport.requests().len(), 1 + MAX_REDIRECTS as usize);
}

#[test]
fn cancel_between_hops_sends_no_further_request() {
    let dir = TempDir::new("redirect-cancel");
    let control = JobControl::new();
    let canceller = control.clone();
    let cdn = "https://cdn.other.test/blob";
    let transport = FakeTransport::new()
        .redirect(asset().url, cdn)
        .serve(cdn, BODY)
        .on_request(Box::new(move |count| {
            if count == 1 {
                canceller.cancel();
            }
        }));
    let clock = FakeClock::default();
    let env = JobEnv {
        transport: &transport,
        free_space: &plenty,
        clock: &clock,
        control: &control,
    };
    let result = run(&one(asset(), &dir.join("zenz")), &env);
    assert_eq!(result, Err(DownloadError::Cancelled));
    assert_eq!(transport.requests(), [asset().url]);
}

#[test]
fn a_redirect_without_location_or_another_status_fails() {
    let transport = FakeTransport::new().redirect_without_location(asset().url);
    assert_eq!(
        fetched("redirect-no-location", &transport),
        Err(DownloadError::Network {
            cause: NetworkCause::Protocol
        })
    );
    let transport = FakeTransport::new().status(asset().url, 404);
    assert_eq!(
        fetched("redirect-status", &transport),
        Err(DownloadError::HttpStatus { status: 404 })
    );
}

#[test]
fn next_url_resolves_the_reference_forms_and_keeps_https_only() {
    let base = "https://example.test/a/b/file?sig=1";
    let cases = [
        ("https://other.test/x?y=1", "https://other.test/x?y=1"),
        ("HTTPS://other.test/x", "HTTPS://other.test/x"),
        ("//other.test/x", "https://other.test/x"),
        ("/x/y", "https://example.test/x/y"),
        ("c?d=2", "https://example.test/a/b/c?d=2"),
        ("?d=2", "https://example.test/a/b/file?d=2"),
        ("c#frag", "https://example.test/a/b/c"),
    ];
    for (location, expected) in cases {
        assert_eq!(
            next_url(base, location).as_deref(),
            Ok(expected),
            "{location}"
        );
    }
    assert_eq!(
        next_url(base, "http://other.test/x"),
        Err(DownloadError::Network {
            cause: NetworkCause::NotHttps
        })
    );
    assert_eq!(
        next_url(base, "ftp://other.test/x"),
        Err(DownloadError::Network {
            cause: NetworkCause::NotHttps
        })
    );
    assert_eq!(
        next_url(base, "https://"),
        Err(DownloadError::Network {
            cause: NetworkCause::Protocol
        })
    );
}
