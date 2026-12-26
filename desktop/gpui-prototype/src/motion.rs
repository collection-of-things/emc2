//! Interruptible interface motion.
//!
//! GPUI's `with_animation` restarts from zero whenever its target flips and
//! drops an element the moment its state closes, so toggles jump when they are
//! interrupted and nothing can animate out. Tracks here hold the value itself:
//! a new target continues from wherever the value is, and a closing surface
//! stays mounted until its exit has finished.
//!
//! `Inbox::render` calls [`begin_frame`] once per render and mounts one
//! [`driver`]. Everything between them reads values with [`tween`],
//! [`presence`] or [`collapse`]. A track that a frame did not read counts as
//! unmounted, so reopening a page never replays an old transition.

use std::{
    any::Any,
    cell::RefCell,
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui::{AnyElement, App, Div, IntoElement, ParentElement, Pixels, Styled, canvas, div, prelude::*, px};

use crate::theme;

/// How a track travels to a new target.
#[derive(Clone, Copy)]
pub(crate) struct Spec {
    duration: Duration,
    easing: fn(f32) -> f32,
}

impl Spec {
    const fn new(ms: u64, easing: fn(f32) -> f32) -> Self {
        Self {
            duration: Duration::from_millis(ms),
            easing,
        }
    }
}

/// Switches, checks and chips: feedback on a direct press.
pub(crate) const PRESS: Spec = Spec::new(150, ease_out);
/// Indicators that slide between positions, and rotating chevrons.
pub(crate) const MOVE: Spec = Spec::new(200, ease_out);
/// Menus, disclosures and inline panels opening.
pub(crate) const OPEN: Spec = Spec::new(190, ease_out);
/// The same surfaces closing. Exits answer the user, so they are quicker.
pub(crate) const CLOSE: Spec = Spec::new(130, ease_out);
/// Dialogs, the composer, side panels and toasts arriving.
pub(crate) const PANEL_IN: Spec = Spec::new(240, ease_drawer);
/// The same panels leaving.
pub(crate) const PANEL_OUT: Spec = Spec::new(170, ease_out);
/// A page or message settling into place after navigation.
pub(crate) const PAGE: Spec = Spec::new(170, ease_out);

/// Loading placeholders. Slow to appear, so quick responses never flash one.
pub(crate) const SKELETON: Spec = Spec::new(420, ease_late);

/// Stays near zero for the first third, then fades up.
fn ease_late(t: f32) -> f32 {
    ((t - 0.35) / 0.65).clamp(0., 1.)
}

/// Strong ease-out for anything entering, leaving or answering a press.
fn ease_out(t: f32) -> f32 {
    cubic_bezier(t, 0.23, 1., 0.32, 1.)
}

/// Drawer curve for larger panels.
fn ease_drawer(t: f32) -> f32 {
    cubic_bezier(t, 0.32, 0.72, 0., 1.)
}

/// Evaluates a CSS-style cubic Bezier timing curve at `x`.
fn cubic_bezier(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    if x <= 0. {
        return 0.;
    }
    if x >= 1. {
        return 1.;
    }
    let axis = |t: f32, a: f32, b: f32| {
        let inv = 1. - t;
        3. * inv * inv * t * a + 3. * inv * t * t * b + t * t * t
    };
    // X rises monotonically for control points inside 0..=1, so bisection
    // always converges; 16 steps are far below one device pixel.
    let (mut low, mut high) = (0., 1.);
    for _ in 0..16 {
        let mid = (low + high) / 2.;
        if axis(mid, x1, x2) < x {
            low = mid;
        } else {
            high = mid;
        }
    }
    axis((low + high) / 2., y1, y2).clamp(0., 1.)
}

struct Track {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
    easing: fn(f32) -> f32,
    frame: u64,
}

impl Track {
    fn settled(value: f32, now: Instant, frame: u64) -> Self {
        Self {
            from: value,
            to: value,
            start: now,
            duration: Duration::ZERO,
            easing: ease_out,
            frame,
        }
    }

    fn running(&self, now: Instant) -> bool {
        self.from != self.to && now.saturating_duration_since(self.start) < self.duration
    }

    fn value(&self, now: Instant) -> f32 {
        if !self.running(now) {
            return self.to;
        }
        let elapsed = now.saturating_duration_since(self.start).as_secs_f32();
        let progress = (self.easing)(elapsed / self.duration.as_secs_f32());
        self.from + (self.to - self.from) * progress
    }

    /// Heads for `target` from the current value. A half-finished transition
    /// that reverses only covers the distance it had travelled, so it takes
    /// proportionally less time.
    fn retarget(&mut self, target: f32, spec: Spec, now: Instant) {
        if self.to == target {
            return;
        }
        let full = (self.to - self.from).abs();
        let current = self.value(now);
        let interrupted = self.running(now) && full > f32::EPSILON;
        let share = if interrupted {
            ((target - current).abs() / full).clamp(0.35, 1.)
        } else {
            1.
        };
        self.from = current;
        self.to = target;
        self.start = now;
        self.duration = spec.duration.mul_f32(share);
        self.easing = spec.easing;
    }
}

struct Registry {
    frame: u64,
    now: Instant,
    tracks: HashMap<String, Track>,
    sizes: HashMap<String, (f32, f32, u64)>,
    held: HashMap<String, Box<dyn Any>>,
    /// Something was painted at a new size or place and needs one more frame.
    measured: bool,
}

impl Registry {
    fn new() -> Self {
        Self {
            frame: 0,
            now: Instant::now(),
            tracks: HashMap::new(),
            sizes: HashMap::new(),
            held: HashMap::new(),
            measured: false,
        }
    }

    fn begin(&mut self, now: Instant) {
        self.frame += 1;
        self.now = now;
        self.measured = false;
        let oldest = self.frame.saturating_sub(1);
        self.tracks.retain(|_, track| track.frame >= oldest);
        self.sizes.retain(|_, (_, _, frame)| *frame >= oldest);
        let tracks = &self.tracks;
        self.held.retain(|key, _| tracks.contains_key(key));
    }

    /// `instant` settles a new target at once but leaves running tracks alone.
    fn tween(
        &mut self,
        key: &str,
        mount: f32,
        target: f32,
        spec: Spec,
        enabled: bool,
        instant: bool,
    ) -> f32 {
        let (now, frame) = (self.now, self.frame);
        if !enabled {
            self.tracks
                .insert(key.to_owned(), Track::settled(target, now, frame));
            return target;
        }
        if !self.tracks.contains_key(key) {
            self.tracks
                .insert(key.to_owned(), Track::settled(mount, now, frame));
        }
        let Some(track) = self.tracks.get_mut(key) else {
            return target;
        };
        track.frame = frame;
        if instant && track.to != target {
            *track = Track::settled(target, now, frame);
        }
        track.retarget(target, spec, now);
        track.value(now)
    }

    fn record(&mut self, key: String, x: f32, length: f32) {
        let previous = self.sizes.insert(key, (x, length, self.frame));
        self.measured |= previous.is_none_or(|(old_x, old, _)| (old_x, old) != (x, length));
    }

    fn active(&self) -> bool {
        self.measured || self.tracks
            .values()
            // One frame past the end lets a closed surface unmount.
            .any(|track| track.frame == self.frame && track.from != track.to && {
                let elapsed = self.now.saturating_duration_since(track.start);
                elapsed < track.duration + Duration::from_millis(40)
            })
    }
}

thread_local! {
    // GPUI renders on one thread and the app has one native window.
    static REGISTRY: RefCell<Registry> = RefCell::new(Registry::new());
}

/// Starts a render pass. Call once, first thing in `Inbox::render`.
pub(crate) fn begin_frame() {
    REGISTRY.with_borrow_mut(|registry| registry.begin(Instant::now()));
}

/// Keeps frames coming while anything moves. Mount once in the root element.
pub(crate) fn driver() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |_, (), window, _| {
            if REGISTRY.with_borrow(Registry::active) {
                window.request_animation_frame();
            }
        },
    )
    .absolute()
    .size_0()
}

/// The current value of `key` on its way to `target`. The first read rests at
/// the target, so controls do not animate when their page opens.
pub(crate) fn tween(key: &str, target: f32, spec: Spec) -> f32 {
    tween_from(key, target, target, spec)
}

/// Like [`tween`], but a newly mounted value starts at `mount`. Use it for
/// things that should arrive, such as a toast or a freshly opened page.
pub(crate) fn tween_from(key: &str, mount: f32, target: f32, spec: Spec) -> f32 {
    REGISTRY.with_borrow_mut(|registry| {
        registry.tween(
            key,
            mount,
            target,
            spec,
            theme::animations_enabled(),
            // Shortcuts repeat all day, so what a key press changes is instant.
            theme::keyboard_focus(),
        )
    })
}

/// Like [`tween_from`] for something the app brings up by itself, such as a
/// loading placeholder. It keeps its timing after a key press.
pub(crate) fn arrive(key: &str, spec: Spec) -> f32 {
    REGISTRY.with_borrow_mut(|registry| {
        registry.tween(key, 0., 1., spec, theme::animations_enabled(), false)
    })
}

/// [`panel`] for something the app brings up by itself, such as a notice. It
/// keeps its timing after a key press.
pub(crate) fn arriving(key: &str, open: bool) -> Option<f32> {
    let spec = if open { PANEL_IN } else { PANEL_OUT };
    let target = f32::from(u8::from(open));
    let value = REGISTRY.with_borrow_mut(|registry| {
        registry.tween(key, 0., target, spec, theme::animations_enabled(), false)
    });
    (open || value > 0.001).then_some(value)
}

/// 0 to 1 for a boolean, using [`PRESS`] in both directions.
pub(crate) fn toggle(key: &str, on: bool) -> f32 {
    tween(key, f32::from(u8::from(on)), PRESS)
}

/// [`tween`] for a position, size or angle. With reduced motion it is already
/// at its target, while colors and fades still use [`tween`].
pub(crate) fn slide(key: &str, target: f32, spec: Spec) -> f32 {
    let value = tween(key, target, spec);
    if theme::reduced_motion() { target } else { value }
}

/// How far open a surface is, or `None` once it is fully closed and must not
/// be mounted. Call it every frame, also while closed, so opening can animate.
pub(crate) fn presence(key: &str, open: bool, enter: Spec, exit: Spec) -> Option<f32> {
    let value = tween(
        key,
        f32::from(u8::from(open)),
        if open { enter } else { exit },
    );
    (open || value > 0.001).then_some(value)
}

/// [`presence`] with the timing for menus and inline panels.
pub(crate) fn popover(key: &str, open: bool) -> Option<f32> {
    presence(key, open, OPEN, CLOSE)
}

/// [`presence`] with the timing for dialogs, side panels and the composer.
pub(crate) fn panel(key: &str, open: bool) -> Option<f32> {
    presence(key, open, PANEL_IN, PANEL_OUT)
}

/// [`presence`] for a surface that shows `value`. While it leaves, the last
/// value is handed back, because the state that opened it is already gone.
pub(crate) fn held<T: Clone + 'static>(
    key: &str,
    value: Option<&T>,
    timing: fn(&str, bool) -> Option<f32>,
) -> Option<(T, f32)> {
    let progress = timing(key, value.is_some());
    REGISTRY.with_borrow_mut(|registry| {
        if let Some(value) = value {
            registry
                .held
                .insert(key.to_owned(), Box::new(value.clone()));
        }
        let Some(progress) = progress else {
            registry.held.remove(key);
            return None;
        };
        let value = registry.held.get(key)?.downcast_ref::<T>()?.clone();
        Some((value, progress))
    })
}

/// A page the user just navigated to settles in with a short rise. Its key must
/// differ per page; returning to a page plays it again.
pub(crate) fn page<E: Styled>(key: &str, body: E) -> E {
    let t = tween_from(&format!("page:{key}"), 0., 1., PAGE);
    drop_in(body, -6., t)
}

/// Pixels still to travel at progress `t`. Zero when the system asks for
/// reduced motion, which leaves only the fade.
pub(crate) fn travel(distance: f32, t: f32) -> f32 {
    if theme::reduced_motion() {
        0.
    } else {
        distance * (1. - t)
    }
}

/// The share of its size a surface takes up at progress `t`. All of it with
/// reduced motion, so the surface only fades.
pub(crate) fn grow(t: f32) -> f32 {
    1. - travel(1., t)
}

/// Fades an element in while it drops `distance` pixels into place from its
/// trigger above. Negative distances rise from below.
pub(crate) fn drop_in<E: Styled>(element: E, distance: f32, t: f32) -> E {
    if t >= 1. {
        return element;
    }
    element.opacity(t).relative().top(px(-travel(distance, t)))
}

/// Remembers the size an element was painted at, for [`measured`].
pub(crate) fn measure(key: String) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            REGISTRY.with_borrow_mut(|registry| {
                registry.record(
                    key,
                    f32::from(bounds.origin.x),
                    f32::from(bounds.size.width),
                );
            });
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Window x position and width recorded by [`measure`] in the last frame.
pub(crate) fn measured(key: &str) -> Option<(f32, f32)> {
    REGISTRY.with_borrow(|registry| registry.sizes.get(key).map(|(x, w, _)| (*x, *w)))
}

/// An in-flow section that grows open and folds shut at its measured height,
/// so rows below it slide instead of jumping. `body` is only built while some
/// of it is visible, and cannot be clicked while it is leaving.
pub(crate) fn collapse<E: IntoElement>(
    key: &str,
    open: bool,
    body: impl FnOnce() -> E,
) -> AnyElement {
    collapse_from(key, open, 0., body)
}

/// [`collapse`] that grows out of something `rest` pixels tall in its place.
pub(crate) fn collapse_from<E: IntoElement>(
    key: &str,
    open: bool,
    rest: f32,
    body: impl FnOnce() -> E,
) -> AnyElement {
    let Some(t) = popover(key, open) else {
        return div().into_any_element();
    };
    let content = div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .child(body());
    let height_key = format!("{key}:height");
    let height: Option<Pixels> = REGISTRY.with_borrow(|registry| {
        registry
            .sizes
            .get(&height_key)
            .map(|(_, height, _)| px(*height))
    });
    let record = canvas(
        move |bounds, _, _| {
            REGISTRY.with_borrow_mut(|registry| {
                registry.record(height_key, 0., f32::from(bounds.size.height));
            });
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();
    let content = content.relative().child(record);
    // The first closing frame is still at 1 but must already be inert.
    if open && t >= 1. {
        return div()
            .w_full()
            .flex()
            .flex_col()
            .child(content)
            .into_any_element();
    }
    let shown = match height {
        Some(height) => px(rest) + (height - px(rest)) * grow(t),
        // Not painted yet: stay at rest until the next frame knows better.
        None => px(rest),
    };
    div()
        .relative()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .h(shown)
        .overflow_hidden()
        .opacity(t)
        .child(content)
        .inert(!open)
        .into_any_element()
}

/// Adds a [`collapse`] to a column. `gap` is the column's own gap in pixels,
/// taken back while the section is shut so it does not jump on arrival.
pub(crate) trait Reveal: ParentElement + Sized {
    fn reveal(self, key: &str, open: bool, gap: f32, body: impl FnOnce(Div) -> Div) -> Self {
        let Some(t) = popover(key, open) else {
            return self;
        };
        let column = div().w_full().flex().flex_col().gap(px(gap));
        self.child(
            div()
                .w_full()
                .mt(px(-travel(gap, t)))
                .child(collapse(key, open, || body(column))),
        )
    }
}

impl<E: ParentElement> Reveal for E {}

/// Keeps a visible surface from being used, for example while it leaves, so a
/// late click or key press cannot repeat its action.
pub(crate) trait Inert: InteractiveElement + ParentElement + Sized {
    /// Call last: the cover has to sit above the other children.
    fn inert(self, inert: bool) -> Self {
        if !inert {
            return self;
        }
        // A focused button clicks when Enter or Space is released.
        self.capture_key_down(|event, _, cx| stop_press(&event.keystroke.key, cx))
            .capture_key_up(|event, _, cx| stop_press(&event.keystroke.key, cx))
            .child(div().absolute().top_0().left_0().size_full().occlude())
    }
}

impl<E: InteractiveElement + ParentElement> Inert for E {}

fn stop_press(key: &str, cx: &mut App) {
    if matches!(key, "enter" | "space") {
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> (Registry, Instant) {
        let start = Instant::now();
        let mut registry = Registry::new();
        registry.begin(start);
        (registry, start)
    }

    fn at(registry: &mut Registry, start: Instant, ms: u64) {
        registry.begin(start + Duration::from_millis(ms));
    }

    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn a_section_ignores_enter_from_its_first_closing_frame(cx: &mut gpui::TestAppContext) {
        struct Question {
            open: bool,
            clicks: usize,
            focus: gpui::FocusHandle,
        }
        impl gpui::Render for Question {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                begin_frame();
                let button = div()
                    .id("confirm")
                    .track_focus(&self.focus)
                    .on_click(cx.listener(|question, _, _, _| question.clicks += 1));
                collapse("question", self.open, || button)
            }
        }
        let (question, cx) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            focus.focus(window);
            Question { open: true, clicks: 0, focus }
        });
        let release_enter = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.simulate_event(gpui::KeyUpEvent {
                keystroke: gpui::Keystroke::parse("enter").unwrap(),
            });
        };
        release_enter(cx);
        assert_eq!(question.read_with(cx, |question, _| question.clicks), 1);
        question.update(cx, |question, cx| {
            question.open = false;
            cx.notify();
        });
        release_enter(cx);
        assert_eq!(question.read_with(cx, |question, _| question.clicks), 1);
    }

    #[test]
    fn a_new_size_asks_for_one_more_frame() {
        let (mut registry, start) = registry();
        let mut paint = |ms, width| {
            at(&mut registry, start, ms);
            registry.record("tab".to_owned(), 10., width);
            registry.active()
        };
        assert!(paint(16, 40.));
        assert!(!paint(32, 40.));
        assert!(paint(48, 52.));
        assert!(!paint(64, 52.));
    }

    #[test]
    fn curves_start_fast_and_hit_both_ends() {
        for curve in [ease_out, ease_drawer] {
            assert_eq!(curve(0.), 0.);
            assert_eq!(curve(1.), 1.);
            assert!(curve(0.25) > 0.35, "entrances must respond immediately");
            let steps: Vec<f32> = (0..=50).map(|step| curve(step as f32 / 50.)).collect();
            assert!(steps.windows(2).all(|pair| pair[1] >= pair[0]));
        }
    }

    #[test]
    fn first_mount_rests_at_its_target() {
        let (mut registry, _) = registry();
        assert_eq!(registry.tween("switch", 1., 1., PRESS, true, false), 1.);
        assert!(!registry.active());
    }

    #[test]
    fn a_reversed_transition_continues_from_where_it_is() {
        let (mut registry, start) = registry();
        registry.tween("menu", 0., 0., OPEN, true, false);
        at(&mut registry, start, 16);
        registry.tween("menu", 0., 1., OPEN, true, false);
        at(&mut registry, start, 66);
        let halfway = registry.tween("menu", 0., 1., OPEN, true, false);
        assert!(halfway > 0. && halfway < 1.);
        let reversed = registry.tween("menu", 0., 0., CLOSE, true, false);
        assert!((reversed - halfway).abs() < 0.001, "no jump on reversal");
        at(&mut registry, start, 96);
        let closing = registry.tween("menu", 0., 0., CLOSE, true, false);
        assert!(closing < halfway && closing > 0.);
        at(&mut registry, start, 400);
        assert_eq!(registry.tween("menu", 0., 0., CLOSE, true, false), 0.);
    }

    #[test]
    fn remounting_a_page_does_not_replay_its_controls() {
        let (mut registry, start) = registry();
        registry.tween("switch", 0., 0., PRESS, true, false);
        at(&mut registry, start, 16);
        registry.tween("switch", 1., 1., PRESS, true, false);
        // The page is closed for one frame, then opened again with the new value.
        at(&mut registry, start, 32);
        at(&mut registry, start, 48);
        assert_eq!(registry.tween("switch", 1., 1., PRESS, true, false), 1.);
        assert!(!registry.active());
    }

    #[test]
    fn frames_stop_once_motion_ends() {
        let (mut registry, start) = registry();
        registry.tween("menu", 0., 0., OPEN, true, false);
        registry.tween("menu", 0., 1., OPEN, true, false);
        assert!(registry.active());
        at(&mut registry, start, 1000);
        registry.tween("menu", 0., 1., OPEN, true, false);
        assert!(!registry.active());
    }

    #[test]
    fn turning_animations_off_settles_every_track() {
        let (mut registry, _) = registry();
        registry.tween("menu", 0., 0., OPEN, true, false);
        assert_eq!(registry.tween("menu", 0., 1., OPEN, false, false), 1.);
        assert!(!registry.active());
    }

    #[test]
    fn small_controls_stay_quick_and_exits_beat_entrances() {
        for spec in [PRESS, MOVE, OPEN, CLOSE, PANEL_IN, PANEL_OUT, PAGE] {
            assert!(spec.duration <= Duration::from_millis(300));
        }
        assert!(CLOSE.duration < OPEN.duration);
        assert!(PANEL_OUT.duration < PANEL_IN.duration);
    }
}
