//! Platform-independent WinIsland timing and motion.
//! All timestamps use one nondecreasing millisecond clock that includes sleep.
#![forbid(unsafe_code)]

mod alert;
mod focus;
pub mod localsend_proto;
mod spring;

pub use alert::AlertLifetime;
pub use focus::FocusTimer;
pub use spring::{Spring, SpringPreset};

/// The host owns one pair. Animation frames and visible countdown labels are
/// scheduled separately, so a held alert never forces a background redraw.
#[derive(Debug, Default)]
pub struct Timers {
    pub focus: FocusTimer,
    pub alert: AlertLifetime,
}

#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub struct TimerUpdate {
    pub focus_finished: bool,
    pub alert_expired: bool,
    /// Earliest pending expiration. None means the host may disarm its timer.
    pub next_deadline_ms: Option<u64>,
}

impl Timers {
    /// Drain both one-shot events after input, a deadline wake or resume.
    /// Recompute the deadline after any follow-up action such as showing Done.
    pub fn advance(&mut self, now_ms: u64) -> TimerUpdate {
        let focus_finished = self.focus.take_finished(now_ms);
        let alert_expired = self.alert.take_expired(now_ms);
        let next_deadline_ms = self
            .focus
            .deadline_ms()
            .into_iter()
            .chain(self.alert.deadline_ms())
            .min();
        TimerUpdate {
            focus_finished,
            alert_expired,
            next_deadline_ms,
        }
    }
}
