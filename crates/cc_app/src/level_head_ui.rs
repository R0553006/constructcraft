//! Levels in elevations and sections on the canvas (issue #453): a click on
//! a level's head, or on its line where no element lies under the pointer,
//! selects the level in that view, which shows its grips. A level's
//! head is dragged up or down off its line with an
//! elbow, so the heads of levels close together do not overlap (dropped
//! near the line it goes back onto it); the elbow's kink is dragged along
//! the line; dragged sideways, the head stretches the line's end, and the
//! ends of the levels aligned with it above and below go along (Shift or
//! Alt drags the one end alone). An end of the selected level without a head has a grip instead,
//! which moves that end of every level's line by the same distance (Alt:
//! that one line's alone). A right click on a level's line or head opens
//! its menu: hide it in the view, tick the ends that carry a head, choose the
//! level head type, edit the type, or put it back as by default. Every
//! change is one `level_head_set` (or `level_set` for the type).

use crate::paint::{HIGHLIGHT, PREVIEW, Xf};
use crate::state::AppState;
use crate::t;
use cc_core::level_head::LevelHeads;
use cc_core::{ElementTypeId, LevelId, ViewId};
use cc_engine::Ref;
use cc_engine::commands::level_heads::{LevelHeadSet, LevelHeadTypeCreate};
use cc_engine::commands::levels::LevelSet;
use cc_views::{Drawing2D, LevelHandle, LevelHeadHandle};
use egui::{Painter, Pos2, Response, Stroke, Ui};
use glam::DVec2;

/// Screen points within which a dragged head goes back onto its line.
const SNAP_PX: f64 = 6.0;
/// Screen points within which a right click finds a level's line.
const PICK_PX: f64 = 5.0;

fn set(view: ViewId, level: LevelId) -> LevelHeadSet {
    LevelHeadSet { view: Ref::Id(view.0), levels: vec![Ref::Id(level.0)], ..Default::default() }
}

/// Screen points within which a press finds an elbow's kink.
const KINK_PX: f64 = 6.0;

/// The level head under `w` (the last drawn on top), with its level and
/// whether `w` is on the kink of its elbow (dragged along the line).
pub fn head_at(drawing: &Drawing2D, w: DVec2, xf: &Xf) -> Option<(LevelId, LevelHeadHandle, bool)> {
    let tol = KINK_PX / xf.scale.max(1e-9);
    let kink = drawing.levels.iter().rev().find_map(|l| {
        l.heads.iter().find(|h| h.kink.is_some_and(|k| k.distance(w) <= tol)).map(|h| (l.level, *h, true))
    });
    kink.or_else(|| {
        drawing.levels.iter().rev().find_map(|l| l.heads.iter().find(|h| h.contains(w)).map(|h| (l.level, *h, false)))
    })
}

/// The levels whose line ends on `head`'s side where its line does (within
/// a screen point): the aligned level ends, which stretch together.
fn aligned(drawing: &Drawing2D, head: &LevelHeadHandle, xf: &Xf) -> Vec<LevelId> {
    let tol = 1.0 / xf.scale.max(1e-9);
    drawing
        .levels
        .iter()
        .filter(|l| ((if head.start { l.a.x } else { l.b.x }) - head.tip.x).abs() <= tol)
        .map(|l| l.level)
        .collect()
}

/// How a head dragged from `start` to `end` changes: sideways it moves the
/// line's end, else up or down its elbow.
fn sideways(start: DVec2, end: DVec2) -> bool {
    (end.x - start.x).abs() > (end.y - start.y).abs()
}

/// The elbow of a head dragged from `start` to `end`: back on the line
/// when dropped within a few points of it.
fn elbow(head: &LevelHeadHandle, start: DVec2, end: DVec2, xf: &Xf) -> f64 {
    let e = head.elbow + (end.y - start.y);
    if e.abs() * xf.scale <= SNAP_PX { 0.0 } else { e }
}

/// A head being dragged: its preview while `raw` is under the pointer, and
/// its new elbow, kink or line end once the drag `stopped` at `end`
/// (`alone`: Shift or Alt, the line's end moves without the aligned ones).
#[allow(clippy::too_many_arguments)]
pub fn drag(
    painter: &Painter,
    xf: &Xf,
    state: &mut AppState,
    drawing: &Drawing2D,
    (view, level, head, kink): (ViewId, LevelId, LevelHeadHandle, bool),
    start: DVec2,
    (raw, end): (Option<DVec2>, Option<DVec2>),
    (stopped, alone): (bool, bool),
) {
    let out = if head.start { -1.0 } else { 1.0 };
    if let Some(k) = head.kink.filter(|_| kink) {
        // The kink slides along the line, between the head and the line's far end.
        let at = |p: DVec2| (out * (head.tip.x - (k.x + p.x - start.x))).max(0.0);
        if let Some(raw) = raw {
            let x = head.tip.x - out * at(raw);
            let s = Stroke::new(1.5, PREVIEW);
            painter.circle_stroke(xf.to_screen(DVec2::new(x, k.y)), 4.0, s);
            painter.line_segment([xf.to_screen(DVec2::new(x, k.y)), xf.to_screen(head.point)], s);
        }
        if stopped {
            state.interaction.drag = None;
            if let Some(p) = end
                && (p.x - start.x).abs() > 1e-6
            {
                let a = Some(Some(at(p)));
                let command = if head.start {
                    LevelHeadSet { start_elbow_at: a, ..set(view, level) }
                } else {
                    LevelHeadSet { elbow_at: a, ..set(view, level) }
                };
                crate::actions::run_command(state, command);
            }
        }
        return;
    }
    if let Some(raw) = raw.filter(|r| sideways(start, *r)) {
        // The line's end, and the aligned ones with it.
        let dx = raw.x - start.x;
        let levels = if alone { vec![level] } else { aligned(drawing, &head, xf) };
        let s = Stroke::new(1.5, PREVIEW);
        for l in drawing.levels.iter().filter(|l| levels.contains(&l.level)) {
            let (from, to) = if head.start { (l.b, l.a) } else { (l.a, l.b) };
            painter.line_segment([xf.to_screen(from), xf.to_screen(to + DVec2::X * dx)], s);
        }
        let c = head.center + DVec2::X * dx;
        let rect =
            egui::Rect::from_center_size(xf.to_screen(c), (head.half * 2.0 * xf.scale).as_vec2().to_array().into());
        painter.rect_stroke(rect, 2.0, s, egui::StrokeKind::Middle);
    } else if let Some(raw) = raw {
        let up = DVec2::new(0.0, elbow(&head, start, raw, xf) - head.elbow);
        let c = head.center + up;
        let rect =
            egui::Rect::from_center_size(xf.to_screen(c), (head.half * 2.0 * xf.scale).as_vec2().to_array().into());
        painter.rect_stroke(rect, 2.0, Stroke::new(1.5, PREVIEW), egui::StrokeKind::Middle);
        painter.line_segment([xf.to_screen(head.tip), xf.to_screen(head.point + up)], Stroke::new(1.0, PREVIEW));
    }
    if !stopped {
        return;
    }
    state.interaction.drag = None;
    if let Some(p) = end
        && sideways(start, p)
    {
        let x = Some(Some(head.tip.x + p.x - start.x));
        let levels = if alone { vec![level] } else { aligned(drawing, &head, xf) };
        let levels = levels.into_iter().map(|l| Ref::Id(l.0)).collect();
        let command = if head.start {
            LevelHeadSet { start: x, levels, ..set(view, level) }
        } else {
            LevelHeadSet { end: x, levels, ..set(view, level) }
        };
        crate::actions::run_command(state, command);
    } else if let Some(p) = end
        && (p.y - start.y).abs() > 1e-6
    {
        let e = Some(elbow(&head, start, p, xf));
        let command = if head.start {
            LevelHeadSet { start_elbow: e, ..set(view, level) }
        } else {
            LevelHeadSet { elbow: e, ..set(view, level) }
        };
        crate::actions::run_command(state, command);
    }
}

/// Screen points within which a press finds an end's grip.
const GRIP_PX: f32 = 7.0;
/// Shortest line a drag leaves, paper millimeters (views draw a shorter one
/// as by default).
const MIN_LENGTH_MM: f64 = 12.0;

/// The grip of an end of a level's line that shows no head.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EndGrip {
    pub level: LevelId,
    /// At the line's start (else its end).
    pub start: bool,
    /// The line's end.
    pub at: DVec2,
    /// Whether the view draws other levels, which go along.
    pub others: bool,
}

/// The line's end on one side.
fn end_of(l: &LevelHandle, start: bool) -> DVec2 {
    if start { l.a } else { l.b }
}

/// The grips of the level lines' ends that show no head.
pub fn end_grips(drawing: &Drawing2D) -> Vec<EndGrip> {
    let others = drawing.levels.len() > 1;
    let sides = |l| [(l, true), (l, false)];
    drawing
        .levels
        .iter()
        .filter(|l| l.b.x - l.a.x > 1e-6)
        .flat_map(sides)
        .filter(|(l, start)| !l.heads.iter().any(|h| h.start == *start))
        .map(|(l, start)| EndGrip { level: l.level, start, at: end_of(l, start), others })
        .collect()
}

/// The grip under the screen point `p`.
pub fn end_grip_at(grips: &[EndGrip], p: Pos2, xf: &Xf) -> Option<EndGrip> {
    let distance = |g: &EndGrip| xf.to_screen(g.at).distance(p);
    grips.iter().filter(|g| distance(g) <= GRIP_PX).min_by(|a, b| distance(a).total_cmp(&distance(b))).copied()
}

fn square(painter: &Painter, at: Pos2, color: egui::Color32) {
    let r = egui::Rect::from_center_size(at, egui::vec2(7.0, 7.0));
    painter.rect_filled(r, 1.5, egui::Color32::WHITE);
    painter.rect_stroke(r, 1.5, Stroke::new(1.5, color), egui::StrokeKind::Middle);
}

/// Draw the grips and, once the pointer rests on one, the key that moves
/// its line alone.
pub fn show_end_grips(ui: &Ui, resp: &Response, painter: &Painter, xf: &Xf, grips: &[EndGrip]) {
    for g in grips {
        square(painter, xf.to_screen(g.at), HIGHLIGHT);
    }
    let hovered = resp.hover_pos().and_then(|p| end_grip_at(grips, p, xf));
    let rested = crate::tools::rested_on_grip(ui, hovered.map(|g| (g.level, g.start)));
    if let Some(g) = hovered.filter(|g| rested && g.others) {
        crate::tools::label(painter, xf.to_screen(g.at), t!("tip-drag-level-alone"));
    }
}

/// The levels whose ends a grip dragged along x by `dx` moves and how far:
/// every level of the view, or (`alone`) the grip's own, which then stops
/// in line with another level's end near it. No line gets too short.
fn end_move(
    drawing: &Drawing2D,
    grip: &EndGrip,
    dx: f64,
    alone: bool,
    xf: &Xf,
    min: f64,
) -> (Vec<(LevelId, f64)>, f64) {
    let moved: Vec<&LevelHandle> = drawing.levels.iter().filter(|l| !alone || l.level == grip.level).collect();
    let mut dx = dx;
    if alone {
        let x = grip.at.x + dx;
        let tol = SNAP_PX / xf.scale.max(1e-9);
        let others = drawing.levels.iter().filter(|l| l.level != grip.level).map(|l| end_of(l, grip.start).x);
        let near = others.filter(|o| (o - x).abs() <= tol).min_by(|a, b| (a - x).abs().total_cmp(&(b - x).abs()));
        dx = near.map_or(dx, |o| o - grip.at.x);
    }
    let room = moved.iter().map(|l| l.b.x - l.a.x - min).fold(f64::MAX, f64::min).max(0.0);
    let dx = if grip.start { dx.min(room) } else { dx.max(-room) };
    (moved.iter().map(|l| (l.level, end_of(l, grip.start).x + dx)).collect(), dx)
}

/// The grip of a level line's end being dragged from `start`: its preview
/// while `raw` is under the pointer, and the new ends, in one undo step,
/// once the drag `stopped` at `end` (`alone`: Alt, the grip's line only).
#[allow(clippy::too_many_arguments)]
pub fn drag_end(
    painter: &Painter,
    xf: &Xf,
    state: &mut AppState,
    drawing: &Drawing2D,
    (view, grip): (ViewId, EndGrip),
    start: DVec2,
    (raw, end): (Option<DVec2>, Option<DVec2>),
    (stopped, alone): (bool, bool),
) {
    let scale = state.project().view(view).map_or(100, |v| v.scale);
    let min = MIN_LENGTH_MM * f64::from(scale.max(1)) / 1000.0;
    let to = |p: DVec2| end_move(drawing, &grip, p.x - start.x, alone, xf, min);
    if let Some((ends, _)) = raw.map(to) {
        for (level, x) in ends {
            let Some(l) = drawing.levels.iter().find(|l| l.level == level) else { continue };
            let at = xf.to_screen(DVec2::new(x, l.a.y));
            painter.line_segment([xf.to_screen(end_of(l, !grip.start)), at], Stroke::new(1.5, PREVIEW));
            square(painter, at, PREVIEW);
        }
    }
    if !stopped {
        return;
    }
    state.interaction.drag = None;
    let Some((ends, dx)) = end.map(to) else { return };
    if dx.abs() <= 1e-6 {
        return;
    }
    // One command for the ends in line with each other, all in one undo step.
    let mut lines: Vec<(f64, Vec<Ref>)> = Vec::new();
    for (level, x) in ends {
        match lines.iter_mut().find(|(other, _)| (other - x).abs() < 1e-6) {
            Some((_, levels)) => levels.push(Ref::Id(level.0)),
            None => lines.push((x, vec![Ref::Id(level.0)])),
        }
    }
    let mut first = None;
    for (x, levels) in lines {
        let x = Some(Some(x));
        let command = LevelHeadSet { view: Ref::Id(view.0), levels, ..Default::default() };
        let command =
            if grip.start { LevelHeadSet { start: x, ..command } } else { LevelHeadSet { end: x, ..command } };
        if crate::actions::run_command(state, command).is_none() {
            break;
        }
        first.get_or_insert_with(|| state.session.doc.history_mark());
    }
    if let Some(mark) = first {
        state.session.doc.fold_since(mark);
    }
}

/// The level selected in `view`, unless something else is selected since.
pub fn selected(state: &AppState, view: ViewId) -> Option<LevelId> {
    let other = !state.selection.is_empty() || state.section_selection.is_some() || state.crop_selection.is_some();
    state.level_selection.filter(|(v, _)| *v == view && !other).map(|(_, level)| level)
}

/// Select `level` in `view`, in place of what was selected.
pub fn select(state: &mut AppState, view: ViewId, level: LevelId) {
    state.selection.clear();
    state.section_selection = None;
    state.crop_selection = None;
    state.level_selection = Some((view, level));
}

/// The level a click at `w` selects: the one whose head is there, else the
/// one whose line is, where no element is (the edges of floors run along it).
pub fn clicked(drawing: &Drawing2D, w: DVec2, xf: &Xf) -> Option<LevelId> {
    let tol = PICK_PX / xf.scale.max(1e-9);
    let (level, head) = drawing.level_at(w, tol)?;
    (head.is_some() || drawing.hit_test(w, tol).is_none()).then_some(level)
}

/// A level's line and the boxes of its heads, over the drawing.
pub fn outline(painter: &Painter, xf: &Xf, drawing: &Drawing2D, level: LevelId, color: egui::Color32) {
    let Some(l) = drawing.levels.iter().find(|l| l.level == level) else { return };
    let s = Stroke::new(2.0, color);
    painter.line_segment([xf.to_screen(l.a), xf.to_screen(l.b)], s);
    for h in &l.heads {
        let size = (h.half * 2.0 * xf.scale).as_vec2().to_array().into();
        let rect = egui::Rect::from_center_size(xf.to_screen(h.center), size);
        painter.rect_stroke(rect, 2.0, Stroke::new(1.0, color), egui::StrokeKind::Middle);
    }
}

/// The level a right click at `w` falls on: on its head or near its line.
pub fn picked(drawing: &Drawing2D, w: DVec2, xf: &Xf) -> Option<LevelId> {
    drawing.level_at(w, PICK_PX / xf.scale.max(1e-9)).map(|(level, _)| level)
}

/// The context menu of the level a right click picked
/// (`Interaction::level_menu`), on the canvas's response.
pub fn menu(resp: &Response, state: &mut AppState) {
    let Some((view, level)) = state.interaction.level_menu else { return };
    let current = state.project().view(view).and_then(|v| v.level_heads.get(&level).copied()).unwrap_or_default();
    let mut command = None;
    let (mut type_change, mut edit) = (None, None);
    let open = resp.context_menu(|ui| {
        if ui.button(t!("menu-hide-level")).clicked() {
            command = Some(LevelHeadSet { hidden: Some(true), ..set(view, level) });
            ui.close();
        }
        ui.separator();
        ui.label(t!("level-heads"));
        let (mut left, mut right) = (current.heads.at_start(), current.heads.at_end());
        let ticked = ui.checkbox(&mut left, t!("level-heads-start")).changed()
            | ui.checkbox(&mut right, t!("level-heads-end")).changed();
        if ticked {
            let heads = Some(LevelHeads::at(left, right).code().to_string());
            command = Some(LevelHeadSet { heads, ..set(view, level) });
            ui.close();
        }
        ui.separator();
        // The level head type, which picks the head's family.
        ui.label(t!("level-head-type"));
        let p = state.project();
        let own = p.level(level).and_then(|l| l.head_type);
        let used = p.level_head_type_for(level).map(|t| t.id);
        let types: Vec<_> = p.level_head_types().map(|t| (t.id, t.name.clone())).collect();
        if types.is_empty() {
            ui.label(egui::RichText::new(t!("level-head-default")).italics());
        }
        for (id, name) in types {
            if ui.radio(used == Some(id), name).clicked() {
                if own != Some(id) {
                    type_change = Some(Some(id));
                }
                ui.close();
            }
        }
        if ui.button(t!("props-edit-type")).clicked() {
            edit = Some(used);
            ui.close();
        }
        ui.separator();
        if ui.add_enabled(!current.is_default(), egui::Button::new(t!("menu-reset-level"))).clicked() {
            command = Some(LevelHeadSet { reset: true, ..set(view, level) });
            ui.close();
        }
    });
    if open.is_none() && !resp.secondary_clicked() {
        state.interaction.level_menu = None;
    }
    if let Some(c) = command {
        crate::actions::run_command(state, c);
    }
    if let Some(t) = type_change {
        set_type(state, level, t);
    }
    // Editing the default first makes it a type (the project's first, so
    // every level without its own keeps being drawn the same).
    if let Some(used) = edit {
        let id = used.or_else(|| {
            let command = LevelHeadTypeCreate::default();
            crate::actions::run_command(state, command).and_then(|o| o["id"].as_u64()).map(ElementTypeId)
        });
        if let Some(id) = id {
            state.dialogs.type_editor = Some(id);
        }
    }
}

/// Draw `level`'s heads with the level head type `ty` (`None`: the project's first).
fn set_type(state: &mut AppState, level: LevelId, ty: Option<ElementTypeId>) {
    let command = LevelSet {
        level: Ref::Id(level.0),
        name: None,
        elevation: None,
        height: None,
        head_type: Some(ty.map(|t| Ref::Id(t.0))),
    };
    crate::actions::run_command(state, command);
}

/// The levels hidden in `view`, for the view's graphics dialog to show again.
pub fn hidden_levels(state: &AppState, view: ViewId) -> Vec<LevelId> {
    let Some(v) = state.project().view(view) else { return Vec::new() };
    v.level_heads.iter().filter(|(_, h)| h.hidden).map(|(level, _)| *level).collect()
}

/// The level nearest in height to where the menu was opened
/// (`Interaction::menu_at`) that `view` (an elevation or a section) hides or
/// draws without a head at either end.
pub fn hidden_head(state: &AppState, view: ViewId) -> Option<LevelId> {
    let project = state.project();
    let v = project.view(view).filter(|v| cc_core::level_head::shows_levels(&v.kind))?;
    let y = state.interaction.menu_at.unwrap_or_default().y;
    let hidden = v.level_heads.iter().filter(|(_, h)| h.hidden || h.heads == LevelHeads::None);
    let levels = hidden.filter_map(|(id, _)| project.level(*id));
    levels.min_by(|a, b| (a.elevation - y).abs().total_cmp(&(b.elevation - y).abs())).map(|l| l.id)
}

/// Show `level` in `view` again, with the head at its end (the default) when
/// it has none; the other levels stay as they are.
pub fn show_head(state: &mut AppState, view: ViewId, level: LevelId) {
    let current = state.project().view(view).and_then(|v| v.level_heads.get(&level).copied()).unwrap_or_default();
    let heads = (current.heads == LevelHeads::None).then(|| LevelHeads::End.code().to_string());
    crate::actions::run_command(state, LevelHeadSet { hidden: Some(false), heads, ..set(view, level) });
}

/// While the right-click menu offers to show a level's head in `view`: a
/// dashed line at that level.
pub fn paint_hidden_head(painter: &Painter, xf: &Xf, state: &AppState, view: ViewId) {
    if state.interaction.element_menu != Some(view) {
        return;
    }
    let level = hidden_head(state, view).and_then(|l| state.project().level(l));
    if let Some(level) = level {
        let y = xf.to_screen(DVec2::new(0.0, level.elevation)).y;
        let clip = painter.clip_rect();
        let line = [Pos2::new(clip.left(), y), Pos2::new(clip.right(), y)];
        painter.extend(egui::Shape::dashed_line(&line, Stroke::new(1.5, HIGHLIGHT), 6.0, 4.0));
    }
}

/// Show the levels hidden in `view` again.
pub fn show_hidden(state: &mut AppState, view: ViewId) {
    let levels: Vec<Ref> = hidden_levels(state, view).into_iter().map(|l| Ref::Id(l.0)).collect();
    if !levels.is_empty() {
        let command = LevelHeadSet { view: Ref::Id(view.0), levels, hidden: Some(false), ..Default::default() };
        crate::actions::run_command(state, command);
    }
}
