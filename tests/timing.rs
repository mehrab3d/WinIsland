use winisland::{Spring, SpringPreset, TimerUpdate, Timers};

const IDLE: TimerUpdate = TimerUpdate {
    focus_finished: false,
    alert_expired: false,
    next_deadline_ms: None,
};

#[test]
fn next_wake_tracks_the_earliest_active_deadline() {
    let mut timers = Timers::default();
    assert_eq!(timers.advance(0), IDLE);
    assert!(timers.focus.start(5, 0));
    timers.alert.show(1_400, 100);
    assert_eq!(timers.advance(100).next_deadline_ms, Some(1_500));
    timers.alert.show(1_400, 500);
    assert_eq!(timers.advance(1_500).next_deadline_ms, Some(1_900));
    let update = timers.advance(1_900);
    assert!(update.alert_expired);
    assert_eq!(update.next_deadline_ms, Some(300_000));
    timers.focus.pause(2_000);
    assert!(timers.focus.is_paused());
    assert_eq!(timers.advance(2_000), IDLE);
    timers.focus.resume(3_000);
    assert_eq!(timers.advance(3_000).next_deadline_ms, Some(301_000));
    timers.focus.cancel();
    assert_eq!(timers.advance(3_001), IDLE);
}

#[test]
fn same_deadline_and_resume_after_sleep_both_deliver_once() {
    for wake in [300_000, 28_800_000] {
        let mut timers = Timers::default();
        assert!(timers.focus.start(5, 0));
        timers.alert.show(4_000, 296_000);
        assert_eq!(timers.advance(299_999).next_deadline_ms, Some(300_000));
        timers.focus.pause(wake);
        timers.alert.set_interaction(true, false, wake);
        assert_eq!(
            timers.advance(wake),
            TimerUpdate {
                focus_finished: true,
                alert_expired: true,
                next_deadline_ms: None,
            }
        );
        assert_eq!(timers.advance(wake), IDLE);
    }
}

#[test]
fn held_alert_does_not_block_focus_completion() {
    let mut timers = Timers::default();
    assert!(timers.focus.start(5, 0));
    timers.alert.show(3_000, 299_000);
    timers.alert.set_interaction(true, false, 299_500);
    assert_eq!(timers.advance(299_500).next_deadline_ms, Some(300_000));
    assert_eq!(
        timers.advance(300_000),
        TimerUpdate {
            focus_finished: true,
            ..IDLE
        }
    );
    timers.alert.set_interaction(false, true, 301_000);
    assert_eq!(timers.advance(305_000), IDLE);
    timers.alert.set_interaction(false, false, 306_000);
    assert_eq!(timers.advance(306_000).next_deadline_ms, Some(309_500));
    assert!(timers.advance(309_500).alert_expired);
    assert_eq!(timers.advance(309_500), IDLE);
}

#[test]
fn both_deadlines_saturate_at_clock_limit() {
    let mut timers = Timers::default();
    assert!(timers.focus.start(15, u64::MAX - 3));
    timers.focus.pause(u64::MAX - 2);
    timers.focus.resume(u64::MAX - 1);
    timers.alert.show(1_400, u64::MAX - 1);
    assert_eq!(
        timers.advance(u64::MAX - 1).next_deadline_ms,
        Some(u64::MAX)
    );
    let update = timers.advance(u64::MAX);
    assert!(update.focus_finished && update.alert_expired);
    assert_eq!(timers.advance(u64::MAX), IDLE);
}

#[test]
fn preview_springs_match_after_a_stall_and_reversal() {
    // Sampled from Spring1D in preview-gooey/motion.js, before layout multipliers.
    // Frame 3 stalls for 130 ms. Frame 6 reverses from expansion to collapse.
    for (preset, x, v, rest_frame) in [
        (
            SpringPreset::Smooth,
            295.11597191289763,
            -174.10125177557137,
            37,
        ),
        (
            SpringPreset::Default,
            320.5411638941984,
            52.139892560241165,
            54,
        ),
        (SpringPreset::Jelly, 332.9465007847777, 291.382266730316, 89),
    ] {
        let (k, c) = preset.coefficients();
        let mut spring = Spring::new(208.0);
        for frame in 0..=rest_frame {
            let target = if frame < 6 { 328.0 } else { 208.0 };
            let dt = if frame == 3 { 0.130 } else { 1.0 / 60.0 };
            assert_eq!(spring.step(target, k, c, dt), frame == rest_frame);
            if frame == 6 {
                assert!((spring.position() - x).abs() < 1e-9);
                assert!((spring.velocity() - v).abs() < 1e-9);
            }
        }
        assert_eq!(spring.position(), 208.0);
        assert_eq!(spring.velocity(), 0.0);
    }
}
