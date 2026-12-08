//! Groups in the app (issue #568): the group commands act on the group
//! being edited, else on the one group the selection touches
//! ([`target`]). *Edit Group* lets single members be picked (picking one
//! member no longer picks the whole group) so *Add to Group* and *Remove
//! from Group* can act on the selection; *Finish* ends it. *Rename Group*
//! opens a small dialog, and *Place Group* starts a tool that shows a copy
//! of the group under the cursor and places one per click (the engine's
//! `group_place`). The project browser lists the groups (see
//! [`crate::browser`]) and the properties palette names the selected one.

use crate::dialog::Dialog;
use crate::modify::paint_ghost;
use crate::paint::Xf;
use crate::settings;
use crate::state::AppState;
use crate::t;
use crate::theme::PALETTE;
use crate::tools::{Tool, draw_snap, snap_at};
use cc_core::{ElementId, GroupId, LevelId, PlanTransform, ViewId};
use cc_engine::Ref;
use cc_engine::commands::modify::{GroupAdd, GroupDelete, GroupPlace, GroupRemove, GroupRename};
use cc_views::Drawing2D;
use egui::{Context, Painter, Response, Ui};
use glam::DVec2;
use std::collections::BTreeSet;
use std::rc::Rc;

/// The app's group state: the group being edited and the preview of the
/// group being placed.
#[derive(Default)]
pub struct Groups {
    /// While some, picking a member picks it alone (not its whole group).
    pub editing: Option<GroupId>,
    preview: Option<Preview>,
}

/// A group drawn in one plan view on one level, built once per placement.
struct Preview {
    group: GroupId,
    view: ViewId,
    level: LevelId,
    revision: u64,
    drawing: Rc<Drawing2D>,
    ids: BTreeSet<ElementId>,
    anchor: DVec2,
}

/// The Rename Group dialog.
#[derive(Debug, Clone)]
pub struct RenameDialog {
    pub group: GroupId,
    pub name: String,
    pub error: Option<String>,
}

/// The group being edited, while it exists.
pub fn editing(state: &AppState) -> Option<GroupId> {
    state.groups.editing.filter(|g| state.project().groups.contains_key(g))
}

/// The group the group commands act on: the one being edited, else the one
/// group the selection touches.
pub fn target(state: &AppState) -> Option<GroupId> {
    if let Some(g) = editing(state) {
        return Some(g);
    }
    let project = state.project();
    let touched: BTreeSet<GroupId> = state.selection.iter().take(2000).filter_map(|id| project.group_of(*id)).collect();
    let mut it = touched.into_iter();
    match (it.next(), it.next()) {
        (Some(g), None) => Some(g),
        _ => None,
    }
}

/// The group whose members are exactly the selection (or the group being
/// edited): the one the properties palette names.
pub fn selected(state: &AppState) -> Option<GroupId> {
    if let Some(g) = editing(state) {
        return Some(g);
    }
    let g = target(state)?;
    (state.project().groups.get(&g)?.members == state.selection).then_some(g)
}

fn members(state: &AppState, g: GroupId) -> BTreeSet<ElementId> {
    state.project().groups.get(&g).map(|g| g.members.clone()).unwrap_or_default()
}

/// The selected elements *Add to Group* puts into [`target`].
pub fn to_add(state: &AppState) -> Vec<ElementId> {
    let Some(g) = target(state) else { return Vec::new() };
    let members = members(state, g);
    state.selection.iter().filter(|id| !members.contains(id)).copied().collect()
}

/// The selected members *Remove from Group* takes out of the group being
/// edited (outside Edit Group a pick takes the whole group).
pub fn to_remove(state: &AppState) -> Vec<ElementId> {
    let Some(g) = editing(state) else { return Vec::new() };
    let members = members(state, g);
    state.selection.iter().filter(|id| members.contains(id)).copied().collect()
}

/// Why *Add to Group* cannot run now.
pub fn add_refusal(state: &AppState) -> Option<String> {
    if target(state).is_none() {
        Some(t!("why-no-group"))
    } else if to_add(state).is_empty() {
        Some(t!("why-group-add"))
    } else {
        None
    }
}

/// Why *Remove from Group* cannot run now.
pub fn remove_refusal(state: &AppState) -> Option<String> {
    if editing(state).is_none() {
        Some(t!("why-group-edit-first"))
    } else if to_remove(state).is_empty() {
        Some(t!("why-group-remove"))
    } else {
        None
    }
}

/// Select a group's members.
pub fn select(state: &mut AppState, g: GroupId) {
    if state.tool != Tool::Select {
        state.set_tool(Tool::Select);
    }
    state.selection = members(state, g);
}

/// Start editing [`target`]: members can be picked alone.
pub fn edit_target(state: &mut AppState) {
    if let Some(g) = target(state) {
        edit(state, g);
    }
}

/// Start editing group `g`.
pub fn edit(state: &mut AppState, g: GroupId) {
    let Some(name) = state.project().groups.get(&g).map(|g| g.name.clone()) else { return };
    if state.tool != Tool::Select {
        state.set_tool(Tool::Select);
    }
    state.groups.editing = Some(g);
    state.selection.clear();
    // Modify stays while nothing is picked: it holds Finish.
    state.ribbon_tab = crate::state::RibbonTab::Modify;
    state.ribbon_tab_before = None;
    state.message = t!("msg-group-editing", "name" => name);
}

/// End Edit Group; the group is selected again.
pub fn finish(state: &mut AppState) {
    let Some(g) = state.groups.editing.take() else { return };
    if state.project().groups.contains_key(&g) {
        state.selection = members(state, g);
    } else {
        state.selection.clear();
    }
    state.message = t!("msg-group-finished");
}

/// Add the selected elements to [`target`] (the engine's `group_add`).
pub fn add_selection(state: &mut AppState) {
    let (Some(g), ids) = (target(state), to_add(state)) else { return };
    let command = GroupAdd { group: Ref::Id(g.0), ids: ids.iter().map(|id| id.0).collect() };
    if let Some(out) = crate::actions::run_command(state, command) {
        let count = out["added"].as_array().map_or(0, Vec::len);
        state.message = t!("msg-group-added", "count" => count);
        if editing(state).is_none() {
            state.selection = members(state, g);
        }
    }
}

/// Take the selected members out of the group being edited (the engine's
/// `group_remove`); emptying it ends Edit Group.
pub fn remove_selection(state: &mut AppState) {
    let (Some(g), ids) = (editing(state), to_remove(state)) else { return };
    let command = GroupRemove { group: Ref::Id(g.0), ids: ids.iter().map(|id| id.0).collect() };
    if let Some(out) = crate::actions::run_command(state, command) {
        state.message = t!("msg-group-removed", "count" => ids.len());
        if out["group_deleted"].as_bool() == Some(true) {
            state.groups.editing = None;
            state.message = t!("msg-group-emptied");
        }
    }
}

/// Open the Rename Group dialog for [`target`].
pub fn rename_target(state: &mut AppState) {
    if let Some(g) = target(state) {
        open_rename(state, g);
    }
}

/// Open the Rename Group dialog for `g`.
pub fn open_rename(state: &mut AppState, g: GroupId) {
    let Some(name) = state.project().groups.get(&g).map(|g| g.name.clone()) else { return };
    state.dialogs.group_rename = Some(RenameDialog { group: g, name, error: None });
}

/// Rename `g` (the engine's `group_rename`): the engine's refusal, if any.
pub fn rename(state: &mut AppState, g: GroupId, name: &str) -> Option<String> {
    match state.session.run(GroupRename { group: Ref::Id(g.0), name: name.to_string() }) {
        Ok(_) => None,
        Err(e) => Some(e.message),
    }
}

/// Dissolve `g`, its elements staying.
pub fn ungroup(state: &mut AppState, g: GroupId) {
    if crate::actions::run_command(state, GroupDelete { group: Ref::Id(g.0), elements: false }).is_some() {
        state.message = t!("msg-ungrouped");
    }
}

/// Delete `g` and its elements.
pub fn delete(state: &mut AppState, g: GroupId) {
    let gone = members(state, g);
    if let Some(out) = crate::actions::run_command(state, GroupDelete { group: Ref::Id(g.0), elements: true }) {
        state.selection.retain(|id| !gone.contains(id));
        state.message = t!("msg-group-deleted", "count" => out["deleted"].as_array().map_or(0, Vec::len));
    }
}

/// The dialog, while open.
pub fn show_rename(ctx: &Context, state: &mut AppState) {
    let Some(mut d) = state.dialogs.group_rename.clone() else { return };
    let mut ok = None;
    let mut enter = false;
    let response = Dialog::new("group-rename", t!("dlg-group-rename")).width(400.0).show(
        ctx,
        |ui| {
            settings::setting(ui, &t!("col-name"), None, |ui| {
                let r = ui.add(settings::text_edit(&mut d.name, 220.0));
                r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, t!("col-name")));
                enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
            if let Some(e) = &d.error {
                ui.add_space(6.0);
                settings::callout(ui, PALETTE.danger, e);
            }
        },
        |f| {
            ok = Some(f.primary(t!("action-ok")));
            f.secondary(t!("action-cancel"));
        },
    );
    if enter || (response.clicked.is_some() && response.clicked == ok) {
        let unchanged = state.project().groups.get(&d.group).is_some_and(|g| g.name == d.name.trim());
        match if unchanged { None } else { rename(state, d.group, &d.name) } {
            None => state.dialogs.group_rename = None,
            Some(e) => {
                d.error = Some(e);
                state.dialogs.group_rename = Some(d);
            }
        }
        return;
    }
    state.dialogs.group_rename = if response.clicked.is_some() || response.dismissed { None } else { Some(d) };
}

/// The rows of the properties palette for the selected group: its name
/// (renamed when the field is left) and its member count.
pub fn property_rows(ui: &mut Ui, state: &mut AppState) {
    let Some(g) = selected(state) else { return };
    let Some((name, count)) = state.project().groups.get(&g).map(|g| (g.name.clone(), g.members.len())) else {
        return;
    };
    crate::table::section(ui, "group", t!("group-group"), |ui| {
        let mut text = name.clone();
        let r = crate::table::row(ui, &t!("col-name"), |ui| {
            crate::table::live_text(ui, ("group-name", g.0), &mut text, |ui, t| ui.text_edit_singleline(t))
        });
        if r.lost_focus()
            && text.trim() != name
            && let Some(e) = rename(state, g, &text)
        {
            state.message = e;
        }
        crate::table::row(ui, &t!("label-group-members"), |ui| ui.label(count.to_string()));
        if editing(state) == Some(g) {
            crate::table::row(ui, &t!("label-group-mode"), |ui| ui.label(t!("group-mode-editing")));
        }
    });
}

/// Start placing copies of `g` in the active plan.
pub fn start_place(state: &mut AppState, g: GroupId) {
    if state.active_level().is_none() {
        state.message = t!("msg-plan-only");
        return;
    }
    let Some(name) = state.project().groups.get(&g).map(|g| g.name.clone()) else { return };
    state.groups.editing = None;
    state.groups.preview = None;
    state.set_tool(Tool::PlaceGroup { group: g });
    state.message = t!("hint-place-group", "name" => name);
}

/// Start placing copies of [`target`].
pub fn place_target(state: &mut AppState) {
    if let Some(g) = target(state) {
        start_place(state, g);
    }
}

/// The group as drawn in `view` on `level`, kept while the document does not change.
fn preview(
    state: &mut AppState,
    g: GroupId,
    view: ViewId,
    level: LevelId,
) -> Option<(Rc<Drawing2D>, BTreeSet<ElementId>, DVec2)> {
    let revision = state.session.doc.revision();
    if let Some(p) = &state.groups.preview
        && (p.group, p.view, p.level, p.revision) == (g, view, level, revision)
    {
        return Some((p.drawing.clone(), p.ids.clone(), p.anchor));
    }
    let members: Vec<ElementId> = members(state, g).into_iter().collect();
    let set = state.project().copy_set(&members);
    let (drawing, ids, anchor) = crate::clipboard::ghost(state.project(), &set, view, level, None)?;
    state.groups.preview =
        Some(Preview { group: g, view, level, revision, drawing: drawing.clone(), ids: ids.clone(), anchor });
    Some((drawing, ids, anchor))
}

/// The Place Group tool: a copy of the group follows the cursor (its
/// center on the snapped point) and each click places one on the view's
/// level, as a new group; Esc ends it.
#[allow(clippy::too_many_arguments)]
pub fn place_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    g: GroupId,
    view: ViewId,
    level: LevelId,
    xf: &Xf,
) {
    if !state.project().groups.contains_key(&g) {
        state.set_tool(Tool::Select);
        return;
    }
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let Some((drawing, ids, anchor)) = preview(state, g, view, level) else {
        if resp.clicked() {
            state.message = t!("msg-group-not-drawn");
        }
        return;
    };
    let shift = ui.input(|i| i.modifiers.shift);
    let s = snap_at(state, Some(level), raw, None, &[], xf.scale, shift);
    draw_snap(painter, xf, s);
    paint_ghost(painter, xf, &drawing, &ids, &PlanTransform::translate(s.point - anchor));
    if resp.clicked() {
        place(state, g, s.point - anchor, Some(level));
    }
}

/// A group dragged from the project browser over the plan `view` of
/// `level`: its ghost follows the pointer (snapped, like the Place Group
/// tool's) and, dropped, a copy is placed there. `true` while a group is
/// over the view, so the tool in use leaves the pointer alone.
pub fn browser_drop(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    view: ViewId,
    level: LevelId,
    xf: &Xf,
) -> bool {
    let over = resp.dnd_hover_payload::<crate::browser::GroupDrag>().map(|d| d.0);
    let dropped = resp.dnd_release_payload::<crate::browser::GroupDrag>().map(|d| d.0);
    let Some(g) = dropped.or(over) else { return false };
    if !state.project().groups.contains_key(&g) {
        return true;
    }
    let Some(raw) = ui.ctx().pointer_interact_pos().map(|p| xf.to_world(p)) else { return true };
    let Some((drawing, ids, anchor)) = preview(state, g, view, level) else {
        if dropped.is_some() {
            state.message = t!("msg-group-not-drawn");
        }
        return true;
    };
    ui.ctx().set_cursor_icon(egui::CursorIcon::Copy);
    let shift = ui.input(|i| i.modifiers.shift);
    let s = snap_at(state, Some(level), raw, None, &[], xf.scale, shift);
    draw_snap(painter, xf, s);
    paint_ghost(painter, xf, &drawing, &ids, &PlanTransform::translate(s.point - anchor));
    if dropped.is_some() {
        place(state, g, s.point - anchor, Some(level));
    }
    true
}

/// Place a copy of `g` moved by `delta` (the engine's `group_place`); the
/// copy's group is selected.
pub fn place(state: &mut AppState, g: GroupId, delta: DVec2, level: Option<LevelId>) {
    let command = GroupPlace {
        group: Ref::Id(g.0),
        delta: Some(delta.to_array()),
        position: None,
        level: level.map(|l| Ref::Id(l.0)),
        name: None,
    };
    let Some(out) = crate::actions::run_command(state, command) else { return };
    state.selection = out["created"]
        .as_array()
        .map(|a| a.iter().filter_map(serde_json::Value::as_u64).map(ElementId).collect())
        .unwrap_or_default();
    state.message = t!("msg-group-placed", "name" => out["name"].as_str().unwrap_or_default());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grouped() -> (AppState, GroupId, Vec<ElementId>) {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        let walls: Vec<ElementId> =
            state.project().elements_of(cc_core::Category::Wall).map(|e| e.id).take(3).collect();
        let ids: Vec<u64> = walls[..2].iter().map(|w| w.0).collect();
        let out = state.session.execute("group_create", serde_json::json!({"ids": ids, "name": "Pair"})).unwrap();
        (state, GroupId(out["id"].as_u64().unwrap()), walls)
    }

    #[test]
    fn editing_a_group_adds_and_removes_single_members() {
        let (mut state, g, walls) = grouped();
        state.selection = [walls[0]].into_iter().collect();
        state.follow_selection();
        assert_eq!(state.selection.len(), 2, "a pick takes the whole group");
        assert_eq!(target(&state), Some(g));
        assert_eq!(selected(&state), Some(g));
        assert_eq!(remove_refusal(&state), Some(t!("why-group-edit-first")));

        edit_target(&mut state);
        assert_eq!(editing(&state), Some(g));
        // While editing, a pick takes one element, and another one can be added.
        state.selection = [walls[2]].into_iter().collect();
        state.follow_selection();
        assert_eq!(state.selection.len(), 1);
        assert_eq!(add_refusal(&state), None);
        add_selection(&mut state);
        assert_eq!(members(&state, g).len(), 3);
        state.selection = [walls[0]].into_iter().collect();
        state.follow_selection();
        assert_eq!(state.selection.len(), 1, "a member alone");
        remove_selection(&mut state);
        assert_eq!(members(&state, g), [walls[1], walls[2]].into_iter().collect());
        finish(&mut state);
        assert_eq!(editing(&state), None);
        assert_eq!(state.selection, members(&state, g));
    }

    #[test]
    fn renaming_refuses_a_taken_name_and_placing_copies_the_group() {
        let (mut state, g, walls) = grouped();
        let other = state.session.execute("group_create", serde_json::json!({"ids": [walls[2].0, walls[2].0]}));
        assert!(other.is_err(), "two elements are needed");
        assert!(rename(&mut state, g, " ").is_some());
        assert_eq!(rename(&mut state, g, "Twin walls"), None);
        assert_eq!(state.project().groups[&g].name, "Twin walls");

        let before = state.project().groups.len();
        place(&mut state, g, DVec2::new(30.0, 0.0), None);
        assert_eq!(state.project().groups.len(), before + 1);
        let copy = state.project().group_of(*state.selection.first().unwrap()).unwrap();
        assert_eq!(state.project().groups[&copy].name, "Twin walls 2");
        assert_eq!(state.project().groups[&copy].source, Some(g));

        // Deleting the copy takes its elements along.
        let (n, copied) = (state.project().elements.len(), state.project().groups[&copy].members.len());
        assert!(copied >= 2, "the walls and their doors and windows");
        delete(&mut state, copy);
        assert_eq!(state.project().elements.len(), n - copied);
        assert!(state.selection.is_empty());
    }
}
