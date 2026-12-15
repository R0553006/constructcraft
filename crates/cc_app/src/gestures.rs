//! Scroll and pinch gestures over the views (issue #174).
//!
//! egui adds the mouse wheel and a trackpad's two-finger scroll into one
//! scroll delta. The views tell them apart by the wheel events of the frame:
//! a wheel reports lines (or pages), a trackpad reports points. A wheel
//! zooms, as in CAD programs; with the *Trackpad scrolling pans* preference
//! (on by default) two fingers move the view and a pinch zooms. The kind of
//! the last wheel event is remembered, since egui spreads a wheel notch over
//! a few frames that have no events of their own.
//!
//! Windows reports a trackpad as a wheel turned by fractions of a notch, and
//! the first finger on a touch screen as the mouse's left button.
//! [`Filter`] sorts both out before egui sees the events: a trackpad's
//! scroll becomes points, and two fingers on the screen pan and pinch
//! without pressing anything. Two quick taps about the same spot are a
//! double click.

use egui::{Context, Event, Id, MouseWheelUnit, Pos2, RawInput, TouchPhase, Ui, Vec2};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// The preference, set once per frame by `preferences::sync_look`.
static TRACKPAD_PANS: AtomicBool = AtomicBool::new(true);

/// Follow the *Trackpad scrolling pans* preference.
pub fn set_trackpad_pans(on: bool) {
    TRACKPAD_PANS.store(on, Ordering::Relaxed);
}

/// What the scroll and pinch of this frame ask a view to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gesture {
    /// Scroll that zooms, in points (a wheel; positive: in).
    pub zoom_scroll: f32,
    /// Pinch (or Ctrl+scroll) zoom factor (1: none).
    pub pinch: f32,
    /// How far the content moves on screen, in points (two fingers on a trackpad).
    pub pan: Vec2,
}

impl Gesture {
    /// The zoom factor, with `rate` per point of wheel scroll.
    pub fn zoom(&self, rate: f64) -> f64 {
        let factor = (f64::from(self.zoom_scroll) * rate).exp() * f64::from(self.pinch);
        if factor.is_finite() && factor > 0.0 { factor } else { 1.0 }
    }
}

fn source_id() -> Id {
    Id::new("gesture-scroll-from-trackpad")
}

/// Whether the last scroll came from a trackpad, updated with this frame's events.
fn from_trackpad(ctx: &Context) -> bool {
    let latest = ctx.input(|i| {
        i.events.iter().rev().find_map(|e| match e {
            Event::MouseWheel { unit, .. } => Some(*unit == MouseWheelUnit::Point),
            _ => None,
        })
    });
    match latest {
        Some(trackpad) => {
            ctx.data_mut(|d| d.insert_temp(source_id(), trackpad));
            trackpad
        }
        None => ctx.data(|d| d.get_temp(source_id())).unwrap_or(false),
    }
}

/// Whether two fingers on the screen hold the view (see [`Filter`]).
fn two_fingers_id() -> Id {
    Id::new("gesture-two-fingers")
}

fn finger_id() -> Id {
    Id::new("gesture-by-finger")
}

/// Whether the pointer is a finger on the screen, not the mouse.
pub fn by_finger(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(finger_id())).unwrap_or(false)
}

/// The gesture of this frame (call it only while the view is hovered).
pub fn read(ui: &Ui) -> Gesture {
    if let Some(touch) = ui.input(|i| i.multi_touch()) {
        let held = ui.data(|d| d.get_temp(two_fingers_id())).unwrap_or(false);
        // A finger that came down during the drag of another does nothing.
        let (pinch, pan) = if held { (touch.zoom_delta, touch.translation_delta) } else { (1.0, Vec2::ZERO) };
        return Gesture { zoom_scroll: 0.0, pinch, pan };
    }
    let trackpad = from_trackpad(ui.ctx());
    let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
    split(scroll, pinch, trackpad && TRACKPAD_PANS.load(Ordering::Relaxed))
}

/// A scroll delta and a pinch as a gesture: `pans` moves the view with the scroll.
fn split(scroll: Vec2, pinch: f32, pans: bool) -> Gesture {
    if pans {
        Gesture { zoom_scroll: 0.0, pinch, pan: scroll }
    } else {
        Gesture { zoom_scroll: scroll.y, pinch, pan: Vec2::ZERO }
    }
}

/// Points a trackpad moves the view by for a wheel notch of scroll, as
/// browsers do on Windows.
const NOTCH_POINTS: f32 = 100.0;

/// Seconds without scroll after which the next event may come from another device.
const SCROLL_PAUSE: f64 = 0.4;

/// Seconds a first finger waits for a second one before it presses.
const FINGER_WAIT: f64 = 0.2;

/// How far a first finger moves, in points, before it presses.
const FINGER_SLOP: f32 = 8.0;

/// Seconds from one tap to the next for a double click, as Windows has it
/// (fingers are slower than a mouse).
const DOUBLE_TAP: f64 = 0.5;

/// How far apart the taps of a double click are, in points: a finger does
/// not come down twice on the same point.
const DOUBLE_TAP_SLOP: f32 = 24.0;

/// What the fingers on a touch screen do.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Fingers {
    /// None is down.
    #[default]
    Up,
    /// One came down at a place and time: its press is held back.
    Waiting(Pos2, f64),
    /// One presses, as the mouse's left button. It came down at the place
    /// given and has not moved from there yet: a finger held still opens the
    /// right-click menu (egui's long touch), and no finger is quite still.
    Pressing(Option<Pos2>),
    /// Two or more came down together: they hold the view until all are up.
    Holding,
}

/// Sorts out the scroll and touch events of the window before egui takes them.
#[derive(Debug, Default)]
pub struct Filter {
    /// The time of the last scroll by lines, and whether a trackpad made it.
    scroll: Option<(f64, bool)>,
    fingers: Fingers,
    /// A finger moved the pointer last.
    by_finger: bool,
    down: BTreeMap<u64, Pos2>,
    /// The events of a waiting finger.
    held: Vec<Event>,
    /// Events for the next frames, one each: a tap is released a frame after
    /// its press, and the pointer leaves a frame after that, since the views
    /// look for it where a click is.
    later: Vec<Event>,
    /// Where and when the last tap was.
    tap: Option<(Pos2, f64)>,
    /// The mouse's time for a double click, while the fingers' is set.
    mouse_delay: Option<f64>,
}

impl Filter {
    /// Sort out the events of a frame.
    pub fn apply(&mut self, ctx: &Context, raw: &mut RawInput) {
        let now = raw.time.unwrap_or_else(|| ctx.input(|i| i.time));
        if cfg!(windows) && TRACKPAD_PANS.load(Ordering::Relaxed) {
            self.trackpad(&mut raw.events, now);
        }
        raw.events = self.touch(std::mem::take(&mut raw.events), now);
        self.double_click_time(ctx, now);
        let held = self.fingers == Fingers::Holding;
        ctx.data_mut(|d| {
            d.insert_temp(two_fingers_id(), held);
            d.insert_temp(finger_id(), self.by_finger);
        });
        if matches!(self.fingers, Fingers::Waiting(..)) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(FINGER_WAIT));
        }
        if !self.later.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Give the taps of a double click more time than the mouse's clicks.
    fn double_click_time(&mut self, ctx: &Context, now: f64) {
        let tapping = self.tap.is_some_and(|(_, at)| now - at < 2.0 * DOUBLE_TAP);
        if tapping && self.mouse_delay.is_none() {
            let mouse = ctx.options(|o| o.input_options.max_double_click_delay);
            self.mouse_delay = Some(mouse);
            ctx.options_mut(|o| o.input_options.max_double_click_delay = mouse.max(DOUBLE_TAP));
        } else if !tapping && let Some(mouse) = self.mouse_delay.take() {
            ctx.options_mut(|o| o.input_options.max_double_click_delay = mouse);
        }
    }

    /// Scroll by fractions of a notch comes from a trackpad, as does whole
    /// notches in the middle of it: in points from here on. With Ctrl, how
    /// Windows reports a pinch, it stays as it is.
    fn trackpad(&mut self, events: &mut [Event], now: f64) {
        for e in events {
            let Event::MouseWheel { unit, delta, modifiers, .. } = e else { continue };
            if *unit != MouseWheelUnit::Line || modifiers.ctrl || modifiers.command {
                continue;
            }
            let part = |v: f32| (v - v.round()).abs() > 1e-3;
            let going = self.scroll.is_some_and(|(last, trackpad)| trackpad && now - last < SCROLL_PAUSE);
            let trackpad = going || part(delta.x) || part(delta.y);
            self.scroll = Some((now, trackpad));
            if trackpad {
                (*unit, *delta) = (MouseWheelUnit::Point, *delta * NOTCH_POINTS);
            }
        }
    }

    /// The events with the presses of the first finger held back until it is
    /// clear that no second one comes, and left out when one does.
    fn touch(&mut self, events: Vec<Event>, now: f64) -> Vec<Event> {
        let pointer = |e: &Event| {
            matches!(e, Event::Touch { .. } | Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone)
        };
        let due = if events.iter().any(pointer) { self.later.len() } else { self.later.len().min(1) };
        let mut out: Vec<Event> = self.later.drain(..due).collect();
        for e in events {
            match &e {
                Event::Touch { id, phase, pos, .. } => {
                    let (phase, pos) = (*phase, *pos);
                    self.by_finger = true;
                    match phase {
                        TouchPhase::Start => {
                            self.fingers = match self.fingers {
                                _ if self.down.is_empty() => Fingers::Waiting(pos, now),
                                Fingers::Waiting(..) => Fingers::Holding,
                                other => other,
                            };
                            self.held.clear();
                            self.down.insert(id.0, pos);
                        }
                        TouchPhase::Move => _ = self.down.insert(id.0, pos),
                        TouchPhase::End | TouchPhase::Cancel => _ = self.down.remove(&id.0),
                    }
                    out.push(e);
                    if self.fingers == Fingers::Holding && !self.down.is_empty() {
                        // The pointer stands between them, where a pinch zooms.
                        let sum = self.down.values().fold(Vec2::ZERO, |s, p| s + p.to_vec2());
                        out.push(Event::PointerMoved((sum / self.down.len() as f32).to_pos2()));
                    }
                }
                Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone => {
                    self.pointer(e, &mut out, now);
                }
                // Fingers lifted over another window are not reported.
                Event::WindowFocused(false) => {
                    (self.fingers, self.down) = (Fingers::Up, BTreeMap::new());
                    self.held.clear();
                    out.push(e);
                }
                _ => out.push(e),
            }
        }
        match self.fingers {
            Fingers::Waiting(at, since) if now - since >= FINGER_WAIT => {
                out.extend(self.held.drain(..).filter(|e| !within_slop(e, at)));
                self.fingers = Fingers::Pressing(Some(at));
            }
            // Every finger is up, and what its lifting did was sorted out.
            Fingers::Pressing(_) | Fingers::Holding if self.down.is_empty() => self.fingers = Fingers::Up,
            _ => {}
        }
        out
    }

    /// A pointer event: the mouse's, or what the first finger does to it.
    fn pointer(&mut self, mut e: Event, out: &mut Vec<Event>, now: f64) {
        match self.fingers {
            Fingers::Pressing(Some(at)) if within_slop(&e, at) => {}
            // After the release, which may be a click.
            Fingers::Pressing(_) if e == Event::PointerGone => self.later.push(e),
            Fingers::Up | Fingers::Pressing(_) => {
                // The mouse again.
                if self.fingers == Fingers::Up && e != Event::PointerGone {
                    self.by_finger = false;
                }
                if matches!((self.fingers, &e), (Fingers::Pressing(_), Event::PointerMoved(_))) {
                    self.fingers = Fingers::Pressing(None);
                }
                out.push(e);
            }
            // The pointer leaves with the last finger; nothing is pressed.
            Fingers::Holding if self.down.is_empty() && e == Event::PointerGone => out.push(e),
            Fingers::Holding => {}
            // The system took the finger away (no release came): nothing was pressed.
            Fingers::Waiting(..) if e == Event::PointerGone && self.later.is_empty() => {
                self.held.clear();
                self.fingers = Fingers::Up;
                out.push(e);
            }
            Fingers::Waiting(from, since) => {
                let moved = matches!(e, Event::PointerMoved(_)) && !within_slop(&e, from);
                if matches!(e, Event::PointerButton { pressed: false, .. } | Event::PointerGone) {
                    // A tap: pressed now, released in the next frame.
                    if e != Event::PointerGone {
                        let near = |(at, then): &(Pos2, f64)| {
                            since - then < DOUBLE_TAP && at.distance(from) <= DOUBLE_TAP_SLOP
                        };
                        // The second tap of a double click is where the first was.
                        if let Some((at, _)) = self.tap.filter(near) {
                            for e in self.held.iter_mut().chain([&mut e]) {
                                if let Event::PointerMoved(pos) | Event::PointerButton { pos, .. } = e {
                                    *pos = at;
                                }
                            }
                        }
                        self.tap = Some((self.tap.filter(near).map_or(from, |(at, _)| at), now));
                    }
                    out.append(&mut self.held);
                    self.later.push(e);
                    if self.later.contains(&Event::PointerGone) {
                        self.fingers = Fingers::Up;
                    }
                    return;
                }
                self.held.push(e);
                if moved {
                    out.append(&mut self.held);
                    self.fingers = Fingers::Pressing(None);
                }
            }
        }
    }
}

/// A move of a finger that is still about where it came down.
fn within_slop(e: &Event, from: Pos2) -> bool {
    matches!(e, Event::PointerMoved(p) if p.distance(from) <= FINGER_SLOP)
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Pos2 = Pos2::new(100.0, 100.0);

    /// What the window sends for a finger: the touch and, for the first one,
    /// the mouse it acts as.
    fn finger(id: u64, phase: TouchPhase, pos: Pos2, first: bool) -> Vec<Event> {
        let touch = Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(id), phase, pos, force: None };
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mouse = match phase {
            _ if !first => vec![],
            TouchPhase::Start => vec![Event::PointerMoved(pos), button(true)],
            TouchPhase::Move => vec![Event::PointerMoved(pos)],
            TouchPhase::End => vec![button(false), Event::PointerGone],
            TouchPhase::Cancel => vec![Event::PointerGone],
        };
        std::iter::once(touch).chain(mouse).collect()
    }

    fn buttons(events: &[Event]) -> Vec<bool> {
        let pressed = |e: &Event| match e {
            Event::PointerButton { pressed, .. } => Some(*pressed),
            _ => None,
        };
        events.iter().filter_map(pressed).collect()
    }

    #[test]
    fn a_fraction_of_a_notch_is_a_trackpad() {
        let wheel = |delta: Vec2, modifiers| Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta,
            phase: TouchPhase::Move,
            modifiers,
        };
        let none = egui::Modifiers::NONE;
        let mut f = Filter::default();
        let mut scroll = |x: f32, y: f32, modifiers, now| {
            let mut events = [wheel(egui::vec2(x, y), modifiers)];
            f.trackpad(&mut events, now);
            let Event::MouseWheel { unit, delta, .. } = events[0] else { panic!("a scroll") };
            (unit, delta)
        };
        let line = MouseWheelUnit::Line;
        assert_eq!(scroll(0.0, 1.0, none, 0.0), (line, egui::vec2(0.0, 1.0)), "a wheel");
        assert_eq!(scroll(0.0, -3.0, none, 0.1).0, line, "a wheel turned fast");
        let (unit, delta) = scroll(0.1, -0.25, none, 0.2);
        assert!(unit == MouseWheelUnit::Point && (delta - egui::vec2(10.0, -25.0)).length() < 1e-3);
        assert_eq!(scroll(0.0, 1.0, none, 0.3).0, MouseWheelUnit::Point, "still the trackpad");
        assert_eq!(scroll(0.0, 0.25, egui::Modifiers::CTRL, 0.35).0, line, "a pinch");
        assert_eq!(scroll(0.0, 1.0, none, 1.0).0, line, "the wheel again");
    }

    #[test]
    fn one_finger_presses_once_no_second_one_comes() {
        // A tap: pressed, and released a frame later.
        let mut f = Filter::default();
        assert!(buttons(&f.touch(finger(1, TouchPhase::Start, START, true), 0.0)).is_empty());
        assert_eq!(buttons(&f.touch(finger(1, TouchPhase::End, START, true), 0.05)), [true]);
        // The pointer is still there for the click, and leaves after it.
        assert_eq!(buttons(&f.touch(vec![], 0.06)), [false]);
        assert_eq!(f.touch(vec![], 0.065), [Event::PointerGone]);
        // Then the mouse is free.
        let moved = Event::PointerMoved(START);
        assert_eq!(f.touch(vec![moved.clone()], 0.07), [moved]);

        // A drag presses where it started.
        f.touch(finger(1, TouchPhase::Start, START, true), 1.0);
        let out = f.touch(finger(1, TouchPhase::Move, START + egui::vec2(20.0, 0.0), true), 1.02);
        assert_eq!(buttons(&out), [true]);
        assert!(out.iter().any(|e| matches!(e, Event::PointerButton { pos, .. } if *pos == START)));
        // A second finger now changes nothing.
        f.touch(finger(2, TouchPhase::Start, START, false), 1.1);
        assert_eq!(f.fingers, Fingers::Pressing(None));
        f.touch(finger(2, TouchPhase::End, START, false), 1.2);
        assert_eq!(buttons(&f.touch(finger(1, TouchPhase::End, START, true), 1.3)), [false]);
        assert_eq!(f.fingers, Fingers::Up);

        // Taken away by the system, it never presses.
        f.touch(finger(1, TouchPhase::Start, START, true), 1.5);
        assert!(buttons(&f.touch(finger(1, TouchPhase::Cancel, START, true), 1.55)).is_empty());
        assert_eq!((f.fingers, f.touch(vec![], 1.56)), (Fingers::Up, vec![]));
        f.touch(finger(1, TouchPhase::Start, START, true), 1.6);
        f.touch(vec![Event::WindowFocused(false)], 1.65);
        assert!(f.fingers == Fingers::Up && f.down.is_empty());

        // A tap right after another loses nothing, and presses where that one did.
        f.touch(finger(1, TouchPhase::Start, START, true), 1.7);
        f.touch(finger(1, TouchPhase::End, START, true), 1.75);
        let near = START + egui::vec2(15.0, 0.0);
        assert_eq!(buttons(&f.touch(finger(1, TouchPhase::Start, near, true), 1.76)), [false]);
        let out = f.touch(finger(1, TouchPhase::End, near, true), 1.8);
        assert!(buttons(&out) == [true], "{out:?}");
        assert!(out.iter().any(|e| matches!(e, Event::PointerButton { pos, .. } if *pos == START)));

        // Held still, it presses after a moment.
        f.touch(finger(1, TouchPhase::Start, START, true), 2.0);
        assert_eq!(buttons(&f.touch(vec![], 2.0 + FINGER_WAIT)), [true]);
        // A little slip is not a move; a drag then is, back to the start too.
        let mut by = |x: f32, now| {
            let out = f.touch(finger(1, TouchPhase::Move, START + egui::vec2(x, 0.0), true), now);
            out.iter().filter(|e| matches!(e, Event::PointerMoved(_))).count()
        };
        assert_eq!([by(7.0, 2.5), by(20.0, 2.6), by(2.0, 2.7)], [0, 1, 1]);
    }

    /// Two fingers move and zoom a view and press nothing, in whatever order they lift.
    #[test]
    fn two_fingers_hold_the_view() {
        for first_lifts_first in [true, false] {
            let (ctx, mut f) = (Context::default(), Filter::default());
            let mut seen = Gesture { zoom_scroll: 0.0, pinch: 1.0, pan: Vec2::ZERO };
            let mut pressed = false;
            let mut frame = |f: &mut Filter, events: Vec<Event>, now: f64| {
                let mut input = RawInput { events, time: Some(now), ..Default::default() };
                f.apply(&ctx, &mut input);
                let mut out = ctx.run_ui(input, |ui| {
                    let g = read(ui);
                    (seen.pinch, seen.pan) = (seen.pinch * g.pinch, seen.pan + g.pan);
                    pressed |= ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
                });
                out.textures_delta.clear();
            };
            let other = START + egui::vec2(100.0, 0.0);
            let by = egui::vec2(30.0, -20.0);
            frame(&mut f, finger(1, TouchPhase::Start, START, true), 0.0);
            frame(&mut f, finger(2, TouchPhase::Start, other, false), 0.03);
            let both = |a, b| [finger(1, TouchPhase::Move, a, true), finger(2, TouchPhase::Move, b, false)].concat();
            frame(&mut f, both(START, other), 0.04);
            frame(&mut f, both(START + by, other + by), 0.06);
            frame(&mut f, both(START + by - egui::vec2(50.0, 0.0), other + by + egui::vec2(50.0, 0.0)), 0.08);
            // The last finger up takes the pointer away, whichever it is.
            let (a, b) = if first_lifts_first { (1, 2) } else { (2, 1) };
            frame(&mut f, finger(a, TouchPhase::End, START, a == 1), 0.1);
            assert_eq!(f.fingers, Fingers::Holding);
            frame(&mut f, finger(b, TouchPhase::End, START, true), 0.12);
            assert_eq!((f.fingers, ctx.input(|i| i.pointer.has_pointer())), (Fingers::Up, false));
            assert!(!pressed);
            assert!((seen.pan - by).length() < 0.5 && (seen.pinch - 2.0).abs() < 0.05, "{seen:?}");
        }
    }

    #[test]
    fn a_wheel_zooms_and_a_trackpad_pans() {
        let wheel = split(egui::vec2(0.0, 40.0), 1.0, false);
        assert_eq!((wheel.zoom_scroll, wheel.pan), (40.0, Vec2::ZERO));
        assert!(wheel.zoom(0.0025) > 1.0);
        let fingers = split(egui::vec2(-12.0, 5.0), 1.0, true);
        assert_eq!((fingers.zoom_scroll, fingers.pan), (0.0, egui::vec2(-12.0, 5.0)));
        assert_eq!(fingers.zoom(0.0025), 1.0);
        // A pinch zooms either way.
        assert!((split(Vec2::ZERO, 1.25, true).zoom(0.0025) - 1.25).abs() < 1e-6);
        assert_eq!(split(Vec2::ZERO, f32::NAN, false).zoom(0.0025), 1.0);
    }

    /// The events of a frame decide the source, and frames without events keep it.
    #[test]
    fn the_source_is_the_last_wheel_event() {
        let ctx = egui::Context::default();
        let frame = |events: Vec<Event>| {
            let input = egui::RawInput { events, ..Default::default() };
            let mut seen = false;
            let mut out = ctx.run_ui(input, |ui| seen = from_trackpad(ui.ctx()));
            out.textures_delta.clear();
            seen
        };
        let wheel = |unit| Event::MouseWheel {
            unit,
            delta: egui::vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(!frame(vec![]), "a wheel until told otherwise");
        assert!(frame(vec![wheel(MouseWheelUnit::Point)]));
        assert!(frame(vec![]), "kept while the scroll goes on");
        assert!(!frame(vec![wheel(MouseWheelUnit::Line)]));
    }
}
