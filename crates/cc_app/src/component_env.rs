//! The component modeling environment: a workspace of its own where one
//! component is shaped. It replaces the project's views with the
//! component's plan, front, side and 3D views, the ribbon with the *Create*
//! tab and the left panel with the component's parameters, types and the
//! selected reference plane or dimension.
//!
//! Every change is an engine command on the component (`component_*`), so
//! it applies to every type of the component and undoes like any edit.
//! *Finish* keeps the changes; *Cancel* undoes everything done since the
//! environment opened.

use crate::paint::{PaintOptions, Xf, paint_drawing};
use crate::state::AppState;
use crate::t;
use crate::theme::{self, PALETTE};
use cc_core::component::SketchPlane;
use cc_core::{ElementTypeId, PlaneAxis, TypeData};
use cc_engine::Ref;
use cc_engine::commands::component as cmd;
use cc_views::{ComponentView, ComponentViewKind, component_view};
use egui::{Color32, Pos2, Sense, Stroke, Ui, vec2};
use egui_dock::{DockArea, DockState, NodeIndex, TabViewer};
use glam::DVec2;
use std::collections::BTreeMap;

/// Scale the views open at (text and dimension sizes): 1:10.
pub(crate) const VIEW_SCALE: u32 = 10;
/// Scales the views can be drawn at, picked in the options bar.
const SCALES: [u32; 8] = [1, 2, 5, 10, 20, 25, 50, 100];
/// Pick distance, screen points.
const PICK_PX: f32 = 6.0;

/// What is selected in the environment.
#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    Plane(String),
    Dimension(usize),
    /// A piece, by its index in the definition.
    Piece(usize),
    /// An equality (EQ), by its index.
    Equal(usize),
    /// A connector, by its index.
    Connector(usize),
    /// 2D pieces of a title block, by their indices in `def.sheet`.
    Sheet(Vec<usize>),
}

/// The tool of the environment.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum EnvTool {
    #[default]
    Select,
    /// Two clicks along the plane's line in a view.
    RefPlane { first: Option<(ComponentViewKind, DVec2)> },
    /// Two parallel planes, then the line's place.
    Dimension { first: Option<(ComponentViewKind, String)> },
    /// Three parallel planes: an outer one, the one kept halfway, the other.
    Equal { picked: Vec<String>, view: Option<ComponentViewKind> },
    /// A click in the plan, front or side view places a connector.
    Connector,
    /// A click on a title block's Sheet view places a text.
    SheetText,
    /// A drag on a title block's Sheet view places a picture.
    SheetImage { picture: std::sync::Arc<crate::title_block_env::Picture>, start: Option<DVec2> },
}

/// Pan and zoom of one view.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Camera {
    center: DVec2,
    /// Screen points per meter.
    scale: f64,
}

pub struct Env {
    /// The type the environment shows (its parameter values).
    pub type_id: ElementTypeId,
    pub dock: DockState<ComponentViewKind>,
    pub pick: Option<Pick>,
    pub tool: EnvTool,
    /// Undo depth when the environment opened (Cancel goes back to it).
    pub start_depth: usize,
    /// The component was made as the environment opened (*New Component*):
    /// *Finish* picks the tool that places it.
    pub created: bool,
    cameras: BTreeMap<u8, Camera>,
    /// Text being typed in the panel's fields, until committed.
    drafts: BTreeMap<String, String>,
    /// Scale the views are drawn at (1:`scale`): the size of their texts and dimensions.
    pub scale: u32,
    /// A title block shows on one Sheet view instead ([`crate::title_block_env`]).
    pub sheet: Option<crate::title_block_env::SheetEditor>,
}

impl Env {
    fn new(type_id: ElementTypeId, start_depth: usize) -> Self {
        let mut dock = DockState::new(vec![ComponentViewKind::Plan]);
        let surface = dock.main_surface_mut();
        let [left, right] = surface.split_right(NodeIndex::root(), 0.5, vec![ComponentViewKind::Front]);
        surface.split_below(left, 0.5, vec![ComponentViewKind::Side]);
        surface.split_below(right, 0.5, vec![ComponentViewKind::ThreeD]);
        Self {
            type_id,
            dock,
            pick: None,
            tool: EnvTool::Select,
            start_depth,
            created: false,
            cameras: BTreeMap::new(),
            scale: VIEW_SCALE,
            drafts: BTreeMap::new(),
            sheet: None,
        }
    }
}

/// Open the environment on the component of type `type_id` (a title block
/// previews the active sheet).
pub fn open(state: &mut AppState, type_id: ElementTypeId) {
    let sheet = crate::actions::active_sheet(state);
    open_on(state, type_id, sheet);
}

/// Open the environment on component type `type_id`; a title block
/// previews `sheet` (its paper and fields), or sample values on A3 paper
/// when there is none.
pub fn open_on(state: &mut AppState, type_id: ElementTypeId, sheet: Option<cc_core::ViewId>) {
    match state.project().element_type(type_id).map(|t| &t.data) {
        // Detail components are 2D: their pieces are edited with commands.
        Some(TypeData::Component { def, .. }) if def.kind == cc_core::ComponentKind::Detail => {
            state.message = t!("msg-detail-component-edit");
            return;
        }
        Some(TypeData::Component { .. }) => {}
        _ => return,
    }
    state.set_tool(crate::tools::Tool::Select);
    state.selection.clear();
    let mut env = Env::new(type_id, state.session.doc.undo_depth());
    let title_block = matches!(
        state.project().element_type(type_id).map(|t| &t.data),
        Some(TypeData::Component { def, .. }) if def.kind == cc_core::ComponentKind::TitleBlock
    );
    if title_block {
        let system = state.project().measurement_system();
        env.sheet = Some(crate::title_block_env::SheetEditor::new(sheet, system));
    }
    state.component_env = Some(env);
}

/// Open the environment on the component type `type_id` just made, at
/// undo depth `start_depth` before it was: *Cancel Editing* removes it.
pub fn open_new(state: &mut AppState, type_id: ElementTypeId, start_depth: usize) {
    open_on(state, type_id, None);
    if let Some(env) = state.component_env.as_mut() {
        env.start_depth = start_depth;
        env.created = true;
    }
}

/// The type of the selected component element, or the one the component tool places.
pub fn target_type(state: &AppState) -> Option<ElementTypeId> {
    let p = state.project();
    let from_selection = state.selection.iter().find_map(|id| {
        let e = p.element(*id)?;
        matches!(
            p.element_type(e.type_id).map(|t| &t.data),
            Some(TypeData::Component { def, .. }) if def.kind != cc_core::ComponentKind::Detail
        )
        .then_some(e.type_id)
    });
    from_selection.or(match state.tool {
        crate::tools::Tool::Component { type_id } => Some(type_id),
        _ => None,
    })
}

/// Save the component as a `.ccomp` file.
pub fn save_file(state: &mut AppState) {
    if let Some((name, _)) = component(state) {
        crate::actions::save_component(state, &name);
    }
}

/// Leave the environment keeping the changes.
pub fn finish(state: &mut AppState) {
    state.sketch = None;
    // A component with nothing to place (no pieces, no opening) is kept
    // without picking its tool.
    let empty = component(state).is_some_and(|(_, def)| def.items.is_empty() && def.opening.is_none());
    if let Some(env) = state.component_env.take()
        && env.created
    {
        if empty {
            let name = state.project().element_type(env.type_id).map(|t| t.name.clone()).unwrap_or_default();
            state.message = t!("msg-component-empty", "name" => name);
            return;
        }
        crate::new_component_dialog::place(state, env.type_id);
    }
}

/// Leave the environment undoing every change made in it.
pub fn cancel(state: &mut AppState) {
    state.sketch = None;
    if let Some(env) = state.component_env.take() {
        state.session.undo_to(env.start_depth);
    }
}

/// The component's definition, name and parameter values of the shown type.
pub(crate) fn component(state: &AppState) -> Option<(String, cc_core::ComponentDef)> {
    let env = state.component_env.as_ref()?;
    match state.project().element_type(env.type_id).map(|t| &t.data) {
        Some(TypeData::Component { component, def }) => Some((component.clone(), def.clone())),
        _ => None,
    }
}

pub(crate) fn type_ref(state: &AppState) -> Ref {
    Ref::Id(state.component_env.as_ref().map_or(0, |e| e.type_id.0))
}

/// The view of the environment's component in `kind`.
/// The scale the views are drawn at (1:10 with no environment open).
pub(crate) fn view_scale(state: &AppState) -> u32 {
    state.component_env.as_ref().map_or(VIEW_SCALE, |e| e.scale)
}

fn view(state: &AppState, kind: ComponentViewKind) -> Option<ComponentView> {
    let (_, def) = component(state)?;
    Some(component_view(&def, &BTreeMap::new(), kind, view_scale(state)))
}

// --- Picking (pure, tested) ---

/// The plane a two-click line in view `kind` makes: the axis it is square
/// to and its position. Mostly vertical lines make planes of constant u.
pub fn plane_from_line(kind: ComponentViewKind, a: DVec2, b: DVec2) -> Option<(PlaneAxis, f64)> {
    let d = b - a;
    if d.length() < 1e-9 {
        return None;
    }
    let vertical = d.y.abs() >= d.x.abs();
    let axis = match (kind, vertical) {
        (ComponentViewKind::Plan | ComponentViewKind::Front, true) => PlaneAxis::X,
        (ComponentViewKind::Side, true) => PlaneAxis::Y,
        (ComponentViewKind::Plan, false) => PlaneAxis::Y,
        (ComponentViewKind::Front | ComponentViewKind::Side, false) => PlaneAxis::Z,
        (ComponentViewKind::ThreeD, _) => return None,
    };
    let at = if vertical { (a.x + b.x) / 2.0 } else { (a.y + b.y) / 2.0 };
    // To the millimeter (1/16" in imperial projects).
    Some((axis, crate::tools::round_fine(at)))
}

/// The plane of `view` whose line passes within `tol` (model units) of `p`.
pub fn plane_at(view: &ComponentView, p: DVec2, tol: f64) -> Option<String> {
    view.planes
        .iter()
        .map(|pl| (cc_geom::polygon::closest_on_segment(pl.a, pl.b, p).0.distance(p), pl))
        .filter(|(d, _)| *d <= tol)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, pl)| pl.name.clone())
}

/// The piece with an edge within `tol` of `p`.
pub fn piece_at(view: &ComponentView, p: DVec2, tol: f64) -> Option<usize> {
    view.pieces
        .iter()
        .flat_map(|(i, edges)| edges.iter().map(move |(a, b)| (*i, *a, *b)))
        .map(|(i, a, b)| (cc_geom::polygon::closest_on_segment(a, b, p).0.distance(p), i))
        .filter(|(d, _)| *d <= tol)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, i)| i)
}

/// The connector whose marker is within `tol` of `p`.
pub fn connector_at(view: &ComponentView, p: DVec2, tol: f64) -> Option<usize> {
    view.connectors
        .iter()
        .map(|k| (k.point.distance(p), k.index))
        .filter(|(d, _)| *d <= tol)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, i)| i)
}

/// Where a click at `p` in view `kind` places a connector: `x`, `y` and `z`
/// as expressions, each coordinate of the view locked to a plane seen
/// edge-on within `tol` (else to the millimeter), the depth at 0; and the
/// way runs leave it (down in plan, back elsewhere).
pub fn connector_from_click(
    view: &ComponentView,
    kind: ComponentViewKind,
    p: DVec2,
    tol: f64,
) -> Option<([String; 3], cc_core::component::ConnectorDirection)> {
    use cc_core::component::ConnectorDirection;
    let snap = |vertical: bool, at: f64| -> String {
        let near = view
            .planes
            .iter()
            .filter(|pl| ((pl.b - pl.a).x.abs() < 1e-9) == vertical)
            .map(|pl| ((if vertical { pl.a.x } else { pl.a.y } - at).abs(), &pl.name))
            .filter(|(d, _)| *d <= tol)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        match near {
            Some((_, name)) => name.clone(),
            None => format!("{}", crate::tools::round_fine(at)),
        }
    };
    let (u, v) = (snap(true, p.x), snap(false, p.y));
    let zero = || "0".to_string();
    match kind {
        ComponentViewKind::Plan => Some(([u, v, zero()], ConnectorDirection::Down)),
        ComponentViewKind::Front => Some(([u, zero(), v], ConnectorDirection::Back)),
        ComponentViewKind::Side => Some(([zero(), u, v], ConnectorDirection::Back)),
        ComponentViewKind::ThreeD => None,
    }
}

/// Paint the connectors of a view: a ring in their system's color, an arrow
/// the way runs leave, a dot when that is toward the viewer and a cross
/// when it is away; the picked one ringed in the accent color.
fn paint_connectors(painter: &egui::Painter, view: &ComponentView, xf: &Xf, picked: Option<usize>) {
    for k in &view.connectors {
        let [r, g, b] = k.system.default_color();
        let color = Color32::from_rgb(r, g, b);
        let at = xf.to_screen(k.point);
        let radius = k.radius.map_or(5.0, |r| (r * xf.scale) as f32).clamp(5.0, 40.0);
        painter.circle(at, radius, color.gamma_multiply(0.25), Stroke::new(1.5, color));
        match k.facing {
            1 => {
                painter.circle_filled(at, 2.0, color);
            }
            -1 => {
                let d = radius * 0.6;
                painter.line_segment([at + vec2(-d, -d), at + vec2(d, d)], Stroke::new(1.2, color));
                painter.line_segment([at + vec2(-d, d), at + vec2(d, -d)], Stroke::new(1.2, color));
            }
            _ => {
                let dir = vec2(k.dir.x as f32, -k.dir.y as f32);
                let tip = at + dir * (radius + 14.0);
                painter.arrow(at + dir * radius, tip - (at + dir * radius), Stroke::new(1.5, color));
            }
        }
        if picked == Some(k.index) {
            painter.circle_stroke(at, radius + 4.0, Stroke::new(1.5, PALETTE.accent));
        }
    }
}

/// The dimension whose line or text is within `tol` of `p`.
pub fn dimension_at(view: &ComponentView, p: DVec2, tol: f64) -> Option<usize> {
    nearest_dimension(&view.dimensions, p, tol)
}

/// The equality (EQ) one of whose dimensions is within `tol` of `p`.
pub fn equal_at(view: &ComponentView, p: DVec2, tol: f64) -> Option<usize> {
    nearest_dimension(&view.equals, p, tol)
}

fn nearest_dimension(dims: &[cc_views::ViewDimension], p: DVec2, tol: f64) -> Option<usize> {
    dims.iter()
        .map(|d| (d.distance_to(p), d.index))
        .filter(|(dist, _)| *dist <= tol)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, i)| i)
}

/// Three planes picked for an equality, in any order, as outer, middle
/// (the one between the others where the view shows them) and outer; `None`
/// unless they are three parallel planes of the view.
pub fn equal_order(view: &ComponentView, picked: &[String]) -> Option<[String; 3]> {
    let mut planes: Vec<(f64, bool, &String)> = picked
        .iter()
        .map(|n| {
            let pl = view.planes.iter().find(|pl| pl.name == *n)?;
            let vertical = (pl.b - pl.a).x.abs() < 1e-9;
            Some((if vertical { pl.a.x } else { pl.a.y }, vertical, n))
        })
        .collect::<Option<_>>()?;
    let [first, ..] = planes.as_slice() else { return None };
    if planes.len() != 3 || planes.iter().any(|p| p.1 != first.1) {
        return None;
    }
    planes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let [a, m, b] = planes.as_slice() else { return None };
    Some([a.2.clone(), m.2.clone(), b.2.clone()])
}

/// Where the padlock of a dimension sits on screen: past the end of its text.
fn padlock_rect(d: &cc_views::ViewDimension, xf: &Xf) -> egui::Rect {
    let along = DVec2::from_angle(d.text_angle);
    let at = d.text_pos + along.perp() * (d.text_height / 2.0) + along * (d.text_width / 2.0);
    let dir = egui::vec2(along.x as f32, -along.y as f32);
    egui::Rect::from_center_size(xf.to_screen(at) + dir * 12.0, egui::vec2(14.0, 14.0))
}

fn view_name(kind: ComponentViewKind) -> &'static str {
    match kind.plane() {
        Some(SketchPlane::Plan) => "plan",
        Some(SketchPlane::Front) => "front",
        _ => "side",
    }
}

// --- Layout ---

/// The *Create* tab of the ribbon.
pub fn ribbon(ui: &mut Ui, state: &mut AppState) {
    if crate::title_block_env::is_open(state) {
        crate::title_block_env::ribbon(ui, state);
        return;
    }
    use crate::commands::UiCommand::*;
    let title = component(state).map(|(name, _)| name).unwrap_or_default();
    crate::title_bar::row(ui, &crate::title_bar::title(state), |ui| {
        ui.label(theme::title(t!("comp-env-title", "name" => title)));
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        crate::ribbon::env_group(ui, state, t!("group-selection"), &[Select]);
        crate::ribbon::env_group(
            ui,
            state,
            t!("comp-env-group-forms"),
            &[CompExtrusion, CompRevolution, CompSweep, CompBlend],
        );
        crate::ribbon::env_group(ui, state, t!("comp-env-group-datum"), &[CompRefPlane, CompDimension, CompEqual]);
        crate::ribbon::env_group(ui, state, t!("comp-connectors"), &[CompConnector]);
        crate::ribbon::env_group(ui, state, t!("comp-env-group-component"), &[CompSaveFile]);
        crate::ribbon::env_group(ui, state, t!("comp-env-group-editor"), &[CompFinish, CompCancel]);
    });
}

/// The hint of the active tool, for the options bar.
pub fn options(ui: &mut Ui, state: &mut AppState) {
    if crate::title_block_env::is_open(state) {
        crate::title_block_env::options(ui, state);
        return;
    }
    let Some(env) = &state.component_env else { return };
    let hint = match &env.tool {
        EnvTool::Select => t!("comp-env-hint-select"),
        EnvTool::RefPlane { first: None } => t!("comp-env-hint-plane"),
        EnvTool::RefPlane { first: Some(_) } => t!("comp-env-hint-plane-second"),
        EnvTool::Dimension { first: None } => t!("comp-env-hint-dimension"),
        EnvTool::Dimension { first: Some(_) } => t!("comp-env-hint-dimension-second"),
        EnvTool::Equal { picked, .. } => t!("comp-env-hint-equal", "count" => picked.len() + 1),
        EnvTool::Connector => t!("comp-env-hint-connector"),
        EnvTool::SheetText => t!("tb-hint-text"),
        EnvTool::SheetImage { .. } => t!("tb-hint-image"),
    };
    ui.label(theme::muted(hint));
    scale_picker(ui, state);
}

/// The scale the views are drawn at, which sizes their texts and
/// dimensions (a small component reads better at 1:1, a large one at 1:50).
fn scale_picker(ui: &mut Ui, state: &mut AppState) {
    let Some(env) = state.component_env.as_mut() else { return };
    ui.separator();
    ui.label(t!("prop-scale"));
    let mut scale = env.scale;
    egui::ComboBox::from_id_salt("comp-env-scale").selected_text(format!("1:{scale}")).show_ui(ui, |ui| {
        for s in SCALES {
            ui.selectable_value(&mut scale, s, format!("1:{s}"));
        }
    });
    env.scale = scale;
}

/// The central area: the component's views in tabs.
pub fn central(ui: &mut Ui, state: &mut AppState) {
    if crate::title_block_env::is_open(state) {
        crate::title_block_env::central(ui, state);
        return;
    }
    let Some(mut dock) = state.component_env.as_mut().map(|e| std::mem::replace(&mut e.dock, DockState::new(vec![])))
    else {
        return;
    };
    DockArea::new(&mut dock)
        .id(egui::Id::new("component-env-dock"))
        .style(theme::dock_style(ui.style()))
        .show_leaf_collapse_buttons(false)
        .show_leaf_close_all_buttons(false)
        .show_close_buttons(false)
        .show_inside(ui, &mut Tabs { state });
    if let Some(env) = state.component_env.as_mut() {
        env.dock = dock;
    }
}

struct Tabs<'a> {
    state: &'a mut AppState,
}

impl TabViewer for Tabs<'_> {
    type Tab = ComponentViewKind;

    fn id(&mut self, tab: &mut ComponentViewKind) -> egui::Id {
        egui::Id::new(("component-env-view", *tab as u8))
    }

    fn title(&mut self, tab: &mut ComponentViewKind) -> egui::WidgetText {
        crate::i18n::tr(tab.key()).into()
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut ComponentViewKind) {
        canvas(ui, self.state, *tab);
    }

    fn scroll_bars(&self, _tab: &ComponentViewKind) -> [bool; 2] {
        [false, false]
    }
}

/// One view: pan (middle or right drag), zoom (wheel), picking and the tools.
fn canvas(ui: &mut Ui, state: &mut AppState, kind: ComponentViewKind) {
    let Some(view) = view(state, kind) else { return };
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, PALETTE.paper);
    let key = kind as u8;
    let Some(env) = state.component_env.as_mut() else { return };
    let mut cam = *env.cameras.entry(key).or_insert_with(|| fit(&view, rect));
    if resp.dragged_by(egui::PointerButton::Middle) || resp.dragged_by(egui::PointerButton::Secondary) {
        let d = resp.drag_delta();
        cam.center -= DVec2::new(d.x as f64, -d.y as f64) / cam.scale;
    }
    if let Some(hover) = resp.hover_pos() {
        let gesture = crate::gestures::read(ui);
        let d = gesture.pan;
        cam.center -= DVec2::new(d.x as f64, -d.y as f64) / cam.scale;
        let factor = gesture.zoom(0.002);
        if (factor - 1.0).abs() > 1e-6 {
            let before = to_world(cam, rect, hover);
            cam.scale = (cam.scale * factor).clamp(5.0, 50_000.0);
            cam.center += before - to_world(cam, rect, hover);
        }
    }
    if resp.double_clicked_by(egui::PointerButton::Middle) {
        cam = fit(&view, rect);
    }
    env.cameras.insert(key, cam);
    let xf = Xf { screen: rect.center(), origin: cam.center, scale: cam.scale, turn: glam::DVec2::X };
    // Text stays readable when zoomed out.
    let px_per_mm = (cam.scale * f64::from(env.scale) / 1000.0).max(4.5);
    let none = Default::default();
    paint_drawing(&painter, &view.drawing, &xf, &PaintOptions { highlight: &none, px_per_mm, mono: None, only: None });
    if !view.errors.is_empty() {
        painter.text(
            rect.left_bottom() + vec2(8.0, -8.0),
            egui::Align2::LEFT_BOTTOM,
            view.errors.join(" · "),
            egui::FontId::proportional(12.0),
            PALETTE.danger,
        );
    }
    let tol = f64::from(PICK_PX) / cam.scale;
    let hover = resp.hover_pos().map(|p| xf.to_world(p));
    let highlight = |name: &str, color: Color32| {
        if let Some(pl) = view.planes.iter().find(|p| p.name == name) {
            painter.line_segment([xf.to_screen(pl.a), xf.to_screen(pl.b)], Stroke::new(2.0, color));
        }
    };
    let pick = env.pick.clone();
    if let Some(Pick::Plane(name)) = &pick {
        highlight(name, PALETTE.accent);
    }
    let mark_dimension = |d: &cc_views::ViewDimension, color: Color32| {
        painter.line_segment([xf.to_screen(d.line.0), xf.to_screen(d.line.1)], Stroke::new(2.0, color));
        let along = DVec2::from_angle(d.text_angle);
        let up = along.perp();
        let (w, h) = (along * (d.text_width / 2.0 + 2.0 / xf.scale), up * d.text_height);
        let base = d.text_pos;
        let corners = [base - w, base + w, base + w + h, base - w + h].map(|p| xf.to_screen(p));
        painter.add(egui::Shape::closed_line(corners.to_vec(), Stroke::new(1.0, color)));
    };
    if let Some(Pick::Dimension(i)) = pick
        && let Some(d) = view.dimensions.iter().find(|d| d.index == i)
    {
        mark_dimension(d, PALETTE.accent);
    }
    if let Some(Pick::Equal(i)) = pick {
        for d in view.equals.iter().filter(|d| d.index == i) {
            mark_dimension(d, PALETTE.accent);
        }
    }
    // Locked dimensions show a closed padlock; the picked one (not driven by
    // a label) an open or closed one that a click toggles.
    let picked_dim = match pick {
        Some(Pick::Dimension(i)) => view.dimensions.iter().find(|d| d.index == i && d.label.is_none()),
        _ => None,
    };
    for d in view.dimensions.iter().filter(|d| d.locked && picked_dim.is_none_or(|p| p.index != d.index)) {
        crate::dim_edit::paint_padlock(&painter, padlock_rect(d, &xf), true, PALETTE.text_muted);
    }
    let mut toggle_lock = None;
    if let Some(d) = picked_dim {
        let rect = padlock_rect(d, &xf);
        let hovered = resp.hover_pos().is_some_and(|p| rect.expand(2.0).contains(p));
        let color = if hovered || d.locked { PALETTE.accent } else { PALETTE.text_muted };
        crate::dim_edit::paint_padlock(&painter, rect, d.locked, color);
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            resp.clone().on_hover_text_at_pointer(t!("hint-comp-dim-lock"));
            if resp.clicked_by(egui::PointerButton::Primary) {
                toggle_lock = Some((d.index, !d.locked));
            }
        }
    }
    if let Some((index, locked)) = toggle_lock {
        let command = cmd::ComponentDimensionSet {
            type_ref: type_ref(state),
            index,
            label: None,
            value: None,
            place: None,
            locked: Some(locked),
        };
        crate::actions::run_command(state, command);
        return;
    }
    let Some(env) = state.component_env.as_mut() else { return };
    if let Some(Pick::Piece(i)) = pick
        && let Some((_, edges)) = view.pieces.iter().find(|(item, _)| *item == i)
    {
        for (a, b) in edges {
            painter.line_segment([xf.to_screen(*a), xf.to_screen(*b)], Stroke::new(2.0, PALETTE.accent));
        }
    }
    // In Select, a dimension or EQ under the pointer wins over the planes.
    let selecting = env.tool == EnvTool::Select && state.sketch.is_none();
    let hovered_dim = hover.filter(|_| selecting).and_then(|p| {
        let equal = equal_at(&view, p, tol * 2.0).and_then(|i| view.equals.iter().find(|d| d.index == i));
        equal.or_else(|| dimension_at(&view, p, tol * 2.0).and_then(|i| view.dimensions.iter().find(|d| d.index == i)))
    });
    if let Some(d) = hovered_dim {
        mark_dimension(d, PALETTE.accent.gamma_multiply(0.5));
    }
    let hovered_plane = hover.and_then(|p| plane_at(&view, p, tol)).filter(|_| hovered_dim.is_none());
    if let Some(name) = &hovered_plane {
        highlight(name, PALETTE.accent.gamma_multiply(0.5));
    }
    let picked_connector = match pick {
        Some(Pick::Connector(i)) => Some(i),
        _ => None,
    };
    paint_connectors(&painter, &view, &xf, picked_connector);
    // A piece being sketched takes the clicks.
    if state.sketch.is_some() {
        crate::component_sketch::canvas(ui, &resp, &painter, state, &view, kind, &xf, tol);
        return;
    }
    let tool = env.tool.clone();
    let clicked = resp.clicked_by(egui::PointerButton::Primary);
    match tool {
        EnvTool::Select => {
            if clicked && let Some(p) = hover {
                let picked = connector_at(&view, p, tol * 2.0)
                    .map(Pick::Connector)
                    .or_else(|| equal_at(&view, p, tol * 2.0).map(Pick::Equal))
                    .or_else(|| dimension_at(&view, p, tol * 2.0).map(Pick::Dimension))
                    .or(hovered_plane.map(Pick::Plane))
                    .or_else(|| piece_at(&view, p, tol).map(Pick::Piece));
                if let Some(env) = state.component_env.as_mut() {
                    env.pick = picked;
                }
            }
        }
        EnvTool::Equal { mut picked, view: picked_view } => {
            if picked_view.is_some_and(|v| v != kind) {
                return;
            }
            for name in &picked {
                highlight(name, PALETTE.accent);
            }
            let (true, Some(p), Some(name)) = (clicked, hover, hovered_plane) else { return };
            if picked.contains(&name) {
                return;
            }
            picked.push(name);
            if let [first, second, third] = picked.as_slice() {
                // In any order: the plane between the others is kept halfway.
                let [a, middle, b] =
                    equal_order(&view, &picked).unwrap_or_else(|| [first.clone(), second.clone(), third.clone()]);
                let place = match view.planes.iter().find(|pl| pl.name == a) {
                    Some(pl) if (pl.b - pl.a).x.abs() < 1e-9 => p.y,
                    _ => p.x,
                };
                let command = cmd::ComponentEqualAdd {
                    type_ref: type_ref(state),
                    view: view_name(kind).into(),
                    a,
                    middle,
                    b,
                    place: Some(place),
                };
                if let Some(out) = crate::actions::run_command(state, command)
                    && let Some(env) = state.component_env.as_mut()
                {
                    env.pick = out["index"].as_u64().map(|i| Pick::Equal(i as usize));
                }
                set_tool(state, EnvTool::Equal { picked: Vec::new(), view: None });
            } else {
                set_tool(state, EnvTool::Equal { picked, view: Some(kind) });
            }
        }
        EnvTool::Connector => {
            let (true, Some(p)) = (clicked, hover) else { return };
            let Some(([x, y, z], direction)) = connector_from_click(&view, kind, p, tol) else { return };
            let (_, def) = component(state).unzip();
            // An electrical device takes power; anything else, water.
            let system = match def.and_then(|d| d.mep).and_then(|m| m.device()) {
                Some(_) => "power",
                None => "cold_water",
            };
            let command = cc_engine::commands::component_connector::ComponentConnectorAdd {
                type_ref: type_ref(state),
                name: None,
                system: Some(system.into()),
                x: Some(cc_engine::commands::component_piece::ExprArg::Text(x)),
                y: Some(cc_engine::commands::component_piece::ExprArg::Text(y)),
                z: Some(cc_engine::commands::component_piece::ExprArg::Text(z)),
                direction: Some(cc_engine::commands::component_connector::direction_name(direction).into()),
                diameter: None,
            };
            if let Some(out) = crate::actions::run_command(state, command)
                && let Some(env) = state.component_env.as_mut()
            {
                env.pick = out["index"].as_u64().map(|i| Pick::Connector(i as usize));
            }
        }
        // Only the title block editor's Sheet view places texts and pictures.
        EnvTool::SheetText | EnvTool::SheetImage { .. } => {}
        EnvTool::RefPlane { first } => {
            let Some(p) = hover else { return };
            match first {
                Some((k, a)) if k == kind => {
                    painter.line_segment([xf.to_screen(a), xf.to_screen(p)], Stroke::new(1.5, PALETTE.accent));
                    if clicked && let Some((axis, at)) = plane_from_line(kind, a, p) {
                        add_plane(state, axis, at);
                        set_tool(state, EnvTool::RefPlane { first: None });
                    }
                }
                _ if clicked && kind != ComponentViewKind::ThreeD => {
                    set_tool(state, EnvTool::RefPlane { first: Some((kind, p)) });
                }
                _ => {}
            }
        }
        EnvTool::Dimension { first } => {
            if let Some((k, name)) = &first
                && *k == kind
            {
                highlight(name, PALETTE.accent);
            }
            if !clicked {
                return;
            }
            let (Some(p), Some(name)) = (hover, hovered_plane) else { return };
            match first {
                Some((k, from)) if k == kind && from != name => {
                    let place = match view.planes.iter().find(|pl| pl.name == name) {
                        Some(pl) if (pl.b - pl.a).x.abs() < 1e-9 => p.y,
                        _ => p.x,
                    };
                    let command = cmd::ComponentDimensionAdd {
                        type_ref: type_ref(state),
                        view: view_name(kind).into(),
                        from,
                        to: name,
                        label: None,
                        place: Some(place),
                        locked: false,
                    };
                    if let Some(out) = crate::actions::run_command(state, command)
                        && let Some(env) = state.component_env.as_mut()
                    {
                        env.pick = out["index"].as_u64().map(|i| Pick::Dimension(i as usize));
                    }
                    set_tool(state, EnvTool::Dimension { first: None });
                }
                _ => set_tool(state, EnvTool::Dimension { first: Some((kind, name)) }),
            }
        }
    }
}

fn to_world(cam: Camera, rect: egui::Rect, p: Pos2) -> DVec2 {
    Xf { screen: rect.center(), origin: cam.center, scale: cam.scale, turn: glam::DVec2::X }.to_world(p)
}

/// The camera that shows the whole view.
fn fit(view: &ComponentView, rect: egui::Rect) -> Camera {
    let (lo, hi) = view.bounds.unwrap_or((DVec2::splat(-0.5), DVec2::splat(0.5)));
    let size = (hi - lo).max(DVec2::splat(0.2)) * 1.4;
    let scale = (f64::from(rect.width()) / size.x).min(f64::from(rect.height()) / size.y).max(5.0);
    Camera { center: (lo + hi) / 2.0, scale }
}

pub fn set_tool(state: &mut AppState, tool: EnvTool) {
    if let Some(env) = state.component_env.as_mut() {
        env.tool = tool;
    }
}

fn add_plane(state: &mut AppState, axis: PlaneAxis, at: f64) {
    let axis = match axis {
        PlaneAxis::X => "x",
        PlaneAxis::Y => "y",
        PlaneAxis::Z => "z",
    };
    let command =
        cmd::ComponentRefPlaneAdd { type_ref: type_ref(state), axis: axis.into(), at: format!("{at}"), name: None };
    if let Some(out) = crate::actions::run_command(state, command)
        && let (Some(env), Some(name)) = (state.component_env.as_mut(), out["name"].as_str())
    {
        env.pick = Some(Pick::Plane(name.to_string()));
    }
}

/// Esc steps back: the tool's first pick, the tool, the selection.
pub fn escape(state: &mut AppState) {
    let Some(env) = state.component_env.as_mut() else { return };
    env.tool = match &env.tool {
        EnvTool::RefPlane { first: Some(_) } => EnvTool::RefPlane { first: None },
        EnvTool::Dimension { first: Some(_) } => EnvTool::Dimension { first: None },
        EnvTool::Equal { picked, .. } if !picked.is_empty() => EnvTool::Equal { picked: Vec::new(), view: None },
        EnvTool::SheetImage { picture, start: Some(_) } => {
            EnvTool::SheetImage { picture: picture.clone(), start: None }
        }
        EnvTool::Select => {
            env.pick = None;
            EnvTool::Select
        }
        _ => EnvTool::Select,
    };
}

/// Delete removes the selected plane or dimension.
pub fn delete_pick(state: &mut AppState) {
    let Some(pick) = state.component_env.as_ref().and_then(|e| e.pick.clone()) else { return };
    let t = type_ref(state);
    let done = match pick {
        Pick::Sheet(list) => {
            crate::title_block_env::delete_pieces(state, &list);
            return;
        }
        Pick::Plane(name) => crate::actions::run_command(state, cmd::ComponentRefPlaneDelete { type_ref: t, name }),
        Pick::Dimension(index) => {
            crate::actions::run_command(state, cmd::ComponentDimensionDelete { type_ref: t, index })
        }
        Pick::Equal(index) => crate::actions::run_command(state, cmd::ComponentEqualDelete { type_ref: t, index }),
        Pick::Connector(index) => crate::actions::run_command(
            state,
            cc_engine::commands::component_connector::ComponentConnectorDelete { type_ref: t, index },
        ),
        Pick::Piece(index) => crate::actions::run_command(
            state,
            cc_engine::commands::component_piece::ComponentPieceDelete { type_ref: t, index },
        ),
    };
    if done.is_some()
        && let Some(env) = state.component_env.as_mut()
    {
        env.pick = None;
    }
}

// --- Left panel ---

/// Text field that commits on Enter or when it loses focus; `None` until then.
pub(crate) fn draft_field(ui: &mut Ui, state: &mut AppState, key: &str, current: &str, width: f32) -> Option<String> {
    let env = state.component_env.as_mut()?;
    let text = env.drafts.entry(key.to_string()).or_insert_with(|| current.to_string());
    let r = ui.add(egui::TextEdit::singleline(text).desired_width(width));
    let commit = r.lost_focus();
    if !r.has_focus() && !commit && *text != current {
        *text = current.to_string();
    }
    if commit {
        let out = text.trim().to_string();
        env.drafts.remove(key);
        return (out != current).then_some(out);
    }
    None
}

/// The component's types, parameters and the selection's properties.
pub fn panel(ui: &mut Ui, state: &mut AppState) {
    let Some((name, def)) = component(state) else {
        finish(state);
        return;
    };
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        // Inset from the panel's edges, so fields and buttons are not cut by its border.
        egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // A piece being sketched shows its picked curve.
            if state.sketch.is_some() {
                crate::sketch_mode::properties(ui, state);
            } else if crate::title_block_env::is_open(state) {
                crate::title_block_env::panel_content(ui, state, &name, &def);
            } else {
                panel_content(ui, state, &name, &def);
            }
        });
    });
}

/// The panel's title, type, parameters and the picked object's values.
fn panel_content(ui: &mut Ui, state: &mut AppState, name: &str, def: &cc_core::ComponentDef) {
    ui.add_space(6.0);
    ui.label(theme::title(name.to_string()));
    types_row(ui, state);
    ui.add_space(6.0);
    crate::table::section(ui, "comp-env-params", t!("comp-params"), |ui| params(ui, state, def, false));
    crate::table::section(ui, "comp-env-actions", t!("section-actions"), |ui| actions(ui, state, def));
    let pick = state.component_env.as_ref().and_then(|e| e.pick.clone());
    match pick {
        Some(Pick::Plane(plane)) => {
            crate::table::section(ui, "comp-env-plane", t!("comp-env-plane"), |ui| plane_props(ui, state, def, &plane));
        }
        Some(Pick::Dimension(index)) => {
            crate::table::section(ui, "comp-env-dimension", t!("comp-env-dimension"), |ui| {
                dimension_props(ui, state, def, index);
            });
        }
        Some(Pick::Equal(index)) => {
            crate::table::section(ui, "comp-env-equal", t!("comp-env-equal"), |ui| {
                if let Some(q) = def.equals.get(index) {
                    crate::table::readonly_row(
                        ui,
                        &t!("comp-env-between"),
                        format!("{} — {} — {}", q.a, q.middle, q.b),
                    );
                    crate::table::readonly_row(ui, &t!("comp-env-at"), q.expression());
                }
                if ui.button(t!("action-delete")).clicked() {
                    delete_pick(state);
                }
            });
        }
        Some(Pick::Piece(index)) => {
            crate::table::section(ui, "comp-env-piece", t!("comp-env-piece"), |ui| {
                crate::component_env::piece_props(ui, state, def, index);
            });
        }
        Some(Pick::Connector(index)) => {
            crate::table::section(ui, "comp-env-connector", t!("comp-connector"), |ui| {
                connector_props(ui, state, def, index);
            });
        }
        Some(Pick::Sheet(_)) | None => {}
    }
    ref_problems(ui, def);
}

/// The planes and dimensions that do not resolve, in the danger color.
pub(crate) fn ref_problems(ui: &mut Ui, def: &cc_core::ComponentDef) {
    let problems = def.ref_problems();
    if !problems.is_empty() {
        ui.add_space(6.0);
        for p in problems {
            ui.label(egui::RichText::new(p).color(PALETTE.danger).size(12.0));
        }
    }
}

/// The type whose values the views show.
pub(crate) fn types_row(ui: &mut Ui, state: &mut AppState) {
    let Some(env) = state.component_env.as_ref() else { return };
    let current = env.type_id;
    let p = state.project();
    let Some(TypeData::Component { component, .. }) = p.element_type(current).map(|t| &t.data) else { return };
    let types: Vec<(ElementTypeId, String)> = p
        .types
        .values()
        .filter(|t| matches!(&t.data, TypeData::Component { component: c, .. } if c == component))
        .map(|t| (t.id, t.name.clone()))
        .collect();
    let mut chosen = current;
    crate::table::row(ui, &t!("comp-env-type"), |ui| {
        egui::ComboBox::from_id_salt("comp-env-type")
            .selected_text(types.iter().find(|(id, _)| *id == current).map_or(String::new(), |(_, n)| n.clone()))
            .show_ui(ui, |ui| {
                for (id, n) in &types {
                    ui.selectable_value(&mut chosen, *id, n);
                }
            });
    });
    if chosen != current
        && let Some(env) = state.component_env.as_mut()
    {
        env.type_id = chosen;
        env.cameras.clear();
    }
}

/// The parameters: name, value, instance and delete per row, then *Add*.
/// A title block's (`title_block`) numbers are plain millimeters, its texts
/// are typed in, and a new parameter is a number starting at 0.
pub(crate) fn params(ui: &mut Ui, state: &mut AppState, def: &cc_core::ComponentDef, title_block: bool) {
    for p in &def.params {
        let mut value = p.value;
        let mut instance = p.instance;
        let mut rename = None;
        let mut text = None;
        let mut delete = false;
        let mut options_open = false;
        let r = ui.horizontal(|ui| {
            let width = if title_block { 100.0 } else { 110.0 };
            rename = draft_field(ui, state, &format!("param:{}", p.name), &p.name, width);
            let r = if title_block && p.kind.is_text() {
                text = draft_field(ui, state, &format!("param-text:{}", p.name), &p.text, 120.0);
                None
            } else if title_block {
                Some(ui.add(egui::DragValue::new(&mut value).speed(0.5)))
            } else {
                Some(ui.add(crate::properties::param_value(&mut value, p.kind)))
            };
            crate::table::checkbox(ui, &mut instance).on_hover_text(t!("comp-param-instance"));
            // How a placed component's options show it (not for a title block's fields).
            if !title_block {
                let id = ui.make_persistent_id(("comp-param-options", p.name.as_str()));
                let mut open = ui.data_mut(|d| *d.get_temp_mut_or(id, false));
                let label = t!("comp-param-options");
                let r = ui.selectable_label(open, "⋯").on_hover_text(label.as_str());
                r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, open, label.as_str()));
                if r.clicked() {
                    open = !open;
                    ui.data_mut(|d| d.insert_temp(id, open));
                }
                options_open = open;
            }
            delete = ui.small_button("×").on_hover_text(t!("action-delete")).clicked();
            r
        });
        if options_open {
            param_options(ui, state, p);
        }
        let t = type_ref(state);
        if r.inner.as_ref().is_some_and(egui::Response::changed) {
            // A dragged value is one undo step per drag (merged until let go).
            let command = cmd::ComponentParamSet {
                type_ref: t.clone(),
                name: p.name.clone(),
                value: Some(value),
                kind: None,
                instance: None,
                rename: None,
                group: None,
                hidden: None,
                clear_range: false,
                label: None,
                min: None,
                max: None,
            };
            let type_id = state.component_env.as_ref().map(|e| e.type_id.0);
            let k = crate::graphics_dialog::key(("comp-param", type_id, &p.name));
            if let Err(e) = state.session.run_merged(k, command) {
                state.message = e.message;
            }
        }
        if r.inner.as_ref().is_some_and(|r| r.drag_stopped() || r.lost_focus()) {
            state.session.doc.break_merge();
        }
        if instance != p.instance {
            let command = cmd::ComponentParamSet {
                type_ref: t.clone(),
                name: p.name.clone(),
                value: None,
                kind: None,
                instance: Some(instance),
                rename: None,
                group: None,
                hidden: None,
                clear_range: false,
                label: None,
                min: None,
                max: None,
            };
            crate::actions::run_command(state, command);
        }
        if let Some(text) = text {
            let command = cc_engine::commands::component_script::ComponentParamsSet {
                type_ref: Some(t.clone()),
                elements: Vec::new(),
                name: p.name.clone(),
                value: serde_json::Value::String(text),
            };
            crate::actions::run_command(state, command);
        }
        if let Some(new) = rename {
            let command = cmd::ComponentParamSet {
                type_ref: t.clone(),
                name: p.name.clone(),
                value: None,
                kind: None,
                instance: None,
                rename: Some(new),
                group: None,
                hidden: None,
                clear_range: false,
                label: None,
                min: None,
                max: None,
            };
            crate::actions::run_command(state, command);
        }
        if delete {
            crate::actions::run_command(state, cmd::ComponentParamDelete { type_ref: t, name: p.name.clone() });
        }
    }
    if ui.button(format!("+ {}", t!("comp-env-add-param"))).clicked() {
        let name = (1..).map(|i| format!("Param{i}")).find(|n| !def.name_taken(n)).unwrap_or_default();
        let command = cmd::ComponentParamAdd {
            type_ref: type_ref(state),
            name,
            value: Some(if title_block { 0.0 } else { 1.0 }),
            kind: title_block.then(|| "number".to_string()),
            instance: None,
            text: None,
            label: None,
            group: None,
            hidden: None,
            min: None,
            max: None,
        };
        crate::actions::run_command(state, command);
    }
}

/// A parameter's command with nothing set, for one change.
fn param_set(state: &AppState, name: &str) -> cmd::ComponentParamSet {
    cmd::ComponentParamSet {
        type_ref: type_ref(state),
        name: name.to_string(),
        value: None,
        kind: None,
        instance: None,
        rename: None,
        label: None,
        group: None,
        hidden: None,
        min: None,
        max: None,
        clear_range: false,
    }
}

/// How a placed component's options show the parameter `p`: its kind, the
/// label and the group it is listed under, whether it is left out, and the
/// range its value stays in (which gives it a slider).
fn param_options(ui: &mut Ui, state: &mut AppState, p: &cc_core::ComponentParam) {
    use cc_core::ParamKind as K;
    let numeric = matches!(p.kind, K::Length | K::Angle | K::Number);
    let mut change: Option<cmd::ComponentParamSet> = None;
    egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 0, top: 2, bottom: 6 }).show(ui, |ui| {
        // The kinds made by hand; a script's parameter keeps the kind it declared.
        if !p.from_script && (numeric || p.kind == K::Boolean) {
            let mut kind = p.kind;
            crate::table::row(ui, &t!("comp-param-kind"), |ui| {
                egui::ComboBox::from_id_salt(("comp-param-kind", p.name.as_str()))
                    .selected_text(crate::i18n::tr(kind.key()))
                    .show_ui(ui, |ui| {
                        for k in [K::Length, K::Angle, K::Number, K::Boolean] {
                            ui.selectable_value(&mut kind, k, crate::i18n::tr(k.key()));
                        }
                    });
            });
            if kind != p.kind {
                let mut set = param_set(state, &p.name);
                set.kind = Some(kind.name().to_string());
                // A yes/no value is 1 or 0, and has no range.
                if kind == K::Boolean {
                    set.value = Some(f64::from(u8::from(p.value != 0.0)));
                    set.clear_range = p.min.is_some() || p.max.is_some();
                }
                change = Some(set);
            }
        }
        crate::table::row(ui, &t!("comp-param-label"), |ui| {
            if let Some(label) = draft_field(ui, state, &format!("param-label:{}", p.name), &p.label, 150.0) {
                let mut set = param_set(state, &p.name);
                set.label = Some(label);
                change = Some(set);
            }
        });
        crate::table::row(ui, &t!("comp-param-group"), |ui| {
            if let Some(group) = draft_field(ui, state, &format!("param-group:{}", p.name), &p.group, 150.0) {
                let mut set = param_set(state, &p.name);
                set.group = Some(group);
                change = Some(set);
            }
        });
        let mut hidden = p.hidden;
        crate::table::row(ui, &t!("comp-param-hidden"), |ui| {
            crate::table::checkbox(ui, &mut hidden).on_hover_text(t!("comp-param-hidden-tip"))
        });
        if hidden != p.hidden {
            let mut set = param_set(state, &p.name);
            set.hidden = Some(hidden);
            change = Some(set);
        }
        if numeric {
            let (lo, hi) = p.range();
            let mut ranged = lo.is_some() || hi.is_some();
            crate::table::row(ui, &t!("comp-param-range"), |ui| {
                crate::table::checkbox(ui, &mut ranged).on_hover_text(t!("comp-param-range-tip"))
            });
            if ranged != (lo.is_some() || hi.is_some()) {
                let mut set = param_set(state, &p.name);
                if ranged {
                    // From zero (or the value, when it is below) to the value (or one).
                    (set.min, set.max) = (Some(p.value.min(0.0)), Some(if p.value > 0.0 { p.value } else { 1.0 }));
                } else {
                    set.clear_range = true;
                }
                change = Some(set);
            } else if ranged {
                let (mut min, mut max) = (lo.unwrap_or(p.value.min(0.0)), hi.unwrap_or(p.value.max(1.0)));
                let ends = crate::table::row(ui, &t!("comp-param-ends"), |ui| {
                    ui.horizontal(|ui| {
                        let a = ui.add(crate::properties::param_value(&mut min, p.kind));
                        ui.label("…");
                        let b = ui.add(crate::properties::param_value(&mut max, p.kind));
                        a.union(b)
                    })
                    .inner
                });
                if ends.changed() && min <= max {
                    let mut set = param_set(state, &p.name);
                    (set.min, set.max) = (Some(min), Some(max));
                    let type_id = state.component_env.as_ref().map(|e| e.type_id.0);
                    let k = crate::graphics_dialog::key(("comp-param-range", type_id, &p.name));
                    if let Err(e) = state.session.run_merged(k, set) {
                        state.message = e.message;
                    }
                }
                if ends.drag_stopped() || ends.lost_focus() {
                    state.session.doc.break_merge();
                }
            }
        }
    });
    if let Some(set) = change {
        crate::actions::run_command(state, set);
    }
}

/// The values of an action as text, `0; 0.2; 0.4`.
fn action_values_text(values: &[f64]) -> String {
    values.iter().map(|v| format!("{v}")).collect::<Vec<_>>().join("; ")
}

/// The numbers of a text of values split by `;` (or spaces); `None` when a part is not a number.
fn parse_action_values(text: &str) -> Option<Vec<f64>> {
    text.split(|c: char| c == ';' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .map(|part| part.replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite()))
        .collect()
}

/// The component's actions (what a click with the Interact tool does to a
/// placed component): each with its name, the instance parameter it changes
/// and, for a number, the values it steps through; then *Add*.
fn actions(ui: &mut Ui, state: &mut AppState, def: &cc_core::ComponentDef) {
    use cc_core::ParamKind as K;
    use cc_engine::commands::component_script::{ComponentActionAdd, ComponentActionDelete, ComponentActionSet};
    // The parameters an action can change: instance ones with a next value.
    let numeric = |k: K| matches!(k, K::Length | K::Angle | K::Number);
    let usable: Vec<&cc_core::ComponentParam> = def
        .params
        .iter()
        .filter(|p| {
            p.instance && (numeric(p.kind) || p.kind == K::Boolean || (p.kind == K::Choice && p.choices.len() >= 2))
        })
        .collect();
    if usable.is_empty() {
        ui.label(theme::muted(t!("comp-action-none")));
        return;
    }
    let set = |state: &AppState, name: &str| ComponentActionSet {
        type_ref: type_ref(state),
        name: name.to_string(),
        rename: None,
        label: None,
        param: None,
        values: None,
    };
    // A parameter's starting values: from zero to its value (or to one).
    let start = |p: &cc_core::ComponentParam| -> Vec<f64> {
        if numeric(p.kind) { vec![0.0, if p.value != 0.0 { p.value } else { 1.0 }] } else { Vec::new() }
    };
    for a in &def.actions {
        let mut change: Option<ComponentActionSet> = None;
        let mut delete = false;
        ui.horizontal(|ui| {
            if let Some(name) = draft_field(ui, state, &format!("action:{}", a.name), &a.name, 100.0) {
                let mut s = set(state, &a.name);
                s.rename = Some(name);
                change = Some(s);
            }
            let mut param = a.param.clone();
            egui::ComboBox::from_id_salt(("comp-action-param", a.name.as_str()))
                .selected_text(def.param(&a.param).map_or(a.param.clone(), |p| p.display().to_string()))
                .width(90.0)
                .show_ui(ui, |ui| {
                    for p in &usable {
                        ui.selectable_value(&mut param, p.name.clone(), p.display());
                    }
                })
                .response
                .on_hover_text(t!("comp-action-param"));
            if param != a.param {
                let mut s = set(state, &a.name);
                // The values go with the parameter: a number needs its own, the others none.
                s.values = usable.iter().find(|p| p.name == param).map(|p| start(p));
                s.param = Some(param);
                change = Some(s);
            }
            delete = ui.small_button("×").on_hover_text(t!("action-delete")).clicked();
        });
        if def.param(&a.param).is_some_and(|p| numeric(p.kind)) {
            let current = action_values_text(&a.values);
            crate::table::row_tip(ui, &t!("comp-action-values"), Some(&t!("comp-action-values-tip")), |ui| {
                let typed = draft_field(ui, state, &format!("action-values:{}", a.name), &current, 150.0);
                if let Some(text) = typed {
                    match parse_action_values(&text) {
                        Some(values) => {
                            let mut s = set(state, &a.name);
                            s.values = Some(values);
                            change = Some(s);
                        }
                        None => state.message = t!("comp-action-values-tip"),
                    }
                }
            });
        }
        if let Some(command) = change {
            crate::actions::run_command(state, command);
        }
        if delete {
            let command = ComponentActionDelete { type_ref: type_ref(state), name: a.name.clone() };
            crate::actions::run_command(state, command);
        }
    }
    if ui.button(format!("+ {}", t!("comp-env-add-action"))).clicked()
        && let Some(p) = usable.iter().find(|p| !def.actions.iter().any(|a| a.param == p.name)).or(usable.first())
    {
        let name = (1..)
            .map(|i| format!("{} {i}", t!("comp-action-name")))
            .find(|n| !def.actions.iter().any(|a| a.name == *n))
            .unwrap_or_default();
        let command = ComponentActionAdd {
            type_ref: type_ref(state),
            name,
            param: p.name.clone(),
            label: None,
            values: start(p),
        };
        crate::actions::run_command(state, command);
    }
}

fn plane_props(ui: &mut Ui, state: &mut AppState, def: &cc_core::ComponentDef, name: &str) {
    let Some(plane) = def.ref_plane(name) else { return };
    let origin = cc_core::component_ref::ORIGIN_PLANES.iter().any(|(n, _)| *n == name);
    let scope = def.scope(&BTreeMap::new(), &[]);
    crate::table::readonly_row(ui, &t!("comp-env-axis"), crate::i18n::tr(plane.axis.key()));
    if origin {
        crate::table::readonly_row(ui, &t!("prop-name"), name.to_string());
        ui.label(theme::muted(t!("msg-comp-origin-plane")));
        return;
    }
    let t = type_ref(state);
    let mut rename = None;
    crate::table::row(ui, &t!("prop-name"), |ui| {
        rename = draft_field(ui, state, &format!("plane-name:{name}"), name, 120.0)
    });
    let mut at = None;
    crate::table::row(ui, &t!("comp-env-at"), |ui| {
        at = draft_field(ui, state, &format!("plane-at:{name}"), &plane.at, 160.0)
    });
    crate::table::readonly_row(ui, &t!("prop-value"), scope.get(name).map_or(String::new(), cc_views::format::length));
    if at.is_some() || rename.is_some() {
        let command =
            cmd::ComponentRefPlaneSet { type_ref: t.clone(), name: name.to_string(), at, rename: rename.clone() };
        if crate::actions::run_command(state, command).is_some()
            && let (Some(new), Some(env)) = (rename, state.component_env.as_mut())
        {
            env.pick = Some(Pick::Plane(new));
        }
    }
    if ui.button(t!("action-delete")).clicked() {
        delete_pick(state);
    }
}

fn dimension_props(ui: &mut Ui, state: &mut AppState, def: &cc_core::ComponentDef, index: usize) {
    let Some(d) = def.dimensions.get(index).cloned() else { return };
    let scope = def.scope(&BTreeMap::new(), &[]);
    let t = type_ref(state);
    crate::table::readonly_row(ui, &t!("comp-env-between"), format!("{} — {}", d.from, d.to));
    if let Ok(mut value) = def.dimension_value(&scope, index) {
        let before = value;
        let r = crate::table::row(ui, &t!("prop-value"), |ui| ui.add(crate::properties::length_drag(&mut value)));
        if r.changed() && value > 0.0 && (value - before).abs() > 1e-12 {
            let command = cmd::ComponentDimensionSet {
                type_ref: t.clone(),
                index,
                label: None,
                value: Some(value),
                place: None,
                locked: None,
            };
            crate::actions::run_command(state, command);
        }
    }
    // Locked: it keeps its distance (a labeled one is held by its parameter).
    if d.label.is_none() {
        let mut locked = d.locked;
        let r = crate::table::row(ui, &t!("prop-dim-locked"), |ui| crate::table::checkbox(ui, &mut locked))
            .on_hover_text(t!("hint-comp-dim-lock"));
        if r.changed() {
            let command = cmd::ComponentDimensionSet {
                type_ref: t.clone(),
                index,
                label: None,
                value: None,
                place: None,
                locked: Some(locked),
            };
            crate::actions::run_command(state, command);
        }
    }
    // The label: none, or a length parameter.
    let none = t!("comp-env-no-label");
    let mut label = d.label.clone().unwrap_or_default();
    let before = label.clone();
    crate::table::row(ui, &t!("comp-env-label"), |ui| {
        egui::ComboBox::from_id_salt("comp-env-label")
            .selected_text(if label.is_empty() { none.clone() } else { label.clone() })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut label, String::new(), none.clone());
                for p in def.params.iter().filter(|p| p.kind == cc_core::ParamKind::Length) {
                    ui.selectable_value(&mut label, p.name.clone(), p.name.clone());
                }
            });
    });
    if label != before {
        let command = cmd::ComponentDimensionSet {
            type_ref: t.clone(),
            index,
            label: Some(label),
            value: None,
            place: None,
            locked: None,
        };
        crate::actions::run_command(state, command);
    }
    // A new parameter named here labels it at once.
    let mut new_label = None;
    crate::table::row(ui, &t!("comp-env-new-label"), |ui| {
        new_label = draft_field(ui, state, &format!("dim-new:{index}"), "", 120.0)
    });
    if let Some(name) = new_label.filter(|n| !n.is_empty()) {
        let command = cmd::ComponentDimensionSet {
            type_ref: t,
            index,
            label: Some(name),
            value: None,
            place: None,
            locked: None,
        };
        crate::actions::run_command(state, command);
    }
    if ui.button(t!("action-delete")).clicked() {
        delete_pick(state);
    }
}

/// A list of sketch points: u and v of each, as expressions; the ⌖ menus
/// lock a coordinate to a plane seen edge-on in the sketch's view. The new
/// list when a coordinate was changed.
#[allow(clippy::too_many_arguments)]
fn points_table(
    ui: &mut Ui,
    state: &mut AppState,
    def: &cc_core::ComponentDef,
    piece: usize,
    which: &str,
    title: &str,
    plane: SketchPlane,
    points: &[cc_core::component::ProfilePoint],
) -> Option<Vec<cc_engine::commands::component_piece::SketchPointArg>> {
    use cc_engine::commands::component_piece::{ExprArg, SketchPointArg};
    let lock = |vertical: bool| -> Vec<String> {
        def.all_ref_planes().into_iter().filter(|p| p.axis.in_view(plane) == Some(vertical)).map(|p| p.name).collect()
    };
    let (us, vs) = (lock(true), lock(false));
    let mut changed: Option<(usize, bool, String)> = None;
    egui::CollapsingHeader::new(format!("{title} ({})", points.len())).id_salt(("comp-env-points", piece, which)).show(
        ui,
        |ui| {
            for (i, p) in points.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(theme::muted(format!("{}", i + 1)));
                    for (is_u, current, planes) in [(true, &p.u, &us), (false, &p.v, &vs)] {
                        let key = format!("pt:{piece}:{which}:{i}:{is_u}");
                        if let Some(new) = draft_field(ui, state, &key, current, 80.0) {
                            changed = Some((i, is_u, new));
                        }
                        ui.menu_button("⌖", |ui| {
                            for name in planes {
                                if ui.button(name).clicked() {
                                    changed = Some((i, is_u, name.clone()));
                                    ui.close();
                                }
                            }
                        });
                    }
                    if !p.radius.trim().is_empty() {
                        ui.label(theme::muted(format!("R {}", p.radius)));
                    }
                });
            }
        },
    );
    let (i, is_u, new) = changed?;
    Some(
        points
            .iter()
            .enumerate()
            .map(|(j, p)| {
                let (mut u, mut v) = (p.u.clone(), p.v.clone());
                if j == i {
                    if is_u { u = new.clone() } else { v = new.clone() }
                }
                SketchPointArg { u: ExprArg::Text(u), v: ExprArg::Text(v), ..SketchPointArg::of(p) }
            })
            .collect(),
    )
}

/// The planes square to `axis`, origin ones first (for locking an end).
fn planes_on(def: &cc_core::ComponentDef, axis: PlaneAxis) -> Vec<String> {
    def.all_ref_planes().into_iter().filter(|p| p.axis == axis).map(|p| p.name).collect()
}

/// An expression field with a menu that locks it to a plane.
fn expr_row(
    ui: &mut Ui,
    state: &mut AppState,
    label: &str,
    key: &str,
    current: &str,
    planes: &[String],
) -> Option<String> {
    let mut out = None;
    crate::table::row(ui, label, |ui| {
        ui.horizontal(|ui| {
            out = draft_field(ui, state, key, current, 130.0);
            if !planes.is_empty() {
                ui.menu_button("⌖", |ui| {
                    for name in planes {
                        if ui.button(name).clicked() {
                            out = Some(name.clone());
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text(t!("comp-env-lock-plane"));
            }
        });
    });
    out
}

/// A connector: name, kind of system, position (each coordinate an
/// expression lockable to a plane square to its axis), direction and diameter.
fn connector_props(ui: &mut Ui, state: &mut AppState, def: &cc_core::ComponentDef, index: usize) {
    use cc_engine::commands::component_connector::{ComponentConnectorSet, direction_name};
    use cc_engine::commands::component_piece::ExprArg;
    let Some(c) = def.connectors.get(index).cloned() else { return };
    let mut set = ComponentConnectorSet {
        type_ref: type_ref(state),
        index,
        name: None,
        system: None,
        x: None,
        y: None,
        z: None,
        direction: None,
        diameter: None,
    };
    crate::table::row(ui, &t!("prop-name"), |ui| {
        set.name = draft_field(ui, state, &format!("conn-name:{index}"), &c.name, 150.0)
    });
    let mut system = c.system;
    crate::table::row(ui, &t!("col-system"), |ui| {
        egui::ComboBox::from_id_salt(("comp-env-conn-system", index))
            .selected_text(crate::i18n::tr(system.key()))
            .show_ui(ui, |ui| {
                for k in cc_core::SystemKind::ALL {
                    ui.selectable_value(&mut system, k, crate::i18n::tr(k.key()));
                }
            });
    });
    if system != c.system {
        set.system = Some(system.name().to_string());
    }
    for (label, axis, current, field) in [
        ("X", PlaneAxis::X, &c.x, &mut set.x),
        ("Y", PlaneAxis::Y, &c.y, &mut set.y),
        ("Z", PlaneAxis::Z, &c.z, &mut set.z),
    ] {
        let planes = planes_on(def, axis);
        *field = expr_row(ui, state, label, &format!("conn-{label}:{index}"), current, &planes).map(ExprArg::Text);
    }
    let mut direction = c.direction;
    crate::table::row(ui, &t!("prop-direction"), |ui| {
        egui::ComboBox::from_id_salt(("comp-env-conn-dir", index))
            .selected_text(crate::i18n::tr(direction.key()))
            .show_ui(ui, |ui| {
                for d in cc_core::component::ConnectorDirection::ALL {
                    ui.selectable_value(&mut direction, d, crate::i18n::tr(d.key()));
                }
            });
    });
    if direction != c.direction {
        set.direction = Some(direction_name(direction).to_string());
    }
    set.diameter = expr_row(ui, state, &t!("prop-diameter"), &format!("conn-diameter:{index}"), &c.diameter, &[])
        .map(ExprArg::Text);
    let changed = set.name.is_some()
        || set.system.is_some()
        || set.x.is_some()
        || set.y.is_some()
        || set.z.is_some()
        || set.direction.is_some()
        || set.diameter.is_some();
    if changed {
        crate::actions::run_command(state, set);
    }
    if ui.button(t!("action-delete")).clicked() {
        delete_pick(state);
    }
}

/// A piece: name, solid or void, material, shown in plans, and where a
/// sketched one starts and ends (or its axis and angle).
pub fn piece_props(ui: &mut Ui, state: &mut AppState, def: &cc_core::ComponentDef, index: usize) {
    use cc_core::ComponentShape as S;
    use cc_engine::commands::component_piece::{ComponentPieceSet, ExprArg};
    let Some(item) = def.items.get(index).cloned() else { return };
    let t = type_ref(state);
    let mut set = ComponentPieceSet {
        type_ref: t,
        index,
        name: None,
        material: None,
        void: None,
        in_plan: None,
        points: None,
        path: None,
        top: None,
        start: None,
        end: None,
        axis: None,
        angle: None,
        detail: None,
        visible: None,
    };
    crate::table::row(ui, &t!("prop-name"), |ui| {
        set.name = draft_field(ui, state, &format!("piece-name:{index}"), &item.name, 150.0)
    });
    if matches!(item.shape, S::Profile { .. } | S::Revolution { .. } | S::Sweep { .. } | S::Blend { .. })
        && ui.button(t!("comp-edit-sketch")).on_hover_text(t!("comp-edit-sketch-tip")).clicked()
    {
        crate::component_sketch::edit(state, index);
        return;
    }
    let mut void = item.void;
    crate::table::row(ui, &t!("comp-sketch-void"), |ui| crate::table::checkbox(ui, &mut void));
    if void != item.void {
        set.void = Some(void);
    }
    // The detail levels of the views that show the piece.
    let mut detail = item.detail;
    crate::table::row(ui, &t!("comp-env-detail"), |ui| {
        ui.horizontal(|ui| {
            for level in cc_core::DetailLevel::ALL {
                let mut on = detail.shows(level);
                if crate::table::labeled_checkbox(ui, &mut on, crate::i18n::tr(level.key())).changed() {
                    detail.set(level, on);
                }
            }
        })
    });
    if detail != item.detail {
        let names = cc_core::DetailLevel::ALL.into_iter().filter(|l| detail.shows(*l)).map(|l| l.name().to_string());
        set.detail = Some(names.collect());
    }
    let mut in_plan = item.in_plan;
    crate::table::row(ui, &t!("comp-env-in-plan"), |ui| crate::table::checkbox(ui, &mut in_plan));
    if in_plan != item.in_plan {
        set.in_plan = Some(in_plan);
    }
    // The condition the piece is part of the component under (empty: always).
    crate::table::row_tip(ui, &t!("comp-env-visible"), Some(&t!("comp-env-visible-tip")), |ui| {
        set.visible = draft_field(ui, state, &format!("piece-visible:{index}"), &item.visible, 150.0);
    });
    let materials: Vec<String> = state.project().materials.iter().map(|m| m.name.clone()).collect();
    let mut material = item.material.clone();
    crate::table::row(ui, &t!("col-material"), |ui| {
        egui::ComboBox::from_id_salt("comp-env-material")
            .selected_text(if material.is_empty() { t!("comp-env-no-label") } else { material.clone() })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut material, String::new(), t!("comp-env-no-label"));
                for m in &materials {
                    ui.selectable_value(&mut material, m.clone(), m);
                }
            });
    });
    if material != item.material {
        set.material = Some(material);
    }
    let normal = |plane: SketchPlane| match plane {
        SketchPlane::Plan => PlaneAxis::Z,
        SketchPlane::Front => PlaneAxis::Y,
        SketchPlane::Side => PlaneAxis::X,
    };
    match &item.shape {
        S::Profile { plane, offset, depth, .. } | S::Blend { plane, offset, depth, .. } => {
            let planes = planes_on(def, normal(*plane));
            let end = cc_engine::commands::component_piece::depth_end(offset, depth);
            set.start = expr_row(ui, state, &t!("comp-env-start"), &format!("piece-start:{index}"), offset, &planes)
                .map(ExprArg::Text);
            set.end = expr_row(ui, state, &t!("comp-env-end"), &format!("piece-end:{index}"), &end, &planes)
                .map(ExprArg::Text);
        }
        S::Sweep { plane, offset, .. } => {
            let planes = planes_on(def, normal(*plane));
            set.start = expr_row(ui, state, &t!("comp-env-start"), &format!("piece-start:{index}"), offset, &planes)
                .map(ExprArg::Text);
        }
        S::Revolution { plane, offset, axis, angle, .. } => {
            let vertical: Vec<String> = def
                .all_ref_planes()
                .into_iter()
                .filter(|p| p.axis.in_view(*plane) == Some(true))
                .map(|p| p.name)
                .collect();
            let planes = planes_on(def, normal(*plane));
            set.start = expr_row(ui, state, &t!("comp-env-start"), &format!("piece-start:{index}"), offset, &planes)
                .map(ExprArg::Text);
            set.axis = expr_row(ui, state, &t!("comp-env-axis-line"), &format!("piece-axis:{index}"), axis, &vertical)
                .map(ExprArg::Text);
            set.angle = expr_row(ui, state, &t!("comp-env-angle"), &format!("piece-angle:{index}"), angle, &[])
                .map(ExprArg::Text);
        }
        _ => {}
    }
    // The outline's points, each coordinate an expression lockable to a plane.
    let lists: Vec<(&str, SketchPlane, &Vec<cc_core::component::ProfilePoint>)> = match &item.shape {
        S::Profile { plane, points, .. } | S::Revolution { plane, points, .. } => vec![("points", *plane, points)],
        S::Sweep { plane, path, profile, .. } => vec![("path", *plane, path), ("section", *plane, profile)],
        S::Blend { plane, bottom, top, .. } => vec![("points", *plane, bottom), ("top", *plane, top)],
        _ => Vec::new(),
    };
    for (which, plane, points) in lists {
        let title = match which {
            "path" => t!("comp-field-path"),
            "section" => t!("comp-field-section"),
            "top" => t!("comp-field-top"),
            _ => t!("comp-env-points"),
        };
        if let Some(new) = points_table(ui, state, def, index, which, &title, plane, points) {
            match which {
                "path" => set.path = Some(new),
                "top" => set.top = Some(new),
                // A sweep's section is its outline (`points`).
                _ => set.points = Some(new),
            }
        }
    }
    let changed = set.name.is_some()
        || set.visible.is_some()
        || set.points.is_some()
        || set.path.is_some()
        || set.top.is_some()
        || set.void.is_some()
        || set.in_plan.is_some()
        || set.detail.is_some()
        || set.material.is_some()
        || set.start.is_some()
        || set.end.is_some()
        || set.axis.is_some()
        || set.angle.is_some();
    if changed {
        crate::actions::run_command(state, set);
    }
    if ui.button(t!("action-delete")).clicked() {
        delete_pick(state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component_sketch::PieceKind;
    use cc_core::Document;
    use cc_core::sketch::SketchCurve;
    use cc_engine::commands::sketch::CurveArg;

    fn table_state() -> (AppState, ElementTypeId) {
        let state = AppState::new(Document::new(crate::actions::new_project()));
        let table = state
            .project()
            .types_of(cc_core::Category::Component)
            .find(|t| matches!(&t.data, TypeData::Component { component, .. } if component == "Mesa"))
            .map(|t| t.id)
            .unwrap();
        (state, table)
    }

    /// #499: the three planes of an equality may be clicked in any order.
    #[test]
    fn equality_planes_are_ordered_by_where_they_are() {
        let (mut state, table) = table_state();
        open(&mut state, table);
        add_plane(&mut state, PlaneAxis::X, 0.4);
        add_plane(&mut state, PlaneAxis::X, -0.4);
        add_plane(&mut state, PlaneAxis::Y, 0.2);
        let plan = view(&state, ComponentViewKind::Plan).unwrap();
        let names = |n: [&str; 3]| n.map(String::from).to_vec();
        let ordered = equal_order(&plan, &names(["CenterX", "Plane1", "Plane2"]));
        assert_eq!(ordered, Some(["Plane2", "CenterX", "Plane1"].map(String::from)));
        assert_eq!(equal_order(&plan, &names(["Plane1", "Plane2", "Plane3"])), None);
        // CenterX in the middle: the outer planes move to keep it halfway.
        let [a, middle, b] = ordered.unwrap();
        let command =
            cmd::ComponentEqualAdd { type_ref: type_ref(&state), view: "plan".into(), a, middle, b, place: None };
        crate::actions::run_command(&mut state, command).unwrap();
        assert_eq!(component(&state).unwrap().1.equals.len(), 1);
    }

    #[test]
    fn two_clicks_make_a_plane_square_to_the_view() {
        use ComponentViewKind::*;
        let (a, b) = (DVec2::new(0.3, -1.0), DVec2::new(0.3004, 1.0));
        assert_eq!(plane_from_line(Plan, a, b), Some((PlaneAxis::X, 0.3)));
        assert_eq!(plane_from_line(Side, a, b), Some((PlaneAxis::Y, 0.3)));
        let (a, b) = (DVec2::new(-1.0, 0.75), DVec2::new(1.0, 0.75));
        assert_eq!(plane_from_line(Front, a, b), Some((PlaneAxis::Z, 0.75)));
        assert_eq!(plane_from_line(Plan, a, b), Some((PlaneAxis::Y, 0.75)));
        assert_eq!(plane_from_line(ThreeD, a, b), None);
        assert_eq!(plane_from_line(Plan, a, a), None);
    }

    #[test]
    fn connectors_are_placed_locked_to_planes_picked_and_deleted() {
        use cc_core::component::ConnectorDirection;
        let (mut state, table) = table_state();
        open(&mut state, table);
        add_plane(&mut state, PlaneAxis::X, 0.4);
        // A click near Plane1 in the front view locks x to it; z is rounded, y left at 0.
        let front = view(&state, ComponentViewKind::Front).unwrap();
        let placed = connector_from_click(&front, ComponentViewKind::Front, DVec2::new(0.402, 0.30049), 0.005);
        let ([x, y, z], direction) = placed.unwrap();
        assert_eq!((x.as_str(), y.as_str(), z.as_str(), direction), ("Plane1", "0", "0.3", ConnectorDirection::Back));
        // In plan, near CenterX and CenterY: both locked, pointing down.
        let plan = view(&state, ComponentViewKind::Plan).unwrap();
        let ([x, y, _], direction) =
            connector_from_click(&plan, ComponentViewKind::Plan, DVec2::new(0.001, -0.002), 0.005).unwrap();
        assert_eq!((x.as_str(), y.as_str(), direction), ("CenterX", "CenterY", ConnectorDirection::Down));
        assert!(connector_from_click(&plan, ComponentViewKind::ThreeD, DVec2::ZERO, 0.005).is_none());

        // The tool's click adds it and picks it; it shows in every view, follows its plane.
        set_tool(&mut state, EnvTool::Connector);
        let command = cc_engine::commands::component_connector::ComponentConnectorAdd {
            type_ref: type_ref(&state),
            name: None,
            system: Some("sanitary".into()),
            x: Some(cc_engine::commands::component_piece::ExprArg::Text("Plane1".into())),
            y: None,
            z: Some(cc_engine::commands::component_piece::ExprArg::Number(0.3)),
            direction: Some("back".into()),
            diameter: None,
        };
        crate::actions::run_command(&mut state, command).unwrap();
        for kind in ComponentViewKind::ALL {
            assert_eq!(view(&state, kind).unwrap().connectors.len(), 1, "{kind:?}");
        }
        let front = view(&state, ComponentViewKind::Front).unwrap();
        assert_eq!(connector_at(&front, DVec2::new(0.401, 0.301), 0.01), Some(0));
        assert_eq!(connector_at(&front, DVec2::new(0.5, 0.3), 0.01), None);
        let command = cmd::ComponentRefPlaneSet {
            type_ref: type_ref(&state),
            name: "Plane1".into(),
            at: Some("0.5".into()),
            rename: None,
        };
        crate::actions::run_command(&mut state, command).unwrap();
        let front = view(&state, ComponentViewKind::Front).unwrap();
        assert!((front.connectors[0].point.x - 0.5).abs() < 1e-12);
        // Delete takes the picked connector away; Esc leaves the tool.
        state.component_env.as_mut().unwrap().pick = Some(Pick::Connector(0));
        delete_pick(&mut state);
        assert!(component(&state).unwrap().1.connectors.is_empty());
        escape(&mut state);
        assert_eq!(state.component_env.as_ref().unwrap().tool, EnvTool::Select);
    }

    #[test]
    fn planes_and_dimensions_are_picked_in_their_views() {
        let (mut state, table) = table_state();
        open(&mut state, table);
        add_plane(&mut state, PlaneAxis::X, 0.4);
        assert_eq!(state.component_env.as_ref().unwrap().pick, Some(Pick::Plane("Plane1".into())));
        let plan = view(&state, ComponentViewKind::Plan).unwrap();
        assert_eq!(plane_at(&plan, DVec2::new(0.401, 0.1), 0.005), Some("Plane1".into()));
        assert_eq!(plane_at(&plan, DVec2::new(0.45, 0.1), 0.005), None);
        let command = cmd::ComponentDimensionAdd {
            type_ref: type_ref(&state),
            view: "plan".into(),
            from: "CenterX".into(),
            to: "Plane1".into(),
            label: Some("Half".into()),
            place: Some(-0.6),
            locked: false,
        };
        crate::actions::run_command(&mut state, command).unwrap();
        let plan = view(&state, ComponentViewKind::Plan).unwrap();
        let text = plan.dimensions[0].text_pos;
        assert_eq!(dimension_at(&plan, text + DVec2::splat(0.001), 0.01), Some(0));
        // #499: anywhere along its line or its text picks it, not just the text's middle.
        let (a, b) = plan.dimensions[0].line;
        assert!((a.y + 0.6).abs() < 1e-9 && (b.y + 0.6).abs() < 1e-9, "{a} {b}");
        assert_eq!(dimension_at(&plan, DVec2::new(0.05, -0.6 + 0.004), 0.01), Some(0));
        assert_eq!(dimension_at(&plan, text + DVec2::new(0.07, 0.015), 0.01), Some(0));
        assert_eq!(dimension_at(&plan, DVec2::new(0.05, -0.7), 0.01), None);
        // #499: the views' scale sizes their texts.
        state.component_env.as_mut().unwrap().scale = 50;
        let big = view(&state, ComponentViewKind::Plan).unwrap();
        assert!((big.dimensions[0].text_height - 5.0 * plan.dimensions[0].text_height).abs() < 1e-12);
        state.component_env.as_mut().unwrap().scale = VIEW_SCALE;
        // Delete takes the selected dimension away; Cancel undoes the whole session.
        state.component_env.as_mut().unwrap().pick = Some(Pick::Dimension(0));
        delete_pick(&mut state);
        assert!(component(&state).unwrap().1.dimensions.is_empty());
        cancel(&mut state);
        assert!(state.component_env.is_none());
        let TypeData::Component { def, .. } = &state.project().element_type(table).unwrap().data else { panic!() };
        assert!(def.ref_planes.is_empty() && def.param("Half").is_none());
    }

    /// The open piece sketch, drawn in `view` with `curves`.
    fn sketch(state: &mut AppState, kind: PieceKind, view: ComponentViewKind, curves: Vec<SketchCurve>) {
        crate::component_sketch::start(state, kind);
        let s = state.sketch.as_mut().unwrap();
        s.curves = curves;
        s.piece.as_mut().unwrap().view = Some(view);
    }

    fn rect(a: (f64, f64), b: (f64, f64)) -> Vec<SketchCurve> {
        CurveArg::Rectangle { corner: [a.0, a.1], opposite: [b.0, b.1], rotation: 0.0 }.curves().unwrap()
    }

    #[test]
    fn sketched_rectangles_become_pieces_locked_to_planes() {
        let (mut state, table) = table_state();
        open(&mut state, table);
        add_plane(&mut state, PlaneAxis::X, 0.3);
        let plan = view(&state, ComponentViewKind::Plan).unwrap();
        assert_eq!(crate::component_sketch::snap(&plan, DVec2::new(0.301, 0.1), 0.01).0.x, 0.3);
        sketch(&mut state, PieceKind::Extrusion, ComponentViewKind::Plan, rect((0.3, 0.1), (0.0, 0.2)));
        state.sketch.as_mut().unwrap().piece.as_mut().unwrap().void = true;
        let before = component(&state).unwrap().1.items.len();
        crate::component_sketch::finish_for_tests(&mut state);
        assert!(state.sketch.is_none(), "{}", state.message);
        let (_, def) = component(&state).unwrap();
        assert_eq!(def.items.len(), before + 1);
        let piece = def.items.last().unwrap();
        assert!(piece.void);
        let cc_core::ComponentShape::Profile { points, .. } = &piece.shape else { panic!("{:?}", piece.shape) };
        assert!(points.iter().any(|p| p.u == "Plane1"));
        // The new piece is selected and picked by its edges.
        assert_eq!(state.component_env.as_ref().unwrap().pick, Some(Pick::Piece(before)));
        let plan = view(&state, ComponentViewKind::Plan).unwrap();
        assert!(plan.pieces.iter().any(|(i, _)| *i == before));
        // Moving the plane moves the piece; Delete removes it.
        let t = type_ref(&state);
        let command =
            cmd::ComponentRefPlaneSet { type_ref: t, name: "Plane1".into(), at: Some("0.35".into()), rename: None };
        crate::actions::run_command(&mut state, command).unwrap();
        let plan = view(&state, ComponentViewKind::Plan).unwrap();
        assert_eq!(piece_at(&plan, DVec2::new(0.35, 0.15), 0.005), Some(before));
        delete_pick(&mut state);
        assert_eq!(component(&state).unwrap().1.items.len(), before);
    }

    #[test]
    fn blends_take_two_outlines_and_sweeps_a_path() {
        let (mut state, table) = table_state();
        open(&mut state, table);
        let before = component(&state).unwrap().1.items.len();
        // The bottom outline is kept; the top one makes the piece.
        sketch(&mut state, PieceKind::Blend, ComponentViewKind::Plan, rect((-0.2, -0.2), (0.2, 0.2)));
        crate::component_sketch::finish_for_tests(&mut state);
        let waiting = state.sketch.as_ref().unwrap();
        assert_eq!(waiting.piece.as_ref().unwrap().bottom.as_ref().map(Vec::len), Some(4));
        assert!(waiting.curves.is_empty());
        assert_eq!(component(&state).unwrap().1.items.len(), before);
        // An ellipse on top.
        let top = SketchCurve::ellipse(DVec2::ZERO, DVec2::new(0.15, 0.1), 0.0);
        state.sketch.as_mut().unwrap().curves = vec![top];
        crate::component_sketch::finish_for_tests(&mut state);
        let (_, def) = component(&state).unwrap();
        let Some(cc_core::ComponentShape::Blend { top, .. }) = def.items.last().map(|i| &i.shape) else { panic!() };
        assert!(top.iter().all(|p| p.ellipse.is_some()), "{top:?}");
        // A sweep's curves are its path, with the section from the options; a revolution waits for its axis.
        let path = vec![
            SketchCurve::Line { a: DVec2::new(-0.5, 0.0), b: DVec2::ZERO },
            SketchCurve::Arc { a: DVec2::ZERO, b: DVec2::new(0.2, 0.2), bulge: (std::f64::consts::PI / 8.0).tan() },
        ];
        sketch(&mut state, PieceKind::Sweep, ComponentViewKind::Plan, path);
        state.sketch.as_mut().unwrap().piece.as_mut().unwrap().round = true;
        crate::component_sketch::finish_for_tests(&mut state);
        let (_, def) = component(&state).unwrap();
        let Some(cc_core::ComponentShape::Sweep { path, profile, .. }) = def.items.last().map(|i| &i.shape) else {
            panic!("{}", state.message)
        };
        assert_eq!((path.len(), profile.len()), (3, 2));
        assert!(!path[1].radius.is_empty());
        assert!(def.resolve(&Default::default()).1.is_empty());
        sketch(&mut state, PieceKind::Revolution, ComponentViewKind::Front, rect((0.1, 0.0), (0.2, 0.3)));
        crate::component_sketch::finish_for_tests(&mut state);
        assert!(state.sketch.as_ref().and_then(|s| s.piece.as_ref()).is_some_and(|p| p.axis));
        crate::sketch_mode::escape(&mut state);
        assert!(state.sketch.as_ref().and_then(|s| s.piece.as_ref()).is_some_and(|p| !p.axis));
    }

    #[test]
    fn edited_sketches_keep_the_points_that_stay() {
        let (mut state, table) = table_state();
        open(&mut state, table);
        add_plane(&mut state, PlaneAxis::X, 0.3);
        sketch(&mut state, PieceKind::Extrusion, ComponentViewKind::Plan, rect((0.3, 0.1), (0.0, 0.2)));
        crate::component_sketch::finish_for_tests(&mut state);
        let index = component(&state).unwrap().1.items.len() - 1;
        // A point written by hand as an expression.
        let mut def = component(&state).unwrap().1;
        let cc_core::ComponentShape::Profile { points, .. } = &mut def.items[index].shape else { panic!() };
        let at = points.iter().position(|p| p.u == "Plane1" && p.v == "0.2").unwrap();
        points[at].v = "0.1 + 0.1".into();
        let t = state.component_env.as_ref().unwrap().type_id;
        let command: cc_engine::commands::types::TypeSet =
            serde_json::from_value(serde_json::json!({ "type": t.0, "params": { "def": def } })).unwrap();
        crate::actions::run_command(&mut state, command).unwrap();
        // Edit Sketch opens its lines; moving the corner at (0, 0.1) leaves the others as written.
        crate::component_sketch::edit(&mut state, index);
        let s = state.sketch.as_mut().unwrap();
        assert_eq!(s.curves.len(), 4);
        for c in &mut s.curves {
            if let SketchCurve::Line { a, b } = c {
                for p in [a, b] {
                    if p.distance(DVec2::new(0.0, 0.1)) < 1e-9 {
                        *p = DVec2::new(-0.1, 0.1);
                    }
                }
            }
        }
        crate::component_sketch::finish_for_tests(&mut state);
        assert!(state.sketch.is_none(), "{}", state.message);
        let def = component(&state).unwrap().1;
        let cc_core::ComponentShape::Profile { points, .. } = &def.items[index].shape else { panic!() };
        assert_eq!(def.items.len(), index + 1, "edited, not added");
        assert!(points.iter().any(|p| p.v == "0.1 + 0.1"), "{points:?}");
        assert!(points.iter().any(|p| p.u == "-0.1"), "{points:?}");
    }

    #[test]
    fn equalities_are_drawn_picked_and_deleted() {
        let (mut state, table) = table_state();
        open(&mut state, table);
        add_plane(&mut state, PlaneAxis::X, -0.4);
        add_plane(&mut state, PlaneAxis::X, 0.4);
        add_plane(&mut state, PlaneAxis::X, 0.1);
        let command = cmd::ComponentEqualAdd {
            type_ref: type_ref(&state),
            view: "plan".into(),
            a: "Plane1".into(),
            middle: "Plane3".into(),
            b: "Plane2".into(),
            place: Some(0.6),
        };
        crate::actions::run_command(&mut state, command).unwrap();
        let plan = view(&state, ComponentViewKind::Plan).unwrap();
        assert_eq!(plan.equals.len(), 2);
        assert!(plan.equals.iter().all(|d| (d.value - 0.4).abs() < 1e-9));
        assert!(plan.planes.iter().any(|p| p.name == "Plane3" && p.a.x.abs() < 1e-9));
        state.component_env.as_mut().unwrap().pick = Some(Pick::Equal(0));
        delete_pick(&mut state);
        assert!(component(&state).unwrap().1.equals.is_empty());
    }

    #[test]
    fn finish_keeps_the_changes_and_esc_steps_back() {
        let (mut state, table) = table_state();
        open(&mut state, table);
        set_tool(&mut state, EnvTool::RefPlane { first: Some((ComponentViewKind::Plan, DVec2::ZERO)) });
        escape(&mut state);
        assert_eq!(state.component_env.as_ref().unwrap().tool, EnvTool::RefPlane { first: None });
        escape(&mut state);
        assert_eq!(state.component_env.as_ref().unwrap().tool, EnvTool::Select);
        add_plane(&mut state, PlaneAxis::Z, 0.75);
        finish(&mut state);
        let TypeData::Component { def, .. } = &state.project().element_type(table).unwrap().data else { panic!() };
        assert_eq!(def.ref_planes.len(), 1);
    }
}
