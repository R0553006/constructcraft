//! The crop region in the app: the Graphics rows of a view's
//! properties switch Clip to Crop (the crop clips the model), Show Crop
//! Outline (its boundary shows in the view) and Annotation Margin (with its
//! offsets on paper), and whether the boundary is printed; the view bar has
//! the first two as toggles. The boundary is drawn over the view here, so
//! it never reaches sheets or exports unless it is printed (then the view's
//! drawing carries it, see `cc_views::callout::boundary`). With the Select
//! tool, a click on the boundary picks it and its four edge grips move one
//! side each, square to itself (`view_set`). None of it moves the view's
//! marks in other views: a section's line, an elevation's marker or a
//! callout follow the view's own definition.
//!
//! The crop can also be turned (Crop Rotation) or edited into any simple
//! polygon (Edit Crop Shape: its corners are dragged, a double click on a side
//! adds one, on a corner takes it away; Reset Crop Shape goes back to the
//! rectangle). View breaks leave strips of the view out where it is placed
//! on sheets: they show here as shaded strips whose sides are dragged.
//! An elevation's Depth Limit sits with its extents.

use crate::paint::{HIGHLIGHT, PREVIEW, Xf};
use crate::state::AppState;
use crate::t;
use crate::table::row;
use crate::tools::Drag;
use cc_core::{BreakAxis, CropBox, CropBreak, CropEdge, CropSettings, View, ViewId, ViewKind};
use egui::{Color32, Painter, Pos2, Response, Shape, Stroke, Ui};
use glam::DVec2;

/// Screen distance at which a grip is grabbed, points.
const GRIP_PX: f32 = 8.0;
/// Screen distance at which the boundary is picked, points.
const PICK_PX: f64 = 5.0;
/// The boundary's ink on screen.
pub(crate) const INK: Color32 = Color32::from_gray(70);
/// The shade of a view break's strip.
const STRIP: Color32 = Color32::from_rgba_premultiplied(40, 70, 120, 40);

/// One side's offset of the annotation crop in a copy of the settings.
type OffsetOf = fn(&mut CropSettings) -> &mut f64;

/// The crop region a view shows and edits: its own crop (an interior
/// elevation fitted to its space has none to edit).
fn crop_of(view: &View) -> Option<CropBox> {
    view.kind.croppable().then_some(view.crop).flatten().filter(CropBox::is_valid)
}

/// Whether Clip to Crop is on: the view has a crop and it clips.
pub fn crop_view_on(view: &View) -> bool {
    crop_of(view).is_some() && view.crop_settings.active
}

/// Whether Show Crop Outline is on: the view has a crop and shows it.
pub fn region_visible(view: &View) -> bool {
    crop_of(view).is_some() && view.crop_settings.visible
}

/// A crop around everything the view draws now, a little larger, for a view
/// that gets its first crop (a crop region starts at the extents).
fn extents_crop(state: &mut AppState, id: ViewId) -> Option<CropBox> {
    // A 3D view: what shows of it now, a little inside the screen's edges.
    if let Some(v3) = state.view3d.get(&id) {
        let [w, h] = v3.pixel_size.unwrap_or([4, 3]);
        let tall = v3.camera.view_height(crate::view3d::HALF_FOV_DEG * 2.0) * 0.45;
        let half = DVec2::new(tall * f64::from(w.max(1)) / f64::from(h.max(1)), tall);
        return Some(CropBox::new(-half, half)).filter(CropBox::is_valid);
    }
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
    let mut settings = view.crop_settings.clone();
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
    let s = view.crop_settings.clone();
    let mut active = crop_view_on(&view);
    if row(ui, &t!("prop-crop-view"), |ui| crate::table::checkbox(ui, &mut active)).changed() {
        set(state, id, None, |x| x.active = active);
    }
    let mut visible = region_visible(&view);
    if row(ui, &t!("prop-crop-region-visible"), |ui| crate::table::checkbox(ui, &mut visible)).changed() {
        set(state, id, None, |x| x.visible = visible);
    }
    let crop = crop_of(&view);
    let has_crop = crop.is_some();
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
            let mut copy = s.clone();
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
    let Some(crop) = crop else { return };
    // A 3D view's crop turns with its camera: no rotation, shape or breaks.
    if matches!(view.kind, cc_core::ViewKind::ThreeD { .. }) {
        return;
    }
    // The view turned: the crop turns on the model, the view with it.
    {
        let mut deg = s.rotation;
        let r = row(ui, &t!("prop-crop-rotation"), |ui| {
            ui.add(egui::DragValue::new(&mut deg).speed(0.5).range(-180.0..=180.0).suffix("°").max_decimals(2))
        });
        if r.changed() {
            set(state, id, Some(crate::properties::key((id, "crop-rotation"))), |x| x.rotation = deg);
        }
        if r.drag_stopped() || r.lost_focus() {
            state.session.doc.break_merge();
        }
    }
    // Edit Crop Shape: the outline becomes corners to drag; Reset Crop Shape, the rectangle again.
    row(ui, "", |ui| {
        ui.horizontal(|ui| {
            let edit = ui.button(t!("action-edit-crop")).on_hover_text(t!("tip-edit-crop"));
            if edit.clicked() {
                set(state, id, None, |x| {
                    if x.shape.is_none() {
                        x.shape = Some(x.outline(crop));
                    }
                    x.visible = true;
                });
                state.crop_selection = Some(id);
                state.selection.clear();
            }
            // Back to the rectangle around the shape, as the turned view has it.
            if ui.add_enabled(s.shape.is_some(), egui::Button::new(t!("action-reset-crop"))).clicked() {
                let rect = unframed_rect(&s, s.frame_bounds(crop));
                crate::engine_edit::view(state, id, None, |v| {
                    v.crop = Some(rect);
                    v.crop_settings.shape = None;
                });
            }
            edit
        })
        .inner
    });
    // View breaks: strips left out on sheets.
    row(ui, &t!("prop-view-breaks"), |ui| {
        ui.horizontal(|ui| {
            let full = s.breaks.len() >= cc_core::callout::MAX_BREAKS;
            let bounds = s.frame_bounds(crop);
            for (axis, label, tip) in [
                (BreakAxis::Vertical, t!("action-add-break-vertical"), t!("tip-add-break-vertical")),
                (BreakAxis::Horizontal, t!("action-add-break-horizontal"), t!("tip-add-break-horizontal")),
            ] {
                if ui.add_enabled(!full, egui::Button::new(label).small()).on_hover_text(tip).clicked() {
                    let (c, size) = (bounds.center(), bounds.size());
                    let (mid, w) = match axis {
                        BreakAxis::Vertical => (c.x, size.x),
                        BreakAxis::Horizontal => (c.y, size.y),
                    };
                    let half = (w * 0.1).max(cc_core::callout::MIN_CROP);
                    set(state, id, None, |x| {
                        x.breaks.push(CropBreak { axis, start: mid - half, end: mid + half });
                        x.visible = true;
                    });
                    state.crop_selection = Some(id);
                    state.selection.clear();
                }
            }
        })
        .response
    })
    .on_hover_text(t!("tip-view-breaks"));
    for (i, b) in s.breaks.iter().copied().enumerate() {
        let axis = match b.axis {
            BreakAxis::Vertical => t!("break-vertical"),
            BreakAxis::Horizontal => t!("break-horizontal"),
        };
        let label = format!("{} {} ({axis})", t!("prop-view-break"), i + 1);
        let remove = row(ui, &label, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "{} – {}",
                    cc_views::format::length(
                        b.start
                            - match b.axis {
                                BreakAxis::Vertical => crop.min.x,
                                BreakAxis::Horizontal => crop.min.y,
                            }
                    ),
                    cc_views::format::length(b.end - b.start)
                ));
                ui.small_button(t!("action-remove")).on_hover_text(t!("tip-remove-break"))
            })
            .inner
        });
        if remove.clicked() {
            set(state, id, None, |x| {
                if i < x.breaks.len() {
                    x.breaks.remove(i);
                }
            });
        }
    }
}

/// An elevation's Depth Limit (nothing farther than the offset from the
/// elevation's marker in plan is drawn) for its Extents section.
pub fn far_clip_rows(ui: &mut Ui, state: &mut AppState, id: ViewId) {
    let Some(view) = state.project().view(id) else { return };
    if !matches!(view.kind, ViewKind::Elevation { .. }) {
        return;
    }
    let far = view.crop_settings.far_clip;
    let mut on = far.is_some();
    let r = row(ui, &t!("prop-far-clipping"), |ui| crate::table::checkbox(ui, &mut on))
        .on_hover_text(t!("tip-far-clipping"));
    if r.changed() {
        crate::engine_edit::view(state, id, None, |v| {
            v.crop_settings.far_clip = on.then_some(10.0);
        });
    }
    if let Some(mut f) = far {
        let r = row(ui, &t!("prop-depth"), |ui| {
            ui.add(
                crate::properties::length_drag(&mut f)
                    .speed(0.05)
                    .range(cc_core::callout::MIN_FAR_CLIP..=cc_core::callout::MAX_FAR_CLIP),
            )
        });
        if r.changed() {
            crate::engine_edit::view(state, id, Some(crate::properties::key((id, "far-clip"))), |v| {
                v.crop_settings.far_clip = Some(f);
            });
        }
        if r.drag_stopped() || r.lost_focus() {
            state.session.doc.break_merge();
        }
    }
}

/// A closed outline on screen, solid or dashed.
fn ring(painter: &Painter, xf: &Xf, pts: &[DVec2], stroke: Stroke, dashed: bool) {
    let mut s: Vec<Pos2> = pts.iter().map(|p| xf.to_screen(*p)).collect();
    if let Some(first) = s.first().copied() {
        s.push(first);
    }
    if dashed {
        painter.extend(Shape::dashed_line(&s, stroke, 6.0, 4.0));
    } else {
        painter.add(Shape::line(s, stroke));
    }
}

/// The closest side of `pts` to `p` within `tol`: its index and the point on it.
fn side_near(pts: &[DVec2], p: DVec2, tol: f64) -> Option<(usize, DVec2)> {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let (q, _) = cc_geom::polygon::closest_on_segment(pts[i], pts[(i + 1) % n], p);
            (i, q, q.distance(p))
        })
        .filter(|(_, _, d)| *d <= tol)
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(i, q, _)| (i, q))
}

/// An edge grip: a small square on the side's midpoint, with a notch
/// pointing outward (the way it moves).
pub(crate) fn grip(painter: &Painter, at: Pos2, edge: CropEdge) {
    square(painter, at);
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

/// A plain grip square.
fn square(painter: &Painter, at: Pos2) {
    let r = egui::Rect::from_center_size(at, egui::vec2(9.0, 9.0));
    painter.rect_filled(r, 1.5, Color32::WHITE);
    painter.rect_stroke(r, 1.5, Stroke::new(1.5, HIGHLIGHT), egui::StrokeKind::Middle);
}

/// A view break's strip across `bounds`, as a rectangle on the view.
fn strip(b: &CropBreak, bounds: CropBox) -> CropBox {
    match b.axis {
        BreakAxis::Vertical => CropBox::new(DVec2::new(b.start, bounds.min.y), DVec2::new(b.end, bounds.max.y)),
        BreakAxis::Horizontal => CropBox::new(DVec2::new(bounds.min.x, b.start), DVec2::new(bounds.max.x, b.end)),
    }
}

/// The midpoint of a strip's side: its start, or its end with `end`.
fn strip_side_mid(b: &CropBreak, bounds: CropBox, end: bool) -> DVec2 {
    let v = if end { b.end } else { b.start };
    let c = bounds.center();
    match b.axis {
        BreakAxis::Vertical => DVec2::new(v, c.y),
        BreakAxis::Horizontal => DVec2::new(c.x, v),
    }
}

/// A rectangle of the turned view (see [`cc_core::CropSettings::frame`])
/// as the crop rectangle on the model that shows as it.
fn unframed_rect(s: &cc_core::CropSettings, r: CropBox) -> CropBox {
    let (c, h) = (s.unframe(r.center()), r.size() * 0.5);
    CropBox::new(c - h, c + h)
}

/// The view breaks' strips across `bounds` (both in the turned view),
/// shaded with dashed sides.
fn draw_strips(
    painter: &Painter,
    xf: &Xf,
    s: &cc_core::CropSettings,
    breaks: &[CropBreak],
    bounds: CropBox,
    stroke: Stroke,
) {
    let at = |p: DVec2| xf.to_screen(s.unframe(p));
    for b in breaks {
        let c = strip(b, bounds).corners();
        painter.add(Shape::convex_polygon(c.iter().map(|p| at(*p)).collect(), STRIP, Stroke::NONE));
        let sides = match b.axis {
            BreakAxis::Vertical => [(c[0], c[3]), (c[1], c[2])],
            BreakAxis::Horizontal => [(c[0], c[1]), (c[3], c[2])],
        };
        for (a, e) in sides {
            painter.extend(Shape::dashed_line(&[at(a), at(e)], stroke, 5.0, 4.0));
        }
    }
}

/// The annotation crop's offset on `edge` through `p` (in the turned view),
/// paper millimeters to the half millimeter.
pub(crate) fn annotation_offset(s: &CropSettings, crop: CropBox, edge: CropEdge, p: DVec2, scale: u32) -> f64 {
    (s.offset_through(crop, edge, p, scale) * 2.0).round() / 2.0
}

/// What a grip under the pointer moves.
#[derive(Clone, Copy)]
enum Grip {
    Edge(CropEdge),
    Vertex(usize),
    Break(usize, bool),
    /// A side of the annotation crop.
    Annotation(CropEdge),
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
    let id = view.id;
    let settings = &view.crop_settings;
    let crop = crop_of(view);
    // Break strips show whenever the view has a crop to break.
    if let Some(rect) = crop
        && !settings.breaks.is_empty()
        && !matches!(state.interaction.drag, Some(Drag::CropBreak { view: v, .. }) if v == id)
    {
        draw_strips(painter, xf, settings, &settings.breaks, settings.frame_bounds(rect), Stroke::new(1.0, INK));
    }
    let Some(rect) = crop.filter(|_| settings.visible) else {
        if state.crop_selection == Some(id) {
            state.crop_selection = None;
        }
        return false;
    };
    let outline = settings.outline(rect);
    // The crop upright, as the turned view has it.
    let frame = settings.frame_bounds(rect);
    let annotation = settings.annotation_region(rect, view.scale);
    let picked = state.crop_selection == Some(id) && state.selection.is_empty();
    let dragging = matches!(
        state.interaction.drag,
        Some(
            Drag::CropEdge { view: v, .. }
                | Drag::CropVertex { view: v, .. }
                | Drag::CropBreak { view: v, .. }
                | Drag::CropAnnotation { view: v, .. }
        ) if v == id
    );
    let sizing_annotation = matches!(state.interaction.drag, Some(Drag::CropAnnotation { view: v, .. }) if v == id);
    // The region: a thin line, the annotation crop dashed outside it.
    let ink = if picked { Stroke::new(2.0, HIGHLIGHT) } else { Stroke::new(1.0, INK) };
    if !dragging || sizing_annotation {
        ring(painter, xf, &outline, ink, false);
    }
    if let Some(a) = annotation.as_ref().filter(|_| !sizing_annotation) {
        ring(painter, xf, a, Stroke::new(1.0, if picked { HIGHLIGHT } else { INK }), true);
    }
    if !select {
        return false;
    }
    let raw = resp.hover_pos().map(|p| xf.to_world(p));
    let tol = PICK_PX / xf.scale;
    let idle = state.interaction.drag.is_none();

    // The picked region's grips: the sides of a plain rectangle, the
    // corners of an edited shape, the sides of the break strips and of the
    // annotation crop.
    let mut grips: Vec<(Pos2, Grip)> = Vec::new();
    if picked && !dragging {
        if let Some(shape) = &settings.shape {
            for (i, p) in shape.iter().enumerate() {
                let at = xf.to_screen(*p);
                square(painter, at);
                grips.push((at, Grip::Vertex(i)));
            }
        } else {
            for edge in CropEdge::ALL {
                let at = xf.to_screen(settings.unframe(frame.edge_mid(edge)));
                grip(painter, at, edge);
                grips.push((at, Grip::Edge(edge)));
            }
        }
        for (i, b) in settings.breaks.iter().enumerate() {
            for end in [false, true] {
                let at = xf.to_screen(settings.unframe(strip_side_mid(b, frame, end)));
                square(painter, at);
                grips.push((at, Grip::Break(i, end)));
            }
        }
        if let Some(a) = settings.annotation_rect(rect, view.scale) {
            for edge in CropEdge::ALL {
                let at = xf.to_screen(settings.unframe(a.edge_mid(edge)));
                grip(painter, at, edge);
                grips.push((at, Grip::Annotation(edge)));
            }
        }
    }
    let grip_at = |p: Pos2| {
        grips
            .iter()
            .map(|(at, g)| (at.distance(p), *g))
            .filter(|(d, _)| *d <= GRIP_PX)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, g)| g)
    };
    let hovering_boundary = raw.is_some_and(|p| side_near(&outline, p, tol).is_some());
    if idle {
        let across = |axis: BreakAxis| match axis {
            BreakAxis::Vertical => egui::CursorIcon::ResizeHorizontal,
            BreakAxis::Horizontal => egui::CursorIcon::ResizeVertical,
        };
        let icon = match resp.hover_pos().and_then(grip_at) {
            Some(Grip::Edge(CropEdge::Left | CropEdge::Right) | Grip::Annotation(CropEdge::Left | CropEdge::Right)) => {
                Some(egui::CursorIcon::ResizeHorizontal)
            }
            Some(Grip::Edge(CropEdge::Bottom | CropEdge::Top) | Grip::Annotation(CropEdge::Bottom | CropEdge::Top)) => {
                Some(egui::CursorIcon::ResizeVertical)
            }
            Some(Grip::Break(i, _)) => settings.breaks.get(i).map(|b| across(b.axis)),
            Some(Grip::Vertex(_)) => Some(egui::CursorIcon::Move),
            None => {
                if hovering_boundary && !picked {
                    ring(painter, xf, &outline, Stroke::new(2.0, HIGHLIGHT.gamma_multiply(0.7)), false);
                }
                None
            }
        };
        if let Some(icon) = icon {
            ui.ctx().set_cursor_icon(icon);
        }
    }

    if resp.drag_started_by(egui::PointerButton::Primary) {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
        let drag = match grip_at(origin) {
            Some(Grip::Edge(edge)) => Drag::CropEdge { view: id, edge },
            Some(Grip::Vertex(index)) => Drag::CropVertex { view: id, index },
            Some(Grip::Break(index, end)) => Drag::CropBreak { view: id, index, end },
            Some(Grip::Annotation(edge)) => Drag::CropAnnotation { view: id, edge },
            None => return false,
        };
        state.interaction.drag = Some(drag);
        return true;
    }

    let step = crate::tools::round_step(xf.scale);
    let snap = |p: DVec2| (p / step).round() * step;
    match state.interaction.drag.clone() {
        Some(Drag::CropAnnotation { view: v, edge }) if v == id => {
            let mut moved = None;
            if let Some(raw) = raw.or(state.cursor) {
                let mm = annotation_offset(settings, rect, edge, settings.frame(raw), view.scale);
                let mut next = settings.clone();
                *next.offsets.side_mut(edge) = mm;
                if let Some(a) = next.annotation_region(rect, view.scale) {
                    ring(painter, xf, &a, Stroke::new(1.5, PREVIEW), true);
                }
                crate::tools::label(painter, xf.to_screen(raw), format!("{mm} mm"));
                moved = (next.offsets != settings.offsets).then_some(mm);
            }
            if resp.drag_stopped() {
                state.interaction.drag = None;
                if let Some(mm) = moved {
                    set(state, id, None, |x| *x.offsets.side_mut(edge) = mm);
                }
            }
            return true;
        }
        Some(Drag::CropEdge { view: v, edge }) if v == id => {
            let mut moved = None;
            if let Some(raw) = raw.or(state.cursor) {
                let next = frame.with_edge(edge, snap(settings.frame(raw)));
                let corners = next.corners().map(|p| settings.unframe(p));
                ring(painter, xf, &corners, Stroke::new(2.0, PREVIEW), false);
                let size = next.size();
                crate::tools::label(
                    painter,
                    xf.to_screen(raw),
                    format!("{} × {}", cc_views::format::length(size.x), cc_views::format::length(size.y)),
                );
                moved = (next.is_valid() && next != frame).then(|| unframed_rect(settings, next));
            }
            if resp.drag_stopped() {
                state.interaction.drag = None;
                if let Some(next) = moved {
                    crate::engine_edit::view(state, id, None, |x| x.crop = Some(next));
                }
            }
            return true;
        }
        Some(Drag::CropVertex { view: v, index }) if v == id => {
            let Some(shape) = settings.shape.clone() else {
                state.interaction.drag = None;
                return true;
            };
            let mut moved = None;
            if let Some(raw) = raw.or(state.cursor)
                && index < shape.len()
            {
                let mut next = shape.clone();
                next[index] = snap(raw);
                let ok = cc_core::callout::is_simple_polygon(&next);
                ring(painter, xf, &next, Stroke::new(2.0, if ok { PREVIEW } else { Color32::RED }), false);
                moved = (ok && next != shape).then_some(next);
            }
            if resp.drag_stopped() {
                state.interaction.drag = None;
                if let Some(next) = moved {
                    set(state, id, None, |x| x.shape = Some(next));
                }
            }
            return true;
        }
        Some(Drag::CropBreak { view: v, index, end }) if v == id => {
            let mut moved = None;
            if let Some(raw) = raw.or(state.cursor)
                && let Some(b) = settings.breaks.get(index).copied()
            {
                let at = b.along(snap(settings.frame(raw)));
                let min = cc_core::callout::MIN_CROP;
                let next = if end {
                    CropBreak { end: at.max(b.start + min), ..b }
                } else {
                    CropBreak { start: at.min(b.end - min), ..b }
                };
                let mut all = settings.breaks.clone();
                all[index] = next;
                draw_strips(painter, xf, settings, &all, frame, Stroke::new(1.5, PREVIEW));
                crate::tools::label(painter, xf.to_screen(raw), cc_views::format::length(next.end - next.start));
                moved = (next != b && next.is_valid()).then_some(next);
            }
            if resp.drag_stopped() {
                state.interaction.drag = None;
                if let Some(next) = moved {
                    set(state, id, None, |x| {
                        if let Some(slot) = x.breaks.get_mut(index) {
                            *slot = next;
                        }
                    });
                }
            }
            return true;
        }
        _ => {}
    }

    // Edit Crop Shape: a double click on a side adds a corner there, on a corner
    // takes it away (a shape keeps three).
    if picked
        && resp.double_clicked()
        && let Some(shape) = settings.shape.clone()
        && let Some(p) = resp.interact_pointer_pos()
    {
        let mut next = shape.clone();
        if let Some(Grip::Vertex(i)) = grip_at(p) {
            if next.len() > 3 {
                next.remove(i);
            }
        } else if let Some((i, q)) = side_near(&shape, xf.to_world(p), tol) {
            next.insert(i + 1, q);
        }
        if next != shape && cc_core::callout::is_simple_polygon(&next) {
            set(state, id, None, |x| x.shape = Some(next));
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

/// The view bar's crop toggles of view `id`: (Clip to Crop, Show Crop
/// Outline), for views that can be cropped.
pub fn bar_state(view: &View) -> Option<(bool, bool)> {
    view.kind.croppable().then(|| (crop_view_on(view), region_visible(view)))
}
