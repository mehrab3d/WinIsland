#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TimerState {
    #[default]
    Idle,
    Running {
        deadline_ms: u64,
    },
    Paused {
        remaining_ms: u64,
    },
}

/// An invalid duration leaves any pending countdown or completion untouched.
#[derive(Debug, PartialEq, Eq, Default)]
pub struct FocusTimer {
    state: TimerState,
}

impl FocusTimer {
    pub const MAX_MINUTES: u16 = 999;

    pub fn deadline_ms(&self) -> Option<u64> {
        match self.state {
            TimerState::Running { deadline_ms } => Some(deadline_ms),
            TimerState::Idle | TimerState::Paused { .. } => None,
        }
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.state, TimerState::Paused { .. })
    }

    #[must_use]
    pub fn start(&mut self, minutes: u16, now_ms: u64) -> bool {
        if !(1..=Self::MAX_MINUTES).contains(&minutes) {
            return false;
        }

        let duration_ms = u64::from(minutes).saturating_mul(60_000);
        let deadline_ms = now_ms.saturating_add(duration_ms);
        self.state = TimerState::Running { deadline_ms };
        true
    }

    pub fn pause(&mut self, now_ms: u64) {
        // Keep an overdue deadline armed until take_finished consumes it.
        if let Some(deadline_ms) = self.deadline_ms()
            && now_ms < deadline_ms
        {
            self.state = TimerState::Paused {
                remaining_ms: deadline_ms.saturating_sub(now_ms),
            };
        }
    }

    pub fn resume(&mut self, now_ms: u64) {
        if let TimerState::Paused { remaining_ms } = self.state {
            self.state = TimerState::Running {
                deadline_ms: now_ms.saturating_add(remaining_ms),
            };
        }
    }

    pub fn cancel(&mut self) {
        self.state = TimerState::Idle;
    }

    pub fn remaining_ms(&self, now_ms: u64) -> u64 {
        match self.state {
            TimerState::Idle => 0,
            TimerState::Running { deadline_ms } => deadline_ms.saturating_sub(now_ms),
            TimerState::Paused { remaining_ms } => remaining_ms,
        }
    }

    #[must_use]
    pub fn take_finished(&mut self, now_ms: u64) -> bool {
        if self
            .deadline_ms()
            .is_some_and(|deadline| now_ms >= deadline)
        {
            self.cancel();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::FocusTimer;

    #[test]
    fn default_is_idle() {
        let mut timer = FocusTimer::default();
        assert_eq!(timer.remaining_ms(0), 0);
        assert_eq!(timer.remaining_ms(100), 0);
        assert!(!timer.take_finished(100));
        timer.pause(500);
        timer.resume(1_000);
        timer.cancel();
        assert_eq!(timer.remaining_ms(1_500), 0);
        assert!(!timer.take_finished(1_500));
    }

    #[test]
    fn preset_and_custom_minutes() {
        let presets = [
            (1, 60_000),
            (7, 420_000),
            (60, 3_600_000),
            (999, 59_940_000),
            (5u16, 300_000u64),
            (15u16, 900_000u64),
            (25u16, 1_500_000u64),
            (45u16, 2_700_000u64),
        ];

        for (minutes, expected_ms) in presets {
            let mut timer = FocusTimer::default();
            assert!(timer.start(minutes, 1_000));
            assert_eq!(timer.remaining_ms(1_000), expected_ms);
            assert_eq!(timer.remaining_ms(1_000 + expected_ms - 1), 1);
            assert!(!timer.take_finished(1_000 + expected_ms - 1));
            assert_eq!(timer.remaining_ms(1_000 + expected_ms), 0);
            assert!(timer.take_finished(1_000 + expected_ms));
            assert!(!timer.take_finished(1_000 + expected_ms));
        }
    }

    #[test]
    fn invalid_input_leaves_state_unchanged() {
        let invalid = [0u16, 1000, u16::MAX];

        let mut idle = FocusTimer::default();
        for minutes in invalid {
            assert!(!idle.start(minutes, 100));
            assert_eq!(idle.remaining_ms(100), 0);
            assert!(!idle.take_finished(100));
        }

        let mut running = FocusTimer::default();
        assert!(running.start(5, 1_000));
        for minutes in invalid {
            assert!(!running.start(minutes, 2_000));
            assert_eq!(running.remaining_ms(2_000), 299_000);
        }

        let mut paused = FocusTimer::default();
        assert!(paused.start(15, 0));
        paused.pause(100_000);
        for minutes in invalid {
            assert!(!paused.start(minutes, 200_000));
            assert_eq!(paused.remaining_ms(200_000), 800_000);
        }

        let mut overdue = FocusTimer::default();
        assert!(overdue.start(5, 0));
        for minutes in invalid {
            assert!(!overdue.start(minutes, 400_000));
        }
        assert!(overdue.take_finished(400_000));
    }

    #[test]
    fn rapid_replacement() {
        let mut timer = FocusTimer::default();
        assert!(timer.start(25, 0));
        assert!(timer.start(5, 5_000));
        assert_eq!(timer.remaining_ms(5_000), 300_000);

        timer.pause(10_000);
        assert!(timer.start(45, 20_000));
        assert_eq!(timer.remaining_ms(20_000), 2_700_000);
        assert!(!timer.take_finished(305_000));

        // Replace an overdue, unconsumed timer.
        assert!(timer.start(15, 5_000_000));
        assert_eq!(timer.remaining_ms(5_000_000), 900_000);
        assert!(!timer.take_finished(5_000_000));
        assert!(timer.take_finished(5_900_000));
    }

    #[test]
    fn repeated_pause_and_resume() {
        let mut timer = FocusTimer::default();
        assert!(timer.start(5, 0));

        timer.pause(60_000);
        assert_eq!(timer.remaining_ms(60_000), 240_000);
        timer.pause(90_000);
        assert_eq!(timer.remaining_ms(120_000), 240_000);

        timer.resume(120_000);
        assert_eq!(timer.remaining_ms(130_000), 230_000);
        timer.resume(200_000);
        assert_eq!(timer.remaining_ms(200_000), 160_000);

        timer.pause(200_000);
        timer.resume(500_000);
        assert_eq!(timer.remaining_ms(500_000), 160_000);
        assert!(!timer.take_finished(659_999));
        assert!(timer.take_finished(660_000));
        assert!(!timer.take_finished(660_000));
    }

    #[test]
    fn cancel_clears_running_paused_and_overdue() {
        let mut running = FocusTimer::default();
        assert!(running.start(5, 0));
        running.cancel();
        assert_eq!(running.remaining_ms(1_000), 0);
        assert!(!running.take_finished(400_000));

        let mut paused = FocusTimer::default();
        assert!(paused.start(15, 0));
        paused.pause(5_000);
        paused.cancel();
        paused.resume(10_000);
        assert_eq!(paused.remaining_ms(10_000), 0);
        assert!(!paused.take_finished(1_000_000));

        let mut overdue = FocusTimer::default();
        assert!(overdue.start(5, 0));
        overdue.pause(400_000);
        overdue.cancel();
        assert!(!overdue.take_finished(400_000));
    }

    #[test]
    fn exact_deadline_and_non_consuming_remaining() {
        let mut timer = FocusTimer::default();
        assert!(timer.start(5, 10_000));
        let deadline = 310_000;

        assert_eq!(timer.remaining_ms(deadline - 1), 1);
        assert!(!timer.take_finished(deadline - 1));
        assert_eq!(timer.remaining_ms(deadline), 0);
        assert_eq!(timer.remaining_ms(deadline + 5_000), 0);
        assert!(timer.take_finished(deadline + 5_000));
        assert!(!timer.take_finished(deadline + 5_000));
    }

    #[test]
    fn overdue_pause_keeps_single_completion() {
        let mut timer = FocusTimer::default();
        assert!(timer.start(5, 0));
        timer.pause(300_000);
        assert_eq!(timer.remaining_ms(300_000), 0);
        timer.resume(350_000);
        assert!(timer.take_finished(350_000));
        assert!(!timer.take_finished(350_000));

        let mut late_pause = FocusTimer::default();
        assert!(late_pause.start(5, 0));
        late_pause.pause(999_999);
        late_pause.pause(1_000_000);
        assert_eq!(late_pause.remaining_ms(1_000_000), 0);
        assert!(late_pause.take_finished(1_000_000));
        assert!(!late_pause.take_finished(1_000_001));
    }

    #[test]
    fn long_sleep_and_saturation() {
        let mut timer = FocusTimer::default();
        assert!(timer.start(25, 0));
        let eight_hours_ms = 8 * 60 * 60 * 1_000;
        assert_eq!(timer.remaining_ms(eight_hours_ms), 0);
        assert_eq!(timer.remaining_ms(eight_hours_ms + 1_000), 0);
        assert!(timer.take_finished(eight_hours_ms + 1_000));
        assert!(!timer.take_finished(eight_hours_ms + 2_000));

        let mut near_max = FocusTimer::default();
        assert!(near_max.start(45, u64::MAX - 10));
        assert_eq!(near_max.remaining_ms(u64::MAX - 1), 1);
        assert!(!near_max.take_finished(u64::MAX - 1));
        assert_eq!(near_max.remaining_ms(u64::MAX), 0);
        assert!(near_max.take_finished(u64::MAX));
        assert!(!near_max.take_finished(u64::MAX));
    }
}
