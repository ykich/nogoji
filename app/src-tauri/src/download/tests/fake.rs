//! An in-memory transport: each URL answers once, with scripted chunks, a
//! redirect or a status. Like the real one, it never follows a redirect.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::sync::Mutex;

use crate::download::error::DownloadError;
use crate::download::transport::{Body, Hop, Transport};

/// Called before each read of the body with the number of chunks served.
pub type Hook = Box<dyn FnMut(usize) + Send>;

pub struct Reply {
    pub content_length: Option<u64>,
    pub chunks: Vec<Vec<u8>>,
    /// The read after this many chunks fails (a dropped connection).
    pub fail_after: Option<usize>,
    pub hook: Option<Hook>,
}

impl Reply {
    /// `body` in chunks of `chunk` bytes, with a matching Content-Length.
    pub fn body(body: &[u8], chunk: usize) -> Self {
        Self {
            content_length: Some(body.len() as u64),
            chunks: body.chunks(chunk).map(<[u8]>::to_vec).collect(),
            fail_after: None,
            hook: None,
        }
    }
}

enum Answer {
    Serve(Result<Reply, DownloadError>),
    Redirect(Option<String>),
    Status(u16),
}

/// Called with the number of requests so far, right after each is recorded.
pub type RequestHook = Box<dyn FnMut(usize) + Send>;

#[derive(Default)]
pub struct FakeTransport {
    answers: Mutex<HashMap<String, Answer>>,
    requests: Mutex<Vec<String>>,
    on_request: Mutex<Option<RequestHook>>,
}

impl FakeTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn serve(self, url: &str, body: &[u8]) -> Self {
        self.reply(url, Ok(Reply::body(body, 4)))
    }

    pub fn reply(self, url: &str, reply: Result<Reply, DownloadError>) -> Self {
        self.answer(url, Answer::Serve(reply))
    }

    /// A 302 to `location` (taken as sent: absolute or relative).
    pub fn redirect(self, url: &str, location: &str) -> Self {
        self.answer(url, Answer::Redirect(Some(location.to_owned())))
    }

    pub fn redirect_without_location(self, url: &str) -> Self {
        self.answer(url, Answer::Redirect(None))
    }

    pub fn status(self, url: &str, status: u16) -> Self {
        self.answer(url, Answer::Status(status))
    }

    pub fn on_request(self, hook: RequestHook) -> Self {
        *self.on_request.lock().expect("hook") = Some(hook);
        self
    }

    fn answer(self, url: &str, answer: Answer) -> Self {
        self.answers
            .lock()
            .expect("answers")
            .insert(url.to_owned(), answer);
        self
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests").clone()
    }
}

impl Transport for FakeTransport {
    fn request(&self, url: &str) -> Result<Hop, DownloadError> {
        let count = {
            let mut requests = self.requests.lock().expect("requests");
            requests.push(url.to_owned());
            requests.len()
        };
        if let Some(hook) = self.on_request.lock().expect("hook").as_mut() {
            hook(count);
        }
        let answer = self
            .answers
            .lock()
            .expect("answers")
            .remove(url)
            .unwrap_or(Answer::Status(404));
        let reply = match answer {
            Answer::Serve(reply) => reply?,
            Answer::Redirect(location) => return Ok(Hop::Redirect { location }),
            Answer::Status(status) => return Ok(Hop::Status(status)),
        };
        Ok(Hop::Body(Body {
            content_length: reply.content_length,
            reader: Box::new(ChunkReader {
                chunks: reply.chunks.into(),
                served: 0,
                fail_after: reply.fail_after,
                hook: reply.hook,
            }),
        }))
    }
}

struct ChunkReader {
    chunks: VecDeque<Vec<u8>>,
    served: usize,
    fail_after: Option<usize>,
    hook: Option<Hook>,
}

impl Read for ChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(hook) = self.hook.as_mut() {
            hook(self.served);
        }
        if self.fail_after == Some(self.served) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::ConnectionReset,
                "reset",
            ));
        }
        let Some(chunk) = self.chunks.pop_front() else {
            return Ok(0);
        };
        // The test chunks are smaller than the job's buffer.
        buf[..chunk.len()].copy_from_slice(&chunk);
        self.served += 1;
        Ok(chunk.len())
    }
}

/// A transport that panics, to stand for a bug in the job thread.
pub struct PanickingTransport;

impl Transport for PanickingTransport {
    fn request(&self, _url: &str) -> Result<Hop, DownloadError> {
        panic!("a bug in the transport");
    }
}
