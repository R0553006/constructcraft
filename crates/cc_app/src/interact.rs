//! The Interact tool: a click on a placed component runs its default action
//! (the engine's `component_interact`), so a door swings, a drawer slides or
//! a light turns on where it stands, in a 2D view or a 3D view, without its
//! properties being edited. A component's actions are made in its editor
//! (see [`crate::component_env`]) and are also buttons in its properties.

use crate::paint::Xf;
use crate::state::AppState;
use crate::t;
use crate::tools::Tool;
use cc_core::{ElementId, ElementKind, TypeData};
use cc_views::Drawing2D;
use egui::{Painter, Response, Ui};

/// How close to a component's linework a click must be, in pixels.
const REACH: f64 = 6.0;

/// Start the tool.
pub fn start(state: &mut AppState) {
    state.set_tool(Tool::Interact);
    state.message = t!("hint-interact");
}

/// How many actions the placed component `id` has (`None`: not a component).
pub fn actions_of(state: &AppState, id: ElementId) -> Option<usize> {
    let p = state.project();
    let e = p.element(id)?;
    let ElementKind::Component(_) = &e.kind else { return None };
    match p.element_type(e.type_id).map(|t| &t.data) {
        Some(TypeData::Component { def, .. }) => Some(def.actions.len()),
        _ => None,
    }
}

/// A click on `picked` (what was under the pointer): a component with an
/// action runs its first one; anything else says why nothing happened.
pub fn click(state: &mut AppState, picked: Option<ElementId>) {
    let Some(id) = picked else { return };
    match actions_of(state, id) {
        Some(n) if n > 0 => {
            let command = cc_engine::commands::component_script::ComponentInteract { element: id.0, action: None };
            if let Some(out) = crate::actions::run_command(state, command) {
                let action = out["action"].as_str().unwrap_or_default().to_string();
                state.message = t!("msg-interacted", "action" => action);
            }
        }
        Some(_) => state.message = t!("msg-no-actions"),
        None => state.message = t!("msg-interact-component"),
    }
}

/// The tool in a 2D view: the component under the pointer that has an
/// action is lit and takes a hand cursor; a click runs its action.
pub fn tool(ui: &Ui, resp: &Response, painter: &Painter, state: &mut AppState, xf: &Xf, drawing: &Drawing2D) {
    let at = |pos: egui::Pos2| drawing.hit_test(xf.to_world(pos), REACH / xf.scale);
    if let Some(id) = resp.hover_pos().and_then(at)
        && actions_of(state, id).is_some_and(|n| n > 0)
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let lit = std::collections::BTreeSet::from([id]);
        crate::modify::paint_ghost(painter, xf, drawing, &lit, &cc_core::PlanTransform::IDENTITY);
    }
    if resp.clicked() {
        click(state, resp.interact_pointer_pos().and_then(at));
    }
}
