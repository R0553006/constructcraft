//! Crop regions and callout marks (see [`cc_core::callout`]).

use crate::{Anchor, Drawing2D, LineStyle, Pen, Prim};
use cc_core::{CropBox, ElementId, Project, View, ViewId};
use glam::DVec2;
use std::collections::BTreeSet;

/// Diameter of a callout's tag on paper, millimeters (as a section head).
const TAG_MM: f64 = 12.0;
/// Pen of a callout's outline, paper millimeters.
const CALLOUT_PEN_MM: f64 = 0.35;
/// Largest corner radius of the outline on paper, millimeters.
const CORNER_MM: f64 = 4.0;
/// Paper height of the detail number and of the sheet number, millimeters.
const NUMBER_MM: f64 = 3.5;
const SHEET_MM: f64 = 2.5;
/// Straight pieces per rounded corner.
const CORNER_STEPS: usize = 6;

/// A callout's mark in its parent, as drawn (meters on the parent's plane).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalloutHandle {
    /// The detail (or drafting) view the callout stands for.
    pub view: ViewId,
    pub rect: CropBox,
    /// Center of the tag's circle.
    pub tag: DVec2,
    pub radius: f64,
}

impl CalloutHandle {
    /// Whether `p` lies on the mark: within `tol` of the rectangle's sides or in the tag.
    pub fn hits(&self, p: DVec2, tol: f64) -> bool {
        if self.tag.distance(p) <= self.radius + tol {
            return true;
        }
        let c = self.rect.corners();
        (0..4).any(|i| cc_geom::polygon::closest_on_segment(c[i], c[(i + 1) % 4], p).0.distance(p) <= tol)
    }
}

/// The marks of the callouts drawn in `view`, each listed in `d.callouts`;
/// those the view's graphics hide are left out.
pub(crate) fn marks(d: &mut Drawing2D, project: &Project, view: &View) {
    if !view.kind.holds_callouts() {
        return;
    }
    let k = f64::from(view.scale.max(1)) / 1000.0;
    let shown = |detail: &View| view.graphics.shows_mark(cc_core::Category::CalloutMark, detail.id);
    let from = d.prims.len();
    for detail in project.callouts_in(view.id).filter(|v| shown(v)) {
        let Some(rect) = detail.callout_rect().filter(|r| r.is_valid()) else { continue };
        let (number, sheet) = crate::plan::section_labels(project, detail);
        let handle = mark(d, rect, k, (&number, &sheet));
        d.callouts.push(CalloutHandle { view: detail.id, ..handle });
    }
    crate::plan::mark_graphics(d, from, &view.graphics, cc_core::Category::CalloutMark);
}

/// A callout mark: the rectangle with rounded corners in a medium pen and,
/// off its lower right corner on a leader, a circle split by a horizontal
/// line with the detail number above it and the sheet number below; `k`
/// turns paper millimeters into meters on the view.
fn mark(d: &mut Drawing2D, rect: CropBox, k: f64, (number, sheet): (&str, &str)) -> CalloutHandle {
    let size = rect.size();
    let rc = (CORNER_MM * k).min(size.min_element() * 0.25).max(0.0);
    let pen = Pen { weight: Some(CALLOUT_PEN_MM), ..Default::default() };
    let outline = rounded(rect, rc);
    for i in 0..outline.len() {
        let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
        if a.distance_squared(b) > 1e-14 {
            d.prims.push(Prim::Line { a, b, style: LineStyle::Annotation, element: None, pen: Some(pen) });
        }
    }
    let r = TAG_MM * 0.5 * k;
    let diagonal = DVec2::new(1.0, -1.0).normalize();
    let corner = DVec2::new(rect.max.x - rc, rect.min.y + rc) + diagonal * rc;
    let tag = corner + diagonal * (r * 2.5);
    d.line(corner, tag - diagonal * r, LineStyle::Annotation, None);
    let circle: Vec<DVec2> = (0..32)
        .map(|i| {
            let a = f64::from(i) / 32.0 * std::f64::consts::TAU;
            tag + DVec2::new(a.cos(), a.sin()) * r
        })
        .collect();
    d.fill(circle.clone(), [255, 255, 255, 255], None);
    d.polyline(&circle, true, LineStyle::Annotation, None);
    d.line(tag - DVec2::X * r, tag + DVec2::X * r, LineStyle::Annotation, None);
    d.text_at(tag + DVec2::Y * r * 0.48, number, NUMBER_MM, Anchor::Center, 0.0);
    d.text_at(tag - DVec2::Y * r * 0.5, sheet, SHEET_MM, Anchor::Center, 0.0);
    CalloutHandle { view: ViewId(0), rect, tag, radius: r }
}

/// The outline of `rect` with corners rounded to radius `rc`, counter-clockwise.
fn rounded(rect: CropBox, rc: f64) -> Vec<DVec2> {
    if rc <= 0.0 {
        return rect.corners().to_vec();
    }
    let centers = [
        (DVec2::new(rect.max.x - rc, rect.min.y + rc), -0.5),
        (DVec2::new(rect.max.x - rc, rect.max.y - rc), 0.0),
        (DVec2::new(rect.min.x + rc, rect.max.y - rc), 0.5),
        (DVec2::new(rect.min.x + rc, rect.min.y + rc), 1.0),
    ];
    let mut out = Vec::with_capacity(4 * (CORNER_STEPS + 1));
    for (c, start) in centers {
        for i in 0..=CORNER_STEPS {
            let a = (start + 0.5 * i as f64 / CORNER_STEPS as f64) * std::f64::consts::PI;
            out.push(c + DVec2::new(a.cos(), a.sin()) * rc);
        }
    }
    out
}

/// What a view is clipped to: its crop rectangle, or a polygon (an edited
/// crop, or the rectangle turned), split into convex parts to clip fills.
pub(crate) enum Clip {
    Rect(CropBox),
    Poly { pts: Vec<DVec2>, parts: Vec<Vec<DVec2>>, bounds: CropBox },
}

impl Clip {
    /// The crop `rect`, or `region` when the view has one.
    pub(crate) fn new(rect: CropBox, region: Option<Vec<DVec2>>) -> Clip {
        let Some(pts) = region.filter(|r| r.len() >= 3) else { return Clip::Rect(rect) };
        let pts = cc_geom::polygon::ccw(&pts);
        let parts = if is_convex(&pts) {
            vec![pts.clone()]
        } else {
            cc_geom::polygon::triangulate(&pts)
                .into_iter()
                .map(|t| cc_geom::polygon::ccw(&[pts[t[0]], pts[t[1]], pts[t[2]]]))
                .collect()
        };
        let (lo, hi) = pts.iter().fold((pts[0], pts[0]), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
        Clip::Poly { pts, parts, bounds: CropBox { min: lo, max: hi } }
    }

    /// The annotation crop of a view with `settings` and crop `rect` at
    /// 1:`scale`, when it has one (turned with the view).
    pub(crate) fn annotation(settings: &cc_core::CropSettings, rect: CropBox, scale: u32) -> Option<Clip> {
        let a = settings.annotation_rect(rect, scale)?;
        Some(if settings.is_turned() { Clip::new(a, settings.annotation_region(rect, scale)) } else { Clip::Rect(a) })
    }

    pub(crate) fn contains(&self, p: DVec2) -> bool {
        match self {
            Clip::Rect(r) => r.contains(p),
            Clip::Poly { pts, .. } => cc_geom::polygon::contains(pts, p),
        }
    }

    /// Whether `p` lies in it, its sides included.
    fn holds(&self, p: DVec2) -> bool {
        match self {
            Clip::Rect(r) => within(*r, p),
            Clip::Poly { .. } => self.contains(p),
        }
    }

    /// The rectangle around it.
    pub(crate) fn bounds(&self) -> CropBox {
        match self {
            Clip::Rect(r) => *r,
            Clip::Poly { bounds, .. } => *bounds,
        }
    }

    /// The outline, counter-clockwise.
    pub(crate) fn outline(&self) -> Vec<DVec2> {
        match self {
            Clip::Rect(r) => r.corners().to_vec(),
            Clip::Poly { pts, .. } => pts.clone(),
        }
    }

    /// One primitive clipped to it: what is left, maybe in pieces.
    fn clip(&self, prim: Prim, out: &mut Vec<Prim>) -> usize {
        let (pts, parts) = match self {
            Clip::Rect(r) => return clip(prim, *r).map(|p| out.push(p)).map_or(0, |_| 1),
            Clip::Poly { pts, parts, .. } => (pts, parts),
        };
        let before = out.len();
        match prim {
            Prim::Line { a, b, style, element, pen } => {
                let d = b - a;
                for (t0, t1) in cc_geom::polygon::clip_line(pts, a, d) {
                    let (t0, t1) = (t0.max(0.0), t1.min(1.0));
                    if t1 - t0 > 1e-12 && d.length() * (t1 - t0) > 1e-7 {
                        out.push(Prim::Line { a: a + d * t0, b: a + d * t1, style, element, pen });
                    }
                }
            }
            Prim::Fill { pts: fill, color, element, cut } => {
                for part in parts {
                    let piece = crate::projected::clip_convex(&fill, part);
                    if piece.len() >= 3 {
                        out.push(Prim::Fill { pts: piece, color, element, cut });
                    }
                }
            }
            Prim::Text { pos, .. } => {
                if self.contains(pos) {
                    out.push(prim);
                }
            }
            Prim::Image { origin, u, v, .. } => {
                if self.contains(origin + (u + v) * 0.5) {
                    out.push(prim);
                }
            }
        }
        out.len() - before
    }
}

/// Every corner turns the same way.
fn is_convex(pts: &[DVec2]) -> bool {
    let n = pts.len();
    (0..n).all(|i| (pts[(i + 1) % n] - pts[i]).perp_dot(pts[(i + 2) % n] - pts[(i + 1) % n]) >= -1e-12)
}

/// Crop the drawing of `view` to `clip`: lines and fills of the model, and
/// the detail items the view owns (detail lines, filled and masking
/// regions, detail components, imported CAD), are clipped to it, texts and
/// pictures outside it dropped; the annotations the view owns (notes,
/// dimensions, level marks, bar tags) are kept whole.
///
/// With an annotation crop `annotation` (a rectangle around the crop, turned
/// with the view), the
/// annotations are measured against it instead: texts and annotation lines
/// (marks, leaders, level lines) are clipped to it, the annotations the
/// view owns are kept whole when they lie within it and dropped whole
/// otherwise, and tags, marks, bubbles and level heads are kept within it.
/// The model and the detail items are still clipped at the crop.
pub(crate) fn crop(d: &mut Drawing2D, project: &Project, view: ViewId, clip: &Clip, annotation: Option<&Clip>) {
    let (mut owned, mut detail) = (BTreeSet::new(), BTreeSet::new());
    for e in project.elements.values().filter(|e| e.owner_view() == Some(view)) {
        if is_detail_item(e) {
            detail.insert(e.id);
        } else {
            owned.insert(e.id);
        }
    }
    // With an annotation crop: the owned elements that reach outside it.
    let outside: BTreeSet<ElementId> = match annotation {
        Some(a) => d
            .prims
            .iter()
            .filter_map(|p| p.element().filter(|e| owned.contains(e)).map(|e| (e, p)))
            .filter(|(_, p)| !prim_points(p).iter().all(|q| a.holds(*q)))
            .map(|(e, _)| e)
            .collect(),
        None => BTreeSet::new(),
    };
    let mut under = 0;
    let mut out = Vec::with_capacity(d.prims.len());
    for (i, prim) in std::mem::take(&mut d.prims).into_iter().enumerate() {
        let own = prim.element().filter(|e| owned.contains(e));
        let is_detail = prim.element().is_some_and(|e| detail.contains(&e));
        let kept = match (own, annotation) {
            _ if is_detail => clip.clip(prim, &mut out),
            (Some(e), Some(_)) => {
                if outside.contains(&e) {
                    0
                } else {
                    out.push(prim);
                    1
                }
            }
            (Some(_), None) => {
                out.push(prim);
                1
            }
            (None, Some(a)) if is_annotation(&prim) => a.clip(prim, &mut out),
            (None, _) => clip.clip(prim, &mut out),
        };
        if i < d.underlay {
            under += kept;
        }
    }
    d.prims = out;
    d.underlay = under;
    let keep = |p: DVec2| annotation.map_or_else(|| clip.contains(p), |a| a.contains(p));
    let span = annotation.map_or_else(|| clip.bounds(), Clip::bounds);
    d.tags.retain(|t| keep(t.center));
    d.fitting_tags.retain(|t| keep(t.tag.center));
    d.marks.retain(|m| keep(m.center));
    d.bubbles.retain(|b| keep(b.center));
    d.levels.retain(|l| span.min.y <= l.a.y && l.a.y <= span.max.y);
    for l in &mut d.levels {
        // The line ends where it is drawn to.
        l.a.x = l.a.x.max(span.min.x).min(span.max.x);
        l.b.x = l.b.x.max(span.min.x).min(span.max.x);
        l.heads.retain(|h| keep(h.point));
    }
    for sections in [&mut d.sections, &mut d.hidden_sections] {
        sections.retain(|s| keep(s.start) || keep(s.end));
    }
    d.callouts.retain(|c| keep(c.tag) || keep(c.rect.min) || keep(c.rect.max));
}

/// Pen of a crop boundary put on paper, millimeters.
const BOUNDARY_PEN_MM: f64 = 0.25;

/// The crop's boundary as lines of the drawing (for sheets and exports that
/// ask for it): the crop solid, the annotation crop dashed outside it.
pub(crate) fn boundary(d: &mut Drawing2D, outline: &[DVec2], annotation: Option<&Clip>) {
    let solid = Pen { weight: Some(BOUNDARY_PEN_MM), ..Default::default() };
    let dashed = Pen { pattern: Some(cc_core::LinePattern::Dash), ..solid };
    let rect = annotation.map(Clip::outline);
    for (c, pen) in [(Some(outline.to_vec()), solid), (rect, dashed)] {
        let Some(c) = c else { continue };
        for i in 0..c.len() {
            d.prims.push(Prim::Line {
                a: c[i],
                b: c[(i + 1) % c.len()],
                style: LineStyle::Annotation,
                element: None,
                pen: Some(pen),
            });
        }
    }
}

/// A detail item: drawn in the view like the model is, so the crop clips it
/// (as opposed to the view's annotations).
fn is_detail_item(e: &cc_core::Element) -> bool {
    use cc_core::ElementKind as K;
    matches!(
        e.kind,
        K::DetailLine(_) | K::FilledRegion(_) | K::MaskingRegion(_) | K::DetailComponent(_) | K::CadImport(_)
    )
}

/// Whether a primitive not owned by the view is an annotation the
/// annotation crop measures (texts, and lines drawn as annotation: marks,
/// leaders, level lines), not the model.
fn is_annotation(prim: &Prim) -> bool {
    matches!(prim, Prim::Text { .. } | Prim::Line { style: LineStyle::Annotation, .. })
}

/// The points a primitive is drawn through (a text's anchor).
fn prim_points(prim: &Prim) -> Vec<DVec2> {
    match prim {
        Prim::Line { a, b, .. } => vec![*a, *b],
        Prim::Fill { pts, .. } => pts.clone(),
        Prim::Text { pos, .. } => vec![*pos],
        Prim::Image { origin, u, v, .. } => Prim::image_corners(*origin, *u, *v).to_vec(),
    }
}

/// `p` within `rect`, give or take rounding.
fn within(rect: CropBox, p: DVec2) -> bool {
    let tol = DVec2::splat(1e-9);
    p.cmpge(rect.min - tol).all() && p.cmple(rect.max + tol).all()
}

/// One primitive clipped to `rect` (`None` when nothing of it is left).
fn clip(prim: Prim, rect: CropBox) -> Option<Prim> {
    match prim {
        Prim::Line { a, b, style, element, pen } => {
            let (a, b) = clip_segment(a, b, rect)?;
            Some(Prim::Line { a, b, style, element, pen })
        }
        Prim::Fill { pts, color, element, cut } => {
            let pts = clip_polygon(&pts, rect);
            (pts.len() >= 3).then_some(Prim::Fill { pts, color, element, cut })
        }
        Prim::Text { pos, .. } => rect.contains(pos).then_some(prim),
        Prim::Image { origin, u, v, .. } => rect.contains(origin + (u + v) * 0.5).then_some(prim),
    }
}

/// The part of segment `a`–`b` inside `rect` (Liang–Barsky).
fn clip_segment(a: DVec2, b: DVec2, rect: CropBox) -> Option<(DVec2, DVec2)> {
    let d = b - a;
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [(-d.x, a.x - rect.min.x), (d.x, rect.max.x - a.x), (-d.y, a.y - rect.min.y), (d.y, rect.max.y - a.y)]
    {
        if p.abs() < 1e-15 {
            if q < 0.0 {
                return None;
            }
            continue;
        }
        let t = q / p;
        if p < 0.0 {
            t0 = t0.max(t);
        } else {
            t1 = t1.min(t);
        }
        if t0 > t1 {
            return None;
        }
    }
    let (p0, p1) = (a + d * t0, a + d * t1);
    (p0.distance_squared(p1) > 1e-14).then_some((p0, p1))
}

/// A polygon clipped to `rect` (Sutherland–Hodgman: a convex clip region
/// keeps any polygon's area exactly; concave parts may leave zero-width
/// bridges along the sides, which fill nothing).
fn clip_polygon(pts: &[DVec2], rect: CropBox) -> Vec<DVec2> {
    let mut poly = pts.to_vec();
    let edges: [fn(DVec2, &CropBox) -> f64; 4] =
        [|p, r| p.x - r.min.x, |p, r| r.max.x - p.x, |p, r| p.y - r.min.y, |p, r| r.max.y - p.y];
    for inside in edges {
        if poly.is_empty() {
            break;
        }
        let mut next = Vec::with_capacity(poly.len() + 4);
        for i in 0..poly.len() {
            let (cur, prev) = (poly[i], poly[(i + poly.len() - 1) % poly.len()]);
            let (dc, dp) = (inside(cur, &rect), inside(prev, &rect));
            if dc >= 0.0 {
                if dp < 0.0 {
                    next.push(prev + (cur - prev) * (dp / (dp - dc)));
                }
                next.push(cur);
            } else if dp >= 0.0 {
                next.push(prev + (cur - prev) * (dp / (dp - dc)));
            }
        }
        poly = next;
    }
    poly
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit() -> CropBox {
        CropBox::new(DVec2::ZERO, DVec2::ONE)
    }

    #[test]
    fn segments_clip_to_the_box() {
        let (a, b) = clip_segment(DVec2::new(-1.0, 0.5), DVec2::new(2.0, 0.5), unit()).unwrap();
        assert!(a.distance(DVec2::new(0.0, 0.5)) < 1e-12 && b.distance(DVec2::new(1.0, 0.5)) < 1e-12);
        assert!(clip_segment(DVec2::new(-1.0, 2.0), DVec2::new(2.0, 2.0), unit()).is_none());
        assert!(clip_segment(DVec2::new(2.0, 0.0), DVec2::new(2.0, 1.0), unit()).is_none());
    }

    #[test]
    fn polygons_clip_to_the_box() {
        let square = [DVec2::new(-1.0, -1.0), DVec2::new(0.5, -1.0), DVec2::new(0.5, 0.5), DVec2::new(-1.0, 0.5)];
        let clipped = clip_polygon(&square, unit());
        let area = cc_core::mass::area(&clipped);
        assert!((area - 0.25).abs() < 1e-12, "{area}");
        let outside = [DVec2::new(2.0, 2.0), DVec2::new(3.0, 2.0), DVec2::new(3.0, 3.0)];
        assert!(clip_polygon(&outside, unit()).len() < 3);
    }

    /// A model line, an annotation line and a text just outside a 1 m crop.
    fn edge_drawing() -> Drawing2D {
        let mut d = Drawing2D::default();
        d.line(DVec2::new(-1.0, 0.5), DVec2::new(2.0, 0.5), LineStyle::Cut, None);
        d.line(DVec2::new(0.5, 0.5), DVec2::new(1.2, 0.5), LineStyle::Annotation, None);
        d.text_at(DVec2::new(1.1, 0.5), "Tag", 2.5, Anchor::LeftBottom, 0.0);
        d
    }

    fn line_extent(d: &Drawing2D, style: LineStyle) -> f64 {
        d.prims
            .iter()
            .filter_map(|p| match p {
                Prim::Line { a, b, style: s, .. } if *s == style => Some(a.x.max(b.x)),
                _ => None,
            })
            .fold(f64::NEG_INFINITY, f64::max)
    }

    #[test]
    fn without_an_annotation_crop_everything_stops_at_the_crop() {
        let p = Project::empty();
        let mut d = edge_drawing();
        crop(&mut d, &p, ViewId(1), &Clip::Rect(unit()), None);
        assert!((line_extent(&d, LineStyle::Cut) - 1.0).abs() < 1e-12);
        assert!((line_extent(&d, LineStyle::Annotation) - 1.0).abs() < 1e-12);
        assert!(!d.prims.iter().any(|p| matches!(p, Prim::Text { .. })), "the text outside is dropped");
    }

    #[test]
    fn the_annotation_crop_keeps_annotations_the_crop_cuts() {
        let p = Project::empty();
        let mut d = edge_drawing();
        let annotation = CropBox::new(DVec2::splat(-0.5), DVec2::splat(1.5));
        crop(&mut d, &p, ViewId(1), &Clip::Rect(unit()), Some(&Clip::Rect(annotation)));
        // The model still stops at the crop...
        assert!((line_extent(&d, LineStyle::Cut) - 1.0).abs() < 1e-12);
        // ...while the annotations near its edge stay.
        assert!((line_extent(&d, LineStyle::Annotation) - 1.2).abs() < 1e-12);
        assert!(d.prims.iter().any(|p| matches!(p, Prim::Text { .. })));
        // Beyond the annotation crop they go too.
        let mut far = edge_drawing();
        let tight = CropBox::new(DVec2::splat(-0.1), DVec2::splat(1.05));
        crop(&mut far, &p, ViewId(1), &Clip::Rect(unit()), Some(&Clip::Rect(tight)));
        assert!((line_extent(&far, LineStyle::Annotation) - 1.05).abs() < 1e-12);
        assert!(!far.prims.iter().any(|p| matches!(p, Prim::Text { .. })));
    }

    /// A level line cut at the crop ends there, where its grip is.
    #[test]
    fn level_lines_end_at_the_crop() {
        let mut d = Drawing2D::default();
        let (a, b) = (DVec2::new(-1.0, 0.5), DVec2::new(0.8, 0.5));
        d.levels.push(crate::LevelHandle { level: cc_core::LevelId(1), a, b, heads: Vec::new() });
        crop(&mut d, &Project::empty(), ViewId(1), &Clip::Rect(unit()), None);
        assert_eq!((d.levels[0].a.x, d.levels[0].b.x), (0.0, 0.8));
    }

    #[test]
    fn the_printed_boundary_is_four_lines_and_four_dashed_ones() {
        let mut d = Drawing2D::default();
        boundary(&mut d, &unit().corners(), None);
        assert_eq!(d.prims.len(), 4);
        boundary(&mut d, &unit().corners(), Some(&Clip::Rect(CropBox::new(DVec2::splat(-1.0), DVec2::splat(2.0)))));
        let dashed = d
            .prims
            .iter()
            .filter(|p| {
                matches!(p, Prim::Line { pen: Some(Pen { pattern: Some(cc_core::LinePattern::Dash), .. }), .. })
            })
            .count();
        assert_eq!((d.prims.len(), dashed), (12, 4));
    }

    #[test]
    fn rounded_outlines_stay_in_the_box() {
        let pts = rounded(CropBox::new(DVec2::ZERO, DVec2::new(2.0, 1.0)), 0.2);
        assert_eq!(pts.len(), 4 * (CORNER_STEPS + 1));
        assert!(pts.iter().all(|p| p.x > -1e-9 && p.x < 2.0 + 1e-9 && p.y > -1e-9 && p.y < 1.0 + 1e-9));
    }

    #[test]
    fn a_concave_crop_cuts_lines_into_pieces_and_keeps_fills_inside() {
        // An L: the unit square's top right quarter is cut away.
        let l = vec![
            DVec2::ZERO,
            DVec2::new(1.0, 0.0),
            DVec2::new(1.0, 0.5),
            DVec2::new(0.5, 0.5),
            DVec2::new(0.5, 1.0),
            DVec2::new(0.0, 1.0),
        ];
        let clip = Clip::new(unit(), Some(l));
        let mut out = Vec::new();
        // A line at y = 0.75 crosses only the left arm.
        let line = |a: DVec2, b: DVec2| Prim::Line { a, b, style: LineStyle::Cut, element: None, pen: None };
        clip.clip(line(DVec2::new(-1.0, 0.75), DVec2::new(2.0, 0.75)), &mut out);
        assert_eq!(out.len(), 1);
        let Prim::Line { a, b, .. } = out[0] else { panic!() };
        assert!(a.distance(DVec2::new(0.0, 0.75)) < 1e-9 && b.distance(DVec2::new(0.5, 0.75)) < 1e-9);
        // A fill over everything keeps the L's area.
        out.clear();
        let big = vec![DVec2::splat(-1.0), DVec2::new(2.0, -1.0), DVec2::splat(2.0), DVec2::new(-1.0, 2.0)];
        clip.clip(Prim::Fill { pts: big, color: [0, 0, 0, 255], element: None, cut: false }, &mut out);
        let area: f64 = out
            .iter()
            .map(|p| match p {
                Prim::Fill { pts, .. } => cc_geom::polygon::area(pts),
                _ => 0.0,
            })
            .sum();
        assert!((area - 0.75).abs() < 1e-9, "{area}");
        assert!(clip.contains(DVec2::new(0.25, 0.75)) && !clip.contains(DVec2::new(0.75, 0.75)));
        assert_eq!(clip.bounds(), unit());
    }

    #[test]
    fn a_turned_crop_clips_to_the_turned_rectangle() {
        let settings = cc_core::CropSettings { rotation: 45.0, ..Default::default() };
        let rect = CropBox::new(DVec2::splat(-1.0), DVec2::splat(1.0));
        let clip = Clip::new(rect, settings.region(rect));
        // The corner of the square is cut off; the diamond reaches √2 along the axes.
        assert!(!clip.contains(DVec2::new(0.95, 0.95)));
        assert!(clip.contains(DVec2::new(1.3, 0.0)));
        let b = clip.bounds();
        assert!((b.max.x - 2f64.sqrt()).abs() < 1e-9);
    }
}
