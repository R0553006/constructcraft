//! Text notes and bar tags dragged by their parts with the Select tool, in
//! every 2D view that holds them: the head of a leader alone, the text alone
//! (its leaders stay on what they point at), or by a leader's line all of
//! it. The bend of a selected note's leader has a grip too.

use crate::paint::{HIGHLIGHT, PREVIEW, PaintOptions, Xf, paint_drawing};
use crate::state::AppState;
use crate::tools::{Drag, draw_snap, near_grip, round_step, snap_at};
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
/// heads and bends snap as when they are placed, the rest moves by round steps.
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
    if let Some((_, at)) = item.points().into_iter().find(|(p, _)| *p == part) {
        // The point keeps its place under the pointer.
        let s = snap_at(state, state.active_level(), raw + (at - start), None, &[], xf.scale, shift);
        draw_snap(painter, xf, s);
        return s.point - at;
    }
    let mut d = raw - start;
    if shift {
        d = if d.x.abs() >= d.y.abs() { DVec2::new(d.x, 0.0) } else { DVec2::new(0.0, d.y) };
    }
    let step = round_step(xf.scale);
    (d / step).round() * step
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
