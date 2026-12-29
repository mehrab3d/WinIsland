const GRACE_MS: u64 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AlertState {
    #[default]
    Inactive,
    Running {
        resume_at_ms: u64,
        remaining_ms: u64,
    },
    Held {
        remaining_ms: u64,
    },
    Expired,
}

/// Pointer and keyboard state persist across replacement of the visible card.
#[derive(Debug, PartialEq, Eq, Default)]
pub struct AlertLifetime {
    state: AlertState,
    hovered: bool,
    focused: bool,
}

impl AlertLifetime {
    fn is_held(&self) -> bool {
        self.hovered || self.focused
    }

    pub fn show(&mut self, duration_ms: u64, now_ms: u64) {
        if self.is_held() {
            self.state = AlertState::Held {
                remaining_ms: duration_ms,
            };
        } else {
            self.state = AlertState::Running {
                resume_at_ms: now_ms,
                remaining_ms: duration_ms,
            };
        }
    }

    pub fn set_interaction(&mut self, hovered: bool, focused: bool, now_ms: u64) {
        let was_held = self.is_held();
        self.hovered = hovered;
        self.focused = focused;
        let is_held = self.is_held();

        match self.state {
            AlertState::Inactive | AlertState::Expired => {}
            AlertState::Running {
                resume_at_ms,
                remaining_ms,
            } => {
                let deadline = resume_at_ms.saturating_add(remaining_ms);
                if now_ms >= deadline {
                    self.state = AlertState::Expired;
                } else if !was_held && is_held {
                    let frozen = if now_ms <= resume_at_ms {
                        remaining_ms
                    } else {
                        deadline.saturating_sub(now_ms)
                    };
                    self.state = AlertState::Held {
                        remaining_ms: frozen,
                    };
                }
            }
            AlertState::Held { remaining_ms } => {
                if was_held && !is_held {
                    self.state = AlertState::Running {
                        resume_at_ms: now_ms.saturating_add(GRACE_MS),
                        remaining_ms,
                    };
                }
            }
        }
    }

    pub fn deadline_ms(&self) -> Option<u64> {
        match self.state {
            AlertState::Running {
                resume_at_ms,
                remaining_ms,
            } => Some(resume_at_ms.saturating_add(remaining_ms)),
            AlertState::Inactive | AlertState::Held { .. } | AlertState::Expired => None,
        }
    }

    #[must_use]
    pub fn take_expired(&mut self, now_ms: u64) -> bool {
        match self.state {
            AlertState::Expired => {
                self.state = AlertState::Inactive;
                true
            }
            AlertState::Running {
                resume_at_ms,
                remaining_ms,
            } if now_ms >= resume_at_ms.saturating_add(remaining_ms) => {
                self.state = AlertState::Inactive;
                true
            }
            _ => false,
        }
    }

    pub fn dismiss(&mut self) {
        self.state = AlertState::Inactive;
    }
}

#[cfg(test)]
mod tests {
    use super::AlertLifetime;

    #[test]
    fn default_is_inactive() {
        let mut alert = AlertLifetime::default();
        assert_eq!(alert.deadline_ms(), None);
        assert!(!alert.take_expired(0));
        assert!(!alert.take_expired(10_000));
    }

    #[test]
    fn standard_durations_expire_once() {
        for duration_ms in [1_400u64, 3_000u64, 4_000u64] {
            let mut alert = AlertLifetime::default();
            alert.show(duration_ms, 500);
            assert_eq!(alert.deadline_ms(), Some(500 + duration_ms));
            assert!(!alert.take_expired(500 + duration_ms - 1));
            assert!(alert.take_expired(500 + duration_ms));
            assert_eq!(alert.deadline_ms(), None);
            assert!(!alert.take_expired(500 + duration_ms + 1_000));
        }
    }

    #[test]
    fn brief_example_expires_at_2900() {
        let mut alert = AlertLifetime::default();
        alert.show(1_400, 0);
        assert_eq!(alert.deadline_ms(), Some(1_400));

        alert.set_interaction(true, false, 400);
        assert_eq!(alert.deadline_ms(), None);
        assert!(!alert.take_expired(899));

        alert.set_interaction(false, false, 900);
        assert_eq!(alert.deadline_ms(), Some(2_900));
        assert!(!alert.take_expired(2_899));
        assert!(alert.take_expired(2_900));
        assert!(!alert.take_expired(2_900));
    }

    #[test]
    fn overlapping_hover_and_focus_holds() {
        let mut alert = AlertLifetime::default();
        alert.show(3_000, 0);

        alert.set_interaction(true, false, 500);
        assert_eq!(alert.deadline_ms(), None);

        alert.set_interaction(true, true, 1_000);
        assert_eq!(alert.deadline_ms(), None);

        alert.set_interaction(false, true, 1_500);
        assert_eq!(alert.deadline_ms(), None);
        assert!(!alert.take_expired(10_000));

        alert.set_interaction(false, false, 12_000);
        // Remaining was 2,500 ms; grace is 1,000 ms -> 12,000 + 1,000 + 2,500 = 15,500.
        assert_eq!(alert.deadline_ms(), Some(15_500));
        assert!(!alert.take_expired(15_499));
        assert!(alert.take_expired(15_500));
    }

    #[test]
    fn grace_reentry_preserves_remaining_duration() {
        let mut alert = AlertLifetime::default();
        alert.show(1_400, 0);

        alert.set_interaction(true, false, 400);
        alert.set_interaction(false, false, 900);
        assert_eq!(alert.deadline_ms(), Some(2_900));

        // Reenter during the 1,000 ms grace window (900..=1,900).
        alert.set_interaction(false, true, 1_500);
        assert_eq!(alert.deadline_ms(), None);

        alert.set_interaction(false, false, 2_000);
        assert_eq!(alert.deadline_ms(), Some(4_000));

        // Reenter after grace has elapsed and part of the remainder has ticked down.
        alert.set_interaction(true, false, 3_250);
        assert_eq!(alert.deadline_ms(), None);
        alert.set_interaction(false, false, 4_000);
        // Remaining was 4,000 - 3,250 = 750 ms; 4,000 + 1,000 + 750 = 5,750.
        assert_eq!(alert.deadline_ms(), Some(5_750));
        assert!(alert.take_expired(5_750));
    }

    #[test]
    fn duplicate_interaction_events_do_not_extend_deadline() {
        let mut alert = AlertLifetime::default();
        alert.show(4_000, 100);
        alert.set_interaction(false, false, 200);
        alert.set_interaction(false, false, 900);
        assert_eq!(alert.deadline_ms(), Some(4_100));

        alert.set_interaction(true, false, 1_000);
        alert.set_interaction(true, false, 2_000);
        alert.set_interaction(false, true, 3_000);
        alert.set_interaction(false, false, 4_000);
        // Remaining frozen at 1,000 was 3,100 ms -> 4,000 + 1,000 + 3,100 = 8,100.
        assert_eq!(alert.deadline_ms(), Some(8_100));

        alert.set_interaction(false, false, 4_500);
        assert_eq!(alert.deadline_ms(), Some(8_100));
        alert.set_interaction(false, false, 6_000);
        assert_eq!(alert.deadline_ms(), Some(8_100));
    }

    #[test]
    fn show_replaces_duration_and_respects_hold() {
        let mut alert = AlertLifetime::default();
        alert.show(1_400, 0);
        alert.show(4_000, 500);
        assert_eq!(alert.deadline_ms(), Some(4_500));

        alert.set_interaction(true, false, 1_000);
        alert.show(3_000, 2_000);
        assert_eq!(alert.deadline_ms(), None);

        alert.set_interaction(false, false, 3_000);
        assert_eq!(alert.deadline_ms(), Some(7_000));

        // Pre-existing hold before showing a new alert keeps it held.
        alert.dismiss();
        alert.set_interaction(false, true, 4_000);
        alert.show(1_400, 5_000);
        assert_eq!(alert.deadline_ms(), None);
        alert.set_interaction(false, false, 6_000);
        assert_eq!(alert.deadline_ms(), Some(8_400));
    }

    #[test]
    fn late_hover_cannot_revive_expired_alert() {
        let mut alert = AlertLifetime::default();
        alert.show(1_400, 0);

        alert.set_interaction(true, false, 1_400);
        assert_eq!(alert.deadline_ms(), None);
        alert.set_interaction(false, false, 2_000);
        assert_eq!(alert.deadline_ms(), None);
        assert!(alert.take_expired(2_000));
        assert!(!alert.take_expired(2_001));

        let mut past_due = AlertLifetime::default();
        past_due.show(3_000, 100);
        past_due.set_interaction(true, true, 5_000);
        assert!(past_due.take_expired(5_000));
        assert!(!past_due.take_expired(5_000));
    }

    #[test]
    fn dismiss_clears_all_states() {
        let mut running = AlertLifetime::default();
        running.show(1_400, 0);
        running.dismiss();
        assert_eq!(running.deadline_ms(), None);
        assert!(!running.take_expired(5_000));

        let mut held = AlertLifetime::default();
        held.show(3_000, 0);
        held.set_interaction(true, false, 100);
        held.dismiss();
        held.set_interaction(false, false, 200);
        assert_eq!(held.deadline_ms(), None);
        assert!(!held.take_expired(10_000));

        let mut grace = AlertLifetime::default();
        grace.show(4_000, 0);
        grace.set_interaction(false, true, 100);
        grace.set_interaction(false, false, 200);
        grace.dismiss();
        assert_eq!(grace.deadline_ms(), None);
        assert!(!grace.take_expired(10_000));

        let mut expired = AlertLifetime::default();
        expired.show(1_400, 0);
        expired.set_interaction(true, false, 1_500);
        expired.dismiss();
        assert!(!expired.take_expired(1_500));
    }

    #[test]
    fn saturating_arithmetic_near_u64_max() {
        let mut alert = AlertLifetime::default();
        alert.show(100, u64::MAX - 50);
        assert_eq!(alert.deadline_ms(), Some(u64::MAX));
        assert!(!alert.take_expired(u64::MAX - 21));

        alert.set_interaction(true, false, u64::MAX - 20);
        assert_eq!(alert.deadline_ms(), None);
        alert.set_interaction(false, false, u64::MAX - 10);
        assert_eq!(alert.deadline_ms(), Some(u64::MAX));
        assert!(alert.take_expired(u64::MAX));
        assert!(!alert.take_expired(u64::MAX));
    }
}
