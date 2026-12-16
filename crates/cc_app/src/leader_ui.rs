//! Text notes dragged by their parts with the Select tool, in every 2D view
//! that holds them: the head of a leader alone, the text alone (its leaders
//! stay on what they point at), or by a leader's line all of it. The bend of
//! a selected note's leader has a grip too.

use crate::paint::{HIGHLIGHT, PREVIEW, PaintOptions, Xf, paint_drawing};
use crate::state::AppState;
use crate::tools::{Drag, draw_snap, near_grip, round_step, snap_at};
use cc_core::{ElementId, ElementKind, TextNote};
use cc_views::Drawing2D;
use cc_views::notes::{NoteStyle, TextLayout, draw_note, leader_points, text_layout};
use egui::{Color32, Painter, Pos2, Response, Stroke, Ui};
use glam::DVec2;
use std::collections::BTreeSet;

/// How near its point a leader's head or bend is grabbed, points.
const GRIP_PX: f64 = 7.0;

/// How near a leader's line it is grabbed, points.
const LINE_PX: f64 = 5.0;

/// What a drag of a note holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The head of its `n`-th leader.
    Head(usize),
    /// The bend of its `n`-th leader.
    Elbow(usize),
    Text,
    /// A leader's line: the whole note.
    All,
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

/// The note `id` of the active view, how its text is written and the view's scale.
fn note_of(state: &AppState, id: ElementId) -> Option<(TextNote, NoteStyle, u32)> {
    let e = state.project().element(id)?;
    let ElementKind::Text(note) = &e.kind else { return None };
    let view = state.active_view.filter(|v| *v == note.view)?;
    Some(((**note).clone(), NoteStyle::of(state.project(), e.type_id), state.project().view(view)?.scale.max(1)))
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

/// The note and the part of it a drag from `p` takes. What is selected comes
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
        .filter_map(|id| Some((id, note_of(state, id)?)))
        .collect();
    notes.sort_by_key(|(id, _)| !chosen(id));
    let other = drawing.hit_test(w, tol).filter(|id| !notes.iter().any(|(n, _)| n == id));
    if other.as_ref().is_some_and(chosen) {
        notes.retain(|(id, _)| chosen(id));
    }
    let head = |reach: f64, all: bool| {
        let near = notes.iter().filter(|(id, _)| all || chosen(id)).flat_map(|(id, (note, ..))| {
            // Only a selected note shows its bends' grips.
            let takes = |part: &Part| matches!(part, Part::Head(_)) || chosen(id);
            points(note).filter(move |(part, _)| takes(part)).map(|(part, at)| (at.distance(w), *id, part))
        });
        near.filter(|(d, ..)| *d <= reach).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, id, part)| (id, part))
    };
    let body = || {
        notes.iter().find_map(|(id, (note, style, scale))| {
            let part = body_at(note, &text_layout(note, (style.size, &style.font), *scale), w, tol)?;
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
    note: &TextNote,
    part: Part,
    (start, raw): (DVec2, DVec2),
) -> DVec2 {
    let shift = ui.input(|i| i.modifiers.shift);
    if let Some((_, at)) = points(note).find(|(p, _)| *p == part) {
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

/// The grips of selected notes' leaders, and the drags of notes by their
/// parts. Returns whether it took the pointer.
pub fn drags(ui: &Ui, resp: &Response, painter: &Painter, state: &mut AppState, xf: &Xf, drawing: &Drawing2D) -> bool {
    if let Some(Drag::Note { id, part, start }) = state.interaction.drag {
        let Some((note, style, scale)) = note_of(state, id) else {
            state.interaction.drag = None;
            return true;
        };
        let at = resp.interact_pointer_pos().or(resp.hover_pos()).map(|p| xf.to_world(p)).or(state.cursor);
        let new = at.map(|raw| dragged(&note, part, delta(ui, painter, state, xf, &note, part, (start, raw))));
        if let Some(new) = &new {
            let mut d = Drawing2D::default();
            draw_note(&mut d, new, &style, scale, None);
            let px_per_mm = xf.scale * f64::from(scale) / 1000.0;
            let opts = PaintOptions { highlight: &BTreeSet::new(), px_per_mm, mono: Some(PREVIEW), only: None };
            paint_drawing(painter, &d, xf, &opts);
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if resp.drag_stopped() {
            state.interaction.drag = None;
            if let Some(new) = new {
                crate::engine_edit::element(state, id, None, |e| {
                    if let ElementKind::Text(n) = &mut e.kind {
                        **n = new;
                    }
                });
            }
        }
        return true;
    }
    if state.interaction.drag.is_some() {
        return false;
    }
    let stroke = Stroke::new(1.5, HIGHLIGHT);
    for id in state.selection.iter().take(50).filter(|id| !state.project().is_pinned(**id)) {
        let Some((note, ..)) = note_of(state, *id) else { continue };
        for (part, at) in points(&note) {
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
