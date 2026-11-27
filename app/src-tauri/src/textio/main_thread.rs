//! Runs a closure on the main thread and hands its result back.

use std::sync::mpsc;
use std::time::Duration;

use objc2::MainThreadMarker;
use tauri::AppHandle;

/// Longest a caller waits for the main thread. Generous: the main thread is
/// only ever busy with UI work, but a huge clipboard takes a while to copy.
const MAIN_THREAD_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum MainThreadError {
    /// The event loop refused the closure (the app is shutting down).
    Dispatch(String),
    /// The closure ran, but not on the main thread.
    NotMainThread,
    /// The main thread did not run the closure in time.
    Timeout,
}

impl std::fmt::Display for MainThreadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Dispatch(detail) => write!(f, "main thread dispatch failed: {detail}"),
            Self::NotMainThread => write!(f, "closure did not run on the main thread"),
            Self::Timeout => write!(f, "main thread did not answer in time"),
        }
    }
}

/// Runs `work` on the main thread and waits for its result.
///
/// Call this from a background thread only. `work` must be short: it runs
/// inside the UI event loop. Keep Objective-C objects inside `work`; return
/// plain Rust data.
pub fn on_main<R, F>(app: &AppHandle, work: F) -> Result<R, MainThreadError>
where
    R: Send + 'static,
    F: FnOnce(MainThreadMarker) -> R + Send + 'static,
{
    let (sender, receiver) = mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let result = MainThreadMarker::new()
            .map(work)
            .ok_or(MainThreadError::NotMainThread);
        // A send error means the caller already gave up (timeout) and
        // reported that; there is nobody left to tell.
        let _caller_gone = sender.send(result);
    })
    .map_err(|error| MainThreadError::Dispatch(error.to_string()))?;
    receiver
        .recv_timeout(MAIN_THREAD_TIMEOUT)
        .unwrap_or(Err(MainThreadError::Timeout))
}
