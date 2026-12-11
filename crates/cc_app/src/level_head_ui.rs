//! Levels in elevations and sections on the canvas (issue #453), as Revit
//! draws them: a level's head is dragged up or down off its line with an
//! elbow, so the heads of levels close together do not overlap (dropped
//! near the line it goes back onto it); the elbow's kink is dragged along
//! the line; dragged sideways, the head stretches the line's end, and the
//! ends of the levels aligned with it above and below go along (Shift
//! drags the one end alone). A right click on a level's line or head opens
//! its menu: hide it in the view, choose the ends that carry a head and the
//! level head type, edit the type, or put it back as by default. Every
//! change is one `level_head_set` (or `level_set` for the type).

use crate::paint::{PREVIEW, Xf};
use crate::state::AppState;
use crate::t;
use cc_core::level_head::LevelHeads;
use cc_core::{ElementTypeId, LevelId, ViewId};
use cc_engine::Ref;
use cc_engine::commands::level_heads::{LevelHeadSet, LevelHeadTypeCreate};
use cc_engine::commands::levels::LevelSet;
use cc_views::{Drawing2D, LevelHeadHandle};
use egui::{Painter, Response, Stroke};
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
/// a screen point): Revit's aligned level ends, which stretch together.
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
/// (`alone`: Shift, the line's end moves without the aligned ones).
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
        for heads in LevelHeads::ALL {
            if ui.radio(current.heads == heads, crate::i18n::tr(heads.key())).clicked() {
                command = Some(LevelHeadSet { heads: Some(heads.code().to_string()), ..set(view, level) });
                ui.close();
            }
        }
        ui.separator();
        // The level head type, as Revit's level type picks its head family.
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

/// Show the levels hidden in `view` again.
pub fn show_hidden(state: &mut AppState, view: ViewId) {
    let levels: Vec<Ref> = hidden_levels(state, view).into_iter().map(|l| Ref::Id(l.0)).collect();
    if !levels.is_empty() {
        let command = LevelHeadSet { view: Ref::Id(view.0), levels, hidden: Some(false), ..Default::default() };
        crate::actions::run_command(state, command);
    }
}
