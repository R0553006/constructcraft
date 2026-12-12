//! Sheet composer: paper, title block and placed viewports.

use crate::paint::HIGHLIGHT;
use crate::state::AppState;

use cc_core::{ViewId, ViewKind};
use egui::{Color32, Rect, Sense, Stroke, Ui};
use glam::DVec2;
use std::collections::BTreeSet;

pub fn show(ui: &mut Ui, state: &mut AppState, sheet_id: ViewId) {
    let Some(sheet) = state.sheet(sheet_id) else { return };
    let paper = sheet.paper;
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
    let rect = resp.rect;
    painter.rect_filled(rect, 0.0, crate::theme::PALETTE.sheet_bg);

    let st = state.view2d.entry(sheet_id).or_default();
    if st.needs_fit(rect) {
        st.fit((DVec2::ZERO, paper), rect);
    }
    st.navigate(ui, &resp, rect);
    let zooming = st.region(ui, &resp, &painter, rect);
    let xf = st.xf(rect);
    let to = |p: DVec2| xf.to_screen(p);

    // Paper with shadow; border, title block and viewports come composed.
    let paper_rect = Rect::from_two_pos(to(DVec2::ZERO), to(paper));
    painter.rect_filled(paper_rect.translate(egui::vec2(4.0, 4.0)), 0.0, Color32::from_black_alpha(60));
    painter.rect_filled(paper_rect, 0.0, Color32::WHITE);
    // Kept between frames on whole pixels: what is drawn over it follows.
    let paper_painter = painter.with_clip_rect(paper_rect.intersect(rect));
    let xf = state.paint_cache.paint(&paper_painter, sheet_id, &sheet, &sheet.drawing, xf, &BTreeSet::new(), xf.scale);
    let to = |p: DVec2| xf.to_screen(p);
    let placed = &sheet.viewports;

    let nav = state.view2d.get(&sheet_id).map(crate::canvas::View2DState::nav).unwrap_or_default();
    if let Some(cmd) = crate::canvas::view_toolbar(ui, state, rect, sheet_id, nav) {
        crate::canvas::zoom(state, sheet_id, cmd, 1.0);
    }
    resp.context_menu(|ui| {
        let enabled = crate::title_block_env::sheet_title_block_of(state, sheet_id).is_some();
        if ui.add_enabled(enabled, egui::Button::new(crate::t!("action-edit-title-block"))).clicked() {
            crate::title_block_env::edit_sheet(state, sheet_id);
            ui.close();
        }
    });
    if zooming {
        return;
    }
    // A view dragged from the project browser: outline the paper, place it where dropped.
    if resp.dnd_hover_payload::<crate::browser::ViewDrag>().is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Copy);
        painter.rect_stroke(paper_rect, 0.0, Stroke::new(2.0, HIGHLIGHT), egui::StrokeKind::Outside);
    }
    if let Some(drag) = resp.dnd_release_payload::<crate::browser::ViewDrag>()
        && let Some(pos) = ui.ctx().pointer_interact_pos()
    {
        let center = xf.to_world(pos).clamp(DVec2::ZERO, paper);
        crate::actions::place_on_sheet_at(state, sheet_id, drag.0, center);
        return;
    }
    crate::nudge::sheet(ui, state, sheet_id, xf.scale);
    // Select and drag viewports, their titles on their own and the length
    // of a title's line by its grip.
    let selected = state.sheet_selection.filter(|(s, _)| *s == sheet_id).map(|(_, i)| i);
    let hit = |pos: egui::Pos2| -> Option<(usize, Part)> {
        let w = xf.to_world(pos);
        if let Some(t) = placed.iter().find(|p| Some(p.index) == selected).and_then(|p| p.title)
            && to(t.line_end).distance(pos) <= GRIP_PX
        {
            return selected.map(|i| (i, Part::Line));
        }
        if let Some(p) = placed.iter().find(|p| Some(p.index) == selected)
            && let Some(c) = p.crop
            && let Some(side) = crop_grips(c.paper).iter().position(|g| to(*g).distance(pos) <= GRIP_PX)
        {
            return Some((p.index, Part::crop(side)));
        }
        if let Some(p) = placed.iter().rev().find(|p| p.title.is_some_and(|t| t.contains(w))) {
            return Some((p.index, Part::Title));
        }
        placed
            .iter()
            .rev()
            .find(|p| (w - p.center).abs().cmple(p.half + DVec2::splat(4.0)).all())
            .map(|p| (p.index, Part::Body))
    };
    let drag_id = ui.id().with(("sheet-drag", sheet_id.0));
    let dragging: Option<(usize, Part)> = ui.data(|d| d.get_temp(drag_id));

    // The selected viewport: a frame around its drawing and title, its
    // title boxed and its line's grip; a hovered one, a lighter frame.
    let frame = |p: &cc_views::PlacedViewport, stroke: Stroke| {
        let (lo, hi) = p.outline();
        let r = Rect::from_two_pos(to(lo - DVec2::splat(2.0)), to(hi + DVec2::splat(2.0)));
        painter.rect_stroke(r, 0.0, stroke, egui::StrokeKind::Middle);
    };
    let hover = resp.hover_pos().and_then(hit).filter(|_| dragging.is_none());
    for p in placed {
        if Some(p.index) == selected {
            frame(p, Stroke::new(1.5, HIGHLIGHT));
            if let Some(c) = p.crop {
                let [a, b, e, f] = [
                    c.paper.min,
                    DVec2::new(c.paper.max.x, c.paper.min.y),
                    c.paper.max,
                    DVec2::new(c.paper.min.x, c.paper.max.y),
                ]
                .map(to);
                painter.extend(egui::Shape::dashed_line(&[a, b, e, f, a], Stroke::new(1.0, HIGHLIGHT), 5.0, 3.0));
                for g in crop_grips(c.paper) {
                    let r = Rect::from_center_size(to(g), egui::vec2(8.0, 8.0));
                    painter.rect_filled(r, 1.5, Color32::WHITE);
                    painter.rect_stroke(r, 1.5, Stroke::new(1.5, HIGHLIGHT), egui::StrokeKind::Middle);
                }
            }
            if let Some(t) = p.title {
                let r = Rect::from_two_pos(to(t.min), to(t.max));
                let c = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
                painter.extend(egui::Shape::dashed_line(&c, Stroke::new(1.0, HIGHLIGHT), 4.0, 3.0));
                let g = Rect::from_center_size(to(t.line_end), egui::vec2(8.0, 8.0));
                painter.rect_filled(g, 1.5, Color32::WHITE);
                painter.rect_stroke(g, 1.5, Stroke::new(1.5, HIGHLIGHT), egui::StrokeKind::Middle);
            }
        } else if hover.is_some_and(|(i, _)| i == p.index) {
            frame(p, Stroke::new(1.0, HIGHLIGHT.gamma_multiply(0.6)));
        }
    }
    match hover.map(|(_, part)| part) {
        Some(Part::Line) => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal),
        Some(Part::Title) => ui.ctx().set_cursor_icon(egui::CursorIcon::Move),
        Some(Part::CropLeft | Part::CropRight) => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal),
        Some(Part::CropBottom | Part::CropTop) => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical),
        _ => {}
    }

    if resp.clicked() {
        state.sheet_selection = resp.interact_pointer_pos().and_then(hit).map(|(i, _)| (sheet_id, i));
        state.selection.clear();
    }
    // A double click on a placed view opens it.
    if resp.double_clicked()
        && let Some((i, _)) = resp.interact_pointer_pos().and_then(hit)
        && let Some(view) = placed.iter().find(|p| p.index == i).map(|p| p.view)
    {
        state.open_view(view);
    }
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let picked = ui.input(|i| i.pointer.press_origin()).and_then(hit);
        state.sheet_selection = picked.map(|(i, _)| (sheet_id, i));
        ui.data_mut(|d| match picked {
            Some(x) => {
                d.insert_temp(drag_id, x);
            }
            None => d.remove::<(usize, Part)>(drag_id),
        });
    }
    // A crop side: previewed while dragged, the view's crop set on release.
    if let Some((index, part)) = ui.data(|d| d.get_temp::<(usize, Part)>(drag_id))
        && let Some(side) = part.crop_side()
    {
        let crop = placed.iter().find(|p| p.index == index).and_then(|p| p.crop);
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos()).map(|p| xf.to_world(p));
        let moved = crop.zip(pointer).map(|(c, at)| crop_side_moved(c.paper, side, at));
        if let Some(r) = moved {
            let [a, b, e, f] = [r.min, DVec2::new(r.max.x, r.min.y), r.max, DVec2::new(r.min.x, r.max.y)].map(to);
            painter.extend(
                [a, b, e, f, a]
                    .windows(2)
                    .map(|w| egui::Shape::line_segment([w[0], w[1]], Stroke::new(2.0, crate::paint::PREVIEW))),
            );
        }
        if resp.drag_stopped() {
            ui.data_mut(|d| d.remove::<(usize, Part)>(drag_id));
            if let (Some(c), Some(r)) = (crop, moved) {
                crop_from_sheet(state, sheet_id, index, c, side, r);
            }
        }
        if let Some(p) = resp.hover_pos() {
            state.cursor = Some(xf.to_world(p));
        }
        return;
    }
    if let Some((index, part)) = ui.data(|d| d.get_temp::<(usize, Part)>(drag_id))
        && resp.dragged_by(egui::PointerButton::Primary)
    {
        let d = resp.drag_delta();
        let delta = DVec2::new(d.x as f64, -d.y as f64) / xf.scale;
        let origin = placed.iter().find(|p| p.index == index).and_then(|p| p.title).map(|t| t.origin);
        let pointer = resp.interact_pointer_pos().map(|p| xf.to_world(p));
        let key = sheet_id.0 ^ ((index as u64) << 48) ^ ((part as u64) << 40);
        crate::engine_edit::view(state, sheet_id, Some(key), |x| {
            if let ViewKind::Sheet { viewports, .. } = &mut x.kind
                && let Some(vp) = viewports.get_mut(index)
            {
                match part {
                    Part::Body => vp.center += delta,
                    Part::CropLeft | Part::CropBottom | Part::CropRight | Part::CropTop => {}
                    Part::Title => vp.title_offset += delta,
                    Part::Line => {
                        if let (Some(o), Some(p)) = (origin, pointer) {
                            vp.title_line = Some((p.x - o.x).clamp(cc_core::MIN_TITLE_LINE, cc_core::MAX_TITLE_LINE));
                        }
                    }
                }
            }
        });
    }
    if resp.drag_stopped() {
        ui.data_mut(|d| d.remove::<(usize, Part)>(drag_id));
        state.session.doc.break_merge();
    }
    if let Some(p) = resp.hover_pos() {
        state.cursor = Some(xf.to_world(p));
    }
}

/// Screen distance at which a title line's grip is grabbed, points.
const GRIP_PX: f32 = 8.0;

/// What of a viewport is picked: its drawing, its title, its title's line
/// grip or a side of its crop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Body = 0,
    Title = 1,
    Line = 2,
    CropLeft = 3,
    CropBottom = 4,
    CropRight = 5,
    CropTop = 6,
}

impl Part {
    /// The part of crop side `side` (as [`crop_grips`] counts them).
    fn crop(side: usize) -> Part {
        match side {
            0 => Part::CropLeft,
            1 => Part::CropBottom,
            2 => Part::CropRight,
            _ => Part::CropTop,
        }
    }

    fn crop_side(self) -> Option<usize> {
        match self {
            Part::CropLeft => Some(0),
            Part::CropBottom => Some(1),
            Part::CropRight => Some(2),
            Part::CropTop => Some(3),
            _ => None,
        }
    }
}

/// The least width or height a crop dragged on a sheet keeps, millimeters.
const MIN_CROP_MM: f64 = 5.0;

/// The middles of the left, bottom, right and top sides of `r`.
fn crop_grips(r: cc_core::CropBox) -> [DVec2; 4] {
    let c = r.center();
    [DVec2::new(r.min.x, c.y), DVec2::new(c.x, r.min.y), DVec2::new(r.max.x, c.y), DVec2::new(c.x, r.max.y)]
}

/// `r` (sheet millimeters) with side `side` moved to `at`, stopping short of
/// the opposite side.
pub(crate) fn crop_side_moved(r: cc_core::CropBox, side: usize, at: DVec2) -> cc_core::CropBox {
    let (mut min, mut max) = (r.min, r.max);
    match side {
        0 => min.x = at.x.min(max.x - MIN_CROP_MM),
        1 => min.y = at.y.min(max.y - MIN_CROP_MM),
        2 => max.x = at.x.max(min.x + MIN_CROP_MM),
        _ => max.y = at.y.max(min.y + MIN_CROP_MM),
    }
    cc_core::CropBox { min, max }
}

/// Crop the view of viewport `index` of sheet `sheet_id` to `to` (sheet
/// millimeters; `crop` is where it was), as dragging side `side` of its crop
/// on the sheet (issue #655): the view gets that crop with Clip to Crop on, and
/// the viewport moves so the sides not dragged stay where they were on the
/// sheet. One undo step.
pub(crate) fn crop_from_sheet(
    state: &mut AppState,
    sheet_id: ViewId,
    index: usize,
    crop: cc_views::PlacedCrop,
    side: usize,
    to: cc_core::CropBox,
) {
    let Some(view) = state.sheet(sheet_id).and_then(|s| s.viewports.iter().find(|p| p.index == index).map(|p| p.view))
    else {
        return;
    };
    let k = crop.k();
    if !(k.is_finite() && k > 0.0) {
        return;
    }
    let model = cc_core::CropBox {
        min: crop.model.min + (to.min - crop.paper.min) / k,
        max: crop.model.max + (to.max - crop.paper.max) / k,
    };
    if !model.is_valid() || model == crop.model {
        return;
    }
    // The corner on the sides not dragged, which stays put on the sheet.
    let fixed = DVec2::new(
        if side == 0 { crop.model.max.x } else { crop.model.min.x },
        if side == 1 { crop.model.max.y } else { crop.model.min.y },
    );
    let was = crop.to_paper(fixed);
    let depth = state.session.doc.undo_depth();
    let cropped = crate::engine_edit::view(state, view, None, |v| {
        v.crop = Some(model);
        v.crop_settings.active = true;
    });
    if !cropped {
        return;
    }
    let now = state
        .sheet(sheet_id)
        .and_then(|s| s.viewports.iter().find(|p| p.index == index).and_then(|p| p.crop))
        .map(|c| c.to_paper(fixed));
    if let Some(shift) = now.map(|now| was - now).filter(|d| d.is_finite() && d.length_squared() > 1e-12) {
        crate::engine_edit::view(state, sheet_id, None, |x| {
            if let ViewKind::Sheet { viewports, .. } = &mut x.kind
                && let Some(vp) = viewports.get_mut(index)
            {
                vp.center += shift;
            }
        });
    }
    state.session.doc.squash_since(depth, crate::t!("prop-crop"));
}
