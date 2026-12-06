//! The crop region in the app, after Revit's: the Graphics rows of a view's
//! properties switch Crop View (the crop clips the model), Crop Region
//! Visible (its boundary shows in the view) and Annotation Crop (with its
//! offsets on paper), and whether the boundary is printed; the view bar has
//! the first two as toggles. The boundary is drawn over the view here, so
//! it never reaches sheets or exports unless it is printed (then the view's
//! drawing carries it, see `cc_views::callout::boundary`). With the Select
//! tool, a click on the boundary picks it and its four edge grips move one
//! side each, square to itself (`view_set`). None of it moves the view's
//! marks in other views: a section's line, an elevation's marker or a
//! callout follow the view's own definition.

use crate::paint::{HIGHLIGHT, PREVIEW, Xf};
use crate::state::AppState;
use crate::t;
use crate::table::row;
use crate::tools::Drag;
use cc_core::{CropBox, CropEdge, CropSettings, View, ViewId};
use egui::{Color32, Painter, Pos2, Response, Shape, Stroke, Ui};
use glam::DVec2;

/// Screen distance at which an edge grip is grabbed, points.
const GRIP_PX: f32 = 8.0;
/// Screen distance at which the boundary is picked, points.
const PICK_PX: f64 = 5.0;
/// The boundary's ink on screen.
const INK: Color32 = Color32::from_gray(70);

/// One side's offset of the annotation crop in a copy of the settings.
type OffsetOf = fn(&mut CropSettings) -> &mut f64;

/// The crop region a view shows and edits: its own crop (an interior
/// elevation fitted to its space has none to edit).
fn crop_of(view: &View) -> Option<CropBox> {
    view.kind.croppable().then_some(view.crop).flatten().filter(CropBox::is_valid)
}

/// Whether Crop View is on: the view has a crop and it clips.
pub fn crop_view_on(view: &View) -> bool {
    crop_of(view).is_some() && view.crop_settings.active
}

/// Whether Crop Region Visible is on: the view has a crop and shows it.
pub fn region_visible(view: &View) -> bool {
    crop_of(view).is_some() && view.crop_settings.visible
}

/// A crop around everything the view draws now, a little larger, for a view
/// that gets its first crop (as Revit's crop region starts at the extents).
fn extents_crop(state: &mut AppState, id: ViewId) -> Option<CropBox> {
    let (lo, hi) = state.drawing(id)?.bounds()?;
    let pad = ((hi - lo).max_element() * 0.02).max(0.5);
    Some(CropBox::new(lo - DVec2::splat(pad), hi + DVec2::splat(pad))).filter(CropBox::is_valid)
}

/// Set the view's crop settings as `f` changes them; a view without a crop
/// gets one around its extents first, clipping only when `f` switches Crop
/// View on (so showing the region alone crops nothing).
pub fn set(state: &mut AppState, id: ViewId, key: Option<u64>, f: impl FnOnce(&mut CropSettings)) -> bool {
    let Some(view) = state.project().view(id).cloned() else { return false };
    if !view.kind.croppable() {
        return false;
    }
    let mut settings = view.crop_settings;
    let fresh = crop_of(&view).is_none();
    if fresh {
        // A crop that does not clip yet: what `f` asks decides.
        settings.active = false;
    }
    f(&mut settings);
    let crop = if fresh { extents_crop(state, id) } else { view.crop };
    if crop.is_none() {
        return false;
    }
    crate::engine_edit::view(state, id, key, |v| {
        if fresh {
            v.crop = crop;
        }
        v.crop_settings = settings;
    })
}

/// The Graphics rows of a croppable view's properties.
pub fn rows(ui: &mut Ui, state: &mut AppState, id: ViewId) {
    let Some(view) = state.project().view(id).cloned() else { return };
    if !view.kind.croppable() {
        return;
    }
    let s = view.crop_settings;
    let mut active = crop_view_on(&view);
    if row(ui, &t!("prop-crop-view"), |ui| crate::table::checkbox(ui, &mut active)).changed() {
        set(state, id, None, |x| x.active = active);
    }
    let mut visible = region_visible(&view);
    if row(ui, &t!("prop-crop-region-visible"), |ui| crate::table::checkbox(ui, &mut visible)).changed() {
        set(state, id, None, |x| x.visible = visible);
    }
    let has_crop = crop_of(&view).is_some();
    let mut annotation = has_crop && s.annotation;
    let r = row(ui, &t!("prop-annotation-crop"), |ui| {
        ui.add_enabled(has_crop, crate::table::boxed(egui::Checkbox::without_text(&mut annotation)))
    });
    if r.changed() {
        set(state, id, None, |x| x.annotation = annotation);
    }
    if has_crop && s.annotation {
        let sides: [(String, OffsetOf); 4] = [
            (t!("prop-annotation-offset-left"), |x| &mut x.offsets.left),
            (t!("prop-annotation-offset-bottom"), |x| &mut x.offsets.bottom),
            (t!("prop-annotation-offset-right"), |x| &mut x.offsets.right),
            (t!("prop-annotation-offset-top"), |x| &mut x.offsets.top),
        ];
        for (i, (label, side)) in sides.into_iter().enumerate() {
            let mut copy = s;
            let mut v = *side(&mut copy);
            let r = row(ui, &label, |ui| {
                ui.add(
                    egui::DragValue::new(&mut v)
                        .speed(0.5)
                        .range(0.0..=cc_core::callout::MAX_ANNOTATION_OFFSET)
                        .suffix(" mm")
                        .max_decimals(1),
                )
            });
            if r.changed() {
                set(state, id, Some(crate::properties::key((id, "annotation-offset", i))), |x| *side(x) = v);
            }
            if r.drag_stopped() || r.lost_focus() {
                state.session.doc.break_merge();
            }
        }
    }
    if has_crop && s.visible {
        let mut printed = s.printed;
        let r = row(ui, &t!("prop-crop-printed"), |ui| crate::table::checkbox(ui, &mut printed))
            .on_hover_text(t!("tip-crop-printed"));
        if r.changed() {
            set(state, id, None, |x| x.printed = printed);
        }
    }
}

/// Outline of `rect` on screen, solid or dashed.
fn outline(painter: &Painter, xf: &Xf, rect: CropBox, stroke: Stroke, dashed: bool) {
    let c = rect.corners();
    let mut pts: Vec<Pos2> = c.iter().map(|p| xf.to_screen(*p)).collect();
    pts.push(pts[0]);
    if dashed {
        painter.extend(Shape::dashed_line(&pts, stroke, 6.0, 4.0));
    } else {
        painter.add(Shape::line(pts, stroke));
    }
}

/// Whether `p` lies within `tol` of the rectangle's sides.
fn on_boundary(rect: CropBox, p: DVec2, tol: f64) -> bool {
    let c = rect.corners();
    (0..4).any(|i| cc_geom::polygon::closest_on_segment(c[i], c[(i + 1) % 4], p).0.distance(p) <= tol)
}

/// An edge grip: a small square on the side's midpoint, with a notch
/// pointing outward (the way it moves).
fn grip(painter: &Painter, at: Pos2, edge: CropEdge) {
    let r = egui::Rect::from_center_size(at, egui::vec2(9.0, 9.0));
    painter.rect_filled(r, 1.5, Color32::WHITE);
    painter.rect_stroke(r, 1.5, Stroke::new(1.5, HIGHLIGHT), egui::StrokeKind::Middle);
    let out = match edge {
        CropEdge::Left => egui::vec2(-1.0, 0.0),
        CropEdge::Right => egui::vec2(1.0, 0.0),
        CropEdge::Bottom => egui::vec2(0.0, 1.0),
        CropEdge::Top => egui::vec2(0.0, -1.0),
    };
    let tip = at + out * 11.0;
    let side = egui::vec2(-out.y, out.x) * 3.5;
    painter.add(Shape::convex_polygon(
        vec![tip, at + out * 6.0 + side, at + out * 6.0 - side],
        HIGHLIGHT,
        Stroke::NONE,
    ));
}

/// The crop region of the active 2D view: drawn when visible (with any
/// tool), and picked and resized with the Select tool (`select`). Returns
/// `true` when it took the pointer this frame.
pub fn handle(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    view: &View,
    xf: &Xf,
    select: bool,
) -> bool {
    let Some(rect) = crop_of(view).filter(|_| view.crop_settings.visible) else {
        if state.crop_selection == Some(view.id) {
            state.crop_selection = None;
        }
        return false;
    };
    let id = view.id;
    let annotation = view.crop_settings.annotation_rect(rect, view.scale);
    let picked = state.crop_selection == Some(id) && state.selection.is_empty();
    let dragging = matches!(state.interaction.drag, Some(Drag::CropEdge { view: v, .. }) if v == id);
    // The region: a thin line, the annotation crop dashed outside it.
    let ink = if picked { Stroke::new(2.0, HIGHLIGHT) } else { Stroke::new(1.0, INK) };
    outline(painter, xf, rect, ink, false);
    if let Some(a) = annotation {
        outline(painter, xf, a, Stroke::new(1.0, if picked { HIGHLIGHT } else { INK }), true);
    }
    if !select {
        return false;
    }
    let raw = resp.hover_pos().map(|p| xf.to_world(p));
    let tol = PICK_PX / xf.scale;
    let idle = state.interaction.drag.is_none();

    // The picked region's edge grips.
    let mut grips: Vec<(Pos2, CropEdge)> = Vec::new();
    if picked && !dragging {
        for edge in CropEdge::ALL {
            let at = xf.to_screen(rect.edge_mid(edge));
            grip(painter, at, edge);
            grips.push((at, edge));
        }
    }
    let grip_at = |p: Pos2| grips.iter().find(|(at, _)| at.distance(p) <= GRIP_PX).map(|(_, e)| *e);
    let hovering_boundary = raw.is_some_and(|p| on_boundary(rect, p, tol));
    if idle {
        if let Some(edge) = resp.hover_pos().and_then(grip_at) {
            let icon = match edge {
                CropEdge::Left | CropEdge::Right => egui::CursorIcon::ResizeHorizontal,
                CropEdge::Bottom | CropEdge::Top => egui::CursorIcon::ResizeVertical,
            };
            ui.ctx().set_cursor_icon(icon);
        } else if hovering_boundary && !picked {
            outline(painter, xf, rect, Stroke::new(2.0, HIGHLIGHT.gamma_multiply(0.7)), false);
        }
    }

    if resp.drag_started_by(egui::PointerButton::Primary) {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
        if let Some(edge) = grip_at(origin) {
            state.interaction.drag = Some(Drag::CropEdge { view: id, edge });
            return true;
        }
        return false;
    }

    if let Some(Drag::CropEdge { view: v, edge }) = state.interaction.drag.clone()
        && v == id
    {
        let mut moved = None;
        if let Some(raw) = raw.or(state.cursor) {
            let step = crate::tools::round_step(xf.scale);
            let next = rect.with_edge(edge, (raw / step).round() * step);
            outline(painter, xf, next, Stroke::new(2.0, PREVIEW), false);
            let size = next.size();
            crate::tools::label(
                painter,
                xf.to_screen(raw),
                format!("{} × {}", cc_views::format::length(size.x), cc_views::format::length(size.y)),
            );
            moved = (next.is_valid() && next != rect).then_some(next);
        }
        if resp.drag_stopped() {
            state.interaction.drag = None;
            if let Some(next) = moved {
                crate::engine_edit::view(state, id, None, |x| x.crop = Some(next));
            }
        }
        return true;
    }

    if resp.clicked() {
        if hovering_boundary {
            state.crop_selection = Some(id);
            state.selection.clear();
            state.section_selection = None;
            return true;
        }
        // A click elsewhere lets go of the region (and picks what is there).
        if picked {
            state.crop_selection = None;
        }
    }
    false
}

/// The view bar's crop toggles of view `id`: (Crop View, Crop Region
/// Visible), for views that can be cropped.
pub fn bar_state(view: &View) -> Option<(bool, bool)> {
    view.kind.croppable().then(|| (crop_view_on(view), region_visible(view)))
}
