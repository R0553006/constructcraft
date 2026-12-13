//! Section marks in plans: picked with the Select tool, moved by dragging,
//! their ends and the pieces of a split line dragged by their handles,
//! flipped with Space (through `view_set`). A right click on a head hides
//! it in the plan (`section_heads_hide`).

use crate::paint::{HIGHLIGHT, PREVIEW, Xf};
use crate::state::AppState;
use crate::t;
use crate::tools::Drag;
use cc_core::grid::BubbleEnds;
use cc_core::{ViewId, ViewKind};
use cc_engine::Ref;
use cc_engine::commands::view_marks::SectionHeadsHide;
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
    let Some(p) = resp.hover_pos().map(|p| xf.to_world(p)) else { return false };
    let tol = 5.0 / xf.scale.max(1e-9);
    let view = drawing.section_at(p, tol).map(|h| h.view).or_else(|| drawing.mark_at(p).map(|m| m.view));
    let Some(view) = view.filter(|v| state.project().view(*v).is_some()) else { return false };
    state.interaction.drag = None;
    state.open_view(view);
    true
}

/// Section marks under the Select tool in a plan. Returns `true` when they
/// took the pointer this frame (the element selection is left alone).
pub fn select(ui: &Ui, resp: &Response, painter: &Painter, state: &mut AppState, xf: &Xf, drawing: &Drawing2D) -> bool {
    if drawing.sections.is_empty() && !matches!(state.interaction.drag, Some(Drag::Section { .. })) {
        if resp.clicked() || resp.drag_started() {
            state.section_selection = None;
        }
        return false;
    }
    let raw = resp.hover_pos().map(|p| xf.to_world(p));
    let tol = 5.0 / xf.scale;
    let shift = ui.input(|i| i.modifiers.shift);
    let current = selected(state, drawing);
    let idle = state.interaction.drag.is_none();

    // The selected mark and its handles: squares at the ends, circles where
    // the pieces of a split line end.
    let mut grips: Vec<(Pos2, Drag)> = Vec::new();
    if let Some(s) = &current {
        mark_outline(painter, xf, s, HIGHLIGHT);
        far_clip(painter, xf, state, s.view);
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
        && let Some(h) = raw.and_then(|p| drawing.section_at(p, tol))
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
        if let Some(h) = drawing.section_at(w, tol) {
            state.section_selection = Some(h.view);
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
        // Where the drag would leave the section.
        let mut moved: Option<(DVec2, DVec2, Option<[f64; 2]>)> = None;
        if let Some(raw) = raw.or(state.cursor) {
            match part {
                Part::Body => {
                    let mut d = raw - start;
                    if shift {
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
            if let Some((a, b, segments)) = moved {
                set(state, view, a, b, segments);
            }
        }
        return true;
    }

    if resp.clicked() {
        if let Some(h) = raw.and_then(|p| drawing.section_at(p, tol)) {
            state.section_selection = Some(h.view);
            state.selection.clear();
            return true;
        }
        state.section_selection = None;
    }
    false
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

fn set(state: &mut AppState, view: ViewId, a: DVec2, b: DVec2, new_segments: Option<[f64; 2]>) {
    crate::engine_edit::view(state, view, None, |x| {
        if let ViewKind::Section { start, end, segments, .. } = &mut x.kind {
            (*start, *end, *segments) = (a, b, new_segments);
        }
    });
}

/// The section whose mark a right click at `w` falls on, and its head there
/// (whether the start's): on a head, or on the line where no element is.
pub fn menu_at(drawing: &Drawing2D, w: DVec2, xf: &Xf) -> Option<(ViewId, Option<bool>)> {
    let tol = 5.0 / xf.scale.max(1e-9);
    let head = drawing.sections.iter().rev().find_map(|s| s.head_at(w, 0.0).map(|start| (s.view, Some(start))));
    let line = || drawing.section_at(w, tol).filter(|_| drawing.hit_test(w, tol).is_none()).map(|s| (s.view, None));
    head.or_else(line)
}

/// Which heads of `section` are hidden in `plan`.
fn hidden_heads(state: &AppState, plan: ViewId, section: ViewId) -> BubbleEnds {
    let view = state.project().view(plan);
    view.and_then(|v| v.hidden_section_heads.get(&section).copied()).unwrap_or(BubbleEnds::None)
}

fn hide_heads(state: &mut AppState, plan: ViewId, section: ViewId, ends: BubbleEnds) {
    let (plan, section) = (Ref::Id(plan.0), Ref::Id(section.0));
    crate::actions::run_command(state, SectionHeadsHide { plan, section, ends: ends.code().into() });
}

/// The context menu of the section mark a right click picked
/// (`Interaction::section_menu`), on the canvas's response: hide the head
/// clicked, show the hidden ones again, or hide the whole mark in the plan.
pub fn menu(resp: &Response, state: &mut AppState) {
    let Some((plan, section, head)) = state.interaction.section_menu else { return };
    let hidden = hidden_heads(state, plan, section);
    let (mut heads, mut hide_mark) = (None, false);
    let open = resp.context_menu(|ui| {
        if let Some(start) = head
            && ui.button(t!("menu-hide-section-head")).clicked()
        {
            heads = Some(BubbleEnds::at(hidden.at_start() || start, hidden.at_end() || !start));
            ui.close();
        }
        let show = egui::Button::new(t!("menu-show-section-heads"));
        if ui.add_enabled(hidden != BubbleEnds::None, show).clicked() {
            heads = Some(BubbleEnds::None);
            ui.close();
        }
        ui.separator();
        if ui.button(t!("action-hide-in-view")).clicked() {
            hide_mark = true;
            ui.close();
        }
    });
    if open.is_none() && !resp.secondary_clicked() {
        state.interaction.section_menu = None;
    }
    if let Some(ends) = heads {
        hide_heads(state, plan, section, ends);
    }
    if hide_mark {
        let command = cc_engine::commands::graphics::ElementHideInView {
            view: Ref::Id(plan.0),
            ids: vec![section.0],
            hidden: true,
        };
        if crate::actions::run_command(state, command).is_some() {
            state.section_selection = None;
        }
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
        // The line's start and end changed places: the heads hidden stay where they are.
        let mark = state.session.doc.history_mark();
        let hidden = state.project().views.values().filter_map(|v| Some((v.id, *v.hidden_section_heads.get(&view)?)));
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
