//! Section marks in plans, elevations and sections: picked with the Select tool, moved by dragging,
//! their ends and the pieces of a split line dragged by their handles,
//! flipped with Space (through `view_set`). In elevations and sections, where
//! a mark stands upright, a drag moves the section sideways, the handles
//! change the line in that view alone (`section_line_set`) and Tab steps to a
//! line over elements ([`crate::preselect`]). A right click on a
//! head hides it in the view, one where a hidden head was shows it again
//! (`section_heads_hide`), as does the view's menu for the nearest one.

use crate::paint::{HIGHLIGHT, PREVIEW, Xf};
use crate::preselect::Candidate;
use crate::state::AppState;
use crate::t;
use crate::tools::Drag;
use cc_core::grid::BubbleEnds;
use cc_core::{ViewId, ViewKind};
use cc_engine::Ref;
use cc_engine::commands::view_marks::{SectionHeadsHide, SectionLineSet};
use cc_views::{Drawing2D, SectionHandle};
use egui::{Color32, Painter, Pos2, Response, Stroke, Ui};
use glam::DVec2;

/// Screen distance at which a handle is grabbed, points.
const GRIP_PX: f32 = 7.0;

/// The selected section's mark in `drawing`.
fn selected(state: &AppState, drawing: &Drawing2D) -> Option<SectionHandle> {
    let view = state.section_selection?;
    drawing.sections.iter().find(|s| s.view == view).cloned()
}

/// The section mark under `w`. An upright one lies over the model: where its
/// line runs over an element the element is taken, unless the section is
/// already selected; its heads always are.
fn pick<'a>(state: &AppState, drawing: &'a Drawing2D, w: DVec2, tol: f64) -> Option<&'a SectionHandle> {
    let mut free = None;
    drawing.sections.iter().rev().find(|s| {
        s.hits(w, tol)
            && (!s.upright
                || state.section_selection == Some(s.view)
                || s.shown_heads().any(|(_, c)| c.distance(w) <= s.radius + tol)
                || *free.get_or_insert_with(|| drawing.hit_test(w, tol).is_none()))
    })
}

/// The section mark a click takes: in plans the one under `w`, upright ones
/// as the pre-selection says (a head, a line over no element, or the one Tab
/// stepped to).
fn clicked<'a>(state: &AppState, drawing: &'a Drawing2D, w: DVec2, tol: f64) -> Option<&'a SectionHandle> {
    if let Some(Candidate::Section(view)) = state.interaction.tab.current {
        return drawing.sections.iter().find(|s| s.upright && s.view == view);
    }
    drawing.section_at(w, tol).filter(|s| !s.upright)
}

/// The ends of `s` with no head in `view` that its menu can show: those
/// hidden there and, of an upright mark, those its mark type leaves out.
fn missing_heads(state: &AppState, view: ViewId, s: &SectionHandle) -> BubbleEnds {
    let hidden = hidden_heads(state, view, s.view);
    let out = |typed: bool| s.upright && !typed;
    BubbleEnds::at(hidden.at_start() || out(s.typed.at_start()), hidden.at_end() || out(s.typed.at_end()))
}

/// How far a section moves in plan when its mark moves by `delta` in the
/// active view: sideways alone where it stands upright.
pub fn plan_delta(state: &AppState, mark: &SectionHandle, delta: DVec2) -> DVec2 {
    if !mark.upright {
        return delta;
    }
    let view = state.active_view.and_then(|v| state.project().view(v));
    view.and_then(|v| v.projection()).map_or(DVec2::ZERO, |p| p.right * delta.x)
}

/// A section mark's line pieces and head circles in one color.
fn outline(painter: &Painter, xf: &Xf, pieces: &[(DVec2, DVec2)], heads: &[DVec2], radius: f64, color: Color32) {
    let stroke = Stroke::new(2.0, color);
    for &(a, b) in pieces {
        painter.line_segment([xf.to_screen(a), xf.to_screen(b)], stroke);
    }
    for c in heads {
        painter.circle_stroke(xf.to_screen(*c), (radius * xf.scale) as f32, stroke);
    }
}

fn mark_outline(painter: &Painter, xf: &Xf, s: &SectionHandle, color: Color32) {
    let heads: Vec<DVec2> = s.shown_heads().map(|(_, c)| c).collect();
    outline(painter, xf, &s.pieces, &heads, s.radius, color);
}

/// The far clip line of a section, dashed: plans (and their exports) leave
/// it out, so it shows only while the section is selected.
fn far_clip(painter: &Painter, xf: &Xf, state: &AppState, view: ViewId) {
    let Some(ViewKind::Section { start, end, depth, .. }) = state.project().view(view).map(|v| &v.kind) else {
        return;
    };
    let Some((a, b)) = cc_views::section_far_line(*start, *end, *depth) else { return };
    let line = [xf.to_screen(a), xf.to_screen(b)];
    painter.extend(egui::Shape::dashed_line(&line, Stroke::new(1.5, HIGHLIGHT), 6.0, 4.0));
}

/// Where the plan hides heads of the selected section: dashed circles, to
/// be right-clicked to show them again.
fn hidden_outline(painter: &Painter, xf: &Xf, s: &SectionHandle, hidden: BubbleEnds) {
    for (_, c) in with_heads(s, hidden).shown_heads() {
        dashed_circle(painter, xf, c, s.radius, 1.5);
    }
}

fn dashed_circle(painter: &Painter, xf: &Xf, center: DVec2, radius: f64, width: f32) {
    let at = |k: i32| center + DVec2::from_angle(f64::from(k) / 48.0 * std::f64::consts::TAU) * radius;
    let points: Vec<Pos2> = (0..=48).map(|k| xf.to_screen(at(k))).collect();
    painter.extend(egui::Shape::dashed_line(&points, Stroke::new(width, HIGHLIGHT), 4.0, 3.0));
}

/// The mark `s` with heads at `heads` instead of those drawn.
fn with_heads(s: &SectionHandle, heads: BubbleEnds) -> SectionHandle {
    SectionHandle { heads, ..s.clone() }
}

/// The mark as it would be with other ends.
fn preview(painter: &Painter, xf: &Xf, s: &SectionHandle, start: DVec2, end: DVec2, segments: Option<[f64; 2]>) {
    let pieces = cc_views::section_pieces(start, end, segments, s.head);
    let heads: Vec<DVec2> = s.shown_heads().map(|(at_start, _)| if at_start { start } else { end }).collect();
    outline(painter, xf, &pieces, &heads, s.radius, PREVIEW);
}

/// Where the piece of a split line next to one head ends, `t` from that
/// head along the line: kept off the head and short of the other piece.
fn segment_length(s: &SectionHandle, at_start: bool, p: DVec2) -> f64 {
    let (head, other) = if at_start { (s.start, s.end) } else { (s.end, s.start) };
    let dir = (other - head).normalize_or_zero();
    let length = head.distance(other);
    let other_piece = s.segments.map_or(0.0, |[a, b]| if at_start { b } else { a });
    let max = (length - other_piece).max(s.head);
    (p - head).dot(dir).clamp(s.head, max.min(cc_core::MAX_SECTION_SEGMENT))
}

/// A double click on a section mark or an elevation marker opens its view
/// (also when it follows a click so closely that it counts as a triple one).
/// Returns whether it did.
pub fn open(resp: &Response, state: &mut AppState, xf: &Xf, drawing: &Drawing2D) -> bool {
    if !(resp.double_clicked() || resp.triple_clicked()) {
        return false;
    }
    let aimed = resp.hover_pos().map(|p| xf.to_world(crate::aim::at(&resp.ctx, state, drawing, xf, p)));
    let Some(p) = aimed else { return false };
    let tol = 5.0 / xf.scale.max(1e-9);
    let view = pick(state, drawing, p, tol).map(|h| h.view).or_else(|| drawing.mark_at(p).map(|m| m.view));
    let Some(view) = view.filter(|v| state.project().view(*v).is_some()) else { return false };
    state.interaction.drag = None;
    state.open_view(view);
    true
}

/// Section marks under the Select tool. Returns `true` when they
/// took the pointer this frame (the element selection is left alone).
pub fn select(ui: &Ui, resp: &Response, painter: &Painter, state: &mut AppState, xf: &Xf, drawing: &Drawing2D) -> bool {
    if drawing.sections.is_empty() && !matches!(state.interaction.drag, Some(Drag::Section { .. })) {
        if resp.clicked() || resp.drag_started() {
            state.section_selection = None;
        }
        return false;
    }
    let raw = resp.hover_pos().map(|p| xf.to_world(p));
    // What a click takes, with more room for a finger (not for its drags).
    let aimed = resp.hover_pos().map(|p| xf.to_world(crate::aim::at(ui.ctx(), state, drawing, xf, p)));
    let tol = 5.0 / xf.scale;
    let shift = ui.input(|i| i.modifiers.shift);
    let current = selected(state, drawing);
    let idle = state.interaction.drag.is_none();

    // The selected mark and its handles: squares at the ends, circles where
    // the pieces of a split line end.
    let mut grips: Vec<(Pos2, Drag)> = Vec::new();
    if let Some(s) = &current {
        mark_outline(painter, xf, s, HIGHLIGHT);
        if !s.upright {
            far_clip(painter, xf, state, s.view);
        }
        if let Some(plan) = state.active_view {
            hidden_outline(painter, xf, s, missing_heads(state, plan, s));
        }
        if idle {
            for (at_start, at, fixed) in [(true, s.start, s.end), (false, s.end, s.start)] {
                let p = xf.to_screen(at);
                let r = egui::Rect::from_center_size(p, egui::vec2(9.0, 9.0));
                painter.rect_filled(r, 1.5, Color32::WHITE);
                painter.rect_stroke(r, 1.5, Stroke::new(1.5, HIGHLIGHT), egui::StrokeKind::Middle);
                grips.push((p, Drag::Section { view: s.view, part: Part::End { at_start, fixed }, start: at }));
            }
            for (at_start, at) in s.segment_ends().into_iter().flat_map(|[a, b]| [(true, a), (false, b)]) {
                let p = xf.to_screen(at);
                painter.circle(p, 4.5, Color32::WHITE, Stroke::new(1.5, HIGHLIGHT));
                grips.push((p, Drag::Section { view: s.view, part: Part::Segment { at_start }, start: at }));
            }
        }
    }
    let grip_at = |p: Pos2| grips.iter().find(|(at, _)| at.distance(p) <= GRIP_PX).map(|(_, d)| d.clone());

    // Pre-selection highlight.
    if idle
        && let Some(h) = aimed.and_then(|p| clicked(state, drawing, p, tol))
        && Some(h.view) != state.section_selection
    {
        mark_outline(painter, xf, h, HIGHLIGHT.gamma_multiply(0.7));
    }
    if idle && resp.hover_pos().and_then(grip_at).is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }

    if resp.drag_started_by(egui::PointerButton::Primary) {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
        let w = xf.to_world(origin);
        if let Some(drag) = grip_at(origin) {
            state.interaction.drag = Some(drag);
            return true;
        }
        // Also the one Tab stepped to.
        let stepped = || clicked(state, drawing, w, tol).filter(|_| state.interaction.tab.stepped().is_some());
        if let Some(h) = pick(state, drawing, w, tol).or_else(stepped) {
            state.section_selection = Some(h.view);
            state.level_selection = None;
            state.selection.clear();
            state.interaction.drag = Some(Drag::Section { view: h.view, part: Part::Body, start: w });
            return true;
        }
        state.section_selection = None;
        return false;
    }

    if let Some(Drag::Section { view, part, start }) = state.interaction.drag.clone() {
        let Some(s) = drawing.sections.iter().find(|s| s.view == view).cloned() else {
            state.interaction.drag = None;
            return true;
        };
        let level = state.active_view.and_then(|v| state.project().view(v)).and_then(|v| v.level());
        // An upright mark is moved by its ends too, when they are dragged sideways.
        let sideways = raw.or(state.cursor).is_some_and(|p| (p.x - start.x).abs() > (p.y - start.y).abs());
        let part = match part {
            Part::End { .. } if s.upright && sideways => Part::Body,
            part => part,
        };
        // Where the drag would leave the section.
        let mut moved: Option<(DVec2, DVec2, Option<[f64; 2]>)> = None;
        if let Some(raw) = raw.or(state.cursor) {
            match part {
                Part::Body => {
                    let mut d = raw - start;
                    if s.upright {
                        d.y = 0.0;
                    } else if shift {
                        d = if d.x.abs() >= d.y.abs() { DVec2::new(d.x, 0.0) } else { DVec2::new(0.0, d.y) };
                    }
                    let step = crate::tools::round_step(xf.scale);
                    let d = (d / step).round() * step;
                    preview(painter, xf, &s, s.start + d, s.end + d, s.segments);
                    crate::tools::label(
                        painter,
                        xf.to_screen(raw),
                        format!("{} {}", t!("label-move"), cc_views::format::length(d.length())),
                    );
                    moved = (d.length() > 1e-6).then_some((s.start + d, s.end + d, s.segments));
                }
                Part::End { at_start, fixed } if s.upright => {
                    let p = DVec2::new(fixed.x, end_height(drawing, &s, at_start, raw.y, xf.scale));
                    let (a, b) = if at_start { (p, fixed) } else { (fixed, p) };
                    preview(painter, xf, &s, a, b, s.segments);
                    crate::tools::label(painter, xf.to_screen(raw), cc_views::format::length(a.distance(b)));
                    moved = (b.y - a.y > 2.0 * s.head).then_some((a, b, s.segments));
                }
                Part::End { at_start, fixed } => {
                    // Shift holds the end on the section's own line, as a wall's:
                    // the line only gets longer or shorter and the cut stays in its plane.
                    let moving = if at_start { s.start } else { s.end };
                    let line = if shift { (moving - fixed).try_normalize() } else { None };
                    let free_lock = shift && line.is_none();
                    let snap = crate::tools::snap_at(state, level, raw, Some(fixed), &[], xf.scale, free_lock);
                    let snap = match line {
                        Some(dir) => crate::tools::along_line(snap, fixed, dir, crate::tools::round_step(xf.scale)),
                        None => snap,
                    };
                    crate::tools::draw_snap(painter, xf, snap);
                    let (a, b) = if at_start { (snap.point, fixed) } else { (fixed, snap.point) };
                    preview(painter, xf, &s, a, b, s.segments);
                    crate::tools::temp_dimension(painter, xf, fixed, snap.point, None, None, 0.0);
                    moved = (a.distance(b) > 0.1).then_some((a, b, s.segments));
                }
                Part::Segment { at_start } => {
                    let t = segment_length(&s, at_start, raw);
                    let [s0, s1] = s.segments.unwrap_or_default();
                    let segments = if at_start { [t, s1] } else { [s0, t] };
                    preview(painter, xf, &s, s.start, s.end, Some(segments));
                    let head = if at_start { s.start } else { s.end };
                    crate::tools::label(
                        painter,
                        xf.to_screen(raw),
                        cc_views::format::length(head.distance(raw).min(t)),
                    );
                    moved = Some((s.start, s.end, Some(segments)));
                }
            }
        }
        if resp.drag_stopped() {
            state.interaction.drag = None;
            match moved {
                Some((a, b, segments)) if s.upright => {
                    let drawn_in = state.active_view.unwrap_or(view);
                    match part {
                        Part::Body => {
                            let delta = plan_delta(state, &s, a - s.start);
                            move_by(state, view, None, delta)
                        }
                        Part::End { at_start: true, .. } => {
                            set_line(state, drawn_in, view, |l| l.start = Some(Some(a.y)))
                        }
                        Part::End { .. } => set_line(state, drawn_in, view, |l| l.end = Some(Some(b.y))),
                        Part::Segment { .. } => set_line(state, drawn_in, view, |l| l.segments = Some(segments)),
                    };
                }
                Some((a, b, segments)) => set(state, view, a, b, segments),
                None => {}
            }
        }
        return true;
    }

    if resp.clicked() {
        if let Some(h) = aimed.and_then(|p| clicked(state, drawing, p, tol)) {
            state.section_selection = Some(h.view);
            state.interaction.tab.cycle = None;
            state.level_selection = None;
            state.selection.clear();
            return true;
        }
        state.section_selection = None;
    }
    false
}

/// The height an upright mark's end is dragged to: in line with another
/// mark's same end near it, else a round one, past the view's crop too (but
/// inside its annotation crop).
fn end_height(drawing: &Drawing2D, s: &SectionHandle, at_start: bool, y: f64, scale: f64) -> f64 {
    let others = drawing.sections.iter().filter(|o| o.upright && o.view != s.view);
    let near = others.map(|o| if at_start { o.start.y } else { o.end.y }).min_by(|a, b| {
        let off = |v: &f64| (v - y).abs();
        off(a).total_cmp(&off(b))
    });
    let step = crate::tools::round_step(scale);
    let y = near.filter(|v| (v - y).abs() * scale <= 8.0).unwrap_or((y / step).round() * step);
    s.room.map_or(y, |(low, high)| y.max(low).min(high))
}

/// Change how `view` draws the upright mark of `section`. Returns whether it did.
fn set_line(state: &mut AppState, view: ViewId, section: ViewId, change: impl FnOnce(&mut SectionLineSet)) -> bool {
    let (view, section) = (Ref::Id(view.0), Ref::Id(section.0));
    let mut command = SectionLineSet { view, section, start: None, end: None, segments: None, heads: None };
    change(&mut command);
    crate::actions::run_command(state, command).is_some()
}

/// What a drag of a section mark holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Part {
    /// The whole mark, moved.
    Body,
    /// One end; `fixed` is the other.
    End { at_start: bool, fixed: DVec2 },
    /// The inner end of a split line's piece next to the start or the end.
    Segment { at_start: bool },
}

/// Move section `view` by `delta` in plan, merged with the last edit of the
/// same `key`. Returns whether it did.
pub fn move_by(state: &mut AppState, view: ViewId, key: Option<u64>, delta: DVec2) -> bool {
    crate::engine_edit::view(state, view, key, |x| {
        if let ViewKind::Section { start, end, .. } = &mut x.kind {
            *start += delta;
            *end += delta;
        }
    })
}

fn set(state: &mut AppState, view: ViewId, a: DVec2, b: DVec2, new_segments: Option<[f64; 2]>) {
    crate::engine_edit::view(state, view, None, |x| {
        if let ViewKind::Section { start, end, segments, .. } = &mut x.kind {
            (*start, *end, *segments) = (a, b, new_segments);
        }
    });
}

/// The section whose mark a right click at `w` in `plan` falls on, and its
/// head there (whether the start's): on a head, or, where no element is or
/// the section is selected, where a hidden head was or on the line. A finger
/// (`finger`) also takes the nearest head beside it; `aimed` is where it
/// points among the lines (see [`crate::aim`]).
pub fn menu_at(
    state: &AppState,
    plan: ViewId,
    drawing: &Drawing2D,
    w: DVec2,
    aimed: DVec2,
    xf: &Xf,
    finger: bool,
) -> Option<(ViewId, Option<bool>)> {
    let tol = 5.0 / xf.scale.max(1e-9);
    let stepped = match state.interaction.tab.stepped() {
        Some(Candidate::Section(view)) => Some(*view),
        // Tab stepped to an element: its own menu.
        Some(_) => return None,
        None => None,
    };
    let head = drawing
        .sections
        .iter()
        .rev()
        .filter(|s| stepped.is_none_or(|v| v == s.view))
        .find_map(|s| s.head_at(w, 0.0).map(|start| (s.view, Some(start))));
    let beside = || {
        let marks = drawing.sections.iter().filter(|s| stepped.is_none_or(|v| v == s.view));
        let heads = marks.flat_map(|s| s.shown_heads().map(|(start, c)| (c.distance(w) - s.radius, s.view, start)));
        let near = heads.filter(|(gap, ..)| *gap <= crate::aim::FINGER_PX / xf.scale.max(1e-9));
        near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, view, start)| (view, Some(start)))
    };
    head.or_else(|| if finger { beside() } else { None }).or_else(|| {
        let w = aimed;
        let free = drawing.hit_test(w, tol).is_none();
        let open = |s: &&SectionHandle| match stepped {
            Some(v) => v == s.view,
            None => free || state.section_selection == Some(s.view),
        };
        let hidden = drawing.sections.iter().rev().filter(open).find_map(|s| {
            let selected = state.section_selection == Some(s.view);
            let heads = if selected { missing_heads(state, plan, s) } else { hidden_heads(state, plan, s.view) };
            with_heads(s, heads).head_at(w, tol).map(|start| (s.view, Some(start)))
        });
        hidden.or_else(|| drawing.sections.iter().rev().filter(open).find(|s| s.hits(w, tol)).map(|s| (s.view, None)))
    })
}

/// A hidden head the menus offer to show again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HiddenHead {
    section: ViewId,
    /// At the line's start (else its end).
    start: bool,
    at: DVec2,
    radius: f64,
    /// The view hides the section's whole mark.
    mark: bool,
    /// The section's mark type draws none there.
    left_out: bool,
    /// Only the mark's own menu offers it: the view hides no head there.
    own: bool,
}

/// The section heads `view` hides, where its `drawing` would show them: a
/// whole mark hidden counts with both its heads, and an upright one with
/// those its mark type leaves out.
pub fn hidden_in(state: &AppState, view: ViewId, drawing: &Drawing2D) -> Vec<HiddenHead> {
    let graphics = state.project().view(view).map(|v| &v.graphics);
    let marks = drawing.sections.iter().chain(&drawing.hidden_sections);
    marks
        .flat_map(|s| {
            let (hidden, missing) = (hidden_heads(state, view, s.view), missing_heads(state, view, s));
            let mark = graphics.is_some_and(|g| g.hidden_marks.contains(&s.view));
            let ends = [
                (true, s.start, missing.at_start(), hidden.at_start(), s.typed.at_start()),
                (false, s.end, missing.at_end(), hidden.at_end(), s.typed.at_end()),
            ];
            let ends = ends.into_iter().filter(move |(_, _, gone, ..)| *gone || mark);
            ends.map(move |(start, at, _, hidden, typed)| HiddenHead {
                section: s.view,
                start,
                at,
                radius: s.radius,
                mark,
                left_out: s.upright && !typed,
                own: s.upright && !typed && !hidden,
            })
        })
        .collect()
}

/// The section head hidden in `view` nearest to where its menu was opened
/// (`Interaction::menu_at`, when `Interaction::hidden_section_heads` were
/// found), of `section` alone when given.
pub fn hidden_head(state: &AppState, view: ViewId, section: Option<ViewId>) -> Option<HiddenHead> {
    let i = &state.interaction;
    let (_, heads) = i.hidden_section_heads.as_ref().filter(|(v, _)| *v == view)?;
    let from = i.menu_at.unwrap_or_default();
    let heads = heads.iter().filter(|h| section.map_or(!h.own, |s| s == h.section)).copied();
    heads.min_by(|a, b| a.at.distance(from).total_cmp(&b.at.distance(from)))
}

/// Show `head` again in `plan` (with its section's mark when that is hidden
/// whole), and no other, in one undo step.
pub fn show_head(state: &mut AppState, plan: ViewId, head: HiddenHead) {
    let hidden = hidden_heads(state, plan, head.section);
    let mut first = None;
    let mut done = |state: &mut AppState, did: bool| {
        if did && first.is_none() {
            first = Some(state.session.doc.history_mark());
        }
    };
    if head.mark {
        let did = set_mark_hidden(state, plan, head.section, false);
        done(state, did);
    }
    let left = BubbleEnds::at(hidden.at_start() && !head.start, hidden.at_end() && head.start);
    if left != hidden {
        let did = hide_heads(state, plan, head.section, left);
        done(state, did);
    }
    if head.left_out {
        let view = state.project().view(plan);
        let more = view.and_then(|v| v.section_lines.get(&head.section)?.heads).unwrap_or(BubbleEnds::None);
        let more = BubbleEnds::at(more.at_start() || head.start, more.at_end() || !head.start);
        let did = set_line(state, plan, head.section, |l| l.heads = Some(more.code().into()));
        done(state, did);
    }
    if let Some(mark) = first {
        state.session.doc.fold_since(mark);
    }
}

/// While a right-click menu offers to show a hidden head of `plan`: a dashed
/// circle where it is.
pub fn paint_hidden_head(painter: &Painter, xf: &Xf, state: &AppState, plan: ViewId) {
    let i = &state.interaction;
    let section = match i.section_menu {
        Some((p, section, _)) if p == plan => Some(section),
        _ if i.element_menu == Some(plan) => None,
        _ => return,
    };
    if let Some(head) = hidden_head(state, plan, section) {
        dashed_circle(painter, xf, head.at, head.radius, 2.5);
    }
}

/// Hide the whole mark of `section` in `plan`, or show it again. Returns
/// whether it did.
fn set_mark_hidden(state: &mut AppState, plan: ViewId, section: ViewId, hidden: bool) -> bool {
    let ids = vec![section.0];
    let command = cc_engine::commands::graphics::ElementHideInView { view: Ref::Id(plan.0), ids, hidden };
    crate::actions::run_command(state, command).is_some()
}

/// Which heads of `section` are hidden in `plan`.
fn hidden_heads(state: &AppState, plan: ViewId, section: ViewId) -> BubbleEnds {
    let view = state.project().view(plan);
    view.and_then(|v| v.hidden_section_heads.get(&section).copied()).unwrap_or(BubbleEnds::None)
}

fn hide_heads(state: &mut AppState, plan: ViewId, section: ViewId, ends: BubbleEnds) -> bool {
    let (plan, section) = (Ref::Id(plan.0), Ref::Id(section.0));
    crate::actions::run_command(state, SectionHeadsHide { plan, section, ends: ends.code().into() }).is_some()
}

/// The context menu of the section mark a right click picked
/// (`Interaction::section_menu`), on the canvas's response: hide the head
/// clicked, show again the hidden one nearest to the click, or hide the whole
/// mark in the plan (show it, when Reveal Hidden let one pick a hidden one).
pub fn menu(resp: &Response, state: &mut AppState) {
    let Some((plan, section, head)) = state.interaction.section_menu else { return };
    let hidden = hidden_heads(state, plan, section);
    let mark_hidden = state.project().view(plan).is_some_and(|v| v.graphics.hidden_marks.contains(&section));
    let nearest = hidden_head(state, plan, Some(section)).filter(|_| !mark_hidden);
    let (mut heads, mut show, mut toggle_mark) = (None, None, false);
    // Not a head the view leaves out.
    let gone = |start: bool| {
        let listed = state.interaction.hidden_section_heads.iter().flat_map(|(_, heads)| heads);
        listed.filter(|h| h.section == section).any(|h| h.start == start)
    };
    let drawn = head.filter(|start| !gone(*start));
    let open = resp.context_menu(|ui| {
        if let Some(start) = drawn
            && ui.button(t!("menu-hide-section-head")).clicked()
        {
            heads = Some(BubbleEnds::at(hidden.at_start() || start, hidden.at_end() || !start));
            ui.close();
        }
        if ui.add_enabled(nearest.is_some(), egui::Button::new(t!("menu-show-section-head"))).clicked() {
            show = nearest;
            ui.close();
        }
        ui.separator();
        let label = if mark_hidden { t!("action-unhide-in-view") } else { t!("action-hide-in-view") };
        if ui.button(label).clicked() {
            toggle_mark = true;
            ui.close();
        }
    });
    if open.is_none() && !resp.secondary_clicked() {
        state.interaction.section_menu = None;
    }
    if let Some(ends) = heads {
        hide_heads(state, plan, section, ends);
    }
    if let Some(head) = show {
        show_head(state, plan, head);
    }
    if toggle_mark && set_mark_hidden(state, plan, section, !mark_hidden) && !mark_hidden {
        state.section_selection = None;
    }
}

/// Turn the selected section to look the other way (Space).
pub fn flip(state: &mut AppState) -> bool {
    let Some(view) = state.section_selection else { return false };
    // A callout's detail view follows its parent section.
    if state.project().view(view).is_none_or(|v| v.is_detail()) {
        return false;
    }
    let done = crate::engine_edit::view(state, view, None, |x| {
        x.kind.flip_section();
    });
    if done {
        // The line's start and end changed places: the heads plans hide stay where
        // they are (upright marks always start at the bottom).
        let mark = state.session.doc.history_mark();
        let plans = state.project().views.values().filter(|v| v.is_plan());
        let hidden = plans.filter_map(|v| Some((v.id, *v.hidden_section_heads.get(&view)?)));
        let hidden: Vec<_> = hidden.filter(|(_, ends)| ends.reversed() != *ends).collect();
        for (plan, ends) in hidden {
            hide_heads(state, plan, view, ends.reversed());
        }
        state.session.doc.fold_since(mark);
        state.message = t!("msg-section-flipped");
    }
    done
}

/// Split the section's line (a piece next to each head, a quarter of it
/// long), or draw it whole again.
pub fn set_split(state: &mut AppState, view: ViewId, split: bool) {
    crate::engine_edit::view(state, view, None, |x| {
        if let ViewKind::Section { start, end, segments, .. } = &mut x.kind {
            let quarter = (start.distance(*end) * 0.25).min(cc_core::MAX_SECTION_SEGMENT);
            *segments = split.then_some([quarter, quarter]);
        }
    });
}
