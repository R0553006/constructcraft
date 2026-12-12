//! 2D view canvas: plans, ceilings, elevations, sections, legends and drafting views.

use crate::icons::{self, Icon};
use crate::paint::Xf;
use crate::state::AppState;
use crate::theme::{self, PALETTE};
use cc_core::ViewId;
use egui::{Rect, Response, Sense, Ui};
use glam::DVec2;

/// Screen points per paper millimeter at "sheet size" (96 points per inch).
const POINTS_PER_MM: f64 = 96.0 / 25.4;
/// Pan/zoom states kept for "previous" and "next".
const HISTORY: usize = 50;

/// Zoom commands of the view toolbar menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZoomCommand {
    /// Drag a window to zoom into.
    Region,
    /// Zoom out by half around the view center.
    OutTwo,
    #[default]
    Fit,
    /// Zoom every open view to fit.
    FitAll,
    /// One paper millimeter shows as one screen millimeter.
    SheetSize,
    Previous,
    Next,
}

impl ZoomCommand {
    pub const ALL: [ZoomCommand; 7] = [
        ZoomCommand::Region,
        ZoomCommand::OutTwo,
        ZoomCommand::Fit,
        ZoomCommand::FitAll,
        ZoomCommand::SheetSize,
        ZoomCommand::Previous,
        ZoomCommand::Next,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ZoomCommand::Region => "zoom-region",
            ZoomCommand::OutTwo => "zoom-out-2x",
            ZoomCommand::Fit => "action-zoom-fit",
            ZoomCommand::FitAll => "zoom-fit-all",
            ZoomCommand::SheetSize => "zoom-sheet-size",
            ZoomCommand::Previous => "zoom-previous",
            ZoomCommand::Next => "zoom-next",
        }
    }

    /// Whether choosing it from the menu makes it the button's command
    /// (previous/next step through the history instead).
    fn becomes_default(self) -> bool {
        !matches!(self, ZoomCommand::Previous | ZoomCommand::Next)
    }
}

/// What the zoom menu can offer in a view.
#[derive(Debug, Clone, Copy, Default)]
pub struct ZoomNav {
    pub back: bool,
    pub forward: bool,
    /// The view has a paper scale ("zoom sheet size").
    pub sheet_size: bool,
}

/// Screen points per drawing unit of a view before anything is fitted.
const EMPTY_PPM: f64 = 40.0;

/// Pan/zoom state of a 2D view.
#[derive(Debug, Clone)]
pub struct View2DState {
    /// Drawing coordinates shown at the canvas center.
    pub center: DVec2,
    /// Screen points per drawing unit.
    pub ppm: f64,
    /// Whether the view has been zoomed to fit at least once (or after "zoom extents").
    pub fitted: bool,
    /// The pan/zoom of the last fit and the canvas size it fitted: while the
    /// view is left as fitted, a resized canvas fits it again.
    auto_fit: Option<(DVec2, f64, egui::Vec2)>,
    /// Earlier and undone (center, ppm) states for "previous" / "next".
    back: Vec<(DVec2, f64)>,
    forward: Vec<(DVec2, f64)>,
    /// Time of the last wheel zoom: a pause starts a new history step.
    last_wheel: f64,
    /// "Zoom in region" waits for a window; the drag's start once it began.
    pub zoom_region: bool,
    region_start: Option<egui::Pos2>,
    /// How the view is turned on screen (see [`cc_views::view_turn`]).
    pub turn: DVec2,
}

impl Default for View2DState {
    fn default() -> Self {
        Self {
            center: DVec2::ZERO,
            ppm: EMPTY_PPM,
            fitted: false,
            auto_fit: None,
            back: Vec::new(),
            forward: Vec::new(),
            last_wheel: f64::NEG_INFINITY,
            zoom_region: false,
            region_start: None,
            turn: DVec2::X,
        }
    }
}

impl View2DState {
    pub fn xf(&self, rect: Rect) -> Xf {
        Xf { screen: rect.center(), origin: self.center, scale: self.ppm, turn: self.turn }
    }

    /// A drawing point as the turned view shows it (upright on screen).
    pub fn framed(&self, p: DVec2) -> DVec2 {
        self.turn.rotate(p)
    }

    /// Remember the current pan/zoom before changing it.
    fn remember(&mut self) {
        if self.back.last() != Some(&(self.center, self.ppm)) {
            self.back.push((self.center, self.ppm));
            if self.back.len() > HISTORY {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    pub fn nav(&self) -> ZoomNav {
        ZoomNav { back: !self.back.is_empty(), forward: !self.forward.is_empty(), sheet_size: true }
    }

    /// Step back (or forward) through the pan/zoom history.
    fn step(&mut self, back: bool) {
        let (from, to) = if back { (&mut self.back, &mut self.forward) } else { (&mut self.forward, &mut self.back) };
        if let Some((center, ppm)) = from.pop() {
            to.push((self.center, self.ppm));
            self.center = center;
            self.ppm = ppm;
        }
    }

    /// Run a zoom command; `mm_scale` is the drawing's paper millimeters
    /// per drawing unit (sheets: 1; plans at 1:100: 10).
    pub fn apply(&mut self, cmd: ZoomCommand, mm_scale: f64) {
        match cmd {
            ZoomCommand::Region => {
                self.zoom_region = true;
                self.region_start = None;
            }
            ZoomCommand::OutTwo => {
                self.remember();
                self.ppm = (self.ppm / 2.0).clamp(1e-3, 1e6);
            }
            ZoomCommand::Fit | ZoomCommand::FitAll => self.request_fit(),
            ZoomCommand::SheetSize => {
                self.remember();
                self.ppm = (POINTS_PER_MM * mm_scale).clamp(1e-3, 1e6);
            }
            ZoomCommand::Previous => self.step(true),
            ZoomCommand::Next => self.step(false),
        }
    }

    /// Zoom to fit on the next frame (fitting needs the drawing's bounds),
    /// remembering the current pan/zoom.
    pub fn request_fit(&mut self) {
        if self.fitted {
            self.remember();
        }
        self.fitted = false;
    }

    /// Where a view with nothing to fit starts. A view of the model shows
    /// the first meters of a building; a drafting view, drawn at its own
    /// scale, shows as much paper as a 1:100 plan does at that zoom, so what
    /// is annotated in it can be read (issue #318: at the zoom of a building
    /// the text of a 1:10 detail is a pixel tall).
    pub fn start_empty(&mut self, scale: u32, drafting: bool) {
        let paper = if drafting { f64::from(scale.max(1)) / 100.0 } else { 1.0 };
        self.center = DVec2::new(5.0, 4.0) * paper;
        if drafting {
            self.ppm = (EMPTY_PPM / paper).clamp(1e-3, 1e6);
        }
        self.fitted = true;
    }

    /// Zoom to the rectangle from `lo` to `hi` as the view shows it (in a
    /// turned view, turned with it: see [`Self::framed`]).
    pub fn fit(&mut self, (lo, hi): (DVec2, DVec2), rect: Rect) {
        let size = (hi - lo).max(DVec2::splat(1e-3));
        let margin = 0.85;
        self.ppm = (rect.width() as f64 / size.x).min(rect.height() as f64 / size.y) * margin;
        self.ppm = self.ppm.clamp(1e-3, 1e6);
        self.center = DVec2::new(self.turn.x, -self.turn.y).rotate((lo + hi) * 0.5);
        self.fitted = true;
        self.auto_fit = Some((self.center, self.ppm, rect.size()));
    }

    /// Whether to zoom to fit now: the view was never fitted, or it was left
    /// as fitted and its canvas changed size.
    pub fn needs_fit(&self, rect: Rect) -> bool {
        !self.fitted
            || self.auto_fit.is_some_and(|(c, ppm, size)| c == self.center && ppm == self.ppm && size != rect.size())
    }

    /// Wheel or pinch zoom around the cursor, two-finger (trackpad) and
    /// middle-button pan (see [`crate::gestures`]).
    pub fn navigate(&mut self, ui: &Ui, resp: &Response, rect: Rect) {
        if resp.hovered() {
            let gesture = crate::gestures::read(ui);
            if gesture.pan != egui::Vec2::ZERO {
                let now = ui.input(|i| i.time);
                if now - self.last_wheel > 0.6 {
                    self.remember();
                }
                self.last_wheel = now;
                let d = gesture.pan;
                self.center += self.xf(rect).unturn(DVec2::new(-d.x as f64, d.y as f64)) / self.ppm;
            }
            let factor = gesture.zoom(0.0025);
            if (factor - 1.0).abs() > 1e-6
                && let Some(cursor) = resp.hover_pos()
            {
                let now = ui.input(|i| i.time);
                if now - self.last_wheel > 0.6 {
                    self.remember();
                }
                self.last_wheel = now;
                let before = self.xf(rect).to_world(cursor);
                self.ppm = (self.ppm * factor).clamp(1e-3, 1e6);
                let after = self.xf(rect).to_world(cursor);
                self.center += before - after;
            }
        }
        if resp.drag_started_by(egui::PointerButton::Middle) {
            self.remember();
        }
        if resp.dragged_by(egui::PointerButton::Middle) {
            let d = resp.drag_delta();
            self.center += self.xf(rect).unturn(DVec2::new(-d.x as f64, d.y as f64)) / self.ppm;
        }
    }

    /// "Zoom in region": drag a window and zoom to it; a click or Esc cancels.
    /// Returns true while it takes the pointer (tools wait meanwhile).
    pub fn region(&mut self, ui: &Ui, resp: &Response, painter: &egui::Painter, rect: Rect) -> bool {
        if !self.zoom_region {
            return false;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) || resp.clicked() {
            self.zoom_region = false;
            self.region_start = None;
            return true;
        }
        if resp.drag_started_by(egui::PointerButton::Primary) {
            self.region_start = ui.input(|i| i.pointer.press_origin());
        }
        let (Some(a), Some(b)) = (self.region_start, resp.interact_pointer_pos().or(resp.hover_pos())) else {
            return true;
        };
        let window = Rect::from_two_pos(a, b);
        painter.rect_filled(window, 0.0, PALETTE.accent.gamma_multiply(0.08));
        painter.rect_stroke(window, 0.0, egui::Stroke::new(1.0, PALETTE.accent), egui::StrokeKind::Middle);
        if resp.drag_stopped() {
            self.zoom_region = false;
            self.region_start = None;
            if window.width() > 4.0 && window.height() > 4.0 {
                let xf = self.xf(rect);
                let (p, q) = (self.framed(xf.to_world(window.min)), self.framed(xf.to_world(window.max)));
                self.remember();
                self.fit((p.min(q), p.max(q)), rect);
                // The window fills the view (no fit margin).
                self.ppm /= 0.85;
            }
        }
        true
    }
}

/// Run a toolbar zoom command on `view` (or, for "fit all", on every view).
pub fn zoom(state: &mut AppState, view: ViewId, cmd: ZoomCommand, mm_scale: f64) {
    if cmd.becomes_default() {
        state.zoom_default = cmd;
    }
    if cmd == ZoomCommand::FitAll {
        for v in state.view2d.values_mut() {
            v.request_fit();
        }
        for v in state.view3d.values_mut() {
            v.request_fit();
        }
        return;
    }
    if let Some(st) = state.view2d.get_mut(&view) {
        st.apply(cmd, mm_scale);
    } else if let Some(v3) = state.view3d.get_mut(&view) {
        v3.apply(cmd);
    }
    if cmd == ZoomCommand::Region {
        state.message = crate::t!("hint-zoom-region");
    }
}

/// What a view fits to as it shows on screen: the drawing's bounds, or in
/// a turned view the crop upright (with its annotation crop), as the turned
/// view has them.
fn turned_bounds(view: &cc_core::View, bounds: Option<(DVec2, DVec2)>) -> Option<(DVec2, DVec2)> {
    let rect = view.crop.filter(|_| cc_views::view_turn(view) != DVec2::X);
    let Some(rect) = rect else { return bounds };
    let s = &view.crop_settings;
    let b = s.annotation_rect(rect, view.scale).unwrap_or_else(|| s.frame_bounds(rect));
    Some((b.min, b.max))
}

/// Show a graphical 2D view and run the active tool on it.
pub fn show(ui: &mut Ui, state: &mut AppState, view_id: ViewId) {
    let Some(view) = state.project().view(view_id).cloned() else { return };
    let drawing = state.drawing(view_id).unwrap_or_default();
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
    let rect = resp.rect;
    painter.rect_filled(rect, 0.0, PALETTE.paper);

    let st = state.view2d.entry(view_id).or_default();
    // A turned view turns on screen (about the canvas center, which stays).
    st.turn = cc_views::view_turn(&view);
    if st.needs_fit(rect) {
        match turned_bounds(&view, drawing.fit_bounds()) {
            Some(b) if b.1.distance(b.0) > 0.5 => st.fit(b, rect),
            _ => st.start_empty(view.scale, view.is_drafting()),
        }
    }
    st.navigate(ui, &resp, rect);
    let zooming = st.region(ui, &resp, &painter, rect);
    let xf = st.xf(rect);
    let px_per_mm = st.ppm * view.scale as f64 / 1000.0;

    // The drawing's meshes are kept between frames on whole pixels: what is
    // drawn over it uses the transform it was painted with.
    let xf = state.paint_cache.paint(&painter, view_id, &drawing, &drawing, xf, &state.selection, px_per_mm);

    if let Some(p) = resp.hover_pos() {
        state.cursor = Some(xf.to_world(p));
    }
    let editing = !zooming
        && (crate::text_tool::canvas(&resp, state, view_id, &xf, &drawing)
            || crate::dim_edit::canvas(ui, &resp, &painter, state, view_id, &xf, px_per_mm, &drawing));
    if !zooming && !editing {
        crate::tools::handle(ui, &resp, &painter, state, &view, &xf, &drawing);
        crate::nudge::canvas(ui, state, &view, &xf, &drawing);
    }
    crate::context_menu::tool(&resp, state, view_id);
    crate::dim_edit::show(ui, state, view_id);
    crate::text_tool::show(ui, state, view_id);
    temporary_frame(ui, state, rect, view_id);
    let nav = state.view2d.get(&view_id).map(View2DState::nav).unwrap_or_default();
    if let Some(cmd) = view_toolbar(ui, state, rect, view_id, nav) {
        zoom(state, view_id, cmd, 1000.0 / view.scale.max(1) as f64);
    }
}

/// While something is temporarily hidden or isolated in the view: a colored
/// border and a chip naming the state, with Reset and Make Permanent. While
/// Reveal Hidden is on: its own border and chip, with Unhide (of what is
/// selected) and Close.
pub fn temporary_frame(ui: &mut Ui, state: &mut AppState, rect: Rect, view_id: ViewId) {
    let Some((hiding, revealing)) = state.session.temporary(view_id).map(|t| (t.hides_any(), t.reveal_hidden)) else {
        return;
    };
    let font = egui::FontId::new(12.0, theme::semibold());
    let frame = |ui: &mut Ui, color: egui::Color32, inset: f32, top: f32, label: String| {
        let painter = ui.painter_at(rect);
        painter.rect_stroke(rect.shrink(inset), 0.0, egui::Stroke::new(3.0, color), egui::StrokeKind::Inside);
        let chip = Rect::from_min_size(rect.left_top() + egui::vec2(10.0, top), egui::vec2(380.0, 28.0));
        painter.rect_filled(chip, 6.0, color);
        let at = egui::pos2(chip.left() + 10.0, chip.center().y);
        painter.text(at, egui::Align2::LEFT_CENTER, label, font.clone(), egui::Color32::WHITE);
        chip
    };
    let button = |chip: Rect, x: f32, w: f32| Rect::from_min_size(egui::pos2(x, chip.top() + 3.0), egui::vec2(w, 22.0));
    let mut top = 10.0;
    if revealing {
        let [r, g, b] = cc_core::REVEALED;
        let chip = frame(ui, egui::Color32::from_rgb(r, g, b), 1.5, top, crate::t!("reveal-active"));
        top += 34.0;
        let close = ui.put(button(chip, chip.right() - 76.0, 70.0), egui::Button::new(crate::t!("reveal-close")));
        let active = state.active_view == Some(view_id);
        let unhide = ui.add_enabled_ui(active && crate::actions::hidden_selected(state), |ui| {
            ui.put(button(chip, chip.right() - 186.0, 106.0), egui::Button::new(crate::t!("action-unhide-in-view")))
        });
        if unhide.inner.clicked() {
            crate::actions::unhide_in_view(state);
        }
        if close.clicked() {
            state.active_view = Some(view_id);
            crate::actions::reveal_hidden(state, Some(false));
        }
    }
    if !hiding {
        return;
    }
    let color = theme::palette(ui.ctx()).temporary;
    let chip = frame(ui, color, if revealing { 4.5 } else { 1.5 }, top, crate::t!("temporary-active"));
    let permanent =
        ui.put(button(chip, chip.right() - 112.0, 106.0), egui::Button::new(crate::t!("temporary-permanent")));
    let reset = ui.put(button(chip, chip.right() - 186.0, 70.0), egui::Button::new(crate::t!("temporary-reset")));
    if reset.clicked() {
        state.active_view = Some(view_id);
        crate::actions::temporary(state, "reset");
    }
    if permanent.clicked() {
        state.active_view = Some(view_id);
        crate::actions::temporary_permanent(state);
    }
}

/// What the view bar of a view offers besides zooming: its scale, detail level and visual style,
/// each when the view has it (see [`ViewBar::of`]).
#[derive(Clone, Copy, Default)]
pub struct ViewBar {
    pub scale: Option<u32>,
    pub detail: Option<cc_core::DetailLevel>,
    pub style: Option<cc_core::VisualStyle>,
    /// Clip to Crop and Show Crop Outline, for views that can be cropped.
    pub crop: Option<(bool, bool)>,
}

impl ViewBar {
    /// The view bar of view `id`: views of the model have all three, drafting views a scale and
    /// a detail level, 3D views no scale, sheets none.
    pub fn of(state: &AppState, id: ViewId) -> ViewBar {
        let Some(view) = state.project().view(id) else { return ViewBar::default() };
        let model = cc_core::ViewTemplate::applies_to(&view.kind);
        let three_d = matches!(view.kind, cc_core::ViewKind::ThreeD { .. });
        let graphical = !matches!(view.kind, cc_core::ViewKind::Schedule { .. } | cc_core::ViewKind::Sheet { .. });
        ViewBar {
            scale: (graphical && !three_d).then_some(view.scale),
            detail: (model || view.is_drafting()).then_some(view.detail),
            style: model.then(|| view.style()),
            crop: crate::crop_ui::bar_state(view),
        }
    }
}

/// Floating chip in the view corner: the scale, detail level and visual style
/// of the view (those [`ViewBar::of`] gives; each opens a menu that sets it,
/// unless the view's template controls it) and the zoom button: a click runs
/// the default zoom command, the arrow opens the menu of all of them. Returns
/// the zoom command to run.
pub fn view_toolbar(
    ui: &mut Ui,
    state: &mut AppState,
    rect: Rect,
    view_id: ViewId,
    nav: ZoomNav,
) -> Option<ZoomCommand> {
    const ICON_W: f32 = 26.0;
    let bar_of = ViewBar::of(state, view_id);
    let default = state.zoom_default;
    let system = state.project().measurement_system();
    let painter = ui.painter_at(rect);
    let font = egui::FontId::new(12.0, theme::semibold());
    let text = bar_of.scale.map(cc_views::format::scale);
    // Wide enough for a long imperial label (`3/16" = 1'-0"`).
    let text_width = text
        .as_ref()
        .map(|t| painter.layout_no_wrap(t.clone(), font.clone(), PALETTE.text_muted).size().x)
        .unwrap_or(0.0);
    let scale_w = if text.is_some() { (text_width + 20.0).max(54.0) } else { 0.0 };
    let crop_icons = if bar_of.crop.is_some() { 2.0 } else { 0.0 };
    let icon_count =
        [bar_of.detail.is_some(), bar_of.style.is_some()].into_iter().filter(|b| *b).count() as f32 + crop_icons;
    let size = egui::vec2(scale_w + icon_count * ICON_W + 52.0, 28.0);
    let bar = Rect::from_min_size(rect.right_bottom() - size - egui::vec2(12.0, 12.0), size);
    painter.rect_filled(bar.translate(egui::vec2(0.0, 1.0)), 7.0, egui::Color32::from_black_alpha(18));
    painter.rect_filled(bar, 7.0, PALETTE.panel);
    painter.rect_stroke(bar, 7.0, egui::Stroke::new(1.0, PALETTE.border), egui::StrokeKind::Inside);
    let hover = |area: Rect, resp: &egui::Response| {
        if resp.hovered() {
            painter.rect_filled(area, theme::RADIUS as f32, PALETTE.hover);
        }
    };
    let locked_tip = |state: &AppState| {
        let template = state.project().view(view_id).and_then(|v| v.template).and_then(|t| state.project().template(t));
        crate::t!("msg-controlled-by-template", "template" => template.map(|t| t.name.clone()).unwrap_or_default())
    };
    let mut x = bar.left() + 4.0;

    // The scale: the usual ones, then a field for any other.
    if let (Some(scale), Some(text)) = (bar_of.scale, text) {
        let area = Rect::from_min_size(egui::pos2(x, bar.top() + 3.0), egui::vec2(scale_w - 4.0, 22.0));
        x += scale_w;
        let locked = crate::graphics_dialog::controlled(state, view_id, "scale");
        let r = ui.interact(area, egui::Id::new(("view-bar-scale", view_id.0)), Sense::click());
        hover(area, &r);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !locked, crate::t!("prop-scale")));
        let r = if locked { r.on_hover_text(locked_tip(state)) } else { r.on_hover_text(crate::t!("prop-scale")) };
        let color = if locked { PALETTE.text_faint } else { PALETTE.text_muted };
        painter.text(egui::pos2(area.left() + 8.0, area.center().y), egui::Align2::LEFT_CENTER, text, font, color);
        if !locked {
            let mut picked = None;
            // Clicks in the field keep the menu open; a scale picked closes it.
            let menu = egui::Popup::menu(&r).align(egui::RectAlign::TOP_START);
            menu.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                let mut options = cc_core::scale::choices(system).to_vec();
                if !options.contains(&scale) {
                    let at = options.partition_point(|s| *s < scale);
                    options.insert(at, scale);
                }
                for s in options {
                    if ui.add(egui::Button::new(cc_core::scale::label(system, s)).selected(s == scale)).clicked() {
                        picked = Some(s);
                    }
                }
                ui.separator();
                // Last, beside the bar the menu opens above.
                let custom_id = egui::Id::new(("view-bar-scale-custom", view_id.0));
                let mut custom: String = ui.data(|d| d.get_temp(custom_id)).unwrap_or_default();
                let field =
                    egui::TextEdit::singleline(&mut custom).hint_text(crate::t!("scale-custom")).desired_width(120.0);
                let f = ui.add(field).on_hover_text(crate::t!("scale-custom-hint"));
                if f.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    picked = cc_core::scale::parse(&custom);
                    if picked.is_some() {
                        custom.clear();
                    }
                }
                ui.data_mut(|d| d.insert_temp(custom_id, custom));
            });
            if let Some(s) = picked.filter(|s| *s != scale) {
                crate::engine_edit::view(state, view_id, None, |v| v.scale = s);
                egui::Popup::close_all(ui.ctx());
            }
        }
    }

    // The detail level and the visual style: an icon each, with a menu of the choices.
    let mut icon_button = |ui: &mut Ui, state: &AppState, what: &str, icon: Icon, name: String| {
        let area = Rect::from_center_size(egui::pos2(x + ICON_W / 2.0, bar.center().y), egui::vec2(24.0, 22.0));
        x += ICON_W;
        let locked = crate::graphics_dialog::controlled(state, view_id, what);
        let r = ui.interact(area, egui::Id::new(("view-bar", what, view_id.0)), Sense::click());
        hover(area, &r);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !locked, &name));
        let r = if locked { r.on_hover_text(locked_tip(state)) } else { r.on_hover_text(&name) };
        let color = if locked { PALETTE.text_faint } else { PALETTE.text_muted };
        icons::paint(&painter, area.shrink(4.0), icon, color);
        (!locked).then_some(r)
    };
    if let Some(detail) = bar_of.detail
        && let Some(r) = icon_button(ui, state, "detail", Icon::DetailLevel, crate::t!("prop-detail-level"))
    {
        let mut picked = detail;
        egui::Popup::menu(&r).align(egui::RectAlign::TOP_START).show(|ui| {
            for level in cc_core::DetailLevel::ALL {
                if ui.add(egui::Button::new(crate::i18n::tr(level.key())).selected(level == detail)).clicked() {
                    picked = level;
                }
            }
        });
        if picked != detail {
            crate::engine_edit::view(state, view_id, None, |v| v.detail = picked);
        }
    }
    if let Some(style) = bar_of.style
        && let Some(r) = icon_button(ui, state, "visual_style", Icon::VisualStyle, crate::t!("prop-visual-style"))
    {
        let mut picked = style;
        egui::Popup::menu(&r).align(egui::RectAlign::TOP_START).show(|ui| {
            for s in cc_core::VisualStyle::ALL {
                if ui.add(egui::Button::new(crate::i18n::tr(s.key())).selected(s == style)).clicked() {
                    picked = s;
                }
            }
        });
        if picked != style {
            crate::engine_edit::view(state, view_id, None, |v| v.visual_style = Some(picked));
        }
    }

    // Clip to Crop and Show Crop Outline: toggles, lit while on (the same
    // switches as the view's Graphics properties).
    if let Some((crop_on, region_on)) = bar_of.crop {
        for (what, icon, on, name) in [
            ("crop_view", Icon::CropView, crop_on, crate::t!("prop-crop-view")),
            ("crop_region", Icon::CropRegion, region_on, crate::t!("prop-crop-region-visible")),
        ] {
            let area = Rect::from_center_size(egui::pos2(x + ICON_W / 2.0, bar.center().y), egui::vec2(24.0, 22.0));
            x += ICON_W;
            let r = ui.interact(area, egui::Id::new(("view-bar", what, view_id.0)), Sense::click());
            if on {
                painter.rect_filled(area, theme::RADIUS as f32, PALETTE.accent.gamma_multiply(0.18));
            }
            hover(area, &r);
            r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, &name));
            let color = if on { PALETTE.accent } else { PALETTE.text_muted };
            icons::paint(&painter, area.shrink(4.0), icon, color);
            if r.on_hover_text(&name).clicked() {
                crate::crop_ui::set(state, view_id, None, |s| match what {
                    "crop_view" => s.active = !on,
                    _ => s.visible = !on,
                });
            }
        }
    }

    // Zoom.
    let button = Rect::from_center_size(egui::pos2(bar.right() - 30.0, bar.center().y), egui::vec2(24.0, 22.0));
    let arrow = Rect::from_center_size(egui::pos2(bar.right() - 11.0, bar.center().y), egui::vec2(14.0, 22.0));
    let r = ui.interact(button, egui::Id::new(("zoom", view_id.0)), Sense::click());
    let a = ui.interact(arrow, egui::Id::new(("zoom-menu", view_id.0)), Sense::click());
    hover(button, &r);
    hover(arrow, &a);
    icons::paint(&painter, button.shrink(4.0), Icon::ZoomFit, PALETTE.text_muted);
    icons::paint(&painter, arrow.shrink2(egui::vec2(1.0, 5.0)), Icon::ChevronDown, PALETTE.text_muted);
    let mut chosen = None;
    let tip = crate::i18n::tr(default.key());
    let tip = if default == ZoomCommand::Fit { format!("{tip} (ZE)") } else { tip };
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &tip));
    a.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, crate::t!("canvas-zoom-menu")));
    if r.on_hover_text(tip).clicked() {
        chosen = Some(default);
    }
    egui::Popup::menu(&a).align(egui::RectAlign::TOP_END).show(|ui| {
        for cmd in ZoomCommand::ALL {
            let enabled = match cmd {
                ZoomCommand::Previous => nav.back,
                ZoomCommand::Next => nav.forward,
                ZoomCommand::SheetSize => nav.sheet_size,
                _ => true,
            };
            let button = egui::Button::new(crate::i18n::tr(cmd.key())).selected(cmd == default);
            if ui.add_enabled(enabled, button).clicked() {
                chosen = Some(cmd);
            }
        }
    });
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fitted() -> (View2DState, Rect) {
        let rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        let mut st = View2DState::default();
        st.fit((DVec2::ZERO, DVec2::new(20.0, 10.0)), rect);
        st.fitted = true;
        (st, rect)
    }

    #[test]
    fn previous_and_next_walk_the_zoom_history() {
        let (mut st, rect) = fitted();
        let start = (st.center, st.ppm);
        assert!(!st.nav().back);
        st.apply(ZoomCommand::OutTwo, 10.0);
        assert!((st.ppm - start.1 / 2.0).abs() < 1e-9);
        st.apply(ZoomCommand::Fit, 10.0);
        st.fit((DVec2::ZERO, DVec2::new(20.0, 10.0)), rect);
        st.apply(ZoomCommand::Previous, 10.0);
        assert!((st.ppm - start.1 / 2.0).abs() < 1e-9);
        st.apply(ZoomCommand::Previous, 10.0);
        assert_eq!((st.center, st.ppm), start);
        assert!(!st.nav().back && st.nav().forward);
        st.apply(ZoomCommand::Next, 10.0);
        assert!((st.ppm - start.1 / 2.0).abs() < 1e-9);
        // A new zoom drops the steps ahead.
        st.apply(ZoomCommand::SheetSize, 10.0);
        assert!(!st.nav().forward);
    }

    #[test]
    fn a_view_left_as_fitted_fits_again_when_resized() {
        let (mut st, rect) = fitted();
        assert!(!st.needs_fit(rect));
        let wider = Rect::from_min_size(rect.min, egui::vec2(1200.0, 600.0));
        assert!(st.needs_fit(wider));
        st.fit((DVec2::ZERO, DVec2::new(20.0, 10.0)), wider);
        assert!(!st.needs_fit(wider));
        // Once zoomed by hand, resizing keeps the zoom.
        st.apply(ZoomCommand::OutTwo, 10.0);
        assert!(!st.needs_fit(rect));
    }

    /// Issue #318: an empty drafting view opens at a zoom where the text of
    /// its dimensions is drawn, as it is in an empty plan.
    #[test]
    fn an_empty_drafting_view_starts_where_its_text_is_readable() {
        let clip = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
        let shown = |scale: u32, drafting: bool| {
            let mut st = View2DState::default();
            st.start_empty(scale, drafting);
            assert!(st.fitted);
            // A 2.5 mm dimension text at the middle of the view.
            let px = (2.5 * st.ppm * f64::from(scale) / 1000.0) as f32;
            (!crate::paint::text_culled("2.00", px, clip.center(), clip), st)
        };
        assert!(shown(100, false).0, "a plan at 1:100");
        for scale in [1, 5, 10, 20, 50] {
            let (readable, st) = shown(scale, true);
            assert!(readable, "a drafting view at 1:{scale}");
            // The same paper as the plan: 4 px per paper millimeter.
            assert!((st.ppm * f64::from(scale) / 1000.0 - 4.0).abs() < 1e-9);
        }
        // Views of the model start as before.
        let (_, plan) = shown(50, false);
        assert_eq!((plan.center, plan.ppm), (DVec2::new(5.0, 4.0), 40.0));
    }

    #[test]
    fn sheet_size_shows_paper_millimeters_at_screen_size() {
        let (mut st, _) = fitted();
        // A plan at 1:50 has 20 paper mm per meter.
        st.apply(ZoomCommand::SheetSize, 20.0);
        assert!((st.ppm - 20.0 * 96.0 / 25.4).abs() < 1e-9);
    }
}
