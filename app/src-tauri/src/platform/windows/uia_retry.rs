//! One more try of a UI Automation question that got no answer.
//!
//! Measured on 2026-12-10: in 57 hotkey runs in VS Code one lookup of the
//! focused element gave no answer within the 500 ms timeout, while the
//! others took 4-16 ms. Such a miss is retried once. An answer, whatever
//! it says (a password field too), is never asked again. If the second
//! try gives no answer either, the caller refuses as before.
//!
//! Both tries together keep to [`BUDGET_MS`]: the second one gets only
//! the time the first left over (at most the usual timeout), and none
//! when less than [`RETRY_MIN_MS`] is left. The timeouts bound each UI
//! Automation request, not the whole try, so the budget is what the
//! timeouts aim at, not a hard limit. Where the timeouts could not be
//! set (the defaults, up to 20 s, stay), no second try is made.

use windows::core::HRESULT;

/// Both tries together: two of the 500 ms timeouts. Assumes the
/// `timeout_ms` given to [`ask`] is 500 (a test in `focus` checks it).
pub(super) const BUDGET_MS: u32 = 1_000;
/// With less time than this left no second try is made.
pub(super) const RETRY_MIN_MS: u32 = 100;

/// A try that gave no answer: its error code, and whether a second try
/// would keep to the budget (false when the timeouts could not be set).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NoAnswer {
    pub code: HRESULT,
    pub may_retry: bool,
}

/// What happened when the first try gave no answer. Logged as one line;
/// it holds times and error codes only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Retry {
    /// Milliseconds from the start of the first try to its failure.
    pub first_ms: u32,
    /// The first try's error code.
    pub first: HRESULT,
    /// The second try, or why there was none.
    pub second: Second,
}

/// The second try after a first one without an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Second {
    /// It was made: how long it took and its error code, `None` when it
    /// was answered.
    Tried { ms: u32, error: Option<HRESULT> },
    /// Less than [`RETRY_MIN_MS`] was left.
    TooLittleTime,
    /// The timeouts could not be set.
    NoTimeouts,
}

impl Retry {
    /// The log line.
    pub fn log_line(&self) -> String {
        let first = format!("first_ms={} first={}", self.first_ms, hex(self.first));
        match self.second {
            Second::TooLittleTime => {
                format!("uia: focus lookup not retried {first} (less than {RETRY_MIN_MS} ms left)")
            }
            Second::NoTimeouts => {
                format!("uia: focus lookup not retried {first} (no timeouts)")
            }
            Second::Tried { ms, error } => {
                let outcome = error.map_or_else(|| "answer".to_owned(), hex);
                format!("uia: focus lookup retried {first} second_ms={ms} second={outcome}")
            }
        }
    }
}

/// Asks with `timeout_ms`, and once more if that gave no answer, within
/// [`BUDGET_MS`]. `ask` gets the timeout for its try; `elapsed_ms` is the
/// time since the first try started. Returns the last try's result and,
/// when the first try failed, what happened.
pub(super) fn ask<T>(
    timeout_ms: u32,
    mut ask: impl FnMut(u32) -> Result<T, NoAnswer>,
    elapsed_ms: impl Fn() -> u32,
) -> (Result<T, HRESULT>, Option<Retry>) {
    let first = match ask(timeout_ms) {
        Ok(answer) => return (Ok(answer), None),
        Err(no_answer) => no_answer,
    };
    let first_ms = elapsed_ms();
    let left = BUDGET_MS.saturating_sub(first_ms);
    let skipped = if !first.may_retry {
        Some(Second::NoTimeouts)
    } else if left < RETRY_MIN_MS {
        Some(Second::TooLittleTime)
    } else {
        None
    };
    if let Some(second) = skipped {
        let retry = Retry {
            first_ms,
            first: first.code,
            second,
        };
        return (Err(first.code), Some(retry));
    }
    let result = ask(left.min(timeout_ms)).map_err(|no_answer| no_answer.code);
    let second = Second::Tried {
        ms: elapsed_ms().saturating_sub(first_ms),
        error: result.as_ref().err().copied(),
    };
    let retry = Retry {
        first_ms,
        first: first.code,
        second,
    };
    (result, Some(retry))
}

/// An HRESULT as eight hex digits, e.g. `0x80131505`.
fn hex(code: HRESULT) -> String {
    format!("{:#010x}", code.0.cast_unsigned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// UIA_E_TIMEOUT.
    const TIMEOUT: HRESULT = HRESULT(0x8013_1505_u32.cast_signed());
    /// E_FAIL.
    const FAIL: HRESULT = HRESULT(0x8000_4005_u32.cast_signed());

    /// A try without an answer, with the timeouts set.
    fn missed(code: HRESULT) -> Result<&'static str, NoAnswer> {
        Err(NoAnswer {
            code,
            may_retry: true,
        })
    }

    /// Runs [`ask`] on scripted tries: each entry is the try's result and
    /// how long it takes. A try past the script panics, so an extra try
    /// fails the test. Returns the result, the note and the timeouts the
    /// tries got.
    fn run(
        tries: &[(Result<&'static str, NoAnswer>, u32)],
    ) -> (Result<&'static str, HRESULT>, Option<Retry>, Vec<u32>) {
        let clock = Cell::new(0_u32);
        let timeouts = RefCell::new(Vec::new());
        let next = Cell::new(0_usize);
        let (result, retry) = ask(
            500,
            |timeout| {
                let (result, takes) = tries[next.get()];
                next.set(next.get() + 1);
                timeouts.borrow_mut().push(timeout);
                clock.set(clock.get() + takes);
                result
            },
            || clock.get(),
        );
        (result, retry, timeouts.into_inner())
    }

    #[test]
    fn an_answer_is_never_asked_again() {
        let (result, retry, timeouts) = run(&[(Ok("not a password field"), 8)]);
        assert_eq!(result, Ok("not a password field"));
        assert_eq!(retry, None);
        assert_eq!(timeouts, [500]);
        // A password field is an answer too.
        let (result, retry, timeouts) = run(&[(Ok("password field"), 8)]);
        assert_eq!(result, Ok("password field"));
        assert_eq!(retry, None);
        assert_eq!(timeouts, [500]);
    }

    #[test]
    fn a_timeout_is_retried_once_with_the_time_left() {
        let (result, retry, timeouts) = run(&[(missed(TIMEOUT), 504), (Ok("answer"), 12)]);
        assert_eq!(result, Ok("answer"));
        assert_eq!(timeouts, [500, 496]);
        let retry = retry.expect("a retry note");
        assert_eq!(
            retry,
            Retry {
                first_ms: 504,
                first: TIMEOUT,
                second: Second::Tried {
                    ms: 12,
                    error: None
                },
            }
        );
        assert_eq!(
            retry.log_line(),
            "uia: focus lookup retried first_ms=504 first=0x80131505 second_ms=12 second=answer"
        );
    }

    #[test]
    fn two_timeouts_refuse() {
        let (result, retry, timeouts) = run(&[(missed(TIMEOUT), 504), (missed(TIMEOUT), 496)]);
        assert_eq!(result, Err(TIMEOUT));
        assert_eq!(timeouts, [500, 496]);
        assert_eq!(
            retry.expect("a retry note").log_line(),
            "uia: focus lookup retried first_ms=504 first=0x80131505 second_ms=496 second=0x80131505"
        );
    }

    #[test]
    fn any_error_is_retried_and_the_second_error_is_returned() {
        let (result, retry, timeouts) = run(&[(missed(FAIL), 2), (missed(TIMEOUT), 500)]);
        assert_eq!(result, Err(TIMEOUT));
        assert_eq!(timeouts, [500, 500]);
        assert_eq!(
            retry.expect("a retry note").log_line(),
            "uia: focus lookup retried first_ms=2 first=0x80004005 second_ms=500 second=0x80131505"
        );
    }

    #[test]
    fn no_retry_without_enough_time_left() {
        let (result, retry, timeouts) = run(&[(missed(TIMEOUT), BUDGET_MS - RETRY_MIN_MS + 1)]);
        assert_eq!(result, Err(TIMEOUT));
        assert_eq!(timeouts, [500]);
        let retry = retry.expect("a retry note");
        assert_eq!(retry.second, Second::TooLittleTime);
        assert_eq!(
            retry.log_line(),
            "uia: focus lookup not retried first_ms=901 first=0x80131505 (less than 100 ms left)"
        );
        // A first try far past the budget: none either.
        let (_, retry, timeouts) = run(&[(missed(TIMEOUT), 1_500)]);
        assert_eq!(retry.map(|retry| retry.second), Some(Second::TooLittleTime));
        assert_eq!(timeouts, [500]);
        // Exactly the minimum left still retries.
        let (_, _, timeouts) = run(&[(missed(TIMEOUT), BUDGET_MS - RETRY_MIN_MS), (Ok("a"), 1)]);
        assert_eq!(timeouts, [500, RETRY_MIN_MS]);
    }

    #[test]
    fn no_retry_when_the_timeouts_could_not_be_set() {
        let no_timeouts = Err(NoAnswer {
            code: FAIL,
            may_retry: false,
        });
        let (result, retry, timeouts) = run(&[(no_timeouts, 3)]);
        assert_eq!(result, Err(FAIL));
        assert_eq!(timeouts, [500]);
        assert_eq!(
            retry.expect("a retry note").log_line(),
            "uia: focus lookup not retried first_ms=3 first=0x80004005 (no timeouts)"
        );
    }
}
