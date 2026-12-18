//! Text notes and bar tags dragged by their parts with the Select tool, in
//! every 2D view that holds them: the head of a leader alone, the text alone
//! (its leaders stay on what they point at), or by a leader's line all of
//! it. The bend of a selected note's leader has a grip too. A head, a bend
//! and the text snap to where the leader's line is level or upright.

use crate::paint::{HIGHLIGHT, PREVIEW, PaintOptions, Xf, paint_drawing};
use crate::state::AppState;
use crate::tools::{Drag, SNAP_PX, aligned, draw_snap, near_grip, round_step, snap_at, straight_with};
use cc_core::bar_tag::BarTag;
use cc_core::{ElementId, ElementKind, TextFont, TextNote};
use cc_views::notes::{NoteStyle, TextLayout, draw_note, leader_points, text_layout};
use cc_views::{Drawing2D, bar_tags};
use egui::{Color32, Painter, Pos2, Response, Stroke, Ui};
use glam::DVec2;
use std::collections::BTreeSet;

/// How near its point a leader's head or bend is grabbed, points.
const GRIP_PX: f64 = 7.0;

/// How near a leader's line it is grabbed, points.
const LINE_PX: f64 = 5.0;

/// What a drag of a note or a bar tag holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The head of its `n`-th leader (a bar tag's one leader: 0).
    Head(usize),
    /// The bend of its `n`-th leader.
    Elbow(usize),
    Text,
    /// A leader's line: the whole note.
    All,
}

/// How a bar tag is written in its view, as the view drew it.
#[derive(Debug, Clone)]
struct Written {
    line: String,
    size: f64,
    font: TextFont,
}

/// A note or a bar tag, with how it is written and its view's scale.
#[derive(Debug, Clone)]
enum Item {
    Note(TextNote, NoteStyle, u32),
    Bar(BarTag, Written, u32),
}

impl Item {
    /// Meters per paper millimeter in its view.
    fn k(&self) -> f64 {
        let (Item::Note(.., s) | Item::Bar(.., s)) = self;
        f64::from(*s) / 1000.0
    }

    /// The item with `part` dragged by `delta`.
    fn dragged(&self, part: Part, delta: DVec2) -> Item {
        match self {
            Item::Note(n, style, s) => Item::Note(dragged(n, part, delta), style.clone(), *s),
            Item::Bar(t, w, s) => {
                let mut t = t.clone();
                if matches!(part, Part::Text | Part::All) {
                    t.position += delta;
                }
                if matches!(part, Part::Head(_) | Part::All) {
                    t.leader = t.leader.map(|l| l + delta);
                }
                Item::Bar(t, w.clone(), *s)
            }
        }
    }

    /// The points its leaders are grabbed at: heads and bends.
    fn points(&self) -> Vec<(Part, DVec2)> {
        match self {
            Item::Note(n, ..) => points(n).collect(),
            Item::Bar(t, ..) => t.leader.map(|l| (Part::Head(0), l)).into_iter().collect(),
        }
    }

    /// Where each leader's line meets the text, and the point it runs to
    /// from there: its bend, else its head.
    fn ties(&self) -> Vec<(DVec2, DVec2)> {
        match self {
            Item::Note(n, style, s) => {
                let layout = text_layout(n, (style.size, &style.font), *s);
                let next = n.leaders.iter().map(|l| l.elbow.unwrap_or(l.end));
                next.map(|p| (layout.attach(p), p)).collect()
            }
            Item::Bar(t, w, _) => bar_tags::shape(t, &w.line, (w.size, &w.font), self.k()).1.into_iter().collect(),
        }
    }

    /// The points a head or a bend is joined to by its leader's line.
    fn joined(&self, part: Part) -> Vec<DVec2> {
        let leader = |i: usize| match self {
            Item::Note(n, ..) => n.leaders.get(i).map(|l| (l.elbow, l.end)),
            Item::Bar(t, ..) => t.leader.map(|end| (None, end)),
        };
        let text = |i: usize| self.ties().get(i).map(|(at, _)| *at);
        match part {
            Part::Head(i) => leader(i).and_then(|(elbow, _)| elbow).or_else(|| text(i)).into_iter().collect(),
            Part::Elbow(i) => text(i).into_iter().chain(leader(i).map(|(_, end)| end)).collect(),
            Part::Text | Part::All => Vec::new(),
        }
    }

    /// The part at `w`, off its heads: its text, else a leader's line.
    fn body_at(&self, w: DVec2, tol: f64) -> Option<Part> {
        match self {
            Item::Note(n, style, s) => body_at(n, &text_layout(n, (style.size, &style.font), *s), w, tol),
            Item::Bar(t, wr, _) => {
                let (outline, leader) = bar_tags::shape(t, &wr.line, (wr.size, &wr.font), self.k());
                if cc_geom::polygon::contains(&outline, w) {
                    return Some(Part::Text);
                }
                let on = |(a, b)| cc_geom::polygon::closest_on_segment(a, b, w).0.distance(w) <= tol;
                leader.is_some_and(on).then_some(Part::All)
            }
        }
    }

    /// Draws it into `d`.
    fn draw(&self, d: &mut Drawing2D) {
        match self {
            Item::Note(n, style, s) => draw_note(d, n, style, *s, None),
            Item::Bar(t, w, _) => bar_tags::draw_tag(d, None, t, &w.line, (w.size, &w.font), self.k()),
        }
    }

    /// Writes it over the element `e`.
    fn write(self, e: &mut cc_core::Element) {
        match (self, &mut e.kind) {
            (Item::Note(new, ..), ElementKind::Text(n)) => **n = new,
            (Item::Bar(new, ..), ElementKind::BarTag(t)) => **t = new,
            _ => {}
        }
    }
}

/// `note` with `part` dragged by `delta`.
fn dragged(note: &TextNote, part: Part, delta: DVec2) -> TextNote {
    let mut n = note.clone();
    match part {
        Part::Head(i) => {
            if let Some(l) = n.leaders.get_mut(i) {
                l.end += delta;
            }
        }
        Part::Elbow(i) => {
            if let Some(e) = n.leaders.get_mut(i).and_then(|l| l.elbow.as_mut()) {
                *e += delta;
            }
        }
        Part::Text => n.position += delta,
        Part::All => {
            n.position += delta;
            for l in &mut n.leaders {
                l.end += delta;
                l.elbow = l.elbow.map(|e| e + delta);
            }
        }
    }
    n
}

/// The note or bar tag `id` of the active view; a bar tag is written as
/// `drawing` wrote it (a tag of a set with no bars there is not).
fn item_of(state: &AppState, drawing: &Drawing2D, id: ElementId) -> Option<Item> {
    let e = state.project().element(id)?;
    let view = state.active_view.filter(|v| Some(*v) == e.owner_view())?;
    let scale = state.project().view(view)?.scale.max(1);
    match &e.kind {
        ElementKind::Text(note) => Some(Item::Note((**note).clone(), NoteStyle::of(state.project(), e.type_id), scale)),
        ElementKind::BarTag(tag) => drawing.prims.iter().find_map(|p| match p {
            cc_views::Prim::Text { text, size, font, element: Some(of), .. } if *of == id => {
                let font = font.as_deref().cloned().unwrap_or_default();
                Some(Item::Bar((**tag).clone(), Written { line: text.clone(), size: *size, font }, scale))
            }
            _ => None,
        }),
        _ => None,
    }
}

/// The points a leader is grabbed at: its head and its bend.
fn points(note: &TextNote) -> impl Iterator<Item = (Part, DVec2)> {
    let of = |(i, l): (usize, &cc_core::Leader)| [Some((Part::Head(i), l.end)), l.elbow.map(|e| (Part::Elbow(i), e))];
    note.leaders.iter().enumerate().flat_map(of).flatten()
}

/// The part of `note` at `w`, off its heads: its text, else a leader's line.
fn body_at(note: &TextNote, layout: &TextLayout, w: DVec2, tol: f64) -> Option<Part> {
    if cc_geom::polygon::contains(&layout.outline, w) {
        return Some(Part::Text);
    }
    let on = |a: DVec2, b: DVec2| cc_geom::polygon::closest_on_segment(a, b, w).0.distance(w) <= tol;
    let line = |l| leader_points(layout, l).windows(2).any(|s| on(s[0], s[1]));
    note.leaders.iter().any(line).then_some(Part::All)
}

/// The note or tag and the part of it a drag from `p` takes. What is selected comes
/// first: a note that is not gives way to it, and to the line of another
/// element through its text.
fn part_at(ui: &Ui, state: &AppState, drawing: &Drawing2D, xf: &Xf, p: Pos2) -> Option<(ElementId, Part)> {
    if near_grip(state, xf, p) {
        return None;
    }
    let (w, scale) = (xf.to_world(p), xf.scale.max(1e-9));
    let (grip, tol) = (GRIP_PX / scale, LINE_PX / scale);
    // A finger has more room on the heads of a selected note.
    let wide = if crate::gestures::by_finger(ui.ctx()) { crate::aim::FINGER_PX / scale } else { grip };
    let chosen = |id: &ElementId| state.selection.contains(id);
    let mut notes: Vec<_> = (drawing.hits_at(w, wide).into_iter())
        .filter(|id| !state.project().is_pinned(*id))
        .filter_map(|id| Some((id, item_of(state, drawing, id)?)))
        .collect();
    notes.sort_by_key(|(id, _)| !chosen(id));
    let other = drawing.hit_test(w, tol).filter(|id| !notes.iter().any(|(n, _)| n == id));
    if other.as_ref().is_some_and(chosen) {
        notes.retain(|(id, _)| chosen(id));
    }
    let head = |reach: f64, all: bool| {
        let near = notes.iter().filter(|(id, _)| all || chosen(id)).flat_map(|(id, item)| {
            // Only a selected note shows its bends' grips.
            let takes = |part: &Part| matches!(part, Part::Head(_)) || chosen(id);
            item.points().into_iter().filter(move |(part, _)| takes(part)).map(|(part, at)| (at.distance(w), *id, part))
        });
        near.filter(|(d, ..)| *d <= reach).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, id, part)| (id, part))
    };
    let body = || {
        notes.iter().find_map(|(id, item)| {
            let part = item.body_at(w, tol)?;
            let crossed = part == Part::Text && !chosen(id) && drawing.hit_test_line(w, tol).is_some_and(|o| o != *id);
            // Several selected elements move together.
            let together = chosen(id) && state.selection.len() > 1;
            (!crossed && !together).then_some((*id, part))
        })
    };
    let in_text = || body().filter(|(_, part)| *part == Part::Text);
    head(grip, true).or_else(in_text).or_else(|| head(wide, false)).or_else(body)
}

/// Where `part` of the note goes when it is dragged from `start` to `raw`:
/// heads and bends snap as when they are placed, and to where their leader's
/// line is level or upright on screen (Shift holds them there); the rest moves
/// by round steps, level or upright with Shift, and the text also snaps to
/// where a leader's line is straight.
fn delta(
    ui: &Ui,
    painter: &Painter,
    state: &mut AppState,
    xf: &Xf,
    item: &Item,
    part: Part,
    (start, raw): (DVec2, DVec2),
) -> DVec2 {
    let shift = ui.input(|i| i.modifiers.shift);
    let (r, step) = (SNAP_PX / xf.scale.max(1e-9), round_step(xf.scale));
    let align = state.prefs.snaps.effective().alignment;
    // The screen's axes, in a view turned on it too.
    let turn = state.active_view.and_then(|v| state.project().view(v)).map_or(DVec2::X, cc_views::view_turn);
    let axes = [DVec2::new(turn.x, -turn.y), DVec2::new(turn.y, turn.x)];
    if let Some((_, at)) = item.points().into_iter().find(|(p, _)| *p == part) {
        // The point keeps its place under the pointer.
        let raw = raw + (at - start);
        let mut s = snap_at(state, state.active_level(), raw, None, &[], xf.scale, false);
        if align || shift {
            let drawing = state.active_view.and_then(|v| state.drawing(v));
            let near = drawing.map(|d| d.lines_near(raw, r * 1.5)).unwrap_or_default();
            let lines: Vec<(DVec2, DVec2)> = near.into_iter().map(|(a, b, _)| (a, b)).collect();
            s = straight_with(s, raw, &item.dragged(part, raw - at).joined(part), axes, (r, step), &lines, shift);
        }
        draw_snap(painter, xf, s);
        return s.point - at;
    }
    let mut by = axes.map(|a| (raw - start).dot(a));
    let mut free = [true; 2];
    if shift {
        let still = if by[0].abs() >= by[1].abs() { 1 } else { 0 };
        (by[still], free[still]) = (0.0, false);
    }
    let vector = |by: [f64; 2]| axes[0] * by[0] + axes[1] * by[1];
    // How far the text is from a straight line of one of its leaders, each way.
    let mut off: [Option<(f64, usize)>; 2] = [None; 2];
    if part == Part::Text && align {
        for (i, (from, to)) in item.dragged(part, vector(by)).ties().into_iter().enumerate() {
            let d = axes.map(|a| (to - from).dot(a));
            for (k, other) in [(0, 1), (1, 0)] {
                let nearer = off[k].is_none_or(|(o, _)| d[k].abs() < o.abs());
                if free[k] && d[k].abs() <= r && d[other].abs() > r && nearer {
                    off[k] = Some((d[k], i));
                }
            }
        }
    }
    for (b, o) in by.iter_mut().zip(off) {
        *b = o.map_or((*b / step).round() * step, |(o, _)| *b + o);
    }
    let delta = vector(by);
    let ties = item.dragged(part, delta).ties();
    for (from, to) in off.iter().flatten().filter_map(|(_, i)| ties.get(*i)) {
        draw_snap(painter, xf, aligned(*to, *from));
    }
    delta
}

/// The leader of the note `id` at `p` that the right-click menu can remove:
/// the nearest one, while the note has more than one and is not pinned.
pub fn removable_at(ui: &Ui, state: &AppState, xf: &Xf, id: ElementId, p: Pos2) -> Option<usize> {
    let (note, layout) = removable(state, id)?;
    let (w, scale) = (xf.to_world(p), xf.scale.max(1e-9));
    if cc_geom::polygon::contains(&layout.outline, w) {
        return None;
    }
    let reach = if crate::gestures::by_finger(ui.ctx()) { crate::aim::FINGER_PX } else { GRIP_PX } / scale;
    let distance = |l| {
        let pts = leader_points(&layout, l);
        let to = |s: &[DVec2]| cc_geom::polygon::closest_on_segment(s[0], s[1], w).0.distance(w);
        pts.windows(2).map(to).fold(f64::INFINITY, f64::min)
    };
    let near = note.leaders.iter().map(distance).enumerate().filter(|(_, d)| *d <= reach);
    near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i)
}

/// The note `id`, when one of its leaders can be removed and one stays.
fn removable(state: &AppState, id: ElementId) -> Option<(TextNote, TextLayout)> {
    let e = state.project().element(id).filter(|_| !state.project().is_pinned(id))?;
    let ElementKind::Text(note) = &e.kind else { return None };
    let view = state.active_view.filter(|v| *v == note.view && note.leaders.len() > 1)?;
    let (style, scale) = (NoteStyle::of(state.project(), e.type_id), state.project().view(view)?.scale.max(1));
    Some(((**note).clone(), text_layout(note, (style.size, &style.font), scale)))
}

/// The leader the open right-click menu offers to remove, shown thick.
pub fn paint_menu_leader(painter: &Painter, state: &AppState, xf: &Xf) {
    let Some((id, index)) = state.interaction.leader_menu else { return };
    let Some((note, layout)) = removable(state, id) else { return };
    let Some(leader) = note.leaders.get(index) else { return };
    let pts = leader_points(&layout, leader).into_iter().map(|p| xf.to_screen(p)).collect();
    painter.add(egui::Shape::line(pts, Stroke::new(4.0, HIGHLIGHT)));
}

/// The grips of selected notes' and bar tags' leaders, and their drags by
/// their parts. Returns whether it took the pointer.
pub fn drags(ui: &Ui, resp: &Response, painter: &Painter, state: &mut AppState, xf: &Xf, drawing: &Drawing2D) -> bool {
    if let Some(Drag::Note { id, part, start }) = state.interaction.drag {
        let Some(item) = item_of(state, drawing, id) else {
            state.interaction.drag = None;
            return true;
        };
        let at = resp.interact_pointer_pos().or(resp.hover_pos()).map(|p| xf.to_world(p)).or(state.cursor);
        let new = at.map(|raw| item.dragged(part, delta(ui, painter, state, xf, &item, part, (start, raw))));
        if let Some(new) = &new {
            let mut d = Drawing2D::default();
            new.draw(&mut d);
            let px_per_mm = xf.scale * item.k();
            let opts = PaintOptions { highlight: &BTreeSet::new(), px_per_mm, mono: Some(PREVIEW), only: None };
            paint_drawing(painter, &d, xf, &opts);
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if resp.drag_stopped() {
            state.interaction.drag = None;
            if let Some(new) = new {
                crate::engine_edit::element(state, id, None, |e| new.write(e));
            }
        }
        return true;
    }
    if state.interaction.drag.is_some() {
        return false;
    }
    let stroke = Stroke::new(1.5, HIGHLIGHT);
    for id in state.selection.iter().take(50).filter(|id| !state.project().is_pinned(**id)) {
        let Some(item) = item_of(state, drawing, *id) else { continue };
        for (part, at) in item.points() {
            let c = xf.to_screen(at);
            if matches!(part, Part::Elbow(_)) {
                painter.circle(c, 4.5, Color32::WHITE, stroke);
            } else {
                let r = egui::Rect::from_center_size(c, egui::vec2(9.0, 9.0));
                painter.rect_filled(r, 1.5, Color32::WHITE);
                painter.rect_stroke(r, 1.5, stroke, egui::StrokeKind::Middle);
            }
        }
    }
    // With Ctrl a drag copies, as of any element.
    if ui.input(|i| i.modifiers.command) {
        return false;
    }
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let Some(origin) = ui.input(|i| i.pointer.press_origin()) else { return false };
        let Some((id, part)) = part_at(ui, state, drawing, xf, origin) else { return false };
        state.selection = BTreeSet::from([id]);
        (state.section_selection, state.level_selection) = (None, None);
        state.interaction.drag = Some(Drag::Note { id, part, start: xf.to_world(origin) });
        return true;
    }
    if resp.hover_pos().is_some_and(|p| part_at(ui, state, drawing, xf, p).is_some()) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
    false
}
