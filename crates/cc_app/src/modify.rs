//! Transform tools on the selection: move, copy, rotate, mirror (picking a
//! line or drawing the axis) and linear array. Each works in plan views,
//! previews the result as a ghost of the selection's linework and applies
//! in one undo step.

use crate::paint::{PREVIEW, PaintOptions, Xf, paint_drawing};
use crate::state::AppState;
use crate::t;
use crate::tools::{Tool, draw_snap, label, move_elements, snap_at, temp_dimension};
use cc_core::wall_ops::Path;
use cc_core::{ElementId, ElementKind, LevelId, PlanTransform};
use cc_engine::align::AlignLine;
use cc_engine::commands::modify as cmd;
use cc_views::{Drawing2D, Prim, SectionHandle, format};
use egui::{Key, Painter, Response, Stroke, Ui};
use glam::DVec2;
use std::collections::BTreeSet;

/// Options of the transform tools, kept between uses.
#[derive(Debug, Clone)]
pub struct ModifyOptions {
    /// Copy keeps placing copies from the same base point.
    pub multiple: bool,
    /// Rotate and mirror make a copy instead of moving.
    pub rotate_copy: bool,
    pub mirror_copy: bool,
    /// Number of items in an array, including the original.
    pub count: u32,
    /// Angle typed in the options bar, degrees.
    pub angle: f64,
    /// Offset distance, meters.
    pub offset: f64,
    /// Elevation of the next terrain point a sketch places, meters above
    /// the level (kept from one sketch to the next).
    pub point_elevation: f64,
    /// Elevation of the next building pad sketched, meters above the level.
    pub pad_elevation: f64,
    /// The face of the walls a sketch's *From Walls* follows (`None`: the
    /// outside finish faces, the inside ones for ceilings).
    pub wall_face: Option<cc_core::LocationLine>,
}

impl Default for ModifyOptions {
    fn default() -> Self {
        Self {
            multiple: true,
            rotate_copy: false,
            mirror_copy: true,
            count: 3,
            angle: 90.0,
            offset: 1.0,
            point_elevation: 0.0,
            pad_elevation: 0.0,
            wall_face: None,
        }
    }
}

/// Start a transform tool on the current selection; without one, explain.
pub fn start(state: &mut AppState, tool: Tool) {
    let targets: Vec<ElementId> = state.selection.iter().copied().collect();
    if targets.is_empty() {
        state.message = t!("msg-select-first");
        return;
    }
    // Views that do not show the model as it stands cannot transform it: say
    // so rather than start a tool that could not go on.
    let flat = state.active_view.and_then(|v| state.project().view(v));
    if flat.is_some_and(|v| !v.is_plan() && cc_views::hosts_cad(&v.kind)) && as_shown(state, &tool).is_none() {
        let owned = |id: &ElementId| state.project().element(*id).is_some_and(|e| e.owner_view().is_some());
        if !targets.iter().all(owned) {
            state.set_tool(Tool::Select);
            state.selection = targets.into_iter().collect();
            state.message = t!("msg-plan-only");
            return;
        }
    }
    state.set_tool(tool.clone());
    state.interaction.targets = targets;
    state.message = crate::i18n::tr(hint_key(&tool));
}

/// The active elevation or section, where the transform tools take elements
/// of the model too, as the view shows them.
pub fn as_shown(state: &AppState, tool: &Tool) -> Option<cc_core::ViewId> {
    level_view(state)
        .filter(|_| matches!(tool, Tool::Move | Tool::Copy | Tool::Array | Tool::Rotate | Tool::Mirror { .. }))
}

/// Start a pick tool (trim, split, offset, align): it acts on clicked elements.
pub fn start_pick(state: &mut AppState, tool: Tool) {
    state.set_tool(tool.clone());
    let key = match tool {
        Tool::Align if crate::modify3d::active_3d(state) => "hint-align-3d",
        _ => hint_key(&tool),
    };
    state.message = crate::i18n::tr(key);
}

fn hint_key(tool: &Tool) -> &'static str {
    match tool {
        Tool::TrimCorner => "hint-trim-corner",
        Tool::TrimExtend => "hint-trim-extend",
        Tool::Split => "hint-split",
        Tool::Offset => "hint-offset",
        Tool::Align => "hint-align",
        Tool::ToggleJoin => "hint-toggle-join",
        Tool::Move | Tool::Copy | Tool::Array => "hint-base-point",
        Tool::Rotate => "hint-rotate",
        Tool::Mirror { draw: false } => "hint-mirror-pick",
        _ => "hint-mirror-draw",
    }
}

/// The selection's linework, transformed (for previews).
fn ghost(drawing: &Drawing2D, ids: &BTreeSet<ElementId>, t: &PlanTransform) -> Drawing2D {
    let mut d = Drawing2D::default();
    for p in drawing.prims_of(ids).into_iter().filter_map(|i| drawing.prims.get(i)) {
        match p {
            Prim::Line { a, b, style, element: Some(e), .. } if ids.contains(e) => {
                d.line(t.apply(*a), t.apply(*b), *style, Some(*e));
            }
            Prim::Fill { pts, color, element: Some(e), .. } if ids.contains(e) && color[3] > 0 => {
                d.fill(pts.iter().map(|q| t.apply(*q)).collect(), *color, Some(*e));
            }
            _ => {}
        }
    }
    d
}

pub(crate) fn paint_ghost(
    painter: &Painter,
    xf: &Xf,
    drawing: &Drawing2D,
    ids: &BTreeSet<ElementId>,
    t: &PlanTransform,
) {
    let g = ghost(drawing, ids, t);
    let opts = PaintOptions { highlight: ids, px_per_mm: 0.0, mono: Some(PREVIEW), only: None };
    paint_drawing(painter, &g, xf, &opts);
}

/// Center of the selection's linework.
fn center_of(drawing: &Drawing2D, ids: &BTreeSet<ElementId>) -> Option<DVec2> {
    let pts = drawing.prims_of(ids).into_iter().filter_map(|i| drawing.prims.get(i)).flat_map(|p| match p {
        Prim::Line { a, b, element: Some(e), .. } if ids.contains(e) => vec![*a, *b],
        _ => Vec::new(),
    });
    let (lo, hi) =
        pts.fold(None, |acc: Option<(DVec2, DVec2)>, p| Some(acc.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p)))))?;
    Some((lo + hi) * 0.5)
}

fn finish(state: &mut AppState, selection: Vec<ElementId>) {
    state.set_tool(Tool::Select);
    state.selection = selection.into_iter().collect();
}

#[allow(clippy::too_many_arguments)]
pub fn handle(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    xf: &Xf,
    drawing: &Drawing2D,
    tool: &Tool,
) {
    if matches!(tool, Tool::TrimCorner | Tool::TrimExtend | Tool::Split | Tool::Offset | Tool::Align | Tool::ToggleJoin)
    {
        pick_tool(resp, painter, state, xf, drawing, tool);
        return;
    }
    let _ = level;
    let targets: BTreeSet<ElementId> = state.interaction.targets.iter().copied().collect();
    if targets.is_empty() {
        state.set_tool(Tool::Select);
        return;
    }
    match tool {
        Tool::Move | Tool::Copy | Tool::Array => {
            base_target(ui, resp, painter, state, level, xf, drawing, tool, &targets)
        }
        Tool::Rotate => rotate(ui, resp, painter, state, level, xf, drawing, &targets),
        Tool::Mirror { draw } => mirror(ui, resp, painter, state, level, xf, drawing, *draw, &targets),
        _ => {}
    }
}

/// Move, copy and array: a base point, then a target point (or a typed distance).
#[allow(clippy::too_many_arguments)]
fn base_target(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    xf: &Xf,
    drawing: &Drawing2D,
    tool: &Tool,
    targets: &BTreeSet<ElementId>,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let anchor = state.interaction.anchor;
    let s = snap_at(state, Some(level), raw, anchor, &[], xf.scale, shift);
    draw_snap(painter, xf, s);
    let Some(a) = anchor else {
        if resp.clicked() {
            state.interaction.anchor = Some(s.point);
            state.message = t!("hint-target-point");
        }
        return;
    };
    let mut p = s.point;
    if !state.typed.is_empty() {
        p = state.typed.apply(a, p, None);
    }
    let step = PlanTransform::translate(p - a);
    let count = state.modify.count.max(2);
    let steps: Vec<PlanTransform> = match tool {
        Tool::Array => (1..count).map(|k| PlanTransform::translate((p - a) * k as f64)).collect(),
        _ => vec![step],
    };
    for t in &steps {
        paint_ghost(painter, xf, drawing, targets, t);
    }
    temp_dimension(painter, xf, a, p, None, Some(&state.typed), 0.0);
    let enter = ui.input(|i| i.key_pressed(Key::Enter)) && !state.typed.is_empty();
    if !(resp.clicked() || enter) || a.distance(p) < 1e-6 {
        return;
    }
    apply_base_target(state, tool, targets, p - a);
}

/// Move, copy or array the targets by `delta` (the target point less the
/// base point), as plans and the 3D view pick them.
pub(crate) fn apply_base_target(state: &mut AppState, tool: &Tool, targets: &BTreeSet<ElementId>, delta: DVec2) {
    let count = state.modify.count.max(2);
    let ids: Vec<ElementId> = targets.iter().copied().collect();
    state.typed.clear();
    let shown = as_shown(state, tool);
    match tool {
        Tool::Move => {
            match shown {
                Some(view) => {
                    crate::nudge::dragged(state, view, &ids, delta, 0);
                }
                None => move_elements(state, &ids, delta),
            }
            finish(state, ids);
        }
        Tool::Copy => {
            let copies = match shown {
                Some(view) => crate::nudge::dragged(state, view, &ids, delta, 1),
                None => crate::tools::copy_elements(state, &ids, delta, 1),
            };
            if copies.is_empty() {
                // Why is in the message.
                state.interaction.targets = ids;
            } else if state.modify.multiple {
                // Keep copying the same selection from the same base point.
                state.interaction.targets = ids;
                state.message = t!("hint-copy-more");
            } else {
                finish(state, copies);
            }
        }
        _ => {
            let copies = match shown {
                Some(view) => crate::nudge::dragged(state, view, &ids, delta, count - 1),
                None => crate::tools::copy_elements(state, &ids, delta, count - 1),
            };
            let mut all = ids;
            all.extend(copies);
            finish(state, all);
        }
    }
}

/// Rotate: a reference direction from the center, then the target direction.
#[allow(clippy::too_many_arguments)]
fn rotate(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    xf: &Xf,
    drawing: &Drawing2D,
    targets: &BTreeSet<ElementId>,
) {
    let Some(center) = state.interaction.center.or_else(|| center_of(drawing, targets)) else { return };
    state.interaction.center = Some(center);
    let c = xf.to_screen(center);
    let stroke = Stroke::new(1.5, PREVIEW);
    painter.circle_stroke(c, 5.0, stroke);
    painter.line_segment([c - egui::vec2(9.0, 0.0), c + egui::vec2(9.0, 0.0)], stroke);
    painter.line_segment([c - egui::vec2(0.0, 9.0), c + egui::vec2(0.0, 9.0)], stroke);
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let s = snap_at(state, Some(level), raw, Some(center), &[], xf.scale, shift);
    draw_snap(painter, xf, s);
    if state.interaction.placing_center {
        if resp.clicked() {
            state.interaction.center = Some(s.point);
            state.interaction.placing_center = false;
            state.interaction.points.clear();
        }
        return;
    }
    let Some(reference) = state.interaction.points.first().copied() else {
        painter.line_segment([c, xf.to_screen(s.point)], Stroke::new(1.0, PREVIEW));
        if resp.clicked() && s.point.distance(center) > 1e-6 {
            state.interaction.points.push(s.point);
            state.message = t!("hint-rotate-target");
        }
        return;
    };
    let r = (reference - center).normalize_or(DVec2::X);
    let v = (s.point - center).normalize_or(r);
    let angle = r.angle_to(v);
    let t = PlanTransform::rotate_about(center, angle);
    paint_ghost(painter, xf, drawing, targets, &t);
    let radius = reference.distance(center).max(1e-6);
    painter.line_segment([c, xf.to_screen(reference)], Stroke::new(1.0, PREVIEW));
    painter.line_segment([c, xf.to_screen(center + v * radius)], Stroke::new(1.0, PREVIEW));
    label(painter, xf.to_screen(s.point), format::angle(angle.to_degrees()));
    if resp.clicked() {
        apply_rotation(state, targets, center, angle);
    }
}

/// Rotate (or copy rotated) by `angle` radians about `center`, and finish.
pub fn apply_rotation(state: &mut AppState, targets: &BTreeSet<ElementId>, center: DVec2, angle: f64) {
    let ids: Vec<ElementId> = targets.iter().copied().collect();
    let copy = state.modify.rotate_copy;
    let result = crate::tools::rotate_elements(state, &ids, center, angle, copy);
    // When nothing could be copied, why is in the message.
    finish(state, if copy && !result.is_empty() { result } else { ids });
}

/// The line of a model element usable as a mirror axis (walls, grids, beams).
pub(crate) fn axis_of(state: &AppState, id: ElementId) -> Option<(DVec2, DVec2)> {
    let e = state.project().element(id)?;
    match &e.kind {
        // An arc wall mirrors across its axis of symmetry (through its center and middle).
        ElementKind::Wall(w) if w.arc().is_some() => {
            let arc = w.arc()?;
            Some((arc.center, arc.point(arc.length() / 2.0)))
        }
        // A spline wall is an axis only when it runs straight (its chord would mislead).
        ElementKind::Wall(w) if w.spline.is_some() => {
            let straight = w.spline_path()?.min_radius().is_infinite();
            straight.then(|| state.project().wall_axis(e, w))
        }
        ElementKind::Wall(w) => Some(state.project().wall_axis(e, w)),
        ElementKind::Grid(g) => Some((g.start, g.end)),
        ElementKind::RoomSeparator(l) => Some((l.start, l.end)),
        ElementKind::Beam(b) => Some((b.start, b.end)),
        ElementKind::Railing(r) => Some((*r.path.first()?, *r.path.last()?)),
        _ => None,
    }
}

/// The element a click at `raw` picks among those `take` accepts. A finger on
/// no line also takes the nearest one beside it, but not a neighbor of
/// `first`, the element picked before, with a second tap on that.
fn pick_near(
    ctx: &egui::Context,
    drawing: &Drawing2D,
    xf: &Xf,
    raw: DVec2,
    first: Option<ElementId>,
    take: impl Fn(ElementId) -> bool,
) -> Option<ElementId> {
    let tol = 6.0 / xf.scale;
    let under = drawing.hit_test(raw, tol);
    let on = under.filter(|id| take(*id));
    if (first.is_some() && under == first) || (on.is_some() && drawing.hit_test_line(raw, tol).is_some()) {
        return on;
    }
    let beside = crate::aim::line(ctx, drawing, xf, raw, |id| Some(id) != first && take(id));
    beside.map(|(_, id)| id).or(on)
}

/// Mirror across a picked line, or across an axis drawn with two clicks.
#[allow(clippy::too_many_arguments)]
fn mirror(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    xf: &Xf,
    drawing: &Drawing2D,
    draw: bool,
    targets: &BTreeSet<ElementId>,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let axis = if draw {
        let shift = ui.input(|i| i.modifiers.shift);
        let anchor = state.interaction.anchor;
        let s = snap_at(state, Some(level), raw, anchor, &[], xf.scale, shift);
        draw_snap(painter, xf, s);
        match anchor {
            None => {
                if resp.clicked() {
                    state.interaction.anchor = Some(s.point);
                }
                None
            }
            Some(a) if a.distance(s.point) > 1e-6 => Some((a, s.point)),
            Some(_) => None,
        }
    } else if level_view(state).is_some() {
        // The line drawn nearest to the pointer, whatever it is of.
        let tol = 6.0 / xf.scale;
        align_aim(&resp.ctx, state, drawing, xf, raw, tol, None).and_then(|(_, line, _)| match line.path {
            Path::Line(a, b) if a.distance(b) > 1e-6 => Some((a, b)),
            _ => None,
        })
    } else {
        let axis = |id| axis_of(state, id);
        pick_near(&resp.ctx, drawing, xf, raw, None, |id| axis(id).is_some()).and_then(axis)
    };
    let Some((a, b)) = axis else { return };
    let (sa, sb) = (xf.to_screen(a), xf.to_screen(b));
    let dir = (sb - sa).normalized();
    painter.extend(egui::Shape::dashed_line(
        &[sa - dir * 2000.0, sb + dir * 2000.0],
        Stroke::new(1.2, PREVIEW),
        10.0,
        5.0,
    ));
    let t = PlanTransform::mirror_across(a, b - a);
    paint_ghost(painter, xf, drawing, targets, &t);
    if resp.clicked() {
        apply_mirror(state, targets, a, b);
    }
}

/// Mirror (or copy mirrored) across the line through `a` and `b`, and finish.
pub(crate) fn apply_mirror(state: &mut AppState, targets: &BTreeSet<ElementId>, a: DVec2, b: DVec2) {
    let ids: Vec<ElementId> = targets.iter().copied().collect();
    let copy = state.modify.mirror_copy;
    let result = crate::tools::mirror_elements(state, &ids, a, b, copy);
    finish(state, if copy && !result.is_empty() { result } else { ids });
}

/// The location line of spline wall `id`, flattened.
fn spline_path(state: &AppState, id: ElementId) -> Option<cc_core::wall_spline::WallPath> {
    state.project().element(id)?.as_wall()?.spline_path()
}

/// The linear element (wall, beam, grid) or detail line under the
/// pointer, and its line (a detail line's chord). Outside plans only
/// detail lines are picked: the view's coordinates are not the plan's.
fn linear_at(state: &AppState, drawing: &Drawing2D, raw: DVec2, tol: f64) -> Option<(ElementId, (DVec2, DVec2))> {
    let id = drawing.hit_test(raw, tol)?;
    Some((id, linear_line(state, id)?))
}

/// The line of `id` when the trims and the tools like them take it (see [`linear_at`]).
fn linear_line(state: &AppState, id: ElementId) -> Option<(DVec2, DVec2)> {
    let e = state.project().element(id)?;
    if let ElementKind::DetailLine(l) = &e.kind {
        let pts = l.curve.points();
        return Some((*pts.first()?, *pts.last()?));
    }
    let plan = state
        .active_view
        .and_then(|v| state.project().view(v))
        .is_some_and(|v| matches!(v.kind, cc_core::ViewKind::FloorPlan { .. } | cc_core::ViewKind::CeilingPlan { .. }));
    if !plan {
        return None;
    }
    cc_core::wall_ops::line_of(e)
}

/// What Align uses of element `id` picked at `at` in plan, as the engine
/// does: the side, the line or the center nearest to the pick.
pub(crate) fn align_line(state: &AppState, id: ElementId, at: DVec2) -> Option<AlignLine> {
    cc_engine::align::in_plan(state.project(), state.session.geom(), None, id, at)
}

/// The active view when it is an elevation or a section (looking level),
/// where Align works by the lines drawn in it rather than in plan.
pub(crate) fn level_view(state: &AppState) -> Option<cc_core::ViewId> {
    use cc_core::ViewKind::*;
    let view = state.project().view(state.active_view?)?;
    matches!(view.kind, Elevation { .. } | Section { .. } | InteriorElevation { .. }).then_some(view.id)
}

/// What Align uses when `id` is picked at `at` in a 2D view: in an
/// elevation or a section by what is drawn there, in plan as [`align_line`]
/// and by the lines the view holds.
fn align_line_2d(state: &AppState, drawing: &Drawing2D, id: ElementId, at: DVec2) -> Option<AlignLine> {
    match level_view(state) {
        Some(_) => cc_engine::align::in_view(state.project(), drawing, id, at),
        None => cc_engine::align::in_plan(state.project(), state.session.geom(), Some(drawing), id, at),
    }
}

/// The element a click at `at` takes for Align, leaving out `but`, and what
/// it takes of it: the nearest side, line or center, also the center of an
/// object no line or fill of which is under the pointer. Among what lies
/// about as near, the one a click selects first.
pub(crate) fn align_pick(
    state: &AppState,
    drawing: &Drawing2D,
    at: DVec2,
    tol: f64,
    but: Option<ElementId>,
) -> Option<(ElementId, AlignLine)> {
    let hits = drawing.hits_at(at, tol);
    let around = drawing.around(at, tol).into_iter().filter(|id| !hits.contains(id));
    let ids = hits.iter().map(|id| (*id, true)).chain(around.map(|id| (id, false)));
    let mut best: Option<(f64, ElementId, AlignLine)> = None;
    for (id, hit) in ids.filter(|(id, _)| Some(*id) != but) {
        let Some(line) = align_line_2d(state, drawing, id, at) else { continue };
        let distance = line.distance(at);
        if (hit || (line.center && distance <= tol)) && best.as_ref().is_none_or(|(d, ..)| distance < d - tol * 0.25) {
            best = Some((distance, id, line));
        }
    }
    best.map(|(_, id, line)| (id, line))
}

/// [`align_pick`] with more room for a finger: also the line nearest to it
/// within its reach, when that is nearer than what it is on. With the point
/// picked, which lies on that line.
fn align_aim(
    ctx: &egui::Context,
    state: &AppState,
    drawing: &Drawing2D,
    xf: &Xf,
    raw: DVec2,
    tol: f64,
    but: Option<ElementId>,
) -> Option<(ElementId, AlignLine, DVec2)> {
    let on = align_pick(state, drawing, raw, tol, but).map(|(id, line)| (id, line, raw));
    let away = on.as_ref().map_or(f64::INFINITY, |(_, line, _)| line.distance(raw));
    // A second tap on the first pick is not meant for its neighbor.
    if away <= tol || (but.is_some() && drawing.hit_test(raw, tol) == but) {
        return on;
    }
    let take = |id| Some(id) != but && align_line_2d(state, drawing, id, raw).is_some();
    let beside = crate::aim::line(ctx, drawing, xf, raw, take).and_then(|(at, _)| {
        let (id, line) = align_pick(state, drawing, at, tol, but)?;
        (at.distance(raw) < away).then_some((id, line, at))
    });
    beside.or(on)
}

/// The points of what Align uses, to draw it.
fn align_points(line: &AlignLine) -> Vec<DVec2> {
    match line.path {
        Path::Line(a, b) => vec![a, b],
        Path::Arc(arc) => arc.points(0.0, arc.length(), 0.0, 0.05),
    }
}

/// Draw the side, line or center Align uses: a center line dash-dotted, a
/// little past the object, with its name.
fn paint_align_line(painter: &Painter, xf: &Xf, line: &AlignLine, color: egui::Color32) {
    let mut pts: Vec<egui::Pos2> = align_points(line).into_iter().map(|p| xf.to_screen(p)).collect();
    if !line.center {
        painter.add(egui::Shape::line(pts, Stroke::new(3.0, color)));
        return;
    }
    if let [a, b] = pts.as_mut_slice() {
        let past = (*b - *a).normalized() * 10.0;
        (*a, *b) = (*a - past, *b + past);
    }
    let gaps = egui::Shape::dashed_line_with_offset(&pts, Stroke::new(2.5, color), &[12.0, 3.0], &[4.0, 4.0], 0.0);
    painter.extend(gaps);
}

/// The color of Align's reference line.
pub(crate) const ALIGN_REFERENCE: egui::Color32 = egui::Color32::from_rgb(220, 38, 38);

/// Align's feedback: the side, line or center under the pointer that a click
/// picks, and once the reference is chosen, its line across the view,
/// dashed in red.
fn align_feedback(
    painter: &Painter,
    xf: &Xf,
    state: &AppState,
    drawing: &Drawing2D,
    hovered: Option<AlignLine>,
    raw: DVec2,
) {
    let first = state.interaction.targets.first().copied();
    let first_pick = state.interaction.points.first().copied();
    if let (Some(r), Some(rp)) = (first, first_pick)
        && let Some(line) = align_line_2d(state, drawing, r, rp)
    {
        if let Path::Line(a, b) = line.path {
            let reach = (painter.clip_rect().size().length() as f64 / xf.scale.max(1e-9)).max(1.0);
            let d = (b - a).normalize_or_zero() * reach;
            let across = [xf.to_screen(a - d), xf.to_screen(b + d)];
            painter.extend(egui::Shape::dashed_line(&across, Stroke::new(1.5, ALIGN_REFERENCE), 8.0, 5.0));
        }
        paint_align_line(painter, xf, &line, ALIGN_REFERENCE);
    }
    if let Some(line) = hovered {
        paint_align_line(painter, xf, &line, PREVIEW);
        if line.center {
            label(painter, xf.to_screen(raw), t!("label-align-center"));
        }
    }
}

/// Align `id` (picked at `pick`) onto `reference` (picked at
/// `reference_pick`): plan points, or points of `view` (an elevation or a section).
pub(crate) fn align_command(
    id: ElementId,
    pick: DVec2,
    reference: ElementId,
    reference_pick: DVec2,
    view: Option<cc_core::ViewId>,
) -> cmd::ElementAlign {
    cmd::ElementAlign {
        id: id.0,
        reference: reference.0,
        pick: Some(pick.to_array()),
        reference_pick: Some(reference_pick.to_array()),
        view: view.map(|v| cc_engine::Ref::Id(v.0)),
    }
}

/// Where the reference line of Align stands upright in an elevation or a
/// section: how far along the view, `None` for a line that leans.
fn upright_reference(state: &AppState, drawing: &Drawing2D, reference: ElementId, pick: DVec2) -> Option<f64> {
    let Path::Line(a, b) = align_line_2d(state, drawing, reference, pick)?.path else { return None };
    let upright = (a.x - b.x).abs() <= 1e-4 * (a.y - b.y).abs() && a.y != b.y;
    upright.then_some((a.x + b.x) * 0.5)
}

/// Align on a section in a plan: once the reference line is picked, a
/// section mark under the pointer is lit and a click turns and moves its
/// line onto the reference (`section_align`); in an elevation or a section
/// its upright mark moves sideways onto an upright reference. A finger also
/// takes a mark beside it that is nearer than `away`, where the line a click
/// would align otherwise is. Returns whether it took the pointer.
fn align_section(
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    xf: &Xf,
    drawing: &Drawing2D,
    raw: DVec2,
    away: f64,
) -> bool {
    let (Some(reference), Some(reference_pick)) =
        (state.interaction.targets.first().copied(), state.interaction.points.first().copied())
    else {
        return false;
    };
    let onto = level_view(state).map(|_| upright_reference(state, drawing, reference, reference_pick));
    if onto == Some(None) {
        return false;
    }
    let tol = 6.0 / xf.scale;
    let takes = |h: &SectionHandle| h.upright == onto.is_some();
    let beside = || crate::aim::section(&resp.ctx, drawing, xf, raw, takes).filter(|(d, _)| *d < away).map(|(_, h)| h);
    let Some(h) = drawing.section_at(raw, tol).filter(|h| takes(h)).or_else(beside) else { return false };
    // A detail view follows its parent section.
    if state.project().view(h.view).is_none_or(|v| v.is_detail()) {
        return false;
    }
    for &(a, b) in &h.pieces {
        painter.line_segment([xf.to_screen(a), xf.to_screen(b)], Stroke::new(3.0, PREVIEW));
    }
    if resp.clicked() {
        if let Some(x) = onto.flatten() {
            let delta = crate::section_mark::plan_delta(state, h, DVec2::new(x - h.start.x, 0.0));
            if delta.length() > 1e-9 {
                crate::section_mark::move_by(state, h.view, None, delta);
            }
        } else {
            let command = cmd::SectionAlign {
                section: cc_engine::Ref::Id(h.view.0),
                reference: reference.0,
                pick: Some(raw.to_array()),
                reference_pick: Some(reference_pick.to_array()),
                view: state.active_view.map(|v| cc_engine::Ref::Id(v.0)),
            };
            report(state, command);
        }
        state.interaction.targets.clear();
        state.interaction.points.clear();
        state.message = crate::i18n::tr(hint_key(&Tool::Align));
    }
    true
}

/// Run a wall edit; a refusal goes to the status bar.
fn report<C: cc_engine::Command + serde::Serialize>(state: &mut AppState, command: C) {
    crate::actions::run_command(state, command);
}

/// Join or unjoin geometry: the first pick stays, and each further pick is
/// joined with it (or unjoined from it) until Esc.
pub fn join_tool(resp: &Response, painter: &Painter, state: &mut AppState, xf: &Xf, drawing: &Drawing2D, unjoin: bool) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let joinable =
        |id: ElementId| state.project().element(id).is_some_and(|e| cc_core::can_join_geometry(e.category()));
    let first = state.interaction.targets.first().copied();
    let hovered = pick_near(&resp.ctx, drawing, xf, raw, first, joinable);
    let mut lit: BTreeSet<ElementId> = first.into_iter().collect();
    lit.extend(hovered);
    paint_ghost(painter, xf, drawing, &lit, &PlanTransform::IDENTITY);
    if resp.clicked() {
        join_pick(state, hovered, unjoin);
    }
}

/// Attach Top: the selected walls wait for a click on the roof, ceiling or
/// floor their tops attach to.
pub fn start_attach(state: &mut AppState) {
    let walls: Vec<ElementId> = state
        .selection
        .iter()
        .copied()
        .filter(|id| matches!(state.project().element(*id).map(|e| &e.kind), Some(cc_core::ElementKind::Wall(_))))
        .collect();
    state.set_tool(Tool::AttachTop);
    state.interaction.targets = walls;
    state.message = t!("hint-attach-top");
}

/// Whether `id` is something a wall's top attaches to.
pub fn attach_target(state: &AppState, id: ElementId) -> bool {
    state.project().element(id).is_some_and(|e| {
        matches!(
            e.kind,
            cc_core::ElementKind::Roof(_) | cc_core::ElementKind::Ceiling(_) | cc_core::ElementKind::Floor(_)
        )
    })
}

/// The Attach Top tool: the roof, ceiling or floor under the pointer is
/// highlighted, and a click attaches the walls' tops to it.
pub fn attach_tool(resp: &Response, painter: &Painter, state: &mut AppState, xf: &Xf, drawing: &Drawing2D) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let hovered = pick_near(&resp.ctx, drawing, xf, raw, None, |id| attach_target(state, id));
    let mut lit: BTreeSet<ElementId> = state.interaction.targets.iter().copied().collect();
    lit.extend(hovered);
    paint_ghost(painter, xf, drawing, &lit, &PlanTransform::IDENTITY);
    if resp.clicked()
        && let Some(target) = hovered
    {
        attach_to(state, target);
    }
}

/// A click of the Attach Top tool in a 3D view on `picked`: a roof, ceiling
/// or floor takes the walls' tops; anything else repeats the hint.
pub(crate) fn attach_pick(state: &mut AppState, picked: Option<ElementId>) {
    match picked.filter(|id| attach_target(state, *id)) {
        Some(target) => attach_to(state, target),
        None => state.message = t!("hint-attach-top"),
    }
}

/// Attach the walls the tool holds to `target`, then go back to selecting them.
pub(crate) fn attach_to(state: &mut AppState, target: ElementId) {
    let walls = std::mem::take(&mut state.interaction.targets);
    if walls.is_empty() {
        return;
    }
    let ids = walls.iter().map(|id| id.0).collect();
    let command = cc_engine::commands::modify::WallAttach { ids, top: Some(target.0), detach: false };
    if crate::actions::run_command(state, command).is_some() {
        state.set_tool(Tool::Select);
        state.selection = walls.into_iter().collect();
    }
}

/// Detach Top: the selected walls keep their own tops again.
pub fn detach_tops(state: &mut AppState) {
    let ids: Vec<u64> = state
        .selection
        .iter()
        .filter(|id| {
            matches!(state.project().element(**id).map(|e| &e.kind), Some(cc_core::ElementKind::Wall(w)) if w.attach_top.is_some())
        })
        .map(|id| id.0)
        .collect();
    if !ids.is_empty() {
        crate::actions::run_command(state, cc_engine::commands::modify::WallAttach { ids, top: None, detach: true });
    }
}

/// Flip Walls: swap the exterior and interior sides of the selected walls
/// (`wall_flip`, one undo step); an error goes to the status bar.
pub fn flip_walls(state: &mut AppState) {
    let walls: Vec<u64> = state
        .selection
        .iter()
        .filter(|id| state.project().element(**id).is_some_and(|e| e.as_wall().is_some()))
        .map(|id| id.0)
        .collect();
    if walls.is_empty() {
        return;
    }
    if crate::actions::run_command(state, cmd::WallFlip { walls }).is_some() {
        state.message = t!("msg-walls-flipped");
    }
}

/// A click of the join tool on `hovered` (a joinable element or nothing):
/// the first pick stays, each further one is joined with it (or unjoined).
pub(crate) fn join_pick(state: &mut AppState, hovered: Option<ElementId>, unjoin: bool) {
    let first = state.interaction.targets.first().copied();
    let Some(id) = hovered else {
        state.message = t!("hint-join-pick");
        return;
    };
    match first {
        None => {
            state.interaction.targets = vec![id];
            state.message = if unjoin { t!("hint-unjoin-second") } else { t!("hint-join-second") };
        }
        Some(first) if first != id => {
            let done = if unjoin {
                crate::actions::run_command(state, cmd::GeometryUnjoin { first: first.0, second: id.0 })
            } else {
                crate::actions::run_command(state, cmd::GeometryJoin { first: first.0, second: id.0 })
            };
            if done.is_some() {
                state.message = if unjoin { t!("msg-unjoined") } else { t!("msg-joined") };
            }
        }
        Some(_) => {}
    }
}

/// Whether `id` is a roof (the only elements Join Roof picks).
pub fn is_roof(state: &AppState, id: ElementId) -> bool {
    matches!(state.project().element(id).map(|e| &e.kind), Some(ElementKind::Roof(_)))
}

/// The selected roofs joined to another (what Unjoin Roof acts on).
pub fn joined_roofs(state: &AppState) -> Vec<ElementId> {
    let joined = |id: &ElementId| matches!(state.project().element(*id).map(|e| &e.kind), Some(ElementKind::Roof(r)) if r.join_to.is_some());
    state.selection.iter().copied().filter(joined).collect()
}

/// The prompt of Join Roof: the wing first, then the roof it meets.
pub fn roof_join_hint(state: &AppState) -> &'static str {
    if state.interaction.targets.is_empty() { "hint-roof-join-first" } else { "hint-roof-join-second" }
}

/// Join Roof: one roof selected is taken as the wing, and the tool goes
/// straight to the roof it meets.
pub fn start_roof_join(state: &mut AppState) {
    let roofs: Vec<ElementId> = state.selection.iter().copied().filter(|id| is_roof(state, *id)).collect();
    state.set_tool(Tool::JoinRoof);
    if let [wing] = roofs[..] {
        state.interaction.targets = vec![wing];
    }
    state.message = crate::i18n::tr(roof_join_hint(state));
}

/// A click of Join Roof on `hovered` (a roof, or nothing): the first pick
/// is the wing, the second the roof it meets, and they are joined; the tool
/// then waits for the next wing.
pub(crate) fn roof_join_pick(state: &mut AppState, hovered: Option<ElementId>) {
    let Some(id) = hovered.filter(|id| is_roof(state, *id)) else {
        state.message = crate::i18n::tr(roof_join_hint(state));
        return;
    };
    match state.interaction.targets.first().copied() {
        None => state.interaction.targets = vec![id],
        Some(wing) if wing == id => {}
        Some(wing) => {
            let join = cc_engine::commands::roof_join::RoofJoin { roof: wing.0, to: id.0 };
            if crate::actions::run_command(state, join).is_some() {
                state.interaction.targets.clear();
                state.message = t!("msg-roof-joined");
            }
            return;
        }
    }
    state.message = crate::i18n::tr(roof_join_hint(state));
}

/// Esc in Join Roof steps back from the second pick to the first; returns
/// whether it did (otherwise Esc leaves the tool).
pub fn roof_join_escape(state: &mut AppState) -> bool {
    if state.tool != Tool::JoinRoof || state.interaction.targets.is_empty() {
        return false;
    }
    state.interaction.targets.clear();
    state.message = crate::i18n::tr(roof_join_hint(state));
    true
}

/// The Join Roof tool in a 2D view: the roof under the pointer is
/// highlighted (with the wing picked), and clicks pick roofs.
pub fn roof_join_tool(resp: &Response, painter: &Painter, state: &mut AppState, xf: &Xf, drawing: &Drawing2D) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let first = state.interaction.targets.first().copied();
    let hovered = pick_near(&resp.ctx, drawing, xf, raw, first, |id| is_roof(state, id));
    let mut lit: BTreeSet<ElementId> = first.into_iter().collect();
    lit.extend(hovered);
    paint_ghost(painter, xf, drawing, &lit, &PlanTransform::IDENTITY);
    if resp.clicked() {
        roof_join_pick(state, hovered);
    }
}

/// Unjoin Roof: the selected roofs are unjoined from the roofs they were
/// joined to, in one undo step.
pub fn unjoin_roofs(state: &mut AppState) {
    let roofs = joined_roofs(state);
    if roofs.is_empty() {
        return;
    }
    let depth = state.session.doc.undo_depth();
    for roof in roofs {
        let unjoin = cc_engine::commands::roof_join::RoofUnjoin { roof: roof.0 };
        if crate::actions::run_command(state, unjoin).is_none() {
            break;
        }
    }
    state.session.doc.squash_since(depth, t!("tx-roof-unjoin"));
}

/// Trim/extend, split, offset and allowing joins in elevation or section
/// `view`: elements of the model by the lines drawn there, and the detail
/// lines it holds.
fn view_tool(
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    xf: &Xf,
    drawing: &Drawing2D,
    tool: &Tool,
    view: cc_core::ViewId,
) {
    use cc_engine::commands::view_lines;
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let Some(frame) = state.project().view(view).and_then(|v| v.projection()) else { return };
    let clicked = resp.clicked();
    let tol = 6.0 / xf.scale;
    let first = state.interaction.targets.first().copied();
    let first_pick = state.interaction.points.first().copied();
    let in_view = Some(cc_engine::Ref::Id(view.0));
    let is_detail =
        |state: &AppState, id| matches!(state.project().element(id).map(|e| &e.kind), Some(ElementKind::DetailLine(_)));
    // The reference of Trim/Extend is any line drawn, as for Align.
    if *tool == Tool::TrimExtend && first.is_none() {
        let Some((id, line, at)) = align_aim(&resp.ctx, state, drawing, xf, raw, tol, None) else { return };
        paint_align_line(painter, xf, &line, PREVIEW);
        if clicked {
            state.interaction.targets = vec![id];
            state.interaction.points = vec![at];
            state.message = t!("hint-trim-extend-second");
        }
        return;
    }
    if *tool == Tool::TrimExtend {
        align_feedback(painter, xf, state, drawing, None, raw);
    }
    let distance = state.modify.offset;
    let p = state.project();
    let takes = |id: ElementId| {
        if *tool == Tool::ToggleJoin {
            return view_lines::join_end(p, view, id, raw).is_some();
        }
        is_detail(state, id)
            || match tool {
                Tool::TrimCorner | Tool::TrimExtend => view_lines::trims(p, frame, id, *tool == Tool::TrimCorner),
                Tool::Split => view_lines::split_point(p, frame, id, raw).is_some(),
                _ => view_lines::offset_delta(p, drawing, frame, id, distance, raw).is_some(),
            }
    };
    let hits = drawing.hits_at(raw, tol);
    let on = hits.iter().copied().find(|id| takes(*id));
    let on_line = on.is_some() && drawing.hit_test_line(raw, tol).is_some();
    let beside =
        || crate::aim::line(&resp.ctx, drawing, xf, raw, |id| Some(id) != first && takes(id)).map(|(_, id)| id);
    let hovered = if on_line || (on.is_some() && on == first) { on } else { beside().or(on) };
    let mut lit: BTreeSet<ElementId> = first.into_iter().filter(|_| *tool == Tool::TrimCorner).collect();
    lit.extend(hovered.filter(|id| Some(*id) != first));
    paint_ghost(painter, xf, drawing, &lit, &PlanTransform::IDENTITY);
    let Some(id) = hovered else {
        if clicked && !hits.is_empty() {
            state.message = if *tool == Tool::ToggleJoin { t!("msg-join-view") } else { t!("msg-view-line") };
        }
        return;
    };
    // Offset only copies, so it may pick what is pinned.
    if clicked && *tool != Tool::Offset && state.project().is_pinned(id) {
        state.message = t!("msg-pinned-skipped", "count" => 1);
        return;
    }
    match tool {
        Tool::Split => {
            if crate::detail_ui::split_pick(painter, xf, state, id, raw, clicked) {
                return;
            }
            let Some((at, dir, along)) = view_lines::split_point(state.project(), frame, id, raw) else { return };
            let n = dir.perp() * (8.0 / xf.scale);
            painter.line_segment([xf.to_screen(at - n), xf.to_screen(at + n)], Stroke::new(2.0, PREVIEW));
            label(painter, xf.to_screen(at), format::length(along));
            if clicked {
                report(state, cmd::ElementSplit { id: id.0, point: at.to_array(), view: in_view });
            }
        }
        Tool::Offset => {
            if crate::detail_ui::offset_pick(painter, xf, state, id, raw, distance, clicked) {
                return;
            }
            let delta = view_lines::offset_delta(state.project(), drawing, frame, id, distance, raw);
            let Some(delta) = delta else { return };
            paint_ghost(painter, xf, drawing, &BTreeSet::from([id]), &PlanTransform::translate(delta));
            if clicked {
                let toward = Some(raw.to_array());
                report(state, cmd::ElementOffset { id: id.0, distance, view: in_view, toward });
            }
        }
        Tool::ToggleJoin => {
            let Some((at_start, at)) = view_lines::join_end(state.project(), view, id, raw) else { return };
            join_at(painter, xf, state, id, at_start, at, clicked);
        }
        _ if !clicked || Some(id) == first => {}
        _ => {
            let (Some(a), Some(pick_a)) = (first, first_pick) else {
                state.interaction.targets = vec![id];
                state.interaction.points = vec![raw];
                state.message = t!("hint-trim-corner-second");
                return;
            };
            if *tool == Tool::TrimExtend {
                // The reference stays for more elements.
                let reference_pick = Some(pick_a.to_array());
                let pick = raw.to_array();
                report(state, cmd::TrimExtend { id: id.0, pick, reference: a.0, view: in_view, reference_pick });
                return;
            }
            let (pick_a, pick_b) = (pick_a.to_array(), raw.to_array());
            state.interaction.targets.clear();
            state.interaction.points.clear();
            state.message = crate::i18n::tr(hint_key(tool));
            report(state, cmd::TrimCorner { a: a.0, pick_a, b: id.0, pick_b, view: in_view });
        }
    }
}

/// Allow/Disallow Join at one end of wall or beam `id`, drawn at `at`: it is
/// ringed, and a click changes whether it joins.
fn join_at(painter: &Painter, xf: &Xf, state: &mut AppState, id: ElementId, at_start: bool, at: DVec2, clicked: bool) {
    painter.circle_stroke(xf.to_screen(at), 7.0, Stroke::new(2.0, PREVIEW));
    let joined = match state.project().element(id).map(|e| &e.kind) {
        Some(ElementKind::Wall(w)) => Some(if at_start { w.join_start } else { w.join_end }),
        Some(ElementKind::Beam(b)) => Some(if at_start { b.join_start } else { b.join_end }),
        _ => None,
    };
    if clicked && let Some(joined) = joined {
        let end = if at_start { "start" } else { "end" };
        report(state, cmd::WallJoin { id: id.0, end: end.into(), joined: !joined });
    }
}

/// Trim/extend to corner or to a reference, split, offset and align.
fn pick_tool(resp: &Response, painter: &Painter, state: &mut AppState, xf: &Xf, drawing: &Drawing2D, tool: &Tool) {
    if matches!(tool, Tool::TrimCorner | Tool::TrimExtend | Tool::Split | Tool::Offset | Tool::ToggleJoin)
        && let Some(view) = level_view(state)
    {
        view_tool(resp, painter, state, xf, drawing, tool, view);
        return;
    }
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let tol = 6.0 / xf.scale;
    let first = state.interaction.targets.first().copied();
    // A finger also takes the nearest line beside it, but not the first
    // pick's neighbor with a second tap on that one.
    let beside = || {
        let on_first = first.is_some() && drawing.hit_test(raw, tol) == first;
        let take = |id| Some(id) != first && linear_line(state, id).is_some();
        let (_, id) = crate::aim::line(&resp.ctx, drawing, xf, raw, take).filter(|_| !on_first)?;
        Some((id, linear_line(state, id)?))
    };
    let hovered = linear_at(state, drawing, raw, tol).or_else(beside);
    // Align takes whatever has a side, a line or a center.
    let aligned = (*tool == Tool::Align).then(|| align_aim(&resp.ctx, state, drawing, xf, raw, tol, first)).flatten();
    // Where the click picks it.
    let at = aligned.as_ref().map_or(raw, |a| a.2);
    let hovered_id = match tool {
        Tool::Align => aligned.as_ref().map(|a| a.0),
        _ => hovered.map(|h| h.0),
    };
    let first_pick = state.interaction.points.first().copied();
    // Align shows just the line it uses; the others highlight the first
    // pick and the element under the pointer.
    if *tool != Tool::Align {
        let mut lit: BTreeSet<ElementId> = first.into_iter().collect();
        lit.extend(hovered_id);
        paint_ghost(painter, xf, drawing, &lit, &PlanTransform::IDENTITY);
    } else {
        let away = aligned.as_ref().map_or(f64::INFINITY, |a| a.1.distance(raw));
        align_feedback(painter, xf, state, drawing, aligned.map(|a| a.1), raw);
        if align_section(resp, painter, state, xf, drawing, raw, away) {
            return;
        }
    }
    let clicked = resp.clicked();
    // Pinned elements are not edited (offset only copies, so it may pick them).
    let pinned = |state: &AppState, id: ElementId| state.project().is_pinned(id);
    if clicked
        && *tool != Tool::Offset
        && let Some(id) = hovered_id
        && pinned(state, id)
        && !(matches!(tool, Tool::TrimExtend | Tool::Align) && first.is_none())
    {
        state.message = t!("msg-pinned-skipped", "count" => 1);
        return;
    }
    match tool {
        Tool::TrimCorner | Tool::Align | Tool::TrimExtend => {
            let Some(id) = hovered_id else { return };
            if !clicked {
                return;
            }
            match (first, first_pick) {
                (None, _) | (_, None) => {
                    state.interaction.targets = vec![id];
                    state.interaction.points = vec![at];
                    state.message = crate::i18n::tr(match tool {
                        Tool::TrimCorner => "hint-trim-corner-second",
                        Tool::Align => "hint-align-second",
                        _ => "hint-trim-extend-second",
                    });
                }
                (Some(a), Some(pick_a)) if a != id => {
                    match tool {
                        Tool::TrimCorner => report(
                            state,
                            cmd::TrimCorner {
                                a: a.0,
                                pick_a: pick_a.to_array(),
                                b: id.0,
                                pick_b: raw.to_array(),
                                view: None,
                            },
                        ),
                        Tool::Align => report(state, align_command(id, at, a, pick_a, state.active_view)),
                        _ => report(
                            state,
                            cmd::TrimExtend {
                                id: id.0,
                                pick: raw.to_array(),
                                reference: a.0,
                                view: None,
                                reference_pick: None,
                            },
                        ),
                    }
                    // Trim/extend keeps its reference for more elements.
                    if *tool != Tool::TrimExtend {
                        state.interaction.targets.clear();
                        state.interaction.points.clear();
                        state.message = crate::i18n::tr(hint_key(tool));
                    }
                }
                _ => {}
            }
        }
        Tool::Split => {
            let Some((id, (a, b))) = hovered else { return };
            if crate::detail_ui::split_pick(painter, xf, state, id, raw, clicked) {
                return;
            }
            // A spline wall splits at the point of its curve nearest the pointer.
            let (p, n, along) = match spline_path(state, id) {
                Some(path) => {
                    let u = path.locate(raw).0.clamp(0.0, path.length());
                    (path.at(u, 0.0), path.normal(u), u)
                }
                None => {
                    let dir = (b - a).normalize_or_zero();
                    let p = a + dir * (raw - a).dot(dir);
                    (p, dir.perp(), a.distance(p))
                }
            };
            let n = n * (8.0 / xf.scale);
            painter.line_segment([xf.to_screen(p - n), xf.to_screen(p + n)], Stroke::new(2.0, PREVIEW));
            label(painter, xf.to_screen(p), format::length(along));
            if clicked {
                report(state, cmd::ElementSplit { id: id.0, point: p.to_array(), view: None });
            }
        }
        Tool::ToggleJoin => {
            let Some((id, (a, b))) = hovered else { return };
            let at_start = raw.distance(a) <= raw.distance(b);
            join_at(painter, xf, state, id, at_start, if at_start { a } else { b }, clicked);
        }
        Tool::Offset => {
            let Some((id, (a, b))) = hovered else { return };
            let distance = state.modify.offset;
            if crate::detail_ui::offset_pick(painter, xf, state, id, raw, distance, clicked) {
                return;
            }
            // A spline wall's copy follows its curve, on the side of the pointer.
            let (d, line) = match spline_path(state, id) {
                Some(path) => {
                    let side = if path.locate(raw).1 >= 0.0 { 1.0 } else { -1.0 };
                    let d = state.modify.offset.abs() * side;
                    (d, path.offset(d).map(|o| o.points().to_vec()).unwrap_or_default())
                }
                None => {
                    let n = (b - a).normalize_or_zero().perp();
                    let side = if (raw - a).dot(n) >= 0.0 { 1.0 } else { -1.0 };
                    let d = state.modify.offset.abs() * side;
                    (d, vec![a + n * d, b + n * d])
                }
            };
            let line: Vec<egui::Pos2> = line.iter().map(|q| xf.to_screen(*q)).collect();
            painter.extend(egui::Shape::dashed_line(&line, Stroke::new(1.5, PREVIEW), 8.0, 4.0));
            if clicked {
                report(state, cmd::ElementOffset { id: id.0, distance: d, view: None, toward: None });
            }
        }
        _ => {}
    }
}

/// Pin or unpin the selection (one undo step).
pub fn set_pinned(state: &mut AppState, pinned: bool) {
    let ids: Vec<ElementId> = state.selection.iter().copied().collect();
    if ids.is_empty() {
        state.message = t!("msg-select-first");
        return;
    }
    let command = cmd::ElementsPin { ids: ids.iter().map(|i| i.0).collect(), pinned };
    let Some(out) = crate::actions::run_command(state, command) else { return };
    let n = out["changed"].as_u64().unwrap_or(0);
    state.message = if pinned { t!("msg-pinned", "count" => n) } else { t!("msg-unpinned", "count" => n) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> AppState {
        AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()))
    }

    #[test]
    fn tools_need_a_selection() {
        let mut state = sample();
        start(&mut state, Tool::Move);
        assert_eq!(state.tool, Tool::Select);
        assert_eq!(state.message, t!("msg-select-first"));
        let wall = state.project().walls().next().map(|(e, _)| e.id).unwrap();
        state.selection = [wall].into_iter().collect();
        start(&mut state, Tool::Rotate);
        assert_eq!(state.tool, Tool::Rotate);
        assert_eq!(state.interaction.targets, vec![wall]);
    }

    /// An arc wall is a mirror axis through its center and middle (its axis of symmetry).
    #[test]
    fn arc_walls_mirror_across_their_axis_of_symmetry() {
        let mut state = sample();
        let created = state
            .session
            .run(cc_engine::commands::create::WallCreate {
                start: [24.0, 0.0],
                end: [16.0, 0.0],
                bulge: Some(1.0),
                ..Default::default()
            })
            .unwrap();
        let id = ElementId(created["id"].as_u64().unwrap());
        let (a, b) = axis_of(&state, id).unwrap();
        assert!(a.distance(DVec2::new(20.0, 0.0)) < 1e-9, "{a}");
        assert!(b.distance(DVec2::new(20.0, 4.0)) < 1e-9, "{b}");
    }

    #[test]
    fn rotation_moves_or_copies_in_one_step() {
        let mut state = sample();
        let (id, start_pt) = state.project().walls().next().map(|(e, w)| (e.id, w.start)).unwrap();
        let targets: BTreeSet<ElementId> = [id].into_iter().collect();
        let center = DVec2::ZERO;
        let depth = state.session.doc.undo_depth();
        apply_rotation(&mut state, &targets, center, std::f64::consts::FRAC_PI_2);
        assert_eq!(state.session.doc.undo_depth(), depth + 1);
        let moved = state.project().element(id).and_then(|e| e.as_wall()).map(|w| w.start).unwrap();
        assert!(moved.distance(DVec2::new(-start_pt.y, start_pt.x)) < 1e-9);
        assert_eq!(state.tool, Tool::Select);
        // With "copy" the original stays and the copy is selected.
        let before = state.project().elements.len();
        state.modify.rotate_copy = true;
        apply_rotation(&mut state, &targets, center, std::f64::consts::FRAC_PI_2);
        assert!(state.project().elements.len() > before);
        assert!(!state.selection.contains(&id));
        assert_eq!(state.project().element(id).and_then(|e| e.as_wall()).map(|w| w.start), Some(moved));
    }

    #[test]
    fn pinned_elements_resist_moves_and_deletes() {
        let mut state = sample();
        let wall = state.project().walls().next().map(|(e, _)| e.id).unwrap();
        state.selection = [wall].into_iter().collect();
        set_pinned(&mut state, true);
        assert!(state.project().is_pinned(wall));
        let before = state.project().element(wall).cloned();
        crate::tools::move_elements(&mut state, &[wall], DVec2::new(1.0, 0.0));
        assert_eq!(state.project().element(wall).cloned(), before);
        state.delete_selection();
        assert!(state.project().element(wall).is_some());
        // Unpin (undoable) and it moves again.
        set_pinned(&mut state, false);
        crate::tools::move_elements(&mut state, &[wall], DVec2::new(1.0, 0.0));
        assert_ne!(state.project().element(wall).cloned(), before);
        state.session.doc.undo();
        state.session.doc.undo();
        assert!(state.project().is_pinned(wall));
    }

    /// An inserted picture is free: the Move tool's two picks displace it (one
    /// undo step), keeping its size, rotation and view.
    #[test]
    fn inserted_pictures_move() {
        let mut state = sample();
        let dir = std::env::temp_dir().join(format!("ccad-app-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("moved.png");
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 36, 24);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&[200; 36 * 24 * 4]).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let view = state.project().views.values().find(|v| cc_views::hosts_cad(&v.kind)).map(|v| v.id).unwrap();
        let args = serde_json::json!({"path": path, "view": view.0, "position": [1.0, 2.0], "rotation": 15.0});
        let id = ElementId(state.session.execute("image_import", args).unwrap()["id"].as_u64().unwrap());
        let picture = |state: &AppState| match state.project().element(id).map(|e| &e.kind) {
            Some(ElementKind::CadImport(c)) => (**c).clone(),
            _ => panic!("no picture"),
        };
        let before = picture(&state);
        assert!(!state.project().is_pinned(id));
        crate::tools::move_elements(&mut state, &[id], DVec2::new(2.0, -1.0));
        let after = picture(&state);
        assert!(after.position.distance(before.position + DVec2::new(2.0, -1.0)) < 1e-9);
        assert!((after.rotation_deg - before.rotation_deg).abs() < 1e-9);
        assert_eq!((after.scale, after.view), (before.scale, before.view));
        state.session.doc.undo();
        assert_eq!(picture(&state), before);
    }
}
