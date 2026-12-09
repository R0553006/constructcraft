//! The app's end of the live link ([`cc_engine::live`]): while the
//! preference is on, the app listens for `ccad mcp` (an AI agent's MCP
//! server) and runs the commands it sends in the open project, between
//! frames, so the user sees each change as it is made. The agent can also
//! read what the user sees ([`context`]: the active view, the selection).
//!
//! Edits wait for a quiet moment: they are refused, with the reason, while a
//! dialog whose Cancel undoes its edits is open, a component is being edited,
//! a macro is being recorded or a long task runs. Commands that replace the
//! project (new, open, import) are refused while it has unsaved changes.

use crate::state::AppState;
use crate::t;
use cc_engine::live::{Server, Waker};
use cc_engine::{CommandKind, EngineError, ErrorCode};
use serde_json::{Value, json};

/// Requests answered in one frame at most (the rest wait for the next).
const PER_FRAME: usize = 64;
/// Elements of the selection listed by [`context`] at most.
const MAX_SELECTION: usize = 500;
/// The commands that replace the open project.
const REPLACING: [&str; 4] = ["project_new", "project_open", "ifc_import", "rvt_import"];

/// The listening side, kept by the app across documents.
#[derive(Default)]
pub struct Link {
    server: Option<Server>,
    /// Starting failed (no data folder, no port): not retried every frame.
    failed: bool,
}

impl Link {
    /// Listen while `on` (the preference), stop otherwise.
    pub fn follow(&mut self, ctx: &egui::Context, on: bool) {
        if !on {
            self.server = None;
            self.failed = false;
            return;
        }
        if self.server.is_some() || self.failed {
            return;
        }
        let Some(dir) = cc_engine::live::default_dir() else {
            self.failed = true;
            return;
        };
        let ctx = ctx.clone();
        let waker: Waker = std::sync::Arc::new(move || ctx.request_repaint());
        match Server::start(&dir, waker) {
            Ok(server) => self.server = Some(server),
            Err(e) => {
                log::warn!("live link: cannot listen: {e}");
                self.failed = true;
            }
        }
    }

    /// Answer the requests waiting; the number of agents connected goes to
    /// `state.live_clients` for the status bar.
    pub fn poll(&mut self, state: &mut AppState) {
        let Some(server) = &self.server else {
            state.live_clients = 0;
            return;
        };
        for _ in 0..PER_FRAME {
            let Some(request) = server.try_recv() else { break };
            let answer = answer(state, &request.method, request.params.clone());
            request.answer(answer);
        }
        state.live_clients = server.clients();
    }
}

/// The answer to one request.
pub fn answer(state: &mut AppState, method: &str, params: Value) -> Result<Value, EngineError> {
    match method {
        "hello" => Ok(json!({
            "app": "ConstructCraft",
            "version": env!("CARGO_PKG_VERSION"),
            "file": state.session.doc.path,
        })),
        "commands" => serde_json::to_value(state.session.commands())
            .map_err(|e| EngineError::new(ErrorCode::Internal, e.to_string())),
        "context" => Ok(context(state)),
        "execute" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            let args = params.get("args").cloned().unwrap_or_else(|| json!({}));
            execute(state, &name, args)
        }
        other => Err(EngineError::invalid(format!("unknown method: {other}"))),
    }
}

/// Why an edit cannot run now, if it cannot.
fn busy(state: &AppState) -> Option<&'static str> {
    if crate::jobs::busy(state) {
        Some("ConstructCraft is busy with a long task (opening, importing or a plugin command); retry in a moment.")
    } else if state.dialogs.edit_start.is_some() {
        Some(
            "the user has a dialog open in ConstructCraft whose Cancel would undo the change; retry when they have \
             closed it.",
        )
    } else if state.component_env.is_some() {
        Some("the user is editing a component in ConstructCraft; retry when they are back in the project.")
    } else if state.session.is_recording() {
        Some("the user is recording a macro in ConstructCraft; retry when the recording stops.")
    } else {
        None
    }
}

/// Run `name` in the app's session, as the command palette does.
fn execute(state: &mut AppState, name: &str, args: Value) -> Result<Value, EngineError> {
    let Some(kind) = state.session.kind_of(name) else {
        return Err(EngineError::new(ErrorCode::UnknownCommand, format!("unknown command: {name}")));
    };
    let replaces = REPLACING.contains(&name);
    if kind != CommandKind::Query
        && let Some(why) = busy(state)
    {
        return Err(EngineError::new(ErrorCode::Rejected, format!("{name} was not run: {why}")));
    }
    if replaces && state.project_open && state.session.doc.is_dirty() {
        return Err(EngineError::new(
            ErrorCode::Rejected,
            format!(
                "{name} was not run: the project open in ConstructCraft has unsaved changes. Ask the user to save \
                 or close it first."
            ),
        ));
    }
    if !replaces && kind != CommandKind::Query && !state.project_open {
        return Err(EngineError::new(
            ErrorCode::Rejected,
            format!(
                "{name} was not run: no project is open in ConstructCraft (its home screen is shown). Run \
                 project_new or project_open, or ask the user to open a project."
            ),
        ));
    }
    let before = state.session.replacements();
    let revision = state.session.doc.revision();
    let result = state.session.execute(name, args);
    let printed = state.session.take_extension_messages();
    crate::plugin_console::record(state, &printed);
    if state.session.replacements() != before {
        adopt(state);
        state.message = t!("live-opened", "command" => name);
    } else if result.is_ok() && state.session.doc.revision() != revision {
        state.message = t!("live-ran", "command" => name);
    }
    result
}

/// The document a command put in the session becomes the app's open project.
fn adopt(state: &mut AppState) {
    let doc = std::mem::replace(&mut state.session.doc, cc_core::Document::new(cc_engine::new_project()));
    let path = doc.path.clone();
    // The session already told the plugins it was opened.
    state.close_document(doc);
    state.project_open = true;
    state.show_home = false;
    if let Some(path) = path {
        crate::home::push_recent(&mut state.recent, &path, state.prefs.recent_count);
    }
}

/// What the user sees: the project, the active view and level, the
/// selection and the last change.
pub fn context(state: &AppState) -> Value {
    let project = state.project();
    let view = state.active_view.and_then(|id| project.view(id).map(|v| (id, v)));
    let level = state.active_level().and_then(|id| project.level(id).map(|l| (id, l)));
    let selection: Vec<Value> = state
        .selection
        .iter()
        .take(MAX_SELECTION)
        .filter_map(|id| project.elements.get(id).map(|e| (id, e)))
        .map(|(id, e)| json!({ "id": id.0, "category": cc_engine::category_name(e.category()) }))
        .collect();
    json!({
        "project_open": state.project_open,
        "file": state.session.doc.path,
        "name": project.info.name,
        "unsaved_changes": state.session.doc.is_dirty(),
        "active_view": view.map(|(id, v)| json!({ "id": id.0, "name": v.name, "kind": serde_json::to_value(&v.kind).unwrap_or(Value::Null) })),
        "active_level": level.map(|(id, l)| json!({ "id": id.0, "name": l.name })),
        "selection": selection,
        "selection_count": state.selection.len(),
        "last_change": state.session.doc.undo_name(),
        "revision": state.session.doc.revision(),
        "busy": busy(state),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cc_core::Document;

    fn state() -> AppState {
        let mut state = AppState::new(Document::new(cc_engine::new_project()));
        state.project_open = true;
        state.show_home = false;
        state
    }

    fn run(state: &mut AppState, name: &str, args: Value) -> Result<Value, EngineError> {
        answer(state, "execute", json!({ "name": name, "args": args }))
    }

    #[test]
    fn edits_run_in_the_open_project_and_show_in_the_status_bar() {
        let mut state = state();
        let out = run(&mut state, "wall_create", json!({"start": [0, 0], "end": [4, 0]})).unwrap();
        let id = cc_core::ElementId(out["id"].as_u64().unwrap());
        assert!(state.project().elements.contains_key(&id));
        assert!(state.message.contains("wall_create"), "{}", state.message);
        // The user selects it; the agent sees the selection.
        state.selection.insert(id);
        let context = answer(&mut state, "context", json!({})).unwrap();
        assert_eq!(context["selection"][0]["id"], id.0);
        assert_eq!(context["selection"][0]["category"], "wall");
        assert_eq!(context["unsaved_changes"], true);
        assert!(context["busy"].is_null());
        assert_eq!(run(&mut state, "nope", json!({})).unwrap_err().code, ErrorCode::UnknownCommand);
    }

    #[test]
    fn edits_wait_while_a_dialog_can_cancel_them() {
        let mut state = state();
        crate::dialog::session::begin(&mut state);
        let refused = run(&mut state, "wall_create", json!({"start": [0, 0], "end": [4, 0]})).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Rejected);
        assert!(refused.message.contains("dialog"), "{}", refused.message);
        // Queries still answer.
        assert!(run(&mut state, "elements_list", json!({})).is_ok());
        crate::dialog::session::commit(&mut state);
        assert!(run(&mut state, "wall_create", json!({"start": [0, 0], "end": [4, 0]})).is_ok());
    }

    #[test]
    fn a_replaced_project_becomes_the_open_one_unless_changes_would_be_lost() {
        let mut state = state();
        run(&mut state, "wall_create", json!({"start": [0, 0], "end": [4, 0]})).unwrap();
        let refused = run(&mut state, "project_new", json!({})).unwrap_err();
        assert!(refused.message.contains("unsaved"), "{}", refused.message);
        assert_eq!(state.project().elements.len(), 1);

        state.session.doc.mark_saved();
        let generation = state.generation;
        run(&mut state, "project_new", json!({})).unwrap();
        assert!(state.project().elements.is_empty());
        assert_ne!(state.generation, generation, "the app's views follow the new project");
        assert!(state.project_open && !state.show_home);
        // Edits now go to the new project.
        run(&mut state, "wall_create", json!({"start": [0, 0], "end": [4, 0]})).unwrap();
        assert_eq!(state.project().elements.len(), 1);
    }

    #[test]
    fn without_an_open_project_only_queries_and_opening_run() {
        let mut state = state();
        state.project_open = false;
        state.show_home = true;
        let refused = run(&mut state, "wall_create", json!({"start": [0, 0], "end": [4, 0]})).unwrap_err();
        assert!(refused.message.contains("no project is open"), "{}", refused.message);
        assert!(run(&mut state, "elements_list", json!({})).is_ok());
        run(&mut state, "project_new", json!({})).unwrap();
        assert!(state.project_open && !state.show_home);
    }
}
