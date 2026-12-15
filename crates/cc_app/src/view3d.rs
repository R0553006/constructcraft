//! Interactive 3D view backed by [`cc_render::Renderer3D`].

use crate::canvas::{ZoomCommand, ZoomNav};
use crate::state::AppState;
use cc_core::{CameraState, ViewId, ViewKind};
use cc_render::{Renderer3D, SceneMesh, pick_ray};
use egui::{PointerButton, Sense, Ui};
use glam::DVec3;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

pub struct View3DState {
    pub camera: CameraState,
    renderer: Option<Renderer3D>,
    pub texture: Option<egui::TextureId>,
    /// The meshes uploaded to the renderer.
    scene: Scene,
    /// Camera changed since it was last written back to the model.
    camera_dirty: bool,
    fit_requested: bool,
    /// The camera of the last fit and the aspect it fitted: while the camera
    /// is left as fitted, a resized view fits it again.
    auto_fit: Option<(CameraState, f32)>,
    /// Camera transition started by the navigation cube.
    anim: Option<Transition>,
    /// Earlier and undone cameras for "previous" / "next" pan/zoom.
    back: Vec<CameraState>,
    forward: Vec<CameraState>,
    /// Time of the last wheel zoom: a pause starts a new history step.
    last_wheel: f64,
    /// The arrow keys are moving the camera.
    walking: bool,
    /// "Zoom in region" waits for a window; the drag's start once it began.
    zoom_region: bool,
    region_start: Option<egui::Pos2>,
    /// Where a window or crossing selection drag started.
    select_start: Option<egui::Pos2>,
    /// What the orbit under way turns about: the middle of the selection
    /// when the drag started (`None`: the camera's target, as with nothing selected).
    orbit_pivot: Option<DVec3>,
    /// Snap points and previews of the modify tools.
    pub(crate) picks: crate::modify3d::PickCache,
    /// The ghost of the opening being placed.
    pub(crate) place: crate::place3d::Cache,
    /// The view's sun: the light and the sun path drawn over the image.
    sun: crate::sun_overlay::SunView,
    /// Size of the viewport in pixels when last drawn (the render window's *View size*).
    pub(crate) pixel_size: Option<[u32; 2]>,
    /// The element under the pointer with the Select tool, and what it was picked for.
    hover: Option<Hover>,
}

/// The element under the pointer (pre-selection), kept while the pointer,
/// the camera and the model stay as they were.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Hover {
    pos: egui::Pos2,
    camera: CameraState,
    revision: (u64, u64),
    id: Option<cc_core::ElementId>,
}

/// What the arrow keys move the camera in a second, as a share of its
/// distance to the target (at least [`WALK_MIN_DISTANCE`]); Shift is
/// [`WALK_FAST`] times that.
const WALK_RATE: f64 = 0.6;
const WALK_FAST: f64 = 3.0;
const WALK_MIN_DISTANCE: f64 = 2.0;

/// Cameras kept for "previous" and "next".
const HISTORY: usize = 50;
/// Half the vertical field of view.
pub(crate) const HALF_FOV_DEG: f64 = 22.5;

/// Smooth turn of the camera to new angles.
#[derive(Debug, Clone, Copy)]
struct Transition {
    from_yaw: f64,
    from_pitch: f64,
    /// Yaw change along the shortest way.
    delta_yaw: f64,
    to_pitch: f64,
    start: f64,
}

const TRANSITION_SECONDS: f64 = 0.35;

impl View3DState {
    fn new(camera: CameraState) -> Self {
        Self {
            camera,
            renderer: None,
            texture: None,
            scene: Scene::default(),
            camera_dirty: false,
            fit_requested: false,
            auto_fit: None,
            anim: None,
            back: Vec::new(),
            forward: Vec::new(),
            last_wheel: f64::NEG_INFINITY,
            walking: false,
            zoom_region: false,
            region_start: None,
            select_start: None,
            orbit_pivot: None,
            picks: Default::default(),
            place: Default::default(),
            sun: Default::default(),
            pixel_size: None,
            hover: None,
        }
    }

    /// Whether the camera is still the one fitted to the model (never moved
    /// since: a resized view fits it again).
    pub(crate) fn auto_fitted(&self) -> bool {
        self.auto_fit.is_some_and(|(camera, _)| camera == self.camera)
    }

    /// Remember the camera before changing it.
    fn remember(&mut self) {
        if self.back.last() != Some(&self.camera) {
            self.back.push(self.camera);
            if self.back.len() > HISTORY {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    /// Move the camera with the arrow keys for `dt` seconds: `right` and
    /// `forward` are -1, 0 or 1. It walks level, the way the camera faces,
    /// faster the farther it is from its target; an orthographic camera,
    /// which going forward would not change, zooms in and out instead.
    fn walk(&mut self, right: f64, forward: f64, fast: bool, dt: f64) {
        self.anim = None;
        let rate = WALK_RATE * if fast { WALK_FAST } else { 1.0 } * dt.clamp(0.0, 0.1);
        let cam = &mut self.camera;
        let yaw = cam.yaw_deg.to_radians();
        let (ahead, side) = (DVec3::new(yaw.sin(), yaw.cos(), 0.0), DVec3::new(yaw.cos(), -yaw.sin(), 0.0));
        let step = cam.distance.max(WALK_MIN_DISTANCE) * rate;
        cam.target += side * right * step;
        if cam.is_orthographic() {
            cam.distance = (cam.distance * (-forward * rate).exp()).clamp(0.5, 5000.0);
        } else {
            cam.target += ahead * forward * step;
        }
        self.camera_dirty = true;
    }

    /// Frame the model on the next frame, remembering the camera.
    pub fn request_fit(&mut self) {
        self.remember();
        self.fit_requested = true;
    }

    pub fn nav(&self) -> ZoomNav {
        ZoomNav { back: !self.back.is_empty(), forward: !self.forward.is_empty(), sheet_size: false }
    }

    /// Run a zoom command of the view toolbar ("fit all" is handled by the caller).
    pub fn apply(&mut self, cmd: ZoomCommand) {
        self.anim = None;
        match cmd {
            ZoomCommand::Region => {
                self.zoom_region = true;
                self.region_start = None;
            }
            ZoomCommand::OutTwo => {
                self.remember();
                self.camera.distance = (self.camera.distance * 2.0).clamp(0.5, 5000.0);
            }
            ZoomCommand::Fit | ZoomCommand::FitAll => self.request_fit(),
            // No paper scale in 3D.
            ZoomCommand::SheetSize => return,
            ZoomCommand::Previous | ZoomCommand::Next => {
                let (from, to) = if cmd == ZoomCommand::Previous {
                    (&mut self.back, &mut self.forward)
                } else {
                    (&mut self.forward, &mut self.back)
                };
                let Some(camera) = from.pop() else { return };
                to.push(self.camera);
                self.camera = camera;
            }
        }
        self.camera_dirty = true;
    }

    /// Zoom so that `window` (screen) fills the view: its center becomes the
    /// target (moved in the plane through the target facing the camera) and
    /// the distance shrinks with the window.
    fn zoom_to_window(&mut self, window: egui::Rect, view: egui::Rect) {
        let cam = &mut self.camera;
        let fwd = cam.forward();
        let right = fwd.cross(DVec3::Z).normalize_or_zero();
        let up = right.cross(fwd);
        let k = cam.distance * 2.0 * HALF_FOV_DEG.to_radians().tan() / view.height().max(1.0) as f64;
        let d = window.center() - view.center();
        cam.target += (right * d.x as f64 - up * d.y as f64) * k;
        let fraction = (window.width() / view.width().max(1.0)).max(window.height() / view.height().max(1.0));
        cam.distance = (cam.distance * fraction as f64).clamp(0.5, 5000.0);
        self.camera_dirty = true;
    }

    /// "Zoom in region": drag a window; a click or Esc cancels. Returns true
    /// while it takes the pointer (orbit and picking wait meanwhile).
    fn region(&mut self, ui: &Ui, resp: &egui::Response, painter: &egui::Painter, rect: egui::Rect) -> bool {
        if !self.zoom_region {
            return false;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) || resp.clicked() {
            self.zoom_region = false;
            self.region_start = None;
            return true;
        }
        if resp.drag_started_by(PointerButton::Primary) {
            self.region_start = ui.input(|i| i.pointer.press_origin());
        }
        let (Some(a), Some(b)) = (self.region_start, resp.interact_pointer_pos().or(resp.hover_pos())) else {
            return true;
        };
        let window = egui::Rect::from_two_pos(a, b);
        let accent = crate::theme::PALETTE.accent;
        painter.rect_filled(window, 0.0, accent.gamma_multiply(0.08));
        painter.rect_stroke(window, 0.0, egui::Stroke::new(1.0, accent), egui::StrokeKind::Middle);
        if resp.drag_stopped() {
            self.zoom_region = false;
            self.region_start = None;
            if window.width() > 4.0 && window.height() > 4.0 {
                self.remember();
                self.zoom_to_window(window, rect);
            }
        }
        true
    }

    fn turn_to(&mut self, yaw: f64, pitch: f64, now: f64) {
        let delta_yaw = (yaw - self.camera.yaw_deg + 540.0).rem_euclid(360.0) - 180.0;
        self.anim = Some(Transition {
            from_yaw: self.camera.yaw_deg,
            from_pitch: self.camera.pitch_deg,
            delta_yaw,
            to_pitch: pitch,
            start: now,
        });
    }

    /// Advance a running transition; returns whether one is running.
    fn animate(&mut self, now: f64) -> bool {
        let Some(a) = self.anim else { return false };
        let t = ((now - a.start) / TRANSITION_SECONDS).clamp(0.0, 1.0);
        let e = t * t * (3.0 - 2.0 * t);
        self.camera.yaw_deg = a.from_yaw + a.delta_yaw * e;
        self.camera.pitch_deg = a.from_pitch + (a.to_pitch - a.from_pitch) * e;
        self.camera_dirty = true;
        if t >= 1.0 {
            self.camera.yaw_deg = self.camera.yaw_deg.rem_euclid(360.0);
            self.anim = None;
        }
        true
    }
}

/// How view graphics show in 3D: the surface color (a solid surface fill or
/// its color), transparency, halftone and the projection line color for edges.
fn solid_style(g: &cc_core::GraphicOverride) -> cc_render::SolidStyle {
    let fill = g.surface_fill;
    let color = match fill.pattern {
        Some(cc_core::Pattern::None) => Some([255, 255, 255]),
        _ => fill.color,
    };
    cc_render::SolidStyle {
        color,
        transparency: g.transparency,
        halftone: g.halftone == Some(true),
        edges: g.projection_lines.color,
    }
}

fn selection_hash(sel: &BTreeSet<cc_core::ElementId>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    sel.hash(&mut h);
    h.finish()
}

/// What a 3D view shows of the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The solids in the view's graphics and visual style.
    Model,
    /// The analytical model over faint solids.
    Analytical,
    /// The reinforcing bars over faint solids.
    Rebar,
}

/// What a base mesh was built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BaseKey {
    revision: u64,
    temporary: u64,
    mode: Mode,
    /// The hash of the selection built into the mesh: only a selection too
    /// scattered for a highlight (see [`cc_render::MAX_HIDDEN_RUNS`]).
    baked: Option<u64>,
}

/// The renderer as [`Scene::update`] drives it.
trait SceneSink {
    fn set_textures(&mut self, set: &cc_render::TextureSet);
    fn upload(&mut self, mesh: &SceneMesh);
    fn set_highlight(&mut self, highlight: Option<&cc_render::Highlight>);
}

struct Gpu<'a> {
    renderer: &'a mut Renderer3D,
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
}

impl SceneSink for Gpu<'_> {
    fn set_textures(&mut self, set: &cc_render::TextureSet) {
        self.renderer.set_textures(self.device, self.queue, set);
    }
    fn upload(&mut self, mesh: &SceneMesh) {
        self.renderer.upload(self.device, mesh);
    }
    fn set_highlight(&mut self, highlight: Option<&cc_render::Highlight>) {
        self.renderer.set_highlight(self.device, highlight);
    }
}

/// The meshes of a 3D view: a base mesh that follows the model and the
/// temporary visibility, and the selection drawn over it as a small
/// highlight, so selecting does not rebuild or upload the whole scene.
#[derive(Default)]
struct Scene {
    base: Option<BaseKey>,
    /// Where each solid part sits in the base mesh.
    spans: Vec<cc_render::Span>,
    /// The base mesh and the selection hash the highlight was made for.
    highlight: Option<(BaseKey, u64)>,
    /// Triangles and edges of the geometry shown, with the revision they were made at.
    tessellation: Option<(u64, cc_render::Tessellation)>,
    /// The materials' textures, decoded, with the revision they follow.
    textures: (Option<u64>, cc_render::TextureSet),
    /// The analytical model, with the revision it was made at.
    analytical: Option<(u64, cc_geom::analytical::AnalyticalModel)>,
    /// How many base meshes were built.
    builds: usize,
}

impl Scene {
    /// Bring the meshes in `sink` up to date with the session, `selection`
    /// and the element under the pointer (`hover`, highlighted as selected).
    fn update(
        &mut self,
        session: &mut cc_engine::Session,
        view_id: ViewId,
        mode: Mode,
        selection: &BTreeSet<cc_core::ElementId>,
        hover: Option<cc_core::ElementId>,
        sink: &mut dyn SceneSink,
    ) {
        session.view_geometry(view_id);
        let (revision, temporary) = (session.doc.revision(), session.temporary_revision());
        let key = |baked| BaseKey { revision, temporary, mode, baked };
        let sel = selection_hash(selection);
        let hover = hover.filter(|id| !selection.contains(id));
        let lit_hash = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (sel, hover).hash(&mut h);
            h.finish()
        };
        if self.base.is_none_or(|b| b != key(b.baked)) {
            self.build_base(session, view_id, mode, &BTreeSet::new(), sink);
            self.base = Some(key(None));
        }
        let Some(base) = self.base else { return };
        if self.highlight == Some((base, lit_hash)) {
            return;
        }
        // A selection scattered over too many runs of the base mesh is built into it instead.
        let scattered =
            mode == Mode::Model && cc_render::hidden_runs(&self.spans, selection) > cc_render::MAX_HIDDEN_RUNS;
        let baked = scattered.then_some(sel);
        if base.baked != baked {
            let built_with = if scattered { selection.clone() } else { BTreeSet::new() };
            self.build_base(session, view_id, mode, &built_with, sink);
            self.base = Some(key(baked));
        }
        let Some(base) = self.base else { return };
        // What the highlight draws: the selection (unless built into the base
        // mesh) and the element under the pointer.
        let mut lit: BTreeSet<cc_core::ElementId> = if scattered { BTreeSet::new() } else { selection.clone() };
        lit.extend(hover);
        let highlight = match mode {
            _ if lit.is_empty() => None,
            Mode::Model => self.tessellation.as_ref().map(|(_, tess)| SceneMesh::highlight(tess, &self.spans, &lit)),
            Mode::Analytical => self.analytical.as_ref().map(|(_, model)| SceneMesh::analytical_highlight(model, &lit)),
            Mode::Rebar => Some(SceneMesh::rebar_highlight(session.geom_for(view_id), &lit)),
        };
        sink.set_highlight(highlight.as_ref());
        self.highlight = Some((base, lit_hash));
    }

    /// Build and upload the base mesh with `selected` built in (none but a scattered selection).
    fn build_base(
        &mut self,
        session: &cc_engine::Session,
        view_id: ViewId,
        mode: Mode,
        selected: &BTreeSet<cc_core::ElementId>,
        sink: &mut dyn SceneSink,
    ) {
        self.builds += 1;
        self.highlight = None;
        let revision = session.doc.revision();
        let project = &session.doc.project;
        let geom = session.geom_for(view_id);
        if self.tessellation.as_ref().is_none_or(|(r, _)| *r != revision) {
            self.tessellation = Some((revision, cc_render::Tessellation::new(geom)));
        }
        let Some((_, tess)) = &self.tessellation else { return };
        let mut mesh = match mode {
            Mode::Analytical => {
                if self.analytical.as_ref().is_none_or(|(r, _)| *r != revision) {
                    self.analytical = Some((revision, cc_geom::analytical::analytical_model(project, geom)));
                }
                let Some((_, model)) = &self.analytical else { return };
                SceneMesh::build_analytical(tess, model, selected)
            }
            Mode::Rebar => SceneMesh::build_rebar(geom, tess, selected),
            Mode::Model => match project.view(view_id) {
                Some(view) => {
                    let temporary = session.temporary(view_id);
                    let mut resolver = cc_views::graphics::Resolver::new(project, geom, view, temporary);
                    let style = &mut |e| resolver.style(e).map(|g| solid_style(&g));
                    if self.textures.0 != Some(revision) {
                        self.textures.1.update(project);
                        self.textures.0 = Some(revision);
                    }
                    sink.set_textures(&self.textures.1);
                    let textures = &self.textures.1;
                    SceneMesh::build_textured(tess, selected, style, view.detail, view.style(), textures)
                }
                None => SceneMesh::build_plain(tess, selected),
            },
        };
        sink.upload(&mesh);
        self.spans = std::mem::take(&mut mesh.spans);
    }
}

/// The element `ray` meets first among those view `view_id` shows (the
/// graded earth inside a building pad picks the pad), with its distance.
fn pick_element(session: &cc_engine::Session, view_id: ViewId, ray: cc_geom::Ray) -> Option<(cc_core::ElementId, f64)> {
    let (project, geom) = (&session.doc.project, session.geom_for(view_id));
    let picked = match project.view(view_id) {
        Some(view) => {
            let mut resolver = cc_views::graphics::Resolver::new(project, geom, view, session.temporary(view_id));
            geom.pick_where(ray, &mut |e| resolver.style(e).is_some())
        }
        None => geom.pick(ray, &[]),
    };
    picked.map(|(id, t)| {
        let hit = ray.origin + ray.dir * t;
        (cc_geom::pad::pad_at(project, id, hit.truncate()).unwrap_or(id), t)
    })
}

/// Zoom the camera to frame the whole model.
pub fn fit_camera(camera: &mut CameraState, geom: &cc_geom::ModelGeometry, aspect: f32) {
    let Some((lo, hi)) = geom.bounds() else { return };
    camera.target = (lo + hi) * 0.5;
    let radius = ((hi - lo).length() * 0.5).max(1.0);
    // The narrower of the vertical (45°) and horizontal fields of view limits the fit:
    // the model's sphere inside the cone, or (orthographic) inside the height seen.
    let half_v = HALF_FOV_DEG.to_radians();
    let half_h = (half_v.tan() * aspect as f64).atan();
    let half = half_v.min(half_h);
    camera.distance = if camera.is_orthographic() { radius / half.tan() } else { radius / half.sin() } * 1.05;
}

/// The live camera of 3D view `view` (what its viewport shows), else the
/// one saved in the view.
fn live_camera(state: &AppState, view: ViewId) -> Option<CameraState> {
    match state.view3d.get(&view) {
        Some(v3) => Some(v3.camera),
        None => match state.project().view(view).map(|v| &v.kind) {
            Some(ViewKind::ThreeD { camera, .. }) => Some(*camera),
            _ => None,
        },
    }
}

/// Switch 3D view `view` to `projection` (`view_set`, one undo step). The
/// live camera is kept first, so only the projection changes; the height
/// seen at the target stays (see [`CameraState::view_height`]).
pub fn set_projection(state: &mut AppState, view: ViewId, projection: cc_core::CameraProjection) {
    let Some(live) = live_camera(state, view) else { return };
    state.session.set_view_camera(view, live);
    if let Some(v3) = state.view3d.get_mut(&view) {
        v3.camera_dirty = false;
    }
    crate::engine_edit::view(state, view, None, |v| {
        if let ViewKind::ThreeD { camera, .. } = &mut v.kind {
            camera.projection = projection;
        }
    });
}

/// Switch 3D view `view` between perspective and orthographic projection.
pub fn toggle_projection(state: &mut AppState, view: ViewId) {
    if let Some(live) = live_camera(state, view) {
        set_projection(state, view, live.projection.toggled());
    }
}

/// Save `home` as the camera the home of 3D view `view` goes back to, or
/// (`None`) go back to the default view (`view_set`, one undo step).
pub fn set_home(state: &mut AppState, view: ViewId, home: Option<CameraState>) {
    crate::engine_edit::view(state, view, None, |v| {
        if let ViewKind::ThreeD { home: h, .. } = &mut v.kind {
            *h = home;
        }
    });
}

/// The arrow keys held down, as (right, forward, Shift, seconds since the
/// last frame); none while a text field or a modal window has the keyboard,
/// or with Ctrl or Alt down.
fn arrow_keys(ui: &Ui) -> Option<(f64, f64, bool, f64)> {
    if ui.ctx().memory(|m| m.focused().is_some() || m.top_modal_layer().is_some()) {
        return None;
    }
    ui.input(|i| {
        use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
        let axis = |plus, minus| f64::from(i8::from(i.key_down(plus)) - i8::from(i.key_down(minus)));
        let (right, forward) = (axis(ArrowRight, ArrowLeft), axis(ArrowUp, ArrowDown));
        let free = !(i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt);
        (free && (right != 0.0 || forward != 0.0)).then(|| (right, forward, i.modifiers.shift, f64::from(i.stable_dt)))
    })
}

pub fn show(ui: &mut Ui, state: &mut AppState, view_id: ViewId, render_state: Option<&egui_wgpu::RenderState>) {
    let Some(ViewKind::ThreeD { camera, home, analytical, rebar }) =
        state.project().view(view_id).map(|v| v.kind.clone())
    else {
        return;
    };
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
    let rect = resp.rect;
    let aspect = rect.width() / rect.height().max(1.0);
    // The crop region: its view, whether it is picked, and the Select tool to pick it.
    let crop_view = state.project().view(view_id).cloned();
    let crop_picked = state.crop_selection == Some(view_id) && state.selection.is_empty();
    let select_tool = state.tool == crate::tools::Tool::Select;
    let Some(rs) = render_state else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            crate::t!("msg-no-gpu"),
            egui::FontId::proportional(16.0),
            egui::Color32::GRAY,
        );
        return;
    };

    // The geometry of the view's phase.
    state.session.view_geometry(view_id);
    // A handle of the wall opening selected alone (or its hole) takes a drag before the view's navigation.
    let held = match state.view3d.get(&view_id) {
        Some(v) => {
            crate::opening_handles::grab_3d(ui, &resp, state, view_id, crate::modify3d::Frame::new(rect, v.camera))
        }
        None => false,
    };
    let geom = state.session.geom_for(view_id);
    let v3 = state.view3d.entry(view_id).or_insert_with(|| {
        let mut v = View3DState::new(camera);
        if geom.bounds().is_some() && camera.is_unmoved() {
            fit_camera(&mut v.camera, geom, aspect);
            v.auto_fit = Some((v.camera, aspect));
        }
        v
    });
    // The projection is the view's (an edit, undone as one); the rest is the live camera.
    if v3.camera.projection != camera.projection {
        v3.camera.projection = camera.projection;
        if let Some((fitted, _)) = &mut v3.auto_fit {
            fitted.projection = camera.projection;
        }
    }
    if v3.fit_requested {
        fit_camera(&mut v3.camera, geom, aspect);
        v3.auto_fit = Some((v3.camera, aspect));
        v3.fit_requested = false;
        v3.camera_dirty = true;
    } else if let Some((camera, fitted)) = v3.auto_fit
        && camera == v3.camera
        && (fitted - aspect).abs() > 1e-3
    {
        fit_camera(&mut v3.camera, geom, aspect);
        v3.auto_fit = Some((v3.camera, aspect));
    }

    // Navigation: left-drag or Shift+middle orbits, middle/right-drag pans, wheel zooms.
    let now = ui.input(|i| i.time);
    if v3.animate(now) {
        ui.ctx().request_repaint();
    }
    let zooming = v3.region(ui, &resp, &painter, rect);
    // A crop grip being dragged takes the pointer as the zoom window does.
    let crop_in = match &crop_view {
        Some(v) => crate::crop3d::input(ui, &resp, v, &v3.camera, rect, crop_picked, select_tool),
        None => crate::crop3d::Input::default(),
    };
    let zooming = zooming || crop_in.taking;
    if resp.dragged() {
        v3.anim = None;
    }
    // A selection box: a left drag with the Select tool, or Shift+drag, as the preference says.
    let shift = ui.input(|i| i.modifiers.shift);
    if resp.drag_started_by(PointerButton::Primary)
        && !zooming
        && !held
        && state.tool == crate::tools::Tool::Select
        && state.prefs.select_drag_3d != shift
    {
        v3.select_start = ui.input(|i| i.pointer.press_origin());
    }
    if resp.drag_started() && !zooming && v3.select_start.is_none() {
        v3.remember();
        // With a selection, the orbit turns about it instead of the view's target (#541).
        v3.orbit_pivot = selection_center(geom, &state.selection);
    }
    if !resp.dragged() {
        v3.orbit_pivot = None;
    }
    // Wheel or pinch zoom, two-finger (trackpad) pan (see `gestures`).
    let gesture = if resp.hovered() { Some(crate::gestures::read(ui)) } else { None };
    let zoom = gesture.map_or(1.0, |g| g.zoom(0.0025));
    let finger_pan = gesture.map_or(egui::Vec2::ZERO, |g| g.pan);
    if (zoom - 1.0).abs() > 1e-6 || finger_pan != egui::Vec2::ZERO {
        if now - v3.last_wheel > 0.6 {
            v3.remember();
        }
        v3.last_wheel = now;
    }
    if resp.double_clicked_by(PointerButton::Middle) {
        v3.remember();
    }
    let cam = &mut v3.camera;
    let d = resp.drag_delta();
    if zooming || held || v3.select_start.is_some() {
        // The zoom window, the selection box and a handle's drag are not an orbit.
    } else if resp.dragged_by(PointerButton::Primary) || (shift && resp.dragged_by(PointerButton::Middle)) {
        orbit(cam, v3.orbit_pivot, d.x as f64 * 0.4, d.y as f64 * 0.4);
        v3.camera_dirty = true;
    } else if resp.dragged_by(PointerButton::Middle)
        || resp.dragged_by(PointerButton::Secondary)
        || finger_pan != egui::Vec2::ZERO
    {
        let d = if finger_pan != egui::Vec2::ZERO { finger_pan } else { d };
        let fwd = cam.forward();
        let right = fwd.cross(DVec3::Z).normalize_or_zero();
        let up = right.cross(fwd);
        let k = cam.distance * 2.0 * HALF_FOV_DEG.to_radians().tan() / rect.height().max(1.0) as f64;
        cam.target += (-right * d.x as f64 + up * d.y as f64) * k;
        v3.camera_dirty = true;
    }
    if (zoom - 1.0).abs() > 1e-6 {
        cam.distance = (cam.distance / zoom).clamp(0.5, 5000.0);
        v3.camera_dirty = true;
    }
    if resp.double_clicked_by(PointerButton::Middle) {
        fit_camera(cam, geom, aspect);
        v3.camera_dirty = true;
    }
    // The arrow keys walk the camera of the active view: up forward, down
    // back, left and right sideways (not while a field or a dialog has the keys).
    let walk = arrow_keys(ui).filter(|_| state.active_view == Some(view_id));
    if let Some((right, forward, fast, dt)) = walk {
        if !v3.walking {
            v3.remember();
        }
        v3.walk(right, forward, fast, dt);
        ui.ctx().request_repaint();
    }
    v3.walking = walk.is_some();

    // Picking (the Demolish tool takes the clicked element instead, once the view state is released).
    let mut demolish_pick = None;
    let mut interact_pick = None;
    let mut attach_pick = None;
    let mut paint_pick = None;
    let mut form_pick = None;
    let mut menu_pick = None;
    // The modify tools that work in 3D take the clicks themselves (see
    // `modify3d`), as do the tools that place there (see `place3d`).
    let modifying = crate::modify3d::works_in_3d(&state.tool) || crate::place3d::works_in_3d(&state.tool);
    // A right click (not a drag, which pans) with the Select tool opens the selection's menu.
    let menu_click = resp.secondary_clicked() && state.tool == crate::tools::Tool::Select;
    if (resp.clicked() || menu_click)
        && !zooming
        && !crop_in.took_click
        && !modifying
        && !held
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let nx = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
        let ny = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
        let ray = pick_ray(&v3.camera, aspect, nx, ny);
        let ctrl = ui.input(|i| i.modifiers.command);
        let picked = pick_element(&state.session, view_id, ray);
        let demolishing = state.tool == crate::tools::Tool::Demolish;
        let interacting = state.tool == crate::tools::Tool::Interact;
        let attaching = state.tool == crate::tools::Tool::AttachTop;
        let form_picking = matches!(state.tool, crate::tools::Tool::Pick { .. });
        let painting = match state.tool {
            crate::tools::Tool::Paint { remove } => Some(remove),
            _ => None,
        };
        match picked {
            _ if menu_click => menu_pick = Some(picked.map(|(id, _)| id)),
            _ if painting.is_some() => paint_pick = painting.map(|remove| (remove, picked.map(|(id, _)| id), ray)),
            _ if demolishing => demolish_pick = Some(picked.map(|(id, _)| id)),
            _ if interacting => interact_pick = Some(picked.map(|(id, _)| id)),
            _ if attaching => attach_pick = Some(picked.map(|(id, _)| id)),
            _ if form_picking => form_pick = Some(picked.map(|(id, _)| id)),
            Some((id, _)) if ctrl => {
                if !state.selection.remove(&id) {
                    state.selection.insert(id);
                }
            }
            Some((id, _)) => state.selection = BTreeSet::from([id]),
            None if !ctrl => state.selection.clear(),
            None => {}
        }
    }

    // Pre-selection, as in plans: with the Select tool the element under the
    // pointer is highlighted and named in the status bar (not while a button
    // is down, so orbiting, panning and box selection show none).
    let pointer = resp.hover_pos().filter(|_| {
        select_tool && !zooming && !crop_in.taking && v3.select_start.is_none() && !ui.input(|i| i.pointer.any_down())
    });
    let revision = (state.session.doc.revision(), state.session.temporary_revision());
    let hovered = match pointer {
        None => None,
        Some(pos) => match v3.hover {
            Some(h) if h.pos == pos && h.camera == v3.camera && h.revision == revision => h.id,
            _ => {
                let nx = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
                let ny = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
                pick_element(&state.session, view_id, pick_ray(&v3.camera, aspect, nx, ny)).map(|(id, _)| id)
            }
        },
    };
    v3.hover = pointer.map(|pos| Hover { pos, camera: v3.camera, revision, id: hovered });
    if let Some(id) = hovered
        && let Some(text) =
            crate::preselect::label(&state.session.doc.project, &crate::preselect::Candidate::One(id), None)
    {
        state.hint.set(text);
    }

    // Rebuild the base mesh when the model or the temporary visibility
    // changed; a new selection or element under the pointer only replaces
    // the highlight drawn over it.
    let renderer = v3.renderer.get_or_insert_with(|| Renderer3D::new(&rs.device));
    let mode = match (analytical, rebar) {
        (true, _) => Mode::Analytical,
        (false, true) => Mode::Rebar,
        (false, false) => Mode::Model,
    };
    let mut gpu = Gpu { renderer: &mut *renderer, device: &rs.device, queue: &rs.queue };
    v3.scene.update(&mut state.session, view_id, mode, &state.selection, hovered, &mut gpu);
    // The view's sun (else the camera's light), as the live camera sees it.
    let light = match state.session.doc.project.view(view_id) {
        Some(view) => {
            let (project, geom, revision) =
                (&state.session.doc.project, state.session.geom_for(view_id), state.session.doc.revision());
            v3.sun.update(project, geom, view, revision, &v3.camera)
        }
        None => None,
    };
    renderer.set_light(light);
    let shading = state.session.doc.project.view(view_id).map(|v| v.shading).unwrap_or_default();
    renderer.set_shading(shading);
    let ppp = ui.ctx().pixels_per_point();
    let size = [(rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32];
    v3.pixel_size = Some(size);
    let Some((texture_view, recreated)) = renderer.render(&rs.device, &rs.queue, size, &v3.camera) else { return };
    {
        let mut egui_renderer = rs.renderer.write();
        match v3.texture {
            None => {
                v3.texture =
                    Some(egui_renderer.register_native_texture(&rs.device, texture_view, wgpu::FilterMode::Linear))
            }
            Some(id) if recreated => egui_renderer.update_egui_texture_from_wgpu_texture(
                &rs.device,
                texture_view,
                wgpu::FilterMode::Linear,
                id,
            ),
            Some(_) => {}
        }
    }
    if let Some(tex) = v3.texture {
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(tex, rect, uv, egui::Color32::WHITE);
    }
    // The sun path over the image, under the selection box, the cube and the tools.
    v3.sun.paint(&painter, &crate::modify3d::Frame::new(rect, v3.camera));
    if let Some(v) = &crop_view {
        crate::crop3d::paint(&painter, v, &v3.camera, rect, crop_picked, &crop_in);
    }
    if let Some(start) = v3.select_start {
        let cur = resp.interact_pointer_pos().or(resp.hover_pos()).unwrap_or(start);
        crate::tools::select_box(&painter, start, cur);
        if resp.drag_stopped() {
            v3.select_start = None;
            let ndc = |p: egui::Pos2| {
                let x = (p.x - rect.left()) / rect.width().max(1.0) * 2.0 - 1.0;
                let y = 1.0 - (p.y - rect.top()) / rect.height().max(1.0) * 2.0;
                glam::DVec2::new(x as f64, y as f64)
            };
            let (a, b, window) = (ndc(start), ndc(cur), cur.x >= start.x);
            let (project, temporary) = (&state.session.doc.project, state.session.temporary(view_id));
            let geom = state.session.geom_for(view_id);
            let ids = match project.view(view_id) {
                Some(view) => {
                    let mut resolver = cc_views::graphics::Resolver::new(project, geom, view, temporary);
                    let mut shown = |e| resolver.style(e).is_some();
                    cc_render::elements_in_rect(&geom.solids, &v3.camera, aspect, a, b, window, &mut shown)
                }
                None => cc_render::elements_in_rect(&geom.solids, &v3.camera, aspect, a, b, window, &mut |_| true),
            };
            if !ui.input(|i| i.modifiers.command) {
                state.selection.clear();
            }
            state.selection.extend(ids);
        }
    }
    let north = state.session.doc.project.info.site.as_ref().map_or(glam::DVec2::Y, |s| s.north());
    let cube = crate::view_cube::show(ui, rect, &v3.camera, north, home.is_some());
    if cube.look_from.is_some() || cube.home {
        v3.remember();
    }
    if let Some(dir) = cube.look_from {
        let (yaw, pitch) = crate::view_cube::angles_from(dir, v3.camera.yaw_deg);
        v3.turn_to(yaw, pitch, now);
        ui.ctx().request_repaint();
    }
    if cube.home {
        // The saved home, else the default angles framing the model.
        let to = match home {
            Some(saved) => {
                v3.camera.target = saved.target;
                v3.camera.distance = saved.distance;
                saved
            }
            None => {
                fit_camera(&mut v3.camera, state.session.geom_for(view_id), aspect);
                CameraState::default()
            }
        };
        v3.turn_to(to.yaw_deg, to.pitch_deg, now);
        ui.ctx().request_repaint();
    }
    if let Some(d) = cube.orbit {
        v3.anim = None;
        // The cube turns the view about the selection too.
        let pivot = selection_center(state.session.geom_for(view_id), &state.selection);
        orbit(&mut v3.camera, pivot, d.x as f64 * 0.4, d.y as f64 * 0.4);
        v3.camera_dirty = true;
    }
    if cube.turn != 0.0 {
        v3.anim = None;
        v3.camera.yaw_deg += cube.turn;
        v3.camera_dirty = true;
    }

    let nav = v3.nav();
    let camera_now = v3.camera;
    if modifying && !zooming {
        let frame = crate::modify3d::Frame::new(rect, camera_now);
        crate::modify3d::handle(ui, &resp, &painter, state, view_id, frame);
        crate::place3d::handle(ui, &resp, &painter, state, view_id, frame);
    }
    if !zooming {
        let frame = crate::modify3d::Frame::new(rect, camera_now);
        crate::opening_handles::paint_3d(ui, &resp, &painter, state, view_id, frame);
    }
    if let Some(picked) = attach_pick {
        crate::modify::attach_pick(state, picked);
    }
    if let Some(picked) = menu_pick {
        let hit: Vec<_> = picked.into_iter().collect();
        crate::context_menu::picked(state, view_id, &hit);
    }
    if let Some(picked) = form_pick {
        crate::plugin_form::picked_element(state, picked);
    }
    if let Some((remove, picked, ray)) = paint_pick {
        crate::paint_ui::pick(state, view_id, remove, picked, ray);
    }
    if let Some(picked) = demolish_pick {
        let ids = crate::phases_dialog::demolishable(state, view_id, picked);
        crate::phases_dialog::demolish(state, view_id, &ids);
    }
    // The Interact tool runs the clicked component's action.
    if let Some(picked) = interact_pick {
        crate::interact::click(state, picked);
    }
    if let Some(projection) = cube.projection {
        set_projection(state, view_id, projection);
    }
    match cube.save_home {
        Some(true) => set_home(state, view_id, Some(camera_now)),
        Some(false) => set_home(state, view_id, None),
        None => {}
    }
    crate::context_menu::show(&resp, state, view_id);
    crate::context_menu::tool(&resp, state, view_id);
    crate::canvas::temporary_frame(ui, state, rect, view_id);
    if let Some(cmd) = crate::canvas::view_toolbar(ui, state, rect, view_id, nav) {
        crate::canvas::zoom(state, view_id, cmd, 1.0);
        ui.ctx().request_repaint();
    }
    // The crop picked, let go of or resized.
    match crop_in.pick {
        Some(true) => {
            state.crop_selection = Some(view_id);
            state.selection.clear();
        }
        Some(false) => state.crop_selection = None,
        None => {}
    }
    if let Some(crop) = crop_in.set {
        crate::engine_edit::view(state, view_id, None, |v| v.crop = Some(crop));
    }
    if let Some((edge, mm)) = crop_in.offset {
        crate::crop_ui::set(state, view_id, None, |s| *s.offsets.side_mut(edge) = mm);
    }
    let Some(v3) = state.view3d.get_mut(&view_id) else { return };

    // Persist the camera into the view when the interaction ends (not undoable).
    let interacting = resp.dragged()
        || v3.walking
        || v3.anim.is_some()
        || ui
            .input(|i| i.smooth_scroll_delta != egui::Vec2::ZERO || i.zoom_delta() != 1.0 || i.multi_touch().is_some())
        || cube.orbit.is_some()
        || cube.turn != 0.0;
    // Its drawing (on sheets) is redrawn in the background once the camera
    // has rested a moment, not after each drag or scroll step.
    if v3.camera_dirty && !interacting {
        v3.camera_dirty = false;
        let camera = v3.camera;
        state.session.set_view_camera_later(view_id, camera);
    } else if interacting {
        state.session.hold_redraw(view_id);
    }
}

/// The middle of the box around the solids of `selection` (`None` when
/// nothing selected has a body).
fn selection_center(geom: &cc_geom::ModelGeometry, selection: &BTreeSet<cc_core::ElementId>) -> Option<DVec3> {
    let (lo, hi) = selection
        .iter()
        .flat_map(|id| geom.solids_of(*id))
        .filter_map(|s| s.bounds())
        .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))?;
    let center = (lo + hi) * 0.5;
    center.is_finite().then_some(center)
}

/// The camera's right, up and forward unit vectors.
fn camera_frame(cam: &CameraState) -> (DVec3, DVec3, DVec3) {
    let fwd = cam.forward();
    let right = fwd.cross(DVec3::Z).normalize_or_zero();
    (right, right.cross(fwd), fwd)
}

/// Turn `cam` by `yaw` and `pitch` degrees (the pitch kept short of
/// straight up or down). About its target, the camera's angles change and
/// nothing else; about a `pivot`, the target moves with the turn so that
/// the pivot keeps its distance from the eye and its place on the screen:
/// the view goes around the pivot, not around the middle of the model.
fn orbit(cam: &mut CameraState, pivot: Option<DVec3>, yaw: f64, pitch: f64) {
    // Where the target is from the pivot, in the camera's own frame.
    let offset = pivot.map(|p| {
        let (right, up, fwd) = camera_frame(cam);
        let v = cam.target - p;
        (p, v.dot(right), v.dot(up), v.dot(fwd))
    });
    cam.yaw_deg += yaw;
    cam.pitch_deg = (cam.pitch_deg + pitch).clamp(-89.0, 89.0);
    if let Some((p, x, y, z)) = offset {
        let (right, up, fwd) = camera_frame(cam);
        let target = p + right * x + up * y + fwd * z;
        if target.is_finite() {
            cam.target = target;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #541: orbiting about a pivot keeps the pivot where it is seen
    /// (same distance from the eye, same place across and up the view),
    /// while the plain orbit keeps the target.
    #[test]
    fn orbiting_about_a_pivot_keeps_it_in_place_on_the_screen() {
        let seen = |cam: &CameraState, p: DVec3| {
            let (right, up, fwd) = camera_frame(cam);
            let v = p - cam.eye();
            DVec3::new(v.dot(right), v.dot(up), v.dot(fwd))
        };
        let start = CameraState::default();
        let pivot = DVec3::new(12.0, -3.0, 4.0);
        let mut cam = start;
        let before = seen(&cam, pivot);
        for (yaw, pitch) in [(25.0, 10.0), (-70.0, 35.0), (140.0, -80.0), (3.0, 200.0)] {
            orbit(&mut cam, Some(pivot), yaw, pitch);
            assert!((seen(&cam, pivot) - before).length() < 1e-9, "{:?}", seen(&cam, pivot));
            assert!((-89.0..=89.0).contains(&cam.pitch_deg));
        }
        assert!((cam.distance - start.distance).abs() < 1e-12);
        assert!(cam.target.distance(start.target) > 1.0, "the target went around the pivot");
        // Without a pivot only the angles change.
        let mut plain = start;
        orbit(&mut plain, None, 25.0, 10.0);
        assert_eq!((plain.target, plain.distance), (start.target, start.distance));
        assert_eq!((plain.yaw_deg, plain.pitch_deg), (start.yaw_deg + 25.0, start.pitch_deg + 10.0));
        // A pivot at the target is the plain orbit.
        let mut same = start;
        orbit(&mut same, Some(start.target), 25.0, 10.0);
        assert!(same.target.distance(start.target) < 1e-9);
    }

    /// Counts what the scene sends to the renderer.
    #[derive(Default)]
    struct Recorder {
        uploads: usize,
        /// Vertices and edge vertices of each highlight set (`None`: cleared).
        highlights: Vec<Option<(usize, usize)>>,
    }

    impl SceneSink for Recorder {
        fn set_textures(&mut self, _: &cc_render::TextureSet) {}
        fn upload(&mut self, _: &SceneMesh) {
            self.uploads += 1;
        }
        fn set_highlight(&mut self, h: Option<&cc_render::Highlight>) {
            self.highlights.push(h.map(|h| (h.mesh.vertices.len(), h.mesh.edges.len())));
        }
    }

    #[test]
    fn a_new_selection_does_not_rebuild_the_scene() {
        let project = cc_core::from_ron(include_str!("../../../examples/casa_simples.ccad")).unwrap();
        let mut session = cc_engine::Session::new(cc_core::Document::new(project));
        let view = session.doc.project.views_of(cc_core::ViewCategory::ThreeD).next().unwrap().id;
        let walls: Vec<cc_core::ElementId> =
            session.doc.project.elements.values().filter(|e| e.as_wall().is_some()).map(|e| e.id).collect();
        let (mut scene, mut gpu) = (Scene::default(), Recorder::default());
        let mut update = |scene: &mut Scene, session: &mut cc_engine::Session, sel: &[cc_core::ElementId]| {
            scene.update(session, view, Mode::Model, &sel.iter().copied().collect(), None, &mut gpu);
        };
        update(&mut scene, &mut session, &[]);
        assert_eq!(scene.builds, 1);
        // Selecting, adding to the selection and clearing it only change the highlight.
        update(&mut scene, &mut session, &walls[..1]);
        update(&mut scene, &mut session, &walls[..1]);
        update(&mut scene, &mut session, &walls[..2]);
        update(&mut scene, &mut session, &[]);
        assert_eq!(scene.builds, 1);
        // An edit rebuilds it, and the highlight over it.
        session.execute("elements_delete", serde_json::json!({"ids": [walls[3].0]})).unwrap();
        update(&mut scene, &mut session, &walls[..1]);
        assert_eq!(scene.builds, 2);
        drop(update);
        assert_eq!(gpu.uploads, 2);
        let h = &gpu.highlights;
        assert_eq!(h.len(), 5, "{h:?}");
        // None at first, one wall, two walls, cleared, the wall again over the new base.
        let one = h[1].unwrap();
        assert!(h[0].is_none() && one.0 > 0 && one.1 > 0);
        assert!(h[2].is_some_and(|(v, _)| v > one.0));
        assert!(h[3].is_none() && h[4].is_some());
    }

    #[test]
    fn the_element_under_the_pointer_is_highlighted_without_a_rebuild() {
        let project = cc_core::from_ron(include_str!("../../../examples/casa_simples.ccad")).unwrap();
        let mut session = cc_engine::Session::new(cc_core::Document::new(project));
        let view = session.doc.project.views_of(cc_core::ViewCategory::ThreeD).next().unwrap().id;
        let walls: Vec<cc_core::ElementId> =
            session.doc.project.elements.values().filter(|e| e.as_wall().is_some()).map(|e| e.id).collect();
        let (mut scene, mut gpu) = (Scene::default(), Recorder::default());
        let mut update = |scene: &mut Scene, sel: &[cc_core::ElementId], hover: Option<cc_core::ElementId>| {
            scene.update(&mut session, view, Mode::Model, &sel.iter().copied().collect(), hover, &mut gpu);
        };
        update(&mut scene, &[], None);
        // Hovering a wall highlights it; the same wall again changes nothing.
        update(&mut scene, &[], Some(walls[0]));
        update(&mut scene, &[], Some(walls[0]));
        // Hovering the selected wall adds nothing to the selection's highlight.
        update(&mut scene, &walls[..1], None);
        update(&mut scene, &walls[..1], Some(walls[0]));
        // Another wall is drawn with the selection; leaving the view takes it away.
        update(&mut scene, &walls[..1], Some(walls[1]));
        update(&mut scene, &walls[..1], None);
        assert_eq!(scene.builds, 1, "hovering never rebuilds the scene");
        drop(update);
        let h = &gpu.highlights;
        assert_eq!(h.len(), 5, "{h:?}");
        let one = h[1].unwrap();
        assert!(h[0].is_none() && one.0 > 0 && one.1 > 0);
        assert_eq!(h[2], Some(one), "the selected wall alone, as when hovered");
        assert!(h[3].is_some_and(|(v, _)| v > one.0), "the selected wall and the hovered one");
        assert_eq!(h[4], Some(one));
    }

    #[test]
    fn zoom_commands_move_the_camera_and_walk_back() {
        let mut v = View3DState::new(CameraState::default());
        let start = v.camera;
        v.apply(ZoomCommand::OutTwo);
        assert!((v.camera.distance - start.distance * 2.0).abs() < 1e-9);
        // A window around the view center halves the distance, keeping the target.
        let view = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        v.remember();
        v.zoom_to_window(egui::Rect::from_center_size(view.center(), egui::vec2(400.0, 300.0)), view);
        assert!((v.camera.distance - start.distance).abs() < 1e-9);
        assert!(v.camera.target.distance(start.target) < 1e-9);
        v.apply(ZoomCommand::Previous);
        v.apply(ZoomCommand::Previous);
        assert_eq!(v.camera, start);
        assert!(!v.nav().back && v.nav().forward);
        v.apply(ZoomCommand::Next);
        assert!((v.camera.distance - start.distance * 2.0).abs() < 1e-9);
        // No paper scale in 3D.
        v.apply(ZoomCommand::SheetSize);
        assert!((v.camera.distance - start.distance * 2.0).abs() < 1e-9);
        assert!(!v.nav().sheet_size);
    }

    /// The arrow keys walk level the way the camera faces and step sideways;
    /// an orthographic camera zooms instead of going forward.
    #[test]
    fn arrow_keys_walk_the_camera() {
        let mut v =
            View3DState::new(CameraState { yaw_deg: 0.0, pitch_deg: 30.0, distance: 10.0, ..Default::default() });
        let start = v.camera;
        v.walk(0.0, 1.0, false, 0.1);
        let moved = v.camera.target - start.target;
        assert!(moved.x.abs() < 1e-9 && moved.z.abs() < 1e-9, "level, along +Y at yaw 0");
        assert!((moved.y - 10.0 * WALK_RATE * 0.1).abs() < 1e-9);
        assert_eq!((v.camera.distance, v.camera.yaw_deg, v.camera.pitch_deg), (10.0, 0.0, 30.0));
        v.walk(0.0, -1.0, false, 0.1);
        assert!(v.camera.target.distance(start.target) < 1e-9, "back again");
        v.walk(1.0, 0.0, true, 0.1);
        let moved = v.camera.target - start.target;
        assert!((moved.x - 10.0 * WALK_RATE * WALK_FAST * 0.1).abs() < 1e-9 && moved.y.abs() < 1e-9, "right is +X");
        // Looking straight down it still walks up the screen.
        let mut top = View3DState::new(CameraState { yaw_deg: 90.0, pitch_deg: 89.0, ..Default::default() });
        let from = top.camera.target;
        top.walk(0.0, 1.0, false, 0.1);
        assert!((top.camera.target - from).x > 0.1);
        // Orthographic: forward zooms in, sideways still moves.
        let mut ortho =
            View3DState::new(CameraState { projection: cc_core::CameraProjection::Orthographic, ..Default::default() });
        let from = ortho.camera;
        ortho.walk(0.0, 1.0, false, 0.1);
        assert!(ortho.camera.distance < from.distance && ortho.camera.target == from.target);
        ortho.walk(-1.0, 0.0, false, 0.1);
        assert!(ortho.camera.target != from.target);
        assert!(v.camera_dirty && top.camera_dirty && ortho.camera_dirty);
    }
}
