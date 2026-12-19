//! Trim, extend, split and offset in an elevation or a section: a linear
//! element of the model is taken by its line as the view shows it (a
//! [`Strand`]), edited there as a sketch curve, and the part left is put
//! back on the element. The app previews with the same functions, and picks
//! the end of a wall or beam that joins with [`join_end`].

use super::modify::{MIN_ALIGNED_HEIGHT, level, lifted, raised, upright};
use super::{created, edit};
use crate::error::{EngineError, Result};
use crate::refs::{self, Point, point};
use crate::session::Session;
use crate::t;
use cc_core::sketch::SketchCurve;
use cc_core::wall_ops::{EditError, Path};
use cc_core::{Element, ElementId, ElementKind, PlanTransform, Project, Projection, ViewId, sketch_edit};
use cc_views::{Drawing2D, Prim};
use glam::DVec2;
use serde_json::Value;
use std::collections::BTreeSet;

/// Shares of a line nearer than this to an end are the end.
const END: f64 = 1e-9;

/// The line of an element of the model, in plan and elevation, and where a
/// view shows it.
#[derive(Debug, Clone, Copy)]
struct Strand {
    from: (DVec2, f64),
    to: (DVec2, f64),
    frame: Projection,
    /// It goes up the element (a column, a wall by its height).
    up: bool,
}

impl Strand {
    /// The line of `element`; `None` for what has none or is seen end on.
    /// A wall seen end on goes by its height, another by its length, or as `up` says.
    fn of(p: &Project, element: &Element, frame: Projection, up: Option<bool>) -> Option<Self> {
        let base = p.level_elevation(element.level);
        let (from, to, up) = match &element.kind {
            ElementKind::Beam(b) if b.arc().is_none() => {
                ((b.start, base + b.top_offset), (b.end, base + b.end_offset.unwrap_or(b.top_offset)), false)
            }
            ElementKind::Pipe(r) | ElementKind::Conduit(r) | ElementKind::CableTray(r) => {
                ((r.start, base + r.start_offset), (r.end, base + r.end_offset), false)
            }
            ElementKind::Sweep(s) if !s.closed && s.bulge(0) == 0.0 => {
                let [a, b] = s.path[..] else { return None };
                ((a, base + s.base_offset), (b, base + s.base_offset), false)
            }
            ElementKind::Column(c) => {
                let (lo, hi) = p.column_span(element, c);
                ((c.position, lo), (c.position, hi), true)
            }
            ElementKind::Wall(w) => {
                let (lo, hi) = (p.wall_base_z(element, w), p.wall_top_z(element, w));
                let run = w.end - w.start;
                let end_on = !w.is_curved() && run.dot(frame.right).abs() < 0.01 * run.length();
                if up.unwrap_or(end_on) {
                    let (a, b) = p.wall_axis(element, w);
                    let middle = (a + b) * 0.5;
                    ((middle, lo), (middle, hi), true)
                } else if w.is_curved() {
                    return None;
                } else {
                    ((w.start, (lo + hi) * 0.5), (w.end, (lo + hi) * 0.5), false)
                }
            }
            _ => return None,
        };
        let strand = Self { from, to, frame, up };
        let (a, b) = strand.ends();
        (a.distance(b) >= 0.01 * strand.length() && a.distance(b) > 1e-6).then_some(strand)
    }

    /// Its ends in the view.
    fn ends(&self) -> (DVec2, DVec2) {
        (self.frame.project(self.from.0, self.from.1), self.frame.project(self.to.0, self.to.1))
    }

    /// Its true length.
    fn length(&self) -> f64 {
        self.from.0.distance(self.to.0).hypot(self.to.1 - self.from.1)
    }

    fn curve(&self) -> SketchCurve {
        let (a, b) = self.ends();
        SketchCurve::Line { a, b }
    }

    /// The point at share `t` of it: 0 at the start, 1 at the end, beyond them where it runs on.
    fn at(&self, t: f64) -> (DVec2, f64) {
        (self.from.0 + (self.to.0 - self.from.0) * t, self.from.1 + (self.to.1 - self.from.1) * t)
    }

    /// The share where point `q` of the view lies along it.
    fn share(&self, q: DVec2) -> f64 {
        let (a, b) = self.ends();
        let t = (q - a).dot(b - a) / a.distance_squared(b);
        let end = [0.0, 1.0].into_iter().find(|end| (t - end).abs() < END);
        end.unwrap_or(t)
    }

    /// `kind` with its line from share `t0` to `t1` of this one; `None`
    /// where its height is not its own (a wall with a profile, a top
    /// attached to a roof). Not for a wall by its length.
    fn cut(&self, kind: &ElementKind, t0: f64, t1: f64) -> Option<ElementKind> {
        let ((a, za), (b, zb)) = (self.at(t0), self.at(t1));
        let (da, db) = (za - self.from.1, zb - self.to.1);
        let mut kind = kind.clone();
        match &mut kind {
            ElementKind::Beam(x) => {
                (x.start, x.end) = (a, b);
                x.top_offset += da;
                if let Some(end) = &mut x.end_offset {
                    *end += db;
                }
            }
            ElementKind::Pipe(r) | ElementKind::Conduit(r) | ElementKind::CableTray(r) => {
                (r.start, r.end) = (a, b);
                r.start_offset += da;
                r.end_offset += db;
            }
            ElementKind::Sweep(s) => s.path = vec![a, b],
            ElementKind::Column(_) | ElementKind::Wall(_) if self.up => {
                if da != 0.0 {
                    kind = raised(&kind, false, da)?;
                }
                if db != 0.0 {
                    kind = raised(&kind, true, db)?;
                }
            }
            _ => return None,
        }
        Some(kind)
    }

    /// Whether the part between the shares is long enough to be one.
    fn enough(&self, t0: f64, t1: f64) -> bool {
        (t1 - t0) * self.length() >= if self.up { MIN_ALIGNED_HEIGHT } else { 1e-3 }
    }
}

fn refused() -> EngineError {
    EngineError::rejected(t!("msg-view-line"))
}

/// The elevation or section `view` is and how it shows the model; `None` for a view the
/// commands take in its own coordinates (a plan, a drafting view).
pub(super) fn projected(s: &Session, view: Option<&refs::Ref>) -> Result<Option<(ViewId, Projection)>> {
    let Some(view) = view else { return Ok(None) };
    let id = refs::view(s.project(), view)?;
    Ok(s.project().view(id).and_then(|v| v.projection()).map(|frame| (id, frame)))
}

fn element(p: &Project, id: ElementId) -> Result<&Element> {
    p.element(id).ok_or_else(|| EngineError::not_found("element"))
}

/// The curve of `id` when it is a detail line that view `view` holds.
fn detail(p: &Project, view: ViewId, id: ElementId) -> Option<SketchCurve> {
    match &p.element(id)?.kind {
        ElementKind::DetailLine(l) if l.view == view => Some(l.curve.clone()),
        _ => None,
    }
}

fn line_ends(c: &SketchCurve) -> Option<(DVec2, DVec2)> {
    match c {
        SketchCurve::Line { a, b } => Some((*a, *b)),
        _ => None,
    }
}

/// `trim_extend` in a view: to the line drawn of the reference nearest to its pick.
pub(super) fn trim(
    s: &mut Session,
    (view, frame): (ViewId, Projection),
    id: ElementId,
    pick: DVec2,
    reference: ElementId,
    reference_pick: Option<Point>,
) -> Result<Value> {
    let boundary = match detail(s.project(), view, reference) {
        Some(curve) => curve,
        None => {
            let at = reference_pick.ok_or_else(|| EngineError::invalid("trimming in a view needs reference_pick"))?;
            let at = point(at)?;
            let drawing = s.drawing(view).ok_or_else(|| EngineError::not_found("view"))?;
            match crate::align::in_view(s.project(), &drawing, reference, at).map(|l| l.path) {
                Some(Path::Line(a, b)) => SketchCurve::Line { a, b },
                _ => return Err(EngineError::invalid(format!("element {} is not drawn in the view", reference.0))),
            }
        }
    };
    if detail(s.project(), view, id).is_some() {
        edit(s, t!("tx-trim"), |e| Ok(e.trim_detail(id, pick, &boundary)?))?;
        return Ok(created(s, id));
    }
    let x = element(s.project(), id)?;
    let onto = line_ends(&boundary);
    let up = match &x.kind {
        // A level line cuts a wall's height, a plumb one its length.
        ElementKind::Wall(_) if onto.is_some_and(|(a, b)| level(a, b)) => Some(true),
        ElementKind::Wall(_) if onto.is_some_and(|(a, b)| upright(a, b)) => Some(false),
        _ => None,
    };
    let strand = Strand::of(s.project(), x, frame, up).ok_or_else(refused)?;
    if matches!(x.kind, ElementKind::Wall(_)) && !strand.up && up.is_none() {
        return Err(refused());
    }
    let line = strand.curve();
    if sketch_edit::crossings(&line, &boundary).is_empty() {
        return Err(EditError::Parallel.into());
    }
    let part = sketch_edit::trim_extend(&line, pick, &boundary).ok_or(EditError::Degenerate)?;
    let change = change(x, &strand, &part)?;
    edit(s, t!("tx-trim"), |e| change.apply(e, id))?;
    Ok(created(s, id))
}

/// What a trim does to an element.
enum Change {
    Kind(Box<ElementKind>),
    /// The ends of a wall that move; its openings keep their places.
    Ends([Option<DVec2>; 2]),
}

impl Change {
    fn apply(self, e: &mut cc_core::EditCtx<'_>, id: ElementId) -> Result<()> {
        match self {
            Change::Kind(kind) => {
                e.element_mut(id).ok_or_else(|| EngineError::not_found("element"))?.kind = *kind;
            }
            Change::Ends(ends) => {
                for (start, to) in [true, false].into_iter().zip(ends) {
                    if let Some(to) = to {
                        e.move_endpoint_alone(id, start, to)?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// The change that leaves `part` of `element`'s line `strand`.
fn change(element: &Element, strand: &Strand, part: &SketchCurve) -> Result<Change> {
    let (a, b) = line_ends(part).ok_or(EditError::Degenerate)?;
    let (t0, t1) = (strand.share(a), strand.share(b));
    if !strand.enough(t0, t1) {
        return Err(EditError::Degenerate.into());
    }
    if matches!(element.kind, ElementKind::Wall(_)) && !strand.up {
        let end = |t: f64, was: f64| (t != was).then(|| strand.at(t).0);
        return Ok(Change::Ends([end(t0, 0.0), end(t1, 1.0)]));
    }
    Ok(Change::Kind(Box::new(strand.cut(&element.kind, t0, t1).ok_or_else(refused)?)))
}

/// The line a corner is made with; none for a wall seen from its side, whose
/// length and height would both do.
fn corner_strand(p: &Project, element: &Element, frame: Projection) -> Option<Strand> {
    Strand::of(p, element, frame, None).filter(|s| s.up || !matches!(element.kind, ElementKind::Wall(_)))
}

/// `trim_corner` in a view: the lines the elements are placed by meet.
pub(super) fn corner(
    s: &mut Session,
    (view, frame): (ViewId, Projection),
    (a, pick_a): (ElementId, DVec2),
    (b, pick_b): (ElementId, DVec2),
) -> Result<()> {
    let p = s.project();
    if detail(p, view, a).is_some() || detail(p, view, b).is_some() {
        // Detail lines meet detail lines only.
        return edit(s, t!("tx-trim"), |e| Ok(e.trim_corner(a, pick_a, b, pick_b)?));
    }
    let (xa, xb) = (element(p, a)?, element(p, b)?);
    let sa = corner_strand(p, xa, frame).ok_or_else(refused)?;
    let sb = corner_strand(p, xb, frame).ok_or_else(refused)?;
    let (ca, cb) = (sa.curve(), sb.curve());
    if sketch_edit::crossings(&ca, &cb).is_empty() {
        return Err(EditError::Parallel.into());
    }
    let (na, nb) = sketch_edit::trim_corner(&ca, pick_a, &cb, pick_b).ok_or(EditError::Degenerate)?;
    let (na, nb) = (change(xa, &sa, &na)?, change(xb, &sb, &nb)?);
    edit(s, t!("tx-trim"), |e| {
        na.apply(e, a)?;
        nb.apply(e, b)
    })
}

/// Whether a wall can be split by its height: nothing in it or about it
/// depends on the whole of it.
fn splits_level(p: &Project, id: ElementId, w: &cc_core::Wall) -> bool {
    w.profile.is_none() && w.attach_top.is_none() && w.cross_section.is_vertical() && p.hosted_by(id).next().is_none()
}

/// The line `id` is split along in a view.
fn split_strand(p: &Project, id: ElementId, frame: Projection) -> Option<Strand> {
    let element = p.element(id)?;
    let strand = Strand::of(p, element, frame, None)?;
    let whole = matches!(&element.kind, ElementKind::Wall(w) if strand.up && !splits_level(p, id, w));
    (!whole).then_some(strand)
}

/// A copy of `id` of another `kind`.
fn duplicate(e: &mut cc_core::EditCtx<'_>, id: ElementId, kind: ElementKind) -> Result<ElementId> {
    let mut copy = e.project().element(id).cloned().ok_or_else(|| EngineError::not_found("element"))?;
    copy.id = ElementId(e.alloc_id());
    copy.uid = Default::default();
    copy.kind = kind;
    Ok(e.add_element(copy))
}

/// `element_split` in a view; returns the new element.
pub(super) fn split(
    s: &mut Session,
    (view, frame): (ViewId, Projection),
    id: ElementId,
    at: DVec2,
) -> Result<ElementId> {
    let p = s.project();
    if detail(p, view, id).is_some() {
        return edit(s, t!("tx-split"), |e| Ok(e.split(id, at)?));
    }
    let kind = element(p, id)?.kind.clone();
    let strand = split_strand(p, id, frame).ok_or_else(refused)?;
    let t = strand.share(at);
    if !strand.enough(0.0, t) || !strand.enough(t, 1.0) {
        return Err(EditError::Degenerate.into());
    }
    if matches!(kind, ElementKind::Wall(_) | ElementKind::Beam(_)) && !strand.up {
        let at = strand.at(t).0;
        return edit(s, t!("tx-split"), |e| Ok(e.split(id, at)?));
    }
    let before = strand.cut(&kind, 0.0, t).ok_or_else(refused)?;
    let after = strand.cut(&kind, t, 1.0).ok_or_else(refused)?;
    edit(s, t!("tx-split"), |e| {
        let new = duplicate(e, id, after)?;
        e.element_mut(id).ok_or_else(|| EngineError::not_found("element"))?.kind = before;
        Ok(new)
    })
}

/// `element_offset` in a view: the copy on the side of `toward`.
pub(super) fn offset(
    s: &mut Session,
    (view, frame): (ViewId, Projection),
    id: ElementId,
    distance: f64,
    toward: Option<Point>,
) -> Result<ElementId> {
    let toward = point(toward.ok_or_else(|| EngineError::invalid("an offset in a view needs toward"))?)?;
    let d = distance.abs();
    if d < 1e-6 {
        return Err(EditError::Degenerate.into());
    }
    if let Some(curve) = detail(s.project(), view, id) {
        let moved = sketch_edit::offset(&curve, d, toward).ok_or(EditError::Degenerate)?;
        let signed = if sketch_edit::offset_left(&curve, d) == Some(moved) { d } else { -d };
        return edit(s, t!("tx-offset"), |e| Ok(e.offset_copy(id, signed)?));
    }
    let drawing = s.drawing(view).ok_or_else(|| EngineError::not_found("view"))?;
    let delta = offset_delta(s.project(), &drawing, frame, id, d, toward).ok_or_else(refused)?;
    let kind = &element(s.project(), id)?.kind;
    let kind = if delta.y.abs() < 1e-9 { kind.clone() } else { lifted(kind, delta.y).ok_or_else(refused)? };
    let across = PlanTransform::translate(frame.right * delta.x);
    edit(s, t!("tx-offset"), |e| {
        let new = duplicate(e, id, kind)?;
        e.transform_elements(&[new], &across);
        Ok(new)
    })
}

/// Whether Trim/Extend (or, with `corner`, Trim/Extend to Corner) takes element `id` of the
/// model in a view.
pub fn trims(p: &Project, frame: Projection, id: ElementId, corner: bool) -> bool {
    p.element(id).is_some_and(|x| match &x.kind {
        _ if corner => corner_strand(p, x, frame).is_some(),
        ElementKind::Wall(_) => true,
        _ => Strand::of(p, x, frame, None).is_some(),
    })
}

/// Where a split of element `id` at point `at` of a view falls: the point, the direction of
/// the line there and the true distance from the element's start.
pub fn split_point(p: &Project, frame: Projection, id: ElementId, at: DVec2) -> Option<(DVec2, DVec2, f64)> {
    let strand = split_strand(p, id, frame)?;
    let t = strand.share(at).clamp(0.0, 1.0);
    let (a, b) = strand.ends();
    Some((a + (b - a) * t, (b - a).try_normalize()?, strand.length() * t))
}

/// The end of wall or beam `id` that point `at` of elevation or section `view` is nearest to:
/// whether it is the start, and where the view shows it (a wall's at the height of `at`). Seen
/// end on, it is the end that faces the view; `None` when a section cuts that end off, for
/// then neither is seen.
pub fn join_end(p: &Project, view: ViewId, id: ElementId, at: DVec2) -> Option<(bool, DVec2)> {
    let view = p.view(view)?;
    let frame = view.projection()?;
    let element = p.element(id)?;
    let base = p.level_elevation(element.level);
    let ends = match &element.kind {
        ElementKind::Wall(w) => {
            let z = at.y.clamp(p.wall_base_z(element, w), p.wall_top_z(element, w));
            [(w.start, z), (w.end, z)]
        }
        ElementKind::Beam(b) => [(b.start, base + b.top_offset), (b.end, base + b.end_offset.unwrap_or(b.top_offset))],
        _ => return None,
    };
    let [start, end] = ends.map(|(q, z)| frame.project(q, z));
    if (start.x - end.x).abs() >= (0.01 * ends[0].0.distance(ends[1].0)).max(1e-6) {
        let at_start = at.distance(start) <= at.distance(end);
        return Some((at_start, if at_start { start } else { end }));
    }
    // How far each end is along the look.
    let [a, b] = ends.map(|(q, _)| (q - frame.origin).dot(frame.right.perp()));
    let open = matches!(view.kind, cc_core::ViewKind::Elevation { .. });
    (open || a.min(b) >= -1e-6).then_some(if a <= b { (true, start) } else { (false, end) })
}

/// How far across a view and up a copy of element `id` goes that is offset by `distance` to
/// the side of `toward`: square to its line or, seen end on, away from its middle, level or
/// plumb. `None` for what has no offset.
pub fn offset_delta(
    p: &Project,
    drawing: &Drawing2D,
    frame: Projection,
    id: ElementId,
    distance: f64,
    toward: DVec2,
) -> Option<DVec2> {
    let element = p.element(id)?;
    let side = |v: f64| if v >= 0.0 { distance.abs() } else { -distance.abs() };
    if let Some(strand) = Strand::of(p, element, frame, None) {
        let (a, b) = strand.ends();
        let n = (b - a).try_normalize()?.perp();
        return Some(n * side((toward - a).dot(n)));
    }
    use ElementKind::*;
    let straight = |s: &cc_core::profile_sweep::Sweep| !s.closed && s.path.len() == 2 && s.bulge(0) == 0.0;
    if !(matches!(element.kind, Beam(_) | Wall(_) | Pipe(_) | Conduit(_) | CableTray(_))
        || matches!(&element.kind, Sweep(s) if straight(s)))
    {
        return None;
    }
    let ends = drawing.prims_of(&BTreeSet::from([id])).into_iter().filter_map(|i| match drawing.prims.get(i)? {
        Prim::Line { a, b, .. } => Some([*a, *b]),
        _ => None,
    });
    let (lo, hi) = ends.flatten().map(|q| (q, q)).reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))?;
    let from = (toward - (lo + hi) * 0.5) / ((hi - lo) * 0.5).max(DVec2::splat(1e-6));
    Some(if from.x.abs() > from.y.abs() { DVec2::new(side(from.x), 0.0) } else { DVec2::new(0.0, side(from.y)) })
}
