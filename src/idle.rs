use windows::Win32::{
    Foundation::{POINT, RECT, SYSTEMTIME},
    System::Power::SYSTEM_POWER_STATUS,
};
use winisland::{Spring, SpringPreset};

#[derive(Default, Clone, PartialEq)]
pub struct Status {
    pub time: String,
    pub battery: Option<(u8, bool)>,
    pub percent: bool,
    pub bolt: bool,
}

impl Status {
    pub fn read(
        now: SYSTEMTIME,
        power: Option<SYSTEM_POWER_STATUS>,
        o: &crate::prefs::Options,
    ) -> (Self, u64) {
        let hour = now.wHour;
        let mut time = if o.military {
            format!("{hour:02}:{:02}", now.wMinute)
        } else {
            format!("{}:{:02}", (hour + 11) % 12 + 1, now.wMinute)
        };
        let seconds_left = if o.seconds {
            time.push_str(&format!(":{:02}", now.wSecond));
            1
        } else {
            60 - now.wSecond
        };
        if !o.military {
            time.push_str(if hour < 12 { " AM" } else { " PM" });
        }
        let battery = power.and_then(|p| {
            (p.BatteryFlag & 128 == 0 && p.BatteryLifePercent <= 100)
                .then_some((p.BatteryLifePercent, p.BatteryFlag & 8 != 0))
        });
        let delay = u64::from(seconds_left) * 1000 - u64::from(now.wMilliseconds);
        (
            Self {
                time,
                battery,
                percent: o.percent,
                bolt: o.bolt,
            },
            delay,
        )
    }
}

pub fn inside_edge(pt: POINT, strip: RECT, island: RECT) -> bool {
    let in_body =
        pt.x >= island.left && pt.x < island.right && pt.y >= island.top && pt.y < island.bottom;
    let in_gap = pt.x >= strip.left
        && pt.x < strip.right
        && pt.y >= strip.top
        && pt.y < strip.bottom.max(island.top);
    in_body || in_gap
}

// OLE sends DragLeave on the thin strip before DragEnter on the island.
// Keep the panel intact across that handoff, including a switch of zones.
#[derive(Default)]
pub struct EdgeExit {
    outside_since: Option<u64>,
    drag_left: Option<u64>,
}
#[derive(Debug, PartialEq)]
pub enum EdgeAction {
    Keep,
    CancelDrag,
    Hide,
}
impl EdgeExit {
    pub fn leave_drag(&mut self, now: u64) {
        self.drag_left.get_or_insert(now);
    }
    pub fn leaving_drag(&self) -> bool {
        self.drag_left.is_some()
    }
    pub fn poll(&mut self, now: u64, delay: u32, inside: bool, dragging: bool) -> EdgeAction {
        if dragging && self.drag_left.is_none() {
            self.outside_since = None;
            return EdgeAction::Keep;
        }
        if !inside {
            // When the file leaves both surfaces, hide directly after the
            // user's delay instead of briefly restoring the idle activity.
            let left = *self.outside_since.get_or_insert(now);
            return if now.saturating_sub(left) >= u64::from(delay) {
                EdgeAction::Hide
            } else {
                EdgeAction::Keep
            };
        }
        self.outside_since = None;
        // Escape or a rejected drop can leave the pointer over the island.
        if self.drag_left.is_some_and(|t| now.saturating_sub(t) >= 120) {
            self.drag_left = None;
            return EdgeAction::CancelDrag;
        }
        EdgeAction::Keep
    }
}

// Keep the live layout intact while the island retracts. Reversing partway
// continues from the same position, even with a tall tray or floating gap.
#[derive(Default)]
pub struct EdgeSlide {
    progress: f64,
    leaving: bool,
}
impl EdgeSlide {
    pub fn hide(&mut self) {
        self.leaving = true;
    }
    pub fn resume(&mut self) {
        self.leaving = false;
    }
    pub fn moving(&self) -> bool {
        self.leaving || self.progress > 0.
    }
    pub fn step(&mut self, dt: f64, reduced: bool) -> f32 {
        let direction = if self.leaving { 1. } else { -1. };
        let step = if reduced {
            1.
        } else {
            dt.clamp(0., 0.05) / 0.19
        };
        self.progress = (self.progress + direction * step).clamp(0., 1.);
        let t = self.progress as f32;
        t * t * (3. - 2. * t)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub offset: f32,
    pub open: bool,
    pub alpha: f32,
}

#[derive(Default, Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    Left,
    #[default]
    Center,
    Right,
}

impl Position {
    /// Keep a stable top-edge target even when a narrow idle face is selected.
    pub fn edge_rect(self, area: RECT, scale: f32) -> RECT {
        let width = (228. * scale).round() as i32;
        let inset = (10. * scale).round() as i32;
        let origin = area.left + self.origin(area.right - area.left, width, scale);
        RECT {
            left: origin + inset,
            top: 0,
            right: origin + width - inset,
            bottom: (2. * scale).ceil().max(1.) as i32,
        }
    }
    // Reserve the largest island footprint so expanding, dragging a file or
    // opening the tray won't suddenly move the pill out from under the cursor.
    pub fn floating_inset(self, area: RECT, scale: f32, other: Option<RECT>) -> i32 {
        let Some(other) = other else {
            return 0;
        };
        let width = (420. * scale).ceil() as i32;
        let x = area.left + self.origin(area.right - area.left, width, scale);
        if other.right <= x
            || other.left >= x + width
            || other.top >= area.bottom
            || other.bottom <= area.top
            || other.right <= other.left
        {
            return 0;
        }
        (other.bottom - area.top)
            .min((area.bottom - area.top - (128. * scale).ceil() as i32).max(0))
    }
    pub fn origin(self, screen: i32, width: i32, scale: f32) -> i32 {
        let margin = (13.0 * scale).round() as i32;
        match self {
            Self::Left => margin,
            Self::Center => (screen - width) / 2,
            Self::Right => screen - width - margin,
        }
        .max(0)
    }
}

#[derive(Default, Clone, Copy)]
pub struct Gesture {
    start: Option<f32>,
    delta: f32,
    dragging: bool,
    on_control: bool,
}
impl Gesture {
    pub fn begin(&mut self, screen_y: f32) {
        *self = Self {
            start: Some(screen_y),
            ..Self::default()
        };
    }
    // Controls give local feedback. Scaling the shell would shift their hit targets.
    pub fn begin_control(&mut self, screen_y: f32) {
        self.begin(screen_y);
        self.on_control = true;
    }
    pub fn active(self) -> bool {
        self.start.is_some()
    }
    pub fn update(&mut self, screen_y: f32) -> bool {
        let Some(start) = self.start else {
            return false;
        };
        let previous = self.delta;
        self.delta = screen_y - start;
        self.dragging |= !self.on_control && self.delta.abs() > 5.;
        self.dragging && previous != self.delta
    }
    pub fn release(&mut self, screen_y: f32, open: bool) -> Option<bool> {
        self.start?;
        self.update(screen_y);
        let state = if !self.dragging {
            !open
        } else if open {
            self.delta >= -18.
        } else {
            self.delta > 24.
        };
        *self = Self::default();
        Some(state)
    }
}

pub struct Motion {
    pub compact: (f64, f64),
    pub expanded: (f64, f64),
    pub corner: f64,
    pub custom: Option<(f64, f64)>,
    width: Spring,
    height: Spring,
    radius: Spring,
    press: Spring,
    drag: Spring,
    pub gesture: Gesture,
    pub hover: bool,
    returning: bool,
    resizing_tray: bool,
    pub open: bool,
    pub preset: SpringPreset,
    pub reduced: bool,
    pub animating: bool,
    elapsed: f64,
    settled: bool,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            compact: (208., 38.),
            expanded: (328., 60.),
            corner: 18.,
            custom: None,
            width: Spring::new(208.0),
            height: Spring::new(38.0),
            radius: Spring::new(18.0),
            press: Spring::new(1.0),
            drag: Spring::new(0.0),
            gesture: Gesture::default(),
            hover: false,
            returning: false,
            resizing_tray: false,
            open: false,
            preset: SpringPreset::Default,
            reduced: false,
            animating: false,
            elapsed: 1.0,
            settled: true,
        }
    }
}

impl Motion {
    /// Initialize a newly visible idle shell without springing from the default size.
    pub fn prepare_idle(&mut self, width: u16) {
        self.width = Spring::new(width.into());
        self.compact = (width.into(), 38.);
    }
    pub fn reveal(&mut self, for_drop: bool) {
        if !self.reduced {
            // Keep the topmost pixel inside the overlay for pointer and OLE
            // hit tests. Only the lower edge should spring into view.
            self.height = Spring::new(if for_drop { 56. } else { 38. });
            self.drag = Spring::new(0.);
            self.wake();
        }
    }
    pub fn concealing_return(&self) -> bool {
        self.returning && !self.gesture.active()
    }
    pub fn wake(&mut self) {
        self.settled = false;
        self.animating = true;
    }
    pub fn resize_tray(&mut self) {
        self.resizing_tray = true;
    }
    pub fn set_open(&mut self, open: bool) {
        if open != self.open {
            self.open = open;
            self.resizing_tray = false;
            self.returning = !open;
            self.wake();
            self.elapsed = 0.0;
        }
    }

    pub fn reset(&mut self) {
        *self = Self {
            preset: self.preset,
            reduced: self.reduced,
            corner: self.corner,
            custom: self.custom,
            ..Self::default()
        };
    }

    pub fn step(&mut self, dt: f64) -> Shape {
        let (mut w, mut h, r) = if self.open {
            (self.expanded.0, self.expanded.1, 25.)
        } else {
            (self.compact.0, self.compact.1, self.corner)
        };
        let dragging = self.gesture.dragging;
        let pressed = self.gesture.active() && !dragging && !self.gesture.on_control;
        if self.hover && (!self.gesture.active() || self.gesture.on_control) && !self.reduced {
            w += 10.;
            h += 2.;
        }
        if self.reduced {
            self.press = Spring::new(1.);
            self.drag = Spring::new(0.);
            self.width = Spring::new(w);
            self.height = Spring::new(h);
            self.radius = Spring::new(r);
            self.settled = true;
        } else if !self.settled {
            let (k, c) = self.custom.unwrap_or_else(|| self.preset.coefficients());
            let crit = 2.0 * k.sqrt() * 0.94;
            let ca = if self.open { c } else { c.max(crit) };
            let a = self.width.step(w, k * 1.18, ca * 1.04, dt);
            // Stop cleanly when adding or removing the tray below active controls.
            let damping = if self.resizing_tray { ca.max(crit) } else { ca };
            let b = self.height.step(h, k * 0.9, damping * 0.96, dt);
            let d = self.radius.step(r, k, crit, dt);
            let e = self
                .press
                .step(if pressed { 0.965 } else { 1. }, 760., 38., dt);
            let f = if dragging {
                self.drag.step(
                    (self.gesture.delta as f64 * 0.32).clamp(-14., 28.),
                    950.,
                    52.,
                    dt,
                )
            } else {
                self.drag.step(0., 420., 24., dt)
            };
            self.settled = a && b && d && e && f;
        }
        if self.settled {
            self.resizing_tray = false;
        }
        self.elapsed += dt;
        // Only hide the status during the large part of the movement. The
        // last subpixel adjustments can continue long after the shell fits.
        if dragging && !self.open {
            self.returning = true;
        }
        let compact = (self.height.position() - h).abs() <= 12.
            && (self.width.position() - w).abs() <= 16.
            && self.drag.position().abs() <= 3.;
        if !dragging && (self.settled || compact) {
            self.returning = false;
        }
        let concealed = !self.open && (self.returning || dragging);
        let alpha = if concealed {
            0.0
        } else if self.reduced || self.open {
            (self.elapsed / 0.18).clamp(0., 1.) as f32
        } else {
            1.0
        };
        self.animating = !self.settled || (!concealed && alpha < 1.0);
        let scale = self.press.position() as f32;
        Shape {
            width: self.width.position() as f32 * scale,
            height: self.height.position() as f32 * scale,
            radius: self.radius.position() as f32 * scale,
            offset: self.drag.position() as f32,
            open: self.open,
            alpha,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_uses_real_levels_and_wakes_on_a_clock_boundary() {
        let mut now = SYSTEMTIME {
            wMinute: 3,
            wSecond: 41,
            wMilliseconds: 235,
            ..Default::default()
        };
        let mut power = SYSTEM_POWER_STATUS {
            BatteryFlag: 9,
            BatteryLifePercent: 90,
            ..Default::default()
        };
        let mut o = crate::prefs::Options::default();
        let (s, delay) = Status::read(now, Some(power), &o);
        assert_eq!(s.time, "12:03 AM");
        assert_eq!(delay, 18_765);
        assert_eq!(s.battery, Some((90, true)));
        now.wHour = 12;
        assert_eq!(Status::read(now, None, &o).0.time, "12:03 PM");
        for (flag, pct) in [(128, 0), (255, 100), (1, 255)] {
            power.BatteryFlag = flag;
            power.BatteryLifePercent = pct;
            assert_eq!(Status::read(now, Some(power), &o).0.battery, None);
        }
        o.military = true;
        o.seconds = true;
        now.wHour = 23;
        let (s, delay) = Status::read(now, None, &o);
        assert_eq!(s.time, "23:03:41");
        assert_eq!(delay, 765);
    }
    #[test]
    fn idle_content_returns_when_the_compact_shell_fits() {
        for preset in [
            SpringPreset::Default,
            SpringPreset::Jelly,
            SpringPreset::Smooth,
        ] {
            let mut m = Motion {
                preset,
                ..Motion::default()
            };
            let idle = m.step(0.);
            m.set_open(true);
            for _ in 0..7 {
                assert!(m.step(1. / 60.).open);
            }
            m.set_open(false);
            let mut restored = false;
            for _ in 0..200 {
                let shape = m.step(1. / 60.);
                if shape.alpha > 0. {
                    assert!((shape.height - idle.height).abs() <= 12.);
                    assert!((shape.width - idle.width).abs() <= 16.);
                    restored |= m.animating;
                }
                if !m.animating {
                    assert_eq!(shape, idle);
                    break;
                }
            }
            assert!(restored && !m.animating);
        }
    }
    #[test]
    fn reduced_motion_snaps_and_fades() {
        let mut m = Motion {
            reduced: true,
            ..Motion::default()
        };
        m.set_open(true);
        let s = m.step(0.);
        assert_eq!((s.width, s.height, s.radius, s.alpha), (328., 60., 25., 0.));
        assert_eq!(m.step(0.09).alpha, 0.5);
        assert_eq!(m.step(0.09).alpha, 1.0);
        assert!(!m.animating);
    }
    #[test]
    fn clicks_thresholds_and_drag_reversals() {
        for (open, dist, expect) in [
            (false, 5., true),
            (false, 6., false),
            (false, 24., false),
            (false, 25., true),
            (true, -18., true),
            (true, -19., false),
            (true, 20., true),
        ] {
            let mut g = Gesture::default();
            g.begin(22.);
            assert_eq!(g.release(22. + dist, open), Some(expect));
            assert_eq!(g.release(44., open), None);
        }
        let mut g = Gesture::default();
        g.begin(8.);
        assert!(g.update(46.));
        assert_eq!(g.release(8., false), Some(false));
    }
    #[test]
    fn pull_hides_status_stops_at_rest_and_springs_back() {
        let mut m = Motion::default();
        let idle = m.step(0.);
        m.gesture.begin(10.);
        m.gesture.update(150.);
        m.wake();
        for _ in 0..120 {
            assert_eq!(m.step(1. / 60.).alpha, 0.);
        }
        assert_eq!(m.step(0.).offset, 28.);
        assert!(!m.animating);
        m.gesture = Gesture::default();
        m.wake();
        for _ in 0..120 {
            m.step(1. / 60.);
        }
        assert_eq!(idle, m.step(0.));
        assert!(!m.animating);
    }
    #[test]
    fn floating_clears_only_the_other_visible_overlay_in_this_position() {
        use windows::Win32::Foundation::RECT;
        let area = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let other = RECT {
            left: 815,
            top: 0,
            right: 1105,
            bottom: 54,
        };
        assert_eq!(Position::Center.floating_inset(area, 1.25, Some(other)), 54);
        assert_eq!(Position::Center.floating_inset(area, 1.25, None), 0);
        assert_eq!(Position::Left.floating_inset(area, 1.25, Some(other)), 0);
        assert_eq!(Position::Right.floating_inset(area, 1.25, Some(other)), 0);
        assert_eq!(
            Position::Center.floating_inset(
                area,
                1.,
                Some(RECT {
                    bottom: 210,
                    ..other
                })
            ),
            210
        );
    }
    #[test]
    fn edge_exit_slides_out_and_reverses_without_a_jump() {
        let mut slide = EdgeSlide::default();
        assert!(!slide.moving());
        slide.hide();
        assert!(slide.moving());
        let mut last = 0.;
        for _ in 0..6 {
            let t = slide.step(1. / 60., false);
            assert!(t > last && t < 1.);
            last = t;
        }
        slide.resume();
        assert_eq!(slide.step(0., false), last);
        assert!(slide.step(1. / 60., false) < last);
        for _ in 0..7 {
            slide.step(1. / 60., false);
        }
        assert!(!slide.moving());
        slide.hide();
        for _ in 0..11 {
            assert!(slide.step(1. / 60., false) < 1.);
        }
        assert_eq!(slide.step(1. / 60., false), 1.);
        slide.resume();
        assert_eq!(slide.step(0., true), 0.);
        slide.hide();
        assert_eq!(slide.step(0., true), 1.);
    }
    #[test]
    fn hovering_at_the_first_pixel_never_loses_the_bezel() {
        let mut motion = Motion {
            custom: Some((290., 25.)),
            expanded: (300., 60.),
            ..Default::default()
        };
        motion.reveal(false);
        motion.hover = true;
        motion.set_open(true);
        for _ in 0..120 {
            let frame = motion.step(1. / 60.);
            assert_eq!(frame.offset, 0.);
            assert!(frame.open);
        }
        assert_eq!(motion.step(0.).width, 310.);
        assert!(!motion.animating);
    }
    #[test]
    fn edge_handoff_keeps_drag_until_real_exit_or_cancel() {
        let mut exit = EdgeExit::default();
        for now in [0, 95, 200, 298] {
            exit.leave_drag(now);
            assert_eq!(exit.poll(now + 60, 400, true, true), EdgeAction::Keep);
            // A new DragEnter resets the pending leave even in the same zone.
            exit = EdgeExit::default();
            assert_eq!(exit.poll(now + 80, 400, false, true), EdgeAction::Keep);
        }
        exit.leave_drag(500);
        assert_eq!(exit.poll(500, 400, false, true), EdgeAction::Keep);
        assert_eq!(exit.poll(899, 400, false, true), EdgeAction::Keep);
        assert_eq!(exit.poll(900, 400, false, true), EdgeAction::Hide);

        let mut exit = EdgeExit::default();
        exit.leave_drag(1000);
        assert_eq!(exit.poll(1119, 0, true, true), EdgeAction::Keep);
        assert_eq!(exit.poll(1120, 0, true, true), EdgeAction::CancelDrag);
        assert_eq!(exit.poll(1180, 0, true, false), EdgeAction::Keep);
        assert_eq!(exit.poll(1240, 0, false, false), EdgeAction::Hide);
    }
    #[test]
    fn drop_reveal_stays_on_the_bezel_at_every_frame() {
        for reduced in [false, true] {
            let height = f64::from(crate::view::TRAY_HEIGHT);
            for target in [(390., height), (330., height)] {
                let mut motion = Motion {
                    custom: Some((290., 25.)),
                    reduced,
                    compact: target,
                    ..Default::default()
                };
                motion.reveal(true);
                let mut last = motion.step(0.);
                for _ in 0..100 {
                    let frame = motion.step(1. / 60.);
                    assert_eq!(frame.offset, 0.);
                    assert!(frame.width >= last.width - 0.1);
                    assert!(frame.height >= last.height - 0.1);
                    last = frame;
                }
                assert_eq!((last.width as f64, last.height as f64), target);
            }
        }
    }
    #[test]
    fn crossing_the_floating_gap_does_not_hide_the_pill() {
        let strip = RECT {
            left: 830,
            top: 0,
            right: 1090,
            bottom: 3,
        };
        let island = RECT {
            left: 815,
            top: 67,
            right: 1105,
            bottom: 121,
        };
        for y in 0..121 {
            assert!(inside_edge(POINT { x: 960, y }, strip, island));
        }
        for (x, y) in [(829, 0), (1090, 4), (960, 121), (0, 0), (960, -1)] {
            assert!(!inside_edge(POINT { x, y }, strip, island));
        }
    }
    #[test]
    fn hot_edge_is_only_the_compact_body_at_the_selected_position() {
        use windows::Win32::Foundation::RECT;
        let area = RECT {
            left: 0,
            top: 40,
            right: 1920,
            bottom: 1080,
        };
        for scale in [1., 1.25, 1.5, 2.] {
            let [left, center, right] = [Position::Left, Position::Center, Position::Right]
                .map(|p| p.edge_rect(area, scale));
            assert!((center.left + center.right - 1920).abs() <= 1);
            assert_eq!(left.left, 1920 - right.right);
            assert!(left.right < center.left && center.right < right.left);
            assert_eq!(center.top, 0);
            assert!((2..=4).contains(&center.bottom));
            assert!(((center.right - center.left) as f32 / scale - 208.).abs() <= 1.);
        }
    }
    #[test]
    fn screen_edge_insets_are_symmetric() {
        for scale in [1.0, 1.25, 1.5] {
            let w = (228.0_f32 * scale).round() as i32;
            assert!((Position::Center.origin(1920, w, scale) * 2 + w - 1920).abs() <= 1);
            assert_eq!(
                Position::Left.origin(1920, w, scale) + Position::Right.origin(1920, w, scale) + w,
                1920
            );
        }
    }
}
