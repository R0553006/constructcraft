//! More room for fingers: a finger on a touch screen covers the thin line it
//! means and seldom comes down on it, so the views take it as pointing at the
//! nearest line about it. The mouse points where it is.

use crate::paint::Xf;
use crate::state::AppState;
use cc_core::ElementKind;
use cc_views::Drawing2D;
use egui::{Context, Pos2};
use glam::DVec2;

/// How far beside a line a finger still means it, points.
pub const FINGER_PX: f64 = 16.0;

/// How near a line the pointer is on it, points (the views' own tolerance).
const ON_PX: f64 = 5.0;

/// Where the pointer at `pos` points for a click: with a finger, the nearest
/// point of the lines within [`FINGER_PX`] (elements, section marks, callouts
/// and levels), also over a surface. A finger on a line, a head, a tag or a
/// note points where it is.
pub fn at(ctx: &Context, state: &AppState, drawing: &Drawing2D, xf: &Xf, pos: Pos2) -> Pos2 {
    if !crate::gestures::by_finger(ctx) {
        return pos;
    }
    let is_note = |id| matches!(state.project().element(id).map(|e| &e.kind), Some(ElementKind::Text(_)));
    point(drawing, xf.to_world(pos), xf.scale.max(1e-9), is_note).map_or(pos, |p| xf.to_screen(p))
}

/// The point a finger at `w` means, when it is another one.
fn point(d: &Drawing2D, w: DVec2, scale: f64, is_note: impl Fn(cc_core::ElementId) -> bool) -> Option<DVec2> {
    let (on, reach) = (ON_PX / scale, FINGER_PX / scale);
    let on_symbol = d.tag_at(w).is_some()
        || d.fitting_tag_at(w).is_some()
        || d.bubble_at(w).is_some()
        || d.mark_at(w).is_some()
        || d.interior_arrow_at(w, on).is_some()
        || d.section_at(w, on).is_some()
        || d.callout_at(w, on).is_some()
        || d.level_at(w, on).is_some();
    if on_symbol || d.line_point(w, on, false).is_some() || d.line_point(w, on, true).is_some() {
        return None;
    }
    if d.hits_at(w, 0.0).into_iter().any(is_note) {
        return None;
    }
    let sections = d.sections.iter().flat_map(|s| s.pieces.iter().copied());
    let callouts = d.callouts.iter().flat_map(|c| {
        let [p, q, r, s] = c.rect.corners();
        [(p, q), (q, r), (r, s), (s, p)]
    });
    let levels = d.levels.iter().map(|l| (l.a, l.b));
    let marks = sections.chain(callouts).chain(levels).map(|(a, b)| cc_geom::polygon::closest_on_segment(a, b, w).0);
    let near = marks.chain(d.line_point(w, reach, false)).filter(|p| p.distance(w) <= reach);
    // An imported drawing lies under everything: its lines come last.
    near.min_by(|a, b| a.distance(w).total_cmp(&b.distance(w))).or_else(|| d.line_point(w, reach, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cc_core::ElementId;
    use cc_views::LineStyle;

    #[test]
    fn a_finger_means_the_nearest_line() {
        let v = DVec2::new;
        let mut d = Drawing2D::default();
        let square = vec![v(-50.0, -50.0), v(50.0, -50.0), v(50.0, 50.0), v(-50.0, 50.0)];
        d.fill(square, [200, 200, 200, 255], Some(ElementId(1)));
        d.line(v(-50.0, 0.0), v(50.0, 0.0), LineStyle::Thin, Some(ElementId(2)));
        d.line(v(-50.0, 20.0), v(50.0, 20.0), LineStyle::Cut, Some(ElementId(3)));
        // A pattern's lines are part of its surface.
        d.line(v(-50.0, 8.0), v(50.0, 8.0), LineStyle::Hatch, Some(ElementId(1)));
        d.line(v(-50.0, -30.0), v(50.0, -30.0), LineStyle::Thin, Some(ElementId(4)));
        d.background.insert(ElementId(4));
        let means = |x, y| point(&d, v(x, y), 1.0, |_| false);
        // On a line, or near enough for the mouse: where it is.
        assert_eq!(means(1.0, 4.0), None);
        // Beside: on the nearest one, over the surface and its pattern.
        assert_eq!(means(1.0, 9.0), Some(v(1.0, 0.0)));
        assert_eq!(means(1.0, 12.0), Some(v(1.0, 20.0)));
        assert_eq!(d.hit_test(v(1.0, 0.0), 5.0), Some(ElementId(2)));
        // An imported drawing's line gives way to the others, even nearer.
        assert_eq!(means(1.0, -15.5), Some(v(1.0, 0.0)));
        assert_eq!(means(1.0, -20.0), Some(v(1.0, -30.0)));
        assert_eq!(means(1.0, -28.0), None);
        // Out of reach, and on a note.
        assert_eq!(means(1.0, 40.0), None);
        assert_eq!(point(&d, v(1.0, 12.0), 1.0, |id| id == ElementId(1)), None);
        // The reach is on the screen: twice as near, half as far.
        assert_eq!(point(&d, v(1.0, 9.0), 2.0, |_| false), None);
    }
}
