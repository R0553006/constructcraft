//! The arrow keys in 2D views: each press moves what is selected a little
//! way along the screen, ten times as far with Shift. How far follows the
//! zoom, in round steps of about a point on screen.

use crate::paint::Xf;
use crate::state::AppState;
use crate::t;
use crate::tools::Tool;
use cc_core::{ElementId, View, ViewId, ViewKind};
use cc_engine::Ref;
use cc_engine::commands::modify::ElementsNudge;
use cc_views::{Drawing2D, format};
use egui::{Event, Key, Ui};
use glam::DVec2;

/// Shift makes a nudge this much longer.
const FAR: f64 = 10.0;

/// The finest step, millimeters.
const FINEST_MM: f64 = 0.1;

/// The arrow presses of a frame.
struct Arrows {
    /// Steps to the right and up.
    steps: DVec2,
    /// Whether a key went down (and is not only held).
    fresh: bool,
}

/// The arrow keys pressed or repeating this frame in view `view`; none with
/// Ctrl or Alt down, or while a tool, a text field, a menu or a dialog is
/// using the keyboard.
fn arrows(ui: &Ui, state: &AppState, view: ViewId) -> Option<Arrows> {
    let ctx = ui.ctx();
    let idle = state.active_view == Some(view)
        && state.tool == Tool::Select
        && state.interaction.drag.is_none()
        && state.sketch.is_none()
        && state.component_env.is_none();
    if !idle || ctx.memory(|m| m.focused().is_some() || m.top_modal_layer().is_some()) || egui::Popup::is_any_open(ctx)
    {
        return None;
    }
    ui.input(|i| {
        let mut out = Arrows { steps: DVec2::ZERO, fresh: false };
        for event in &i.events {
            let Event::Key { key, pressed: true, repeat, modifiers, .. } = event else { continue };
            let dir = match key {
                Key::ArrowLeft => DVec2::NEG_X,
                Key::ArrowRight => DVec2::X,
                Key::ArrowUp => DVec2::Y,
                Key::ArrowDown => DVec2::NEG_Y,
                _ => continue,
            };
            if modifiers.command || modifiers.ctrl || modifiers.alt {
                continue;
            }
            out.steps += dir * if modifiers.shift { FAR } else { 1.0 };
            out.fresh |= !repeat;
        }
        (out.steps != DVec2::ZERO).then_some(out)
    })
}

/// The round step that shows at least a point long at `scale` points per
/// millimeter, in millimeters: 1, 2 or 5 and their tens, or in imperial
/// projects inches halved down to 1/64" and doubled up.
fn step_mm(scale: f64, imperial: bool) -> f64 {
    let least = 1.0 / scale.max(1e-9);
    if imperial {
        let inch = cc_core::units::INCH * 1000.0;
        return inch * (least / inch).log2().ceil().clamp(-6.0, 20.0).exp2();
    }
    if least <= FINEST_MM {
        return FINEST_MM;
    }
    let ten = 10f64.powf(least.log10().floor());
    [1.0, 2.0, 5.0].into_iter().map(|m| m * ten).find(|s| *s >= least * (1.0 - 1e-9)).unwrap_or(10.0 * ten)
}

/// A distance as the status bar tells it.
fn shown(mm: f64) -> String {
    if format::imperial() {
        format!("{}\"", format::trimmed(mm / (cc_core::units::INCH * 1000.0), 4))
    } else {
        format!("{} mm", format::trimmed(mm, 1))
    }
}

/// Say how far what was selected moved.
fn report(state: &mut AppState, mm: DVec2) {
    state.message = t!("msg-nudged", "distance" => shown(mm.length()));
}

/// Nudge the selection of 2D view `view`, its drawing shown through `xf`:
/// the elements selected, else the section mark or callout.
pub fn canvas(ui: &Ui, state: &mut AppState, view: &View, xf: &Xf, drawing: &Drawing2D) {
    if state.selection.is_empty() && state.section_selection.is_none() {
        return;
    }
    let Some(arrows) = arrows(ui, state, view.id) else { return };
    let mm = arrows.steps * step_mm(xf.scale / 1000.0, format::imperial());
    // Along the screen, also where the view is turned on it.
    let delta = xf.unturn(mm / 1000.0);
    if arrows.fresh {
        // Every press is an undo step; holding the key down goes on with it.
        state.session.doc.break_merge();
    }
    if !state.selection.is_empty() {
        elements(state, view.id, delta, mm);
        return;
    }
    let Some(mark) = state.section_selection else { return };
    let key = Some(crate::properties::key(("nudge-mark", mark)));
    let done = if let Some(h) = drawing.callouts.iter().find(|c| c.view == mark) {
        let rect = h.rect.translated(delta);
        crate::engine_edit::view(state, mark, key, |x| {
            x.set_callout_rect(rect);
        })
    } else if let Some(s) = drawing.sections.iter().find(|s| s.view == mark) {
        let delta = crate::section_mark::plan_delta(state, s, delta);
        if delta == DVec2::ZERO {
            return;
        }
        crate::section_mark::move_by(state, mark, key, delta)
    } else {
        false
    };
    if done {
        report(state, mm);
    }
}

fn nudge_of(view: ViewId, ids: &[ElementId], delta: DVec2, copies: u32) -> ElementsNudge {
    ElementsNudge {
        view: Ref::Id(view.0),
        ids: ids.iter().map(|id| id.0).collect(),
        delta: delta.to_array(),
        copy: copies > 0,
        count: (copies > 1).then_some(copies),
    }
}

/// `ids` dragged by `delta` in an elevation, a section, a legend or a
/// drafting view: moved as the view shows them or, with `copies`, so many
/// copied there, each `delta` from the one before. Returns the copies, which
/// are selected.
pub fn dragged(state: &mut AppState, view: ViewId, ids: &[ElementId], delta: DVec2, copies: u32) -> Vec<ElementId> {
    let Some(out) = crate::actions::run_command(state, nudge_of(view, ids, delta, copies)) else { return Vec::new() };
    let list = |what: &str| -> Vec<ElementId> {
        let ids = out[what].as_array().into_iter().flatten();
        ids.filter_map(serde_json::Value::as_u64).map(ElementId).collect()
    };
    let (created, pinned) = (list("created"), list("pinned_skipped").len());
    if pinned > 0 {
        state.message = t!("msg-pinned-skipped", "count" => pinned);
    } else if created.is_empty() && list("changed").is_empty() {
        state.message = t!("msg-nudge-fixed");
    }
    if !created.is_empty() {
        state.selection = created.iter().copied().collect();
    }
    created
}

fn elements(state: &mut AppState, view: ViewId, delta: DVec2, mm: DVec2) {
    let ids: Vec<ElementId> = state.selection.iter().copied().collect();
    let key = crate::properties::key(("nudge", view, &ids));
    let command = nudge_of(view, &ids, delta, 0);
    match state.session.run_merged(key, command) {
        Ok(out) => {
            let count = |what: &str| out[what].as_array().map_or(0, Vec::len);
            let (changed, pinned) = (count("changed"), count("pinned_skipped"));
            if pinned > 0 {
                state.message = t!("msg-pinned-skipped", "count" => pinned);
            } else if changed == 0 {
                state.message = t!("msg-nudge-fixed");
            } else {
                report(state, mm);
            }
        }
        Err(e) => state.message = e.message,
    }
}

/// Nudge the selected viewport of sheet `sheet`, shown at `scale` points
/// per paper millimeter.
pub fn sheet(ui: &Ui, state: &mut AppState, sheet: ViewId, scale: f64) {
    let Some((_, index)) = state.sheet_selection.filter(|(s, _)| *s == sheet) else { return };
    let Some(arrows) = arrows(ui, state, sheet) else { return };
    let mm = arrows.steps * step_mm(scale, format::imperial());
    if arrows.fresh {
        state.session.doc.break_merge();
    }
    let key = Some(crate::properties::key(("nudge-viewport", sheet, index)));
    let done = crate::engine_edit::view(state, sheet, key, |x| {
        if let ViewKind::Sheet { viewports, .. } = &mut x.kind
            && let Some(vp) = viewports.get_mut(index)
        {
            vp.center += mm;
        }
    });
    if done {
        report(state, mm);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_step_is_round_and_follows_the_zoom() {
        // Points per millimeter, and the step.
        for (scale, step) in [(0.01, 100.0), (0.04, 50.0), (0.3, 5.0), (0.5, 2.0), (1.0, 1.0), (4.0, 0.5), (900.0, 0.1)]
        {
            assert!((step_mm(scale, false) - step).abs() < 1e-9, "{scale}: {}", step_mm(scale, false));
        }
        let inch = |scale: f64| step_mm(scale / 25.4, true) / 25.4;
        for (scale, step) in [(0.3, 4.0), (1.0, 1.0), (3.0, 0.5), (1e6, 1.0 / 64.0)] {
            assert!((inch(scale) - step).abs() < 1e-9, "{scale}: {}", inch(scale));
        }
    }
}
