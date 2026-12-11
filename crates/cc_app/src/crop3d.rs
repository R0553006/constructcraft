//! The crop region of a 3D view on screen, after Revit's: the crop goes
//! with the camera (see [`cc_core::View::drawn_crop`]), so it is a rectangle
//! about the screen's center, as large as it is on the model at the
//! camera's target. With Crop View on, what lies outside it is hidden; with
//! Crop Region Visible, its boundary shows (the annotation crop dashed
//! outside it), a click on it picks it, and with the Select tool the grips
//! on the sides of both resize the crop or set the annotation crop's offsets.

use crate::crop_ui::{INK, annotation_offset, grip};
use crate::paint::{HIGHLIGHT, PREVIEW};
use cc_core::{CameraState, CropBox, CropEdge, View, ViewKind};
use egui::{Color32, Painter, Pos2, Rect, Response, Shape, Stroke, Ui};
use glam::DVec2;

/// The 3D view's background (the renderer clears to it), for what the crop hides.
const BACKGROUND: Color32 = Color32::from_rgb(214, 224, 237);
/// How near a grip the pointer picks it, points.
const GRIP_PX: f32 = 8.0;
/// How near the boundary a click picks it, points.
const PICK_PX: f32 = 5.0;

/// A grip of the crop: a side of the crop, or of its annotation crop.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Held {
    Crop(CropEdge),
    Annotation(CropEdge),
}

/// What the pointer did with the crop this frame.
#[derive(Default)]
pub struct Input {
    /// The crop has the pointer (a grip is dragged): no orbit, pick or box.
    pub taking: bool,
    /// The click went to the boundary: no element is picked.
    pub took_click: bool,
    /// Pick the crop (`Some(true)`) or let go of it (`Some(false)`).
    pub pick: Option<bool>,
    /// The crop resized, to write to the view.
    pub set: Option<CropBox>,
    /// An annotation crop's side moved: its new offset, paper millimeters.
    pub offset: Option<(CropEdge, f64)>,
    /// What is being dragged, to draw: the crop, or the annotation crop with
    /// one side's offset.
    pub preview: Option<CropBox>,
    pub preview_offset: Option<(CropEdge, f64)>,
}

/// Screen points per meter at the camera's target, in a view `rect`.
fn scale(camera: &CameraState, rect: Rect) -> f64 {
    f64::from(rect.height()) / camera.view_height(crate::view3d::HALF_FOV_DEG * 2.0).max(1e-9)
}

/// A crop (meters about the target) on screen.
fn on_screen(crop: CropBox, camera: &CameraState, rect: Rect) -> Rect {
    let (k, c) = (scale(camera, rect), rect.center());
    let at = |p: DVec2| Pos2::new(c.x + (p.x * k) as f32, c.y - (p.y * k) as f32);
    Rect::from_two_pos(at(crop.min), at(crop.max))
}

/// A screen point as meters about the target.
fn off_screen(p: Pos2, camera: &CameraState, rect: Rect) -> DVec2 {
    let (k, c) = (scale(camera, rect), rect.center());
    DVec2::new(f64::from(p.x - c.x), f64::from(c.y - p.y)) / k
}

/// The 3D view's crop, when it has one.
fn crop_of(view: &View) -> Option<CropBox> {
    matches!(view.kind, ViewKind::ThreeD { .. }).then_some(view.crop).flatten().filter(CropBox::is_valid)
}

/// The annotation crop of 3D `view` with crop `crop`, the offset of `side`
/// replaced, when it has one.
fn annotation_of(view: &View, crop: CropBox, side: Option<(CropEdge, f64)>) -> Option<CropBox> {
    let mut s = view.crop_settings.clone();
    if let Some((edge, mm)) = side {
        *s.offsets.side_mut(edge) = mm;
    }
    s.annotation_rect(crop, view.scale)
}

fn edge_mid(r: Rect, edge: CropEdge) -> Pos2 {
    match edge {
        CropEdge::Left => r.left_center(),
        CropEdge::Right => r.right_center(),
        CropEdge::Bottom => r.center_bottom(),
        CropEdge::Top => r.center_top(),
    }
}

/// Whether `p` lies on the boundary of `r`.
fn on_boundary(r: Rect, p: Pos2) -> bool {
    r.expand(PICK_PX).contains(p) && !r.shrink(PICK_PX).contains(p)
}

fn drag_id(view: &View) -> egui::Id {
    egui::Id::new(("crop3d-drag", view.id.0))
}

/// The grips of the crop on screen `r` and of its annotation crop on screen `a`.
fn grips(r: Rect, a: Option<Rect>) -> Vec<(Pos2, Held)> {
    let mut out: Vec<(Pos2, Held)> = CropEdge::ALL.into_iter().map(|e| (edge_mid(r, e), Held::Crop(e))).collect();
    if let Some(a) = a {
        out.extend(CropEdge::ALL.into_iter().map(|e| (edge_mid(a, e), Held::Annotation(e))));
    }
    out
}

/// The grip under `p`, the nearest.
fn grip_at(grips: &[(Pos2, Held)], p: Pos2) -> Option<Held> {
    grips
        .iter()
        .map(|(at, g)| (at.distance(p), *g))
        .filter(|(d, _)| *d <= GRIP_PX)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, g)| g)
}

/// The pointer on the crop of 3D `view` seen by `camera` in `rect`;
/// `picked` when the crop is picked, `select` with the Select tool.
pub fn input(
    ui: &Ui,
    resp: &Response,
    view: &View,
    camera: &CameraState,
    rect: Rect,
    picked: bool,
    select: bool,
) -> Input {
    let mut out = Input::default();
    let Some(crop) = crop_of(view).filter(|_| view.crop_settings.visible && select) else { return out };
    let r = on_screen(crop, camera, rect);
    let a = annotation_of(view, crop, None).map(|a| on_screen(a, camera, rect));
    let grips = grips(r, a);
    let id = drag_id(view);
    let mut held: Option<Held> = ui.data(|d| d.get_temp(id));
    if picked
        && held.is_none()
        && resp.drag_started_by(egui::PointerButton::Primary)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        held = grip_at(&grips, origin);
        if let Some(h) = held {
            ui.data_mut(|d| d.insert_temp(id, h));
        }
    }
    if let Some(h) = held {
        out.taking = true;
        let at = resp.interact_pointer_pos().or(resp.hover_pos()).map(|p| off_screen(p, camera, rect));
        let done = resp.drag_stopped() || !ui.input(|i| i.pointer.primary_down());
        if done {
            ui.data_mut(|d| d.remove::<Held>(id));
        }
        match h {
            Held::Crop(edge) => {
                let next = at.map(|p| crop.with_edge(edge, p)).filter(|c| c.is_valid());
                out.preview = next;
                if done {
                    out.set = next.filter(|c| *c != crop);
                }
            }
            Held::Annotation(edge) => {
                let s = &view.crop_settings;
                let next = at.map(|p| (edge, annotation_offset(s, crop, edge, p, view.scale)));
                out.preview_offset = next;
                if done {
                    let mut was = s.offsets;
                    out.offset = next.filter(|(e, mm)| *was.side_mut(*e) != *mm);
                }
            }
        }
        return out;
    }
    if resp.clicked()
        && let Some(p) = resp.interact_pointer_pos()
    {
        if on_boundary(r, p) {
            out.pick = Some(true);
            out.took_click = true;
        } else if picked {
            out.pick = Some(false);
        }
    }
    if !picked && resp.hover_pos().is_some_and(|p| on_boundary(r, p)) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if picked && let Some(h) = resp.hover_pos().and_then(|p| grip_at(&grips, p)) {
        let (Held::Crop(edge) | Held::Annotation(edge)) = h;
        ui.ctx().set_cursor_icon(match edge {
            CropEdge::Left | CropEdge::Right => egui::CursorIcon::ResizeHorizontal,
            CropEdge::Bottom | CropEdge::Top => egui::CursorIcon::ResizeVertical,
        });
    }
    out
}

/// A dashed rectangle.
fn dashed(painter: &Painter, r: Rect, stroke: Stroke) {
    let c = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    painter.extend(Shape::dashed_line(&c, stroke, 6.0, 4.0));
}

/// Draw the crop of 3D `view` over its image: what Crop View hides, the
/// boundary and the annotation crop when visible (with their grips when
/// `picked`), and what is being dragged (see [`Input`]).
pub fn paint(painter: &Painter, view: &View, camera: &CameraState, rect: Rect, picked: bool, input: &Input) {
    let Some(crop) = crop_of(view) else { return };
    let s = &view.crop_settings;
    let r = on_screen(crop, camera, rect);
    if s.active {
        // Everything of the view outside the crop, as four bands.
        let clip = r.intersect(rect);
        for band in [
            Rect::from_min_max(rect.min, Pos2::new(rect.max.x, clip.min.y)),
            Rect::from_min_max(Pos2::new(rect.min.x, clip.max.y), rect.max),
            Rect::from_min_max(Pos2::new(rect.min.x, clip.min.y), Pos2::new(clip.min.x, clip.max.y)),
            Rect::from_min_max(Pos2::new(clip.max.x, clip.min.y), Pos2::new(rect.max.x, clip.max.y)),
        ] {
            if band.is_positive() {
                painter.rect_filled(band, 0.0, BACKGROUND);
            }
        }
    }
    if !s.visible {
        return;
    }
    let ink = if picked { Stroke::new(2.0, HIGHLIGHT) } else { Stroke::new(1.0, INK) };
    painter.rect_stroke(r, 0.0, ink, egui::StrokeKind::Middle);
    let a = annotation_of(view, crop, None).map(|a| on_screen(a, camera, rect));
    if let Some(side) = input.preview_offset {
        if let Some(next) = annotation_of(view, crop, Some(side)) {
            dashed(painter, on_screen(next, camera, rect), Stroke::new(1.5, PREVIEW));
        }
        if let Some(p) = painter.ctx().pointer_hover_pos() {
            crate::tools::label(painter, p, format!("{} mm", side.1));
        }
        return;
    }
    if let Some(a) = a {
        dashed(painter, a, Stroke::new(1.0, if picked { HIGHLIGHT } else { INK }));
    }
    if let Some(next) = input.preview {
        painter.rect_stroke(on_screen(next, camera, rect), 0.0, Stroke::new(2.0, PREVIEW), egui::StrokeKind::Middle);
        let size = next.size();
        let label = format!("{} × {}", cc_views::format::length(size.x), cc_views::format::length(size.y));
        crate::tools::label(painter, on_screen(next, camera, rect).right_bottom(), label);
    } else if picked {
        for (at, h) in grips(r, a) {
            let (Held::Crop(edge) | Held::Annotation(edge)) = h;
            grip(painter, at, edge);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crop_is_about_the_screen_center_at_the_target_scale() {
        let camera = CameraState::default();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let crop = CropBox::new(DVec2::new(-2.0, -1.0), DVec2::new(2.0, 1.0));
        let r = on_screen(crop, &camera, rect);
        assert!((r.center() - rect.center()).length() < 1e-3);
        let k = scale(&camera, rect) as f32;
        assert!((r.width() - 4.0 * k).abs() < 1e-2 && (r.height() - 2.0 * k).abs() < 1e-2);
        let back = off_screen(r.right_top(), &camera, rect);
        assert!(back.distance(DVec2::new(2.0, 1.0)) < 1e-4, "{back}");
    }

    #[test]
    fn the_annotation_crop_has_a_grip_on_each_side() {
        let r = Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(300.0, 200.0));
        let a = r.expand(20.0);
        let g = grips(r, Some(a));
        assert_eq!(g.len(), 8);
        assert_eq!(grip_at(&g, Pos2::new(80.0, 150.0)), Some(Held::Annotation(CropEdge::Left)));
        assert_eq!(grip_at(&g, Pos2::new(200.0, 101.0)), Some(Held::Crop(CropEdge::Top)));
    }
}
