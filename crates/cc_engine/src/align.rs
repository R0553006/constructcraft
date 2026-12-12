//! The line Align takes of an element: the side, the line or the center
//! nearest to where it was clicked. The app previews the same line.

use cc_core::sketch::SketchCurve;
use cc_core::wall_ops::{Path, is_spline, path_of};
use cc_core::{ElementId, ElementKind, Project};
use cc_geom::ModelGeometry;
use cc_geom::polygon::closest_on_segment;
use cc_views::{Drawing2D, LineStyle, Prim};
use glam::DVec2;
use std::collections::BTreeSet;

/// How much of each end of a center line a click does not take (meters, at
/// most a quarter of it), so that the middle of a side stays the side's.
const INSET: f64 = 0.25;

type Segment = (DVec2, DVec2);

/// What Align takes of an element.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlignLine {
    pub path: Path,
    /// The middle of the element, not a side or a line of it.
    pub center: bool,
}

impl AlignLine {
    /// How far `p` is from it.
    pub fn distance(&self, p: DVec2) -> f64 {
        match self.path {
            Path::Line(a, b) => segment_distance((a, b), p),
            Path::Arc(arc) => {
                let (u, v) = arc.locate(p);
                let on = arc.point(u.clamp(0.0, arc.length()));
                if v.is_finite() { on.distance(p) } else { f64::INFINITY }
            }
        }
    }
}

fn segment_distance((a, b): Segment, p: DVec2) -> f64 {
    closest_on_segment(a, b, p).0.distance(p)
}

/// The line nearest to a point so far.
struct Nearest {
    at: DVec2,
    best: Option<(f64, Segment, bool)>,
}

impl Nearest {
    fn offer(&mut self, distance: f64, line: Segment, center: bool) {
        if distance.is_finite() && line.0.distance(line.1) > 1e-9 && self.best.is_none_or(|(d, ..)| distance < d) {
            self.best = Some((distance, line, center));
        }
    }

    fn side(&mut self, line: Segment) {
        self.offer(segment_distance(line, self.at), line, false);
    }

    fn center(&mut self, (a, b): Segment) {
        let inset = (b - a).normalize_or_zero() * INSET.min(a.distance(b) * 0.25);
        self.offer(segment_distance((a + inset, b - inset), self.at), (a, b), true);
    }

    fn found(self) -> Option<AlignLine> {
        self.best.map(|(_, (a, b), center)| AlignLine { path: Path::Line(a, b), center })
    }
}

/// The line of element `id` that Align uses when it is picked at `at` in
/// plan: a side (a wall's face, a column's side), its own line (grids,
/// separators, detail lines) or its center (a wall's middle, the two axes
/// of a column or a component, the middle of a door or window). An arc
/// wall gives its arc. With the `drawing` of the view, the lines drawn of
/// elements with no sides in plan (imported drawings, regions, property
/// lines) are taken too, and the sides and center of a picture.
pub fn in_plan(
    project: &Project,
    geom: &ModelGeometry,
    drawing: Option<&Drawing2D>,
    id: ElementId,
    at: DVec2,
) -> Option<AlignLine> {
    let element = project.element(id)?;
    if is_spline(element) {
        return None;
    }
    let path = path_of(element);
    if let Some(path @ Path::Arc(_)) = path {
        return Some(AlignLine { path, center: matches!(element.kind, ElementKind::Wall(_) | ElementKind::Beam(_)) });
    }
    let mut near = Nearest { at, best: None };
    let own = element.owner_view().is_some();
    let sides = if own { Vec::new() } else { geom.plan_edges(id) };
    for side in &sides {
        near.side(*side);
    }
    match &element.kind {
        ElementKind::Wall(_) | ElementKind::Beam(_) => {
            if let Some(Path::Line(a, b)) = path {
                near.center(middle(&sides, a, b).unwrap_or((a, b)));
            }
        }
        ElementKind::Pipe(run) | ElementKind::Conduit(run) | ElementKind::CableTray(run) => {
            near.center((run.start, run.end));
        }
        ElementKind::Door(h) | ElementKind::Window(h) | ElementKind::Niche(h) | ElementKind::WallOpening(h) => {
            let wall = project.element(h.host).filter(|e| !is_spline(e)).and_then(|e| e.as_wall());
            if let Some(w) = wall.filter(|w| w.arc().is_none()) {
                let dir = w.direction();
                let on = w.start + dir * h.offset;
                let across = sides.iter().flat_map(|s| [s.0, s.1]).map(|p| (p - on).dot(dir.perp()));
                let (lo, hi) = across.fold((-0.05_f64, 0.05_f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
                near.center((on + dir.perp() * lo, on + dir.perp() * hi));
            }
        }
        kind => {
            if let Some(x) = axis(kind, &sides) {
                for line in axes(sides.iter().flat_map(|s| [s.0, s.1]), x) {
                    near.center(line);
                }
            } else if let Some(Path::Line(a, b)) = path {
                near.side((a, b));
            }
        }
    }
    if near.best.is_none()
        && let Some(drawing) = drawing
    {
        drawn(&mut near, drawing, id, &element.kind);
    }
    near.found()
}

/// The line of element `id` that Align uses when it is picked at `at` in an
/// elevation or a section: a line drawn of it there, or its middle, across
/// or up.
pub fn in_view(project: &Project, drawing: &Drawing2D, id: ElementId, at: DVec2) -> Option<AlignLine> {
    let mut near = Nearest { at, best: None };
    drawn(&mut near, drawing, id, &project.element(id)?.kind);
    near.found()
}

/// The sides, lines and center of what `drawing` shows of element `id`.
fn drawn(near: &mut Nearest, drawing: &Drawing2D, id: ElementId, kind: &ElementKind) {
    let round = match kind {
        ElementKind::DetailLine(l) => !matches!(l.curve, SketchCurve::Line { .. } | SketchCurve::Arc { .. }),
        _ => false,
    };
    let mut bounds: Option<(DVec2, DVec2)> = None;
    let mut grow = |p: DVec2| bounds = Some(bounds.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))));
    for prim in drawing.prims_of(&BTreeSet::from([id])).into_iter().filter_map(|i| drawing.prims.get(i)) {
        match prim {
            Prim::Line { a, b, style, .. }
                if !matches!(style, LineStyle::Hatch | LineStyle::Annotation | LineStyle::Faint) =>
            {
                grow(*a);
                grow(*b);
                // The chords a circle is drawn with are not lines of it.
                if !round {
                    near.side((*a, *b));
                }
            }
            Prim::Fill { pts, .. } => pts.iter().copied().for_each(&mut grow),
            Prim::Image { origin, u, v, .. } => {
                let [a, b, c, d] = Prim::image_corners(*origin, *u, *v);
                for side in [(a, b), (b, c), (c, d), (d, a)] {
                    near.side(side);
                }
                near.center(((a + d) * 0.5, (b + c) * 0.5));
                near.center(((a + b) * 0.5, (c + d) * 0.5));
            }
            _ => {}
        }
    }
    if (round || has_center(kind))
        && let Some((lo, hi)) = bounds
    {
        for line in axes([lo, hi].into_iter(), DVec2::X) {
            near.center(line);
        }
    }
}

/// Whether an element is an object with a middle to align by, and not a
/// line, a surface or a note.
fn has_center(kind: &ElementKind) -> bool {
    use ElementKind::*;
    matches!(
        kind,
        Wall(_)
            | Door(_)
            | Window(_)
            | Niche(_)
            | WallOpening(_)
            | Column(_)
            | Beam(_)
            | Component(_)
            | Foundation(_)
            | Pile(_)
            | Mass(_)
            | Stair(_)
            | Pipe(_)
            | Conduit(_)
            | CableTray(_)
            | FilledRegion(_)
            | MaskingRegion(_)
            | DetailComponent(_)
    )
}

/// The direction of an object's own x axis in plan: as it is turned, else
/// along its longest side. `None` for what has no center to align by.
fn axis(kind: &ElementKind, sides: &[Segment]) -> Option<DVec2> {
    let turned = |deg: f64| Some(DVec2::from_angle(deg.to_radians()));
    match kind {
        ElementKind::Column(c) => turned(c.rotation_deg),
        ElementKind::Component(c) => turned(c.rotation_deg),
        ElementKind::Foundation(f) => match f.shape {
            cc_core::FoundationShape::Pad { rotation_deg, .. } => turned(rotation_deg),
            _ => longest(sides),
        },
        ElementKind::Pile(_) | ElementKind::Mass(_) | ElementKind::Stair(_) => longest(sides),
        _ => None,
    }
}

fn longest(sides: &[Segment]) -> Option<DVec2> {
    let side = sides.iter().max_by(|x, y| x.0.distance(x.1).total_cmp(&y.0.distance(y.1)))?;
    (side.1 - side.0).try_normalize()
}

/// The two center lines of the box around `points`, turned to lie along `x`.
fn axes(points: impl Iterator<Item = DVec2>, x: DVec2) -> Vec<Segment> {
    let y = x.perp();
    let local = points.map(|p| DVec2::new(p.dot(x), p.dot(y)));
    let Some((lo, hi)) = local.map(|p| (p, p)).reduce(|(a, b), (c, d)| (a.min(c), b.max(d))) else {
        return Vec::new();
    };
    let mid = (lo + hi) * 0.5;
    let at = |u: f64, v: f64| x * u + y * v;
    vec![(at(lo.x, mid.y), at(hi.x, mid.y)), (at(mid.x, lo.y), at(mid.x, hi.y))]
}

/// The line halfway between the faces of a wall or beam drawn from `a` to
/// `b` (which may be one of its faces: see [`cc_core::LocationLine`]).
fn middle(sides: &[Segment], a: DVec2, b: DVec2) -> Option<Segment> {
    let dir = (b - a).try_normalize()?;
    let n = dir.perp();
    let faces = sides.iter().filter(|(p, q)| (*q - *p).normalize_or_zero().dot(n).abs() < 1e-6);
    let offsets = faces.map(|(p, _)| (*p - a).dot(n));
    let (lo, hi) = offsets.map(|v| (v, v)).reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))?;
    let shift = n * ((lo + hi) * 0.5);
    Some((a + shift, b + shift))
}
