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

/// What of a viewport is picked: its drawing, its title or its title's line grip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Body = 0,
    Title = 1,
    Line = 2,
}
