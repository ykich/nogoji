//! How a job gets bytes from a URL. The app uses [`super::http`]; tests use
//! an in-memory fake, so no test touches the network.
//!
//! A transport makes one request per call and never follows a redirect:
//! [`super::redirect::get`] does, one hop at a time, so cancel is checked
//! between hops and no redirect body is ever read.

use std::io::Read;

use super::error::DownloadError;

/// A 200 response, before its body is read.
pub struct Body {
    /// The Content-Length header, if the server sent one.
    pub content_length: Option<u64>,
    /// The raw body bytes (no content decoding).
    pub reader: Box<dyn Read + Send>,
}

/// The answer to one request.
pub enum Hop {
    /// 200 OK.
    Body(Body),
    /// 301, 302, 303, 307 or 308. `location` is the raw header (it may carry
    /// a signed query string: never log it). The body is not read.
    Redirect { location: Option<String> },
    /// Any other status.
    Status(u16),
}

pub trait Transport: Send + Sync {
    /// One GET of `url`, redirects not followed.
    fn request(&self, url: &str) -> Result<Hop, DownloadError>;
}
