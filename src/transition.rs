//! Content can change while every shell spring is at rest. Keep one visible
//! layer and one current destination, with no queue or captured screenshots.
use crate::{
    idle::{Motion, Shape},
    view::{Indicator, View},
};
use winisland::Spring;

// Leave headroom for concurrent activities, folders and spring motion.
pub const MAX_HEIGHT: f32 = 768.;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Panel {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub alpha: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub shell: Shape,
    pub left: f32,
    pub width: f32,
    pub height: f32,
    pub bubble: Panel,
    pub card: Panel,
    pub folders: Panel,
    pub dy: f32,
    pub bridge: bool,
}

impl Layout {
    pub fn card_reveal(self) -> f32 {
        ((self.card.y + self.card.h - self.shell.height - 23.) / 30.).clamp(0., 1.)
    }
    pub fn bubble_reveal(self) -> f32 {
        ((self.bubble.w - 19.) / 15.).clamp(0., 1.)
    }
}

#[derive(Clone, Copy)]
struct Ink {
    alpha: f32,
    dy: f32,
}
impl Ink {
    const REST: Self = Self { alpha: 1., dy: 0. };
    const ENTER: Self = Self { alpha: 0., dy: 5. };
    fn toward(self, to: Self, t: f32) -> Self {
        Self {
            alpha: self.alpha + (to.alpha - self.alpha) * t,
            dy: self.dy + (to.dy - self.dy) * t,
        }
    }
}
const EXIT: f32 = 0.076;
const ENTER: f32 = 0.180;

struct Swap {
    outgoing: Option<View>,
    from: Ink,
    ink: Ink,
    elapsed: f32,
    shared_card: bool,
    shared_bubble: bool,
}
impl Default for Swap {
    fn default() -> Self {
        Self {
            outgoing: None,
            from: Ink::REST,
            ink: Ink::REST,
            elapsed: ENTER,
            shared_card: false,
            shared_bubble: false,
        }
    }
}
impl Swap {
    fn start(&mut self, from: Ink, outgoing: Option<View>) {
        *self = Self {
            from,
            ink: from,
            outgoing,
            elapsed: 0.,
            ..Self::default()
        };
    }

    fn change(&mut self, mut previous: View, next: &View, reduced: bool) {
        let old = self.outgoing.as_ref().unwrap_or(&previous);
        let shared_card = old.card.is_some() && next.card.is_some();
        let shared_bubble = old.bubble.is_some() && old.bubble == next.bubble;
        if reduced {
            self.start(Ink { alpha: 0., dy: 0. }, None);
        } else if self.outgoing.is_some() {
            // A reversal brings the visible layer back from its current pose.
            // A third activity simply replaces the unseen destination.
            if old.same_activity(next) {
                self.start(self.ink, None);
            }
        } else if previous.lines.is_empty() || self.ink.alpha <= 0.01 {
            // The idle status must never be retained as an outgoing layer.
            self.start(Ink::ENTER, None);
        } else {
            previous.clear_private_content();
            self.start(self.ink, Some(previous));
        }
        self.shared_card = shared_card;
        self.shared_bubble = shared_bubble;
    }
    fn step(&mut self, dt: f32, reduced: bool, wait_for_idle: bool) -> bool {
        if self.elapsed >= ENTER {
            return false;
        }
        self.elapsed += dt;
        if self.outgoing.is_some() {
            let duration = EXIT * self.from.alpha.sqrt();
            if !reduced && self.elapsed < duration {
                let p = self.elapsed / duration;
                self.ink = self
                    .from
                    .toward(Ink { alpha: 0., dy: -4. }, p * p * (3. - 2. * p));
                return true;
            }
            let remainder = (self.elapsed - duration).max(0.);
            self.outgoing = None;
            self.from = Ink::ENTER;
            self.elapsed = remainder;
        }
        if wait_for_idle {
            self.elapsed = 0.;
            self.ink = Ink::ENTER;
            return true;
        }
        let p = (self.elapsed / ENTER).min(1.);
        self.ink = self.from.toward(Ink::REST, 1. - (1. - p).powi(3));
        if reduced {
            self.ink.dy = 0.;
        }
        p < 1.
    }
}

pub struct Scene {
    pub view: View,
    open: bool,
    swap: Swap,
    pub animating: bool,
    reduced: bool,
    equalizer_time: f64,
    bar_alpha: f32,
    interrupted_close: bool,
    level: Spring,
    warmth: Spring,
    side: Spring,
    gap: Spring,
    lower: Spring,
    lower_y: Spring,
    card_w: Spring,
    card_h: Spring,
    folders: Spring,
}
impl Default for Scene {
    fn default() -> Self {
        Self {
            view: View {
                accent: crate::accent::Accent::default().foreground(),
                top_radius: crate::prefs::DEFAULT_TOP_RADIUS,
                ..View::default()
            },
            open: false,
            swap: Swap::default(),
            animating: false,
            reduced: false,
            equalizer_time: 0.,
            bar_alpha: 0.,
            interrupted_close: false,
            level: Spring::new(0.),
            warmth: Spring::new(0.),
            side: Spring::new(0.),
            gap: Spring::new(-22.),
            lower: Spring::new(0.),
            lower_y: Spring::new(0.),
            card_w: Spring::new(288.),
            card_h: Spring::new(62.),
            folders: Spring::new(0.),
        }
    }
}
impl Scene {
    pub fn update(&mut self, next: View, m: &Motion, visible: bool) {
        let had_meter = self.displayed().level.is_some();
        let prev = std::mem::replace(&mut self.view, next);
        if !had_meter && let Some((kind, n)) = self.view.level {
            self.level = Spring::new(n as f64);
            self.warmth = Spring::new(if kind == Indicator::Brightness {
                1.
            } else {
                0.
            });
        }
        if prev.folders.is_some() != self.view.folders.is_some() {
            self.animating = true;
        }
        let open_changed = self.open != m.open;
        self.open = m.open;
        if !visible {
            self.swap = Swap::default();
            self.step_channels(0., m, true);
            self.bar_alpha = if self.view.level.is_some() { 1. } else { 0. };
            self.interrupted_close = false;
            self.animating = false;
            return;
        }
        if self.view.drop_target && !prev.drop_target {
            // The previous activity may have been updated while hidden.
            // Never flash that row or its side bubble on a drag reveal.
            self.swap = Swap::default();
            self.step_channels(0., m, true);
            self.interrupted_close = m.concealing_return();
            self.animating = false;
        } else if open_changed {
            // Expansion owns its own timing and idle concealment.
            // A compact activity already has its own row. Render it throughout
            // the collapse instead of hiding it until the springs reach rest.
            self.interrupted_close = !m.open && !self.view.lines.is_empty();
            self.swap = Swap::default();
            if self.interrupted_close && self.view.transient {
                self.swap.start(Ink::ENTER, None);
            }
            self.animating = true;
        } else if !prev.same_activity(&self.view) {
            if !m.open && !self.view.lines.is_empty() && m.concealing_return() {
                self.interrupted_close = true;
            }
            self.swap.change(prev, &self.view, m.reduced);
            self.animating = true;
        } else if prev.level != self.view.level {
            self.animating = true;
        }
    }
    pub fn equalizer_active(&self, m: &Motion) -> bool {
        !m.reduced && self.view.equalizer == Some(true)
    }
    pub fn equalizer_bars(&self) -> [f32; 3] {
        if self.displayed().equalizer != Some(true) {
            return [1.5; 3];
        }
        if self.reduced {
            return [5., 9., 6.];
        }
        // Different rhythms share a three-second loop. These are half-heights in DIPs.
        let t = self.equalizer_time as f32 * (std::f32::consts::TAU / 3.);
        [
            5.3 + 2.4 * (5. * t).sin() + 0.9 * (3. * t).sin(),
            6.1 + 2.6 * (7. * t).cos() - 0.8 * (2. * t).sin(),
            5.3 - 2.5 * (6. * t).sin() + 0.8 * (5. * t).cos(),
        ]
    }
    pub fn step(&mut self, dt: f64, m: &Motion) {
        if self.equalizer_active(m) {
            self.equalizer_time = (self.equalizer_time + dt.clamp(0., 0.1)) % 3.;
        }
        if !m.concealing_return() {
            self.interrupted_close = false;
        }
        if !self.animating && self.reduced == m.reduced {
            return;
        }
        self.reduced = m.reduced;
        let dt = dt.clamp(0., 0.032);
        let moving = self.step_channels(dt, m, m.reduced);
        let waiting = !m.open
            && self.view.lines.is_empty()
            && (self.side.position() > 0.12 || self.lower.position() > 0.12);
        self.animating = self.swap.step(dt as f32, m.reduced, waiting) || moving;
        if self.displayed().level.is_none() {
            self.bar_alpha = 0.;
        } else if m.reduced {
            self.bar_alpha = self.alpha();
        } else if self.view.level.is_some() {
            self.bar_alpha = (self.bar_alpha + dt as f32 / 0.115).min(1.);
            self.animating |= self.bar_alpha < 1.;
        } else {
            self.bar_alpha = self.bar_alpha.min(self.alpha());
        }
    }
    pub fn content_opacity(&self, s: Shape) -> f32 {
        if self.interrupted_close && !s.open && !self.view.lines.is_empty() {
            1.
        } else {
            s.alpha
        }
    }
    fn step_channels(&mut self, dt: f64, m: &Motion, snap: bool) -> bool {
        let (k, c) = m.custom.unwrap_or_else(|| m.preset.coefficients());
        let mut moving = false;
        let mut advance = |s: &mut Spring, goal: f64, stiffness: f64, damping: f64| {
            if snap {
                *s = Spring::new(goal);
            } else {
                moving |= !s.step(goal, stiffness, damping, dt);
            }
        };
        advance(
            &mut self.folders,
            if self.view.folders.is_some() { 1. } else { 0. },
            620.,
            46.,
        );
        // Limit rebound so a detached panel never rejoins a second time.
        let close = c.max(1.88 * k.sqrt());
        let damping = c.max(1.5 * k.sqrt());
        let side = self.view.bubble.is_some();
        let gap = if side { 8. } else { -22. };
        let drag = if side { damping } else { close };
        advance(
            &mut self.side,
            if side { 1. } else { 0. },
            k * 0.85,
            drag * 0.92,
        );
        advance(&mut self.gap, gap, k * 0.78, drag * 0.88);
        let card = self.view.card.as_ref();
        let target = if card.is_some() { 1. } else { 0. };
        let drag = if card.is_some() { damping } else { close };
        advance(&mut self.lower, target, k * 0.88, drag * 0.90);
        advance(&mut self.lower_y, target, k * 0.82, drag * 0.92);
        if let Some((w, h, _)) = card {
            advance(&mut self.card_w, *w as f64, k * 1.05, drag);
            advance(&mut self.card_h, *h as f64, k * 0.84, drag);
        } else if self.lower.position() == 0. {
            self.card_w = Spring::new(288.);
            self.card_h = Spring::new(62.);
        }
        if let Some((kind, n)) = self.view.level {
            let warmth = if kind == Indicator::Brightness {
                1.
            } else {
                0.
            };
            // Keep the outgoing number credible while it fades, then catch up
            // promptly. Auto-repeat stays on the faster response throughout.
            let (k, c) = if self.exiting() {
                (440., 40.)
            } else {
                (2300., 92.)
            };
            advance(&mut self.level, n as f64, k, c);
            advance(&mut self.warmth, warmth, 650., 49.);
        }
        moving
    }
    pub fn displayed(&self) -> &View {
        self.swap.outgoing.as_ref().unwrap_or(&self.view)
    }
    pub fn exiting(&self) -> bool {
        self.swap.outgoing.is_some()
    }
    pub fn alpha(&self) -> f32 {
        self.swap.ink.alpha
    }
    pub fn shared_card(&self) -> bool {
        self.swap.shared_card
    }
    pub fn shared_bubble(&self) -> bool {
        self.swap.shared_bubble
    }
    pub fn bar_alpha(&self) -> f32 {
        self.bar_alpha
    }
    pub fn level(&self) -> f32 {
        (self.level.position() as f32 / 100.).clamp(0., 1.)
    }
    pub fn warmth(&self) -> f32 {
        (self.warmth.position() as f32).clamp(0., 1.)
    }
    pub fn layout(&self, mut s: Shape) -> Layout {
        let p = (self.side.position() as f32).clamp(0., 1.10);
        let radius = (18. * p).min(s.height * 0.5);
        let opacity = |v: f32| ((v - 0.12) * 1.5).clamp(0., 1.);
        let center = self.gap.position() as f32 + 18.;
        let extra = (center + radius).max(0.);
        let t = (self.lower.position() as f32).clamp(0., 1.);
        let travel = (self.lower_y.position() as f32).clamp(0., 1.08);
        // Bound the whole footprint to the dynamic DIB, including the
        // shoulders and any in-flight card below a collapsing large shell.
        let margin = if self.view.floating {
            10.
        } else {
            f32::from(self.view.top_radius).max(10.)
        };
        s.width = s.width.min(420. - 2. * margin - extra);
        s.height = s
            .height
            .min((MAX_HEIGHT - 4. * travel - 80. * t) / (1. + travel - t));
        let (w, h) = (s.width, s.height);
        let cw = w + (self.card_w.position() as f32 - w) * t;
        let ch = h + (self.card_h.position() as f32 - h) * t;
        let width = (w + extra).max(cw) + 2. * margin;
        let left = (width - w - extra) * 0.5;
        let card = Panel {
            x: (width - cw) * 0.5,
            y: (h + 4.) * travel,
            w: cw,
            h: ch,
            alpha: opacity(t),
        };
        let bubble = Panel {
            x: left + w + center - radius,
            y: h * 0.5 - radius,
            w: 2. * radius,
            h: 2. * radius,
            alpha: opacity(p),
        };
        let reveal = (self.folders.position() as f32).clamp(0., 1.);
        let folders = Panel {
            x: left,
            y: h + crate::view::FOLDER_SPACE * reveal - crate::view::FOLDER_HEIGHT,
            w,
            h: crate::view::FOLDER_HEIGHT,
            alpha: opacity(reveal),
        };
        let height = h
            .max(card.y + ch)
            .max(bubble.y + bubble.h)
            .max(folders.y + folders.h)
            .min(MAX_HEIGHT);
        Layout {
            shell: s,
            left,
            width,
            height,
            bubble,
            card,
            folders,
            dy: self.swap.ink.dy,
            bridge: self.animating
                && !self.reduced
                && ((bubble.alpha > 0. && bubble.x - left - w < 6.)
                    || (card.alpha > 0. && card.y - h < 3.)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio::Snapshot,
        prefs::Options,
        view::{Alert, Content},
    };
    use Alert::*;
    use winisland::SpringPreset;

    fn view(a: Option<&Alert>) -> View {
        View::build(Content {
            audio: &Snapshot::default(),
            timer: "",
            paused: false,
            tray: &[],
            send_queue: &[],
            share: None,
            alert: a,
            drag: crate::transfer::DropZone::None,
            open: false,
            focus: None,
            options: &Options::default(),
        })
    }
    fn settle(scene: &mut Scene, m: &Motion) {
        for _ in 0..240 {
            scene.step(1. / 60., m);
            if !scene.animating {
                return;
            }
        }
        panic!("still animating");
    }
    #[test]
    fn quick_folders_slide_independently_and_snap_with_reduced_motion() {
        let mut scene = Scene::default();
        let mut motion = Motion::default();
        motion.set_open(true);
        let plain = view(None);
        motion.expanded = plain.size(true, &Options::default());
        let mut shape = motion.step(0.);
        for _ in 0..180 {
            shape = motion.step(1. / 60.);
        }
        scene.update(plain.clone(), &motion, false);
        let mut pinned = plain.clone();
        pinned.folders = Some(crate::view::FolderStrip::new(&Options::default(), 0));
        for reduced in [false, true] {
            motion.reduced = reduced;
            scene.update(pinned.clone(), &motion, true);
            scene.step(1. / 60., &motion);
            let first = scene.layout(shape);
            assert_eq!(
                first.height == shape.height + crate::view::FOLDER_SPACE,
                reduced
            );
            assert!(!scene.exiting());
            settle(&mut scene, &motion);
            let layout = scene.layout(shape);
            assert_eq!(layout.shell.height, shape.height);
            assert_eq!(layout.folders.alpha, 1.);
            assert_eq!(layout.height, shape.height + crate::view::FOLDER_SPACE);
            scene.update(plain.clone(), &motion, true);
            settle(&mut scene, &motion);
            assert_eq!(scene.layout(shape).height, shape.height);
        }
    }
    #[test]
    fn equalizer_moves_independently_without_keeping_transitions_running() {
        let mut scene = Scene::default();
        let mut m = Motion::default();
        assert!(!scene.equalizer_active(&m));
        scene.view.equalizer = Some(true);
        assert!(scene.equalizer_active(&m));
        let start = scene.equalizer_bars();
        let mut low = start;
        let mut high = start;
        for _ in 0..90 {
            scene.step(1. / 30., &m);
            assert!(!scene.animating);
            for (i, h) in scene.equalizer_bars().into_iter().enumerate() {
                assert!((1.5..=9.6).contains(&h));
                low[i] = low[i].min(h);
                high[i] = high[i].max(h);
            }
        }
        for (i, h) in scene.equalizer_bars().into_iter().enumerate() {
            assert!(high[i] - low[i] > 4.);
            assert!((h - start[i]).abs() < 0.001);
        }
        scene.step(0.05, &m);
        let h = scene.equalizer_bars();
        assert!(h[0] > start[0] && h[2] < start[2]);
        let time = scene.equalizer_time;
        m.reduced = true;
        scene.step(0.05, &m);
        assert!(!scene.equalizer_active(&m));
        assert_eq!(scene.equalizer_bars(), [5., 9., 6.]);
        m.reduced = false;
        scene.view.equalizer = Some(false);
        scene.step(0.05, &m);
        assert!(!scene.equalizer_active(&m));
        assert_eq!(scene.equalizer_bars(), [1.5; 3]);
        assert_eq!(scene.equalizer_time, time);
    }
    #[test]
    fn same_level_switch_preserves_meter_and_moves_icon() {
        let m = Motion::default();
        let mut scene = Scene::default();
        scene.update(view(Some(&Volume(50, false))), &m, false);
        scene.update(view(Some(&Brightness(50))), &m, true);
        assert!(scene.animating);
        scene.step(0.032, &m);
        assert!(scene.exiting());
        assert!(scene.alpha() < 1. && scene.alpha() > 0.);
        assert_eq!(scene.level(), 0.5);
        assert_eq!(scene.bar_alpha(), 1.);
        assert!(scene.warmth() > 0. && scene.warmth() < 1.);
        for _ in 0..4 {
            scene.step(0.016, &m);
            assert_eq!(scene.bar_alpha(), 1.);
        }
        assert!(!scene.exiting());
        assert!(scene.alpha() > 0. && scene.alpha() < 1.);
        settle(&mut scene, &m);
        assert_eq!(scene.warmth(), 1.);
        assert_eq!(scene.alpha(), 1.);
    }
    #[test]
    fn repeating_keys_and_reversal_keep_pose_and_velocity() {
        let m = Motion::default();
        let mut scene = Scene::default();
        scene.update(view(Some(&Volume(15, false))), &m, false);
        for n in 16..=51 {
            scene.update(view(Some(&Volume(n, false))), &m, true);
            scene.step(0.016, &m);
            assert_eq!(scene.alpha(), 1.);
            assert!(!scene.exiting());
            assert!(scene.level() < n as f32 / 100.);
        }
        scene.update(view(Some(&Brightness(90))), &m, true);
        scene.step(0.024, &m);
        let pose = (scene.level, scene.alpha(), scene.swap.ink.dy, scene.gap);
        scene.update(view(Some(&Volume(48, false))), &m, true);
        assert_eq!(
            pose,
            (scene.level, scene.alpha(), scene.swap.ink.dy, scene.gap)
        );
        assert!(!scene.exiting());
        for i in 0..31 {
            let alert = if i % 2 == 0 {
                Brightness(i)
            } else {
                Volume(i, false)
            };
            scene.update(view(Some(&alert)), &m, true);
            scene.step(0.019, &m);
        }
        settle(&mut scene, &m);
        assert_eq!(scene.displayed().level, Some((Indicator::Brightness, 30)));
        assert_eq!(scene.level(), 0.30);
    }
    #[test]
    fn third_target_supersedes_unseen_activity() {
        let m = Motion::default();
        let mut scene = Scene::default();
        scene.update(view(Some(&Caps(false))), &m, false);
        scene.update(view(Some(&Volume(80, false))), &m, true);
        scene.step(0.032, &m);
        let a = scene.alpha();
        scene.update(view(Some(&Brightness(40))), &m, true);
        assert_eq!(scene.alpha(), a);
        for _ in 0..20 {
            scene.step(0.016, &m);
            assert!(!matches!(
                scene.displayed().level,
                Some((Indicator::Volume, _))
            ));
        }
        settle(&mut scene, &m);
        assert_eq!(scene.level(), 0.4);
    }
    #[test]
    fn secondary_shapes_reverse_and_come_to_exact_rest() {
        for preset in [
            SpringPreset::Smooth,
            SpringPreset::Default,
            SpringPreset::Jelly,
        ] {
            let mut m = Motion::default();
            m.preset = preset;
            let s = m.step(0.);
            let mut scene = Scene::default();
            for a in [Volume(65, false), Done, Headphones(true), Brightness(40)] {
                let old = scene.layout(s);
                scene.update(view(Some(&a)), &m, true);
                scene.step(0., &m);
                let new = scene.layout(s);
                assert_eq!((old.width, old.height), (new.width, new.height));
                for _ in 0..5 {
                    scene.step(0.016, &m);
                }
                let pose = (scene.side, scene.gap, scene.lower, scene.lower_y);
                scene.update(view(None), &m, true);
                assert_eq!(pose, (scene.side, scene.gap, scene.lower, scene.lower_y));
                scene.step(0.016, &m);
                scene.update(view(Some(&a)), &m, true);
                settle(&mut scene, &m);
                let l = scene.layout(s);
                assert!(!l.bridge);
                if a.is_level() {
                    assert_eq!(l.bubble.x - l.left - s.width, 8.);
                } else {
                    assert_eq!(l.card.y - s.height, 4.);
                }
                scene.update(view(None), &m, true);
                settle(&mut scene, &m);
                let l = scene.layout(s);
                assert_eq!((l.width, l.height), (228., 38.));
                assert!(!l.bridge);
            }
        }
    }
    #[test]
    fn reduced_motion_snaps_geometry_and_only_fades_content() {
        let mut m = Motion::default();
        m.reduced = true;
        let s = m.step(0.);
        let mut scene = Scene::default();
        for a in [Volume(55, true), Brightness(80), Charger(false)] {
            scene.update(view(Some(&a)), &m, true);
            scene.step(0., &m);
            let l = scene.layout(s);
            assert_eq!(l.dy, 0.);
            assert!(!l.bridge);
            assert_eq!(scene.alpha(), 0.);
            for _ in 0..5 {
                scene.step(0.03, &m);
                assert_eq!(scene.layout(s), l);
            }
            assert!(scene.alpha() < 1.);
            scene.step(0.032, &m);
            assert!(!scene.animating);
        }
    }
    #[test]
    fn hiding_releases_previews_and_stops_motion() {
        let m = Motion::default();
        let mut scene = Scene::default();
        let data: std::sync::Arc<[u8]> = vec![0; 64].into();
        let mut v = view(Some(&Copied));
        v.preview = Some(data.clone());
        scene.update(v, &m, false);
        scene.update(view(Some(&Done)), &m, true);
        assert_eq!(std::sync::Arc::strong_count(&data), 1);
        assert!(scene.exiting());
        scene.update(view(None), &m, false);
        assert!(!scene.animating && !scene.exiting());
    }
    #[test]
    fn countdown_and_playback_ticks_leave_controls_alone() {
        let mut audio = Snapshot {
            track: Some(crate::audio::Track {
                title: "A song".into(),
                length: 123,
                ..Default::default()
            }),
            ..Default::default()
        };
        let render = |audio: &Snapshot, timer: &str, open| {
            View::build(Content {
                audio,
                timer,
                paused: false,
                tray: &[],
                send_queue: &[],
                share: None,
                alert: None,
                drag: crate::transfer::DropZone::None,
                open,
                focus: None,
                options: &Options::default(),
            })
        };
        for open in [true, false] {
            let v = render(&audio, "05:00", open);
            audio.track.as_mut().unwrap().position += 1;
            assert!(v.same_activity(&render(&audio, "04:59", open)));
            assert!(!v.same_activity(&render(&audio, "", open)));
            audio.track.as_mut().unwrap().title.push('!');
            assert!(!v.same_activity(&render(&audio, "04:59", open)));
        }
    }

    #[test]
    fn level_change_timing_tracks_icon_and_return() {
        let m = Motion::default();
        let mut scene = Scene::default();
        scene.update(view(Some(&Volume(90, false))), &m, false);
        scene.update(view(Some(&Brightness(10))), &m, true);
        scene.step(0.032, &m);
        assert!(scene.level() > 0.70 && scene.level() < 0.90);
        for _ in 0..9 {
            scene.step(1. / 60., &m);
        }
        assert!((scene.level() - 0.10).abs() < 0.03);
        scene.update(view(None), &m, true);
        for _ in 0..12 {
            scene.step(1. / 60., &m);
            if !scene.exiting() && scene.side.position() > 0.12 {
                assert_eq!(scene.alpha(), 0.);
            }
        }
        settle(&mut scene, &m);
        assert_eq!(scene.alpha(), 1.);
    }
    #[test]
    fn music_stays_visible_on_every_frame_of_collapse() {
        for playing in [true, false] {
            let audio = Snapshot {
                track: Some(crate::audio::Track {
                    title: "Evening light".into(),
                    playing,
                    toggle: true,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let music = |open| {
                View::build(Content {
                    audio: &audio,
                    timer: "",
                    paused: false,
                    tray: &[],
                    send_queue: &[],
                    share: None,
                    alert: None,
                    drag: crate::transfer::DropZone::None,
                    open,
                    focus: None,
                    options: &Options::default(),
                })
            };
            let mut m = Motion::default();
            let mut scene = Scene::default();
            m.expanded = music(true).size(true, &Default::default());
            m.compact = music(false).size(false, &Default::default());
            m.set_open(true);
            scene.update(music(true), &m, true);
            for _ in 0..120 {
                m.step(1. / 60.);
                scene.step(1. / 60., &m);
            }
            m.set_open(false);
            scene.update(music(false), &m, true);
            for _ in 0..120 {
                let s = m.step(1. / 60.);
                scene.step(1. / 60., &m);
                assert_eq!(scene.content_opacity(s) * scene.alpha(), 1.);
                assert_eq!(scene.displayed().equalizer, Some(playing));
            }
        }
    }
    #[test]
    fn alerts_during_collapse_do_not_wait_for_shell_rest() {
        let mut scene = Scene::default();
        let mut m = Motion::default();
        m.set_open(true);
        scene.update(view(None), &m, true);
        for _ in 0..60 {
            m.step(1. / 60.);
            scene.step(1. / 60., &m);
        }
        m.set_open(false);
        scene.update(view(Some(&Volume(45, false))), &m, true);
        let s = m.step(0.016);
        scene.step(0.016, &m);
        assert_eq!(s.alpha, 0.);
        assert!(scene.content_opacity(s) * scene.alpha() > 0.);
        scene.update(view(None), &m, true);
        assert_eq!(scene.content_opacity(s), 0.);
    }
    #[test]
    fn same_size_card_replacement_keeps_header() {
        let m = Motion::default();
        let mut scene = Scene::default();
        scene.update(view(Some(&Headphones(true))), &m, false);
        scene.update(view(Some(&Headphones(false))), &m, true);
        for _ in 0..10 {
            scene.step(0.016, &m);
            assert!(scene.shared_card());
        }
        assert!(!scene.exiting());
        assert!(scene.alpha() < 1.);
    }

    #[test]
    fn a_delayed_frame_obeys_the_same_time_cap_as_the_shell() {
        let m = Motion::default();
        let mut a = Scene::default();
        let mut b = Scene::default();
        for scene in [&mut a, &mut b] {
            scene.update(view(Some(&Volume(83, false))), &m, false);
            scene.update(view(Some(&Done)), &m, true);
        }
        a.step(1., &m);
        b.step(0.032, &m);
        assert_eq!(a.alpha(), b.alpha());
        assert_eq!(a.side, b.side);
        assert_eq!(a.lower_y, b.lower_y);
        assert_eq!(a.gap, b.gap);
        assert!(a.exiting());
    }
    #[test]
    fn revealing_drop_targets_never_displays_the_hidden_mic_row() {
        use crate::transfer::DropZone;
        let mut m = Motion::default();
        let mut scene = Scene::default();
        let build = |drag| {
            View::build(Content {
                audio: &Snapshot {
                    mute: Some(false),
                    ..Default::default()
                },
                timer: "",
                paused: false,
                tray: &[],
                send_queue: &[],
                share: None,
                alert: Some(&Microphone(false)),
                drag,
                open: false,
                focus: None,
                options: &Options {
                    edge_only: true,
                    floating: true,
                    ..Default::default()
                },
            })
        };
        scene.update(build(DropZone::None), &m, false);
        assert_eq!(scene.displayed().lines[0].label, "Mic live");
        m.reveal(true);
        for zone in [
            DropZone::Tray,
            DropZone::Tray,
            DropZone::Send,
            DropZone::Tray,
        ] {
            let next = build(zone);
            m.compact = next.size(false, &Default::default());
            scene.update(next, &m, true);
            for _ in 0..8 {
                let s = m.step(1. / 60.);
                scene.step(1. / 60., &m);
                assert_eq!(scene.displayed().drop_zone, zone);
                assert!(!scene.displayed().floating);
                assert_eq!(scene.alpha() * scene.content_opacity(s), 1.);
            }
        }
    }
    #[test]
    fn ongoing_capture_leaves_music_unchanged() {
        let mut m = Motion::default();
        let mut scene = Scene::default();
        let song = |mute| {
            View::build(Content {
                audio: &Snapshot {
                    track: Some(crate::audio::Track {
                        title: "Track".into(),
                        ..Default::default()
                    }),
                    mute,
                    ..Default::default()
                },
                timer: "",
                paused: false,
                tray: &[],
                send_queue: &[],
                share: None,
                alert: None,
                drag: crate::transfer::DropZone::None,
                open: false,
                focus: None,
                options: &Options::default(),
            })
        };
        let s = m.step(0.);
        scene.update(song(None), &m, false);
        scene.update(song(Some(false)), &m, true);
        for _ in 0..60 {
            scene.step(1. / 60., &m);
            assert_eq!(scene.alpha(), 1.);
            assert!(scene.displayed().bubble.is_none());
            assert!(!scene.layout(s).bridge);
            assert!(scene.view.regions(scene.layout(s)).is_empty());
        }
    }
}
