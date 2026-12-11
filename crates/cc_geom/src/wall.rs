use crate::polygon::line_intersect;
use crate::{Face, Solid};
use cc_core::arc::{ARC_STEP, Arc, segments};
use cc_core::layer_extent::Extent;
use cc_core::wall_profile::Chains;
use cc_core::wall_spline::WallPath;
use cc_core::{Category, ElementId};
use glam::{DVec2, DVec3};
use std::sync::Arc as Shared;

#[path = "wall_layers.rs"]
mod layers;
pub use layers::{Band, Lin};

/// A rectangular hole through a wall, in wall-local coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    pub element: ElementId,
    pub u0: f64,
    pub u1: f64,
    pub z0: f64,
    pub z1: f64,
    /// A wall opening (issue #567): a plain hole with no filling, which
    /// stands for itself in picking by the box it empties (see
    /// [`WallGeom::hole_solid`] and [`crate::ModelGeometry::pick_where`]).
    pub plain: bool,
}

/// A recess in one face of a wall (a niche): the wall is open from that
/// face `depth` in, between `u0` and `u1` along it and `z0` and `z1` in
/// height, and whole behind it. Unlike an [`Opening`] it does not split the
/// wall into columns: the wall stands there for joins, rooms and bars.
#[derive(Debug, Clone, PartialEq)]
pub struct Recess {
    pub element: ElementId,
    pub u0: f64,
    pub u1: f64,
    pub z0: f64,
    pub z1: f64,
    /// The face it is in: +1 the left one, -1 the right one.
    pub side: f64,
    pub depth: f64,
}

impl Recess {
    /// Offsets across a wall `half` thick of the face it opens and of its back.
    pub fn across(&self, half: f64) -> (f64, f64) {
        (self.side * half, self.side * (half - self.depth))
    }

    fn overlaps(&self, u: (f64, f64), z: (f64, f64)) -> bool {
        self.u0 < u.1 - 1e-9 && u.0 < self.u1 - 1e-9 && self.z0 < z.1 - 1e-9 && z.0 < self.z1 - 1e-9
    }
}

/// The least a recess leaves of its wall behind it, meters.
pub const RECESS_MIN_BACK: f64 = 0.01;

/// A vertical slice of a wall between opening boundaries.
///
/// Its footprint is a quad whose left (+v) edge spans `left` and right (-v)
/// edge spans `right` along the wall axis; end columns may be mitered.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub left: (f64, f64),
    pub right: (f64, f64),
    /// Solid z-intervals (absolute elevations), bottom to top.
    pub solid: Vec<(f64, f64)>,
}

impl Column {
    pub fn is_solid_at(&self, z: f64) -> bool {
        self.solid.iter().any(|&(a, b)| a <= z && z <= b)
    }

    pub fn top(&self) -> Option<f64> {
        self.solid.last().map(|s| s.1)
    }
}

/// Resolved wall geometry: frame, joins, openings and columns.
///
/// Wall-local coordinates are `u`, the distance along the body centerline
/// from its start, and `v`, the distance to its left. A straight wall's
/// frame is `origin`, `dir` and `normal`; an arc wall's centerline is `arc`
/// (`dir` and `normal` are then its frame at the start), and its faces and
/// layer boundaries are concentric arcs; a spline wall's centerline is
/// `spline`, a flattened curve (see [`cc_core::wall_spline`]: `u` runs
/// along its chords), and its faces and layer boundaries are the polylines
/// through the offsets of its stations.
#[derive(Debug, Clone)]
pub struct WallGeom {
    pub element: ElementId,
    pub origin: DVec2,
    pub dir: DVec2,
    /// Left normal (+v).
    pub normal: DVec2,
    pub length: f64,
    pub half: f64,
    pub base_z: f64,
    pub top_z: f64,
    /// Axial extents `(left, right)` of the start/end faces after joins.
    pub start_ext: (f64, f64),
    pub end_ext: (f64, f64),
    pub start_joined: bool,
    pub end_joined: bool,
    /// Where three or more walls meet at a point and no pair runs through,
    /// the polygon between their mitered ends that this wall's end carries
    /// past its cut: wall-local `(u, v)` points in outline order (from the
    /// left face's corner to the right face's at the start, the other way
    /// at the end; both corners left out). Usually empty.
    pub start_tip: Vec<DVec2>,
    pub end_tip: Vec<DVec2>,
    pub openings: Vec<Opening>,
    /// Recesses in its faces (niches), apart from each other and from the openings.
    pub recesses: Vec<Recess>,
    pub columns: Vec<Column>,
    /// Layer boundaries as `(v_from, v_to, material)`, from the left face inward.
    pub layers: Vec<(f64, f64, String)>,
    /// Stretches of a face where another wall meets it in a T, as
    /// `(side, u0, u1)` with side +1 for the left face and -1 for the right.
    pub face_gaps: Vec<(f64, f64, f64)>,
    /// Offsets `(left, right)` of the core's faces, when the type has a
    /// structure core with other layers beside it.
    pub core: Option<(f64, f64)>,
    /// At an end met in a T (`[start, end]`), where the core layers end
    /// instead: the `u` of the core's left and right faces, through the
    /// other wall's outer layers to its core.
    pub core_ends: [Option<(f64, f64)>; 2],
    /// Where the cores of walls met in a T pass through this wall's outer layers.
    pub layer_gaps: Vec<LayerGap>,
    /// The body centerline of an arc wall.
    pub arc: Option<Arc>,
    /// The body centerline of a spline wall, flattened.
    pub spline: Option<Shared<WallPath>>,
    /// A top that follows what the wall is attached to, or its elevation
    /// profile's top chain: segments `(u0, u1, z0, z1)` along the
    /// centerline, the top running straight from `z0` to `z1` (empty: the
    /// flat `top_z`).
    pub top_profile: Vec<(f64, f64, f64, f64)>,
    /// The bottom chain of an elevation profile, segments like
    /// `top_profile` (empty: the flat `base_z`).
    pub bottom_profile: Vec<(f64, f64, f64, f64)>,
    /// The wall's elevation profile (see [`cc_core::wall_profile`]) in
    /// absolute elevations: its body lies between the chains, from where
    /// they start to where they end along the centerline. `base_z` stays the
    /// wall's nominal base and `top_z` is the highest point of the top.
    pub profile: Option<Chains>,
    /// The panels and mullions of a curtain wall (its body instead of layers).
    pub curtain: Option<crate::curtain::CurtainGeom>,
    /// Each layer's own vertical extent (see [`cc_core::layer_extent`]), in
    /// the order of `layers`; empty when every layer spans the whole wall.
    /// With them the body is stepped across the wall ([`Self::bands`]).
    pub layer_extents: Vec<Extent>,
    /// A slanted wall's lean (see [`cc_core::wall_slant`]): how far its body
    /// moves along `normal` per meter above `base_z` (`tan` of the angle; 0
    /// upright). Everything else here describes the upright wall, which
    /// [`Self::to_solid`] shears; plans cut it where [`Self::at_height`] puts it.
    pub slant: f64,
    /// How each end (`[start, end]`) follows the wall it is joined to when
    /// one of the two leans (see [`EndPull`]); none for the other ends.
    pub end_pull: [EndPull; 2],
}

/// How an end of a wall slides along the wall, height by height, so that it
/// stays on the leaning face of the wall it is joined to (issue #625): a
/// slanted wall pulls the ends of the walls that meet it, and its own end
/// slides to stay on the face of a wall it meets askew. The corner is then
/// closed at every height, as it is at the base, where the join is resolved.
///
/// Above their bases the two walls' faces have moved `t (z - base)` along
/// their normals (`t` the tangent of each lean). The end goes where both
/// faces still meet, which from where the wall's own lean puts it is
/// `other (z - other_base) - own (z - base_z)` along its direction.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EndPull {
    /// The other wall's lean, per meter above its base, over the cosine
    /// between this wall's direction and the other's normal.
    pub other: f64,
    /// The heights the other wall leans over (its lean is held outside them).
    pub other_base: f64,
    pub other_top: f64,
    /// This wall's own lean seen across the other wall, per meter above its base.
    pub own: f64,
}

impl EndPull {
    pub fn is_none(&self) -> bool {
        self.other == 0.0 && self.own == 0.0
    }

    /// How far along the wall (toward its end) the end has slid at height
    /// `z`, for a wall whose base is at `base_z`.
    pub fn at(&self, z: f64, base_z: f64) -> f64 {
        if self.is_none() {
            return 0.0;
        }
        let top = self.other_top.max(self.other_base);
        let slide = self.other * (z.clamp(self.other_base, top) - self.other_base) - self.own * (z - base_z);
        if slide.is_finite() { slide } else { 0.0 }
    }

    /// The slide summed over the heights from `base_z` to `top_z` (an area:
    /// meters along the wall times meters of height). The slide runs
    /// straight between the heights where the other wall starts and stops
    /// leaning, so the sum is exact.
    pub fn over(&self, base_z: f64, top_z: f64) -> f64 {
        if self.is_none() || top_z.partial_cmp(&base_z) != Some(std::cmp::Ordering::Greater) {
            return 0.0;
        }
        let mut stops = vec![base_z, top_z];
        stops.extend([self.other_base, self.other_top].into_iter().filter(|z| *z > base_z && *z < top_z));
        stops.sort_by(f64::total_cmp);
        stops.windows(2).map(|w| 0.5 * (self.at(w[0], base_z) + self.at(w[1], base_z)) * (w[1] - w[0])).sum()
    }
}

/// Walls closer to parallel than this (the cosine between one's direction
/// and the other's normal) do not pull each other's ends: the end would run
/// away along the wall.
const MIN_PULL_COS: f64 = 0.2;

/// The pull on one end of `walls[me]` (`at_start` selects it), joined there
/// to `host` in a T or to the walls that end at the same point: `slants` are
/// the walls' leans (0 upright) and `heights` their bases and tops. None
/// when neither wall leans, or for curved walls. Among several walls at a
/// junction, a leaning one that crosses this wall most squarely pulls.
pub(crate) fn end_pull(
    walls: &[WallLine],
    me: usize,
    at_start: bool,
    host: Option<usize>,
    slants: &[f64],
    heights: &[(f64, f64)],
) -> EndPull {
    let none = EndPull::default();
    let straight = |w: &WallLine| w.bulge == 0.0 && w.path.is_none();
    let Some(a) = walls.get(me).filter(|a| straight(a)) else { return none };
    let own_slant = slants.get(me).copied().unwrap_or(0.0);
    let (dir, normal) = (a.chord_dir(), a.chord_dir().perp());
    let q = a.drawn[if at_start { 0 } else { 1 }];
    let meets = |b: &WallLine| {
        (b.drawn[0].distance(q) < JOIN_TOL && b.join_start) || (b.drawn[1].distance(q) < JOIN_TOL && b.join_end)
    };
    let mut best: Option<(bool, f64, EndPull)> = None;
    for (j, b) in walls.iter().enumerate() {
        let joined = match host {
            Some(h) => j == h,
            None => j != me && meets(b),
        };
        if !joined || j == me || !straight(b) {
            continue;
        }
        let other_slant = slants.get(j).copied().unwrap_or(0.0);
        if own_slant == 0.0 && other_slant == 0.0 {
            continue;
        }
        let other_normal = b.chord_dir().perp();
        let cos = dir.dot(other_normal);
        if cos.is_nan() || cos.abs() < MIN_PULL_COS {
            continue;
        }
        let (other_base, other_top) = heights.get(j).copied().unwrap_or_default();
        let pull = EndPull {
            other: other_slant / cos,
            other_base,
            other_top,
            own: own_slant * normal.dot(other_normal) / cos,
        };
        // A leaning neighbour first, then the squarest crossing.
        let rank = (other_slant != 0.0, cos.abs());
        if best.as_ref().is_none_or(|(leans, c, _)| rank > (*leans, *c)) {
            best = Some((rank.0, rank.1, pull));
        }
    }
    best.map_or(none, |(_, _, pull)| if pull.other.is_finite() && pull.own.is_finite() { pull } else { none })
}

/// Where the core of a wall met in a T runs through the outer layers of the
/// wall it meets (layer cleanup): those layers open between the core's faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerGap {
    /// Offsets of this wall's face and of its core's face on that side.
    pub v_face: f64,
    pub v_core: f64,
    /// Along this wall, where the joining core's faces cross the face and
    /// the core's face (each sorted).
    pub at_face: (f64, f64),
    pub at_core: (f64, f64),
    /// The cores are of one material: no line between them along the core's face.
    pub merge: bool,
}

impl LayerGap {
    /// The opening along the wall at offset `v`; `None` outside the outer layers.
    pub fn at(&self, v: f64) -> Option<(f64, f64)> {
        let (lo, hi) = (self.v_face.min(self.v_core), self.v_face.max(self.v_core));
        let span = self.v_core - self.v_face;
        if v < lo - 1e-9 || v > hi + 1e-9 || span.abs() < 1e-9 {
            return None;
        }
        let t = (v - self.v_face) / span;
        let lerp = |a: f64, b: f64| a + (b - a) * t;
        Some((lerp(self.at_face.0, self.at_core.0), lerp(self.at_face.1, self.at_core.1)))
    }
}

/// How one end of a wall is cut by a neighbor.
#[derive(Debug, Clone, Default)]
pub(crate) struct EndJoin {
    /// Distance along the ray (pointing into this wall) of the ray-left and ray-right faces.
    pub ray_left: f64,
    pub ray_right: f64,
    /// For a T-join, the wall whose face this end meets.
    pub host: Option<usize>,
    /// At a junction of three or more ends with no pair running through
    /// (see [`junction`]): every end there is mitered against its neighbours.
    pub junction: bool,
    /// The polygon left between the mitered ends of such a junction, which
    /// this end carries past its cut: plan points from its ray-left face's
    /// corner to its ray-right face's (both left out), counter-clockwise.
    pub tip: Vec<DVec2>,
}

/// Minimal wall description used while resolving joins.
#[derive(Debug, Clone)]
pub(crate) struct WallLine {
    pub start: DVec2,
    pub end: DVec2,
    pub half: f64,
    /// Whether each end may join (a disallowed end stays square and is ignored by neighbors).
    pub join_start: bool,
    pub join_end: bool,
    /// Bulge of the centerline (0 for a straight wall; see [`cc_core::arc`]).
    pub bulge: f64,
    /// The ends of the line the wall was drawn on (its location line): ends
    /// meet where these coincide, even when the body centerlines, shifted
    /// across by the location line, do not.
    pub drawn: [DVec2; 2],
    /// The flattened centerline of a spline wall (`start` and `end` are its
    /// ends, and there is no bulge).
    pub path: Option<Shared<WallPath>>,
}

/// A wall face (or any line parallel to a wall's centerline) in plan.
#[derive(Debug, Clone)]
enum Curve {
    /// Through `p` along the unit direction `d`.
    Line {
        p: DVec2,
        d: DVec2,
    },
    Circle {
        c: DVec2,
        r: f64,
    },
    /// The chords of a spline wall's face around where walls meet.
    Poly(Vec<DVec2>),
}

/// Where the segment `a`–`b` crosses the segment `c`–`d`.
fn chords_cross(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> Option<DVec2> {
    let (e, f) = (b - a, d - c);
    let den = e.perp_dot(f);
    if den.abs() < 1e-15 {
        return None;
    }
    let w = c - a;
    let (t, s) = (w.perp_dot(f) / den, w.perp_dot(e) / den);
    let on = |x: f64| (-1e-9..=1.0 + 1e-9).contains(&x);
    (on(t) && on(s)).then(|| a + e * t)
}

/// Where two curves cross: the crossing nearest `near`.
fn meet(a: &Curve, b: &Curve, near: DVec2) -> Option<DVec2> {
    let nearest = |pts: [DVec2; 2]| {
        pts.into_iter().filter(|p| p.is_finite()).min_by(|x, y| x.distance(near).total_cmp(&y.distance(near)))
    };
    // The nearest of the crossings of every chord of a polyline.
    let nearest_of = |found: &mut dyn Iterator<Item = DVec2>| {
        found.filter(|p| p.is_finite()).min_by(|x, y| x.distance(near).total_cmp(&y.distance(near)))
    };
    match (a, b) {
        (Curve::Poly(pts), Curve::Line { p, d }) | (Curve::Line { p, d }, Curve::Poly(pts)) => {
            nearest_of(&mut pts.windows(2).filter_map(|w| {
                let e = w[1] - w[0];
                let s = line_intersect(w[0], e, *p, *d)?;
                (-1e-9..=1.0 + 1e-9).contains(&s).then(|| w[0] + e * s)
            }))
        }
        (Curve::Poly(pts), Curve::Circle { c, r }) | (Curve::Circle { c, r }, Curve::Poly(pts)) => {
            nearest_of(&mut pts.windows(2).flat_map(|w| {
                // |w0 + s e - c|² = r².
                let e = w[1] - w[0];
                let (len2, q) = (e.length_squared(), w[0] - *c);
                let (half_b, k) = (e.dot(q), q.length_squared() - r * r);
                let disc = half_b * half_b - len2 * k;
                let roots = if len2 > 1e-24 && disc >= 0.0 {
                    let s = disc.sqrt();
                    [(-half_b - s) / len2, (-half_b + s) / len2]
                } else {
                    [f64::NAN; 2]
                };
                roots.into_iter().filter(|s| (-1e-9..=1.0 + 1e-9).contains(s)).map(move |s| w[0] + e * s)
            }))
        }
        (Curve::Poly(x), Curve::Poly(y)) => nearest_of(
            &mut x.windows(2).flat_map(|w| y.windows(2).filter_map(|v| chords_cross(w[0], w[1], v[0], v[1]))),
        ),
        (Curve::Line { p: p1, d: d1 }, Curve::Line { p: p2, d: d2 }) => {
            line_intersect(*p1, *d1, *p2, *d2).map(|t| *p1 + *d1 * t).filter(|p| p.is_finite())
        }
        (Curve::Line { p, d }, Curve::Circle { c, r }) | (Curve::Circle { c, r }, Curve::Line { p, d }) => {
            let (p, d, c, r) = (*p, *d, *c, *r);
            // |p + t d - c|² = r² with |d| = 1.
            let w = p - c;
            let b = d.dot(w);
            let disc = b * b - (w.length_squared() - r * r);
            if disc < 0.0 {
                return None;
            }
            let s = disc.sqrt();
            nearest([p + d * (-b - s), p + d * (-b + s)])
        }
        (Curve::Circle { c: c1, r: r1 }, Curve::Circle { c: c2, r: r2 }) => {
            let (c1, r1, c2, r2) = (*c1, *r1, *c2, *r2);
            let d = c2 - c1;
            let dist = d.length();
            if dist < 1e-9 {
                return None;
            }
            let a = (r1 * r1 - r2 * r2 + dist * dist) / (2.0 * dist);
            let h2 = r1 * r1 - a * a;
            if h2 < 0.0 {
                return None;
            }
            let m = c1 + d * (a / dist);
            let off = d.perp() * (h2.sqrt() / dist);
            nearest([m + off, m - off])
        }
    }
}

impl WallLine {
    /// The centerline arc, when the wall bulges and both faces keep a positive radius.
    pub(crate) fn arc(&self) -> Option<Arc> {
        if self.path.is_some() {
            return None;
        }
        Arc::from_bulge(self.start, self.end, self.bulge).filter(|a| a.radius - self.half > 1e-3)
    }

    /// Whether the centerline is an arc or a spline.
    fn is_curved(&self) -> bool {
        self.path.is_some() || self.arc().is_some()
    }

    fn chord_dir(&self) -> DVec2 {
        (self.end - self.start).try_normalize().unwrap_or(DVec2::X)
    }

    fn length(&self) -> f64 {
        if let Some(path) = &self.path {
            return path.length();
        }
        self.arc().map_or(self.start.distance(self.end), |a| a.length())
    }

    /// The end point and the unit direction into the wall there (a spline
    /// wall's direction at its end).
    fn end_ray(&self, at_start: bool) -> (DVec2, DVec2) {
        if let Some(path) = &self.path {
            return if at_start { (self.start, path.tangent(0.0)) } else { (self.end, -path.tangent(path.length())) };
        }
        match (self.arc(), at_start) {
            (Some(a), true) => (self.start, a.tangent(0.0)),
            (Some(a), false) => (self.end, -a.tangent(a.length())),
            (None, true) => (self.start, self.chord_dir()),
            (None, false) => (self.end, -self.chord_dir()),
        }
    }

    /// `(u, v)` of `p`: along the centerline from the start and to its left.
    fn locate(&self, p: DVec2) -> (f64, f64) {
        if let Some(path) = &self.path {
            return path.locate(p);
        }
        match self.arc() {
            Some(a) => a.locate(p),
            None => {
                let d = self.chord_dir();
                ((p - self.start).dot(d), (p - self.start).dot(d.perp()))
            }
        }
    }

    fn tangent_at(&self, u: f64) -> DVec2 {
        if let Some(path) = &self.path {
            return path.tangent(u);
        }
        self.arc().map_or(self.chord_dir(), |a| a.tangent(u))
    }

    /// The curve `v` to the left of the centerline (of a spline wall, its
    /// chords around `near`, carried on straight past an end of the wall).
    fn face(&self, v: f64, near: DVec2) -> Curve {
        if let Some(path) = &self.path {
            // As far as any join reaches, and more.
            let reach = FACE_REACH.max(40.0 * self.half);
            return Curve::Poly(path.face_near(v, path.locate(near).0, reach, reach));
        }
        match self.arc() {
            Some(a) => Curve::Circle { c: a.center, r: a.radius_at(v) },
            None => {
                let d = self.chord_dir();
                Curve::Line { p: self.start + d.perp() * v, d }
            }
        }
    }

    /// Offsets to the left of the centerline of the ray-left and ray-right
    /// faces at one end (the ray runs into the wall).
    fn ray_faces(&self, at_start: bool) -> (f64, f64) {
        if at_start { (self.half, -self.half) } else { (-self.half, self.half) }
    }

    /// Distance into the wall from one end of the face point `p`.
    fn depth(&self, at_start: bool, p: DVec2) -> f64 {
        let u = self.locate(p).0;
        if at_start { u } else { self.length() - u }
    }
}

const JOIN_TOL: f64 = 0.01;

/// How far along a spline wall from where walls meet its face is looked at, meters.
const FACE_REACH: f64 = 5.0;

/// How far short of another wall's face an end may stop and still join it.
const GAP_TOL: f64 = 0.05;

/// Distance into wall `a` (from the end at `p`, ray `da`) where its face
/// `va` meets `face`: the exact crossing of the two curves, or for curves
/// that miss each other the crossing of `a`'s tangent face line with
/// `fallback` (a line through a point along a direction).
fn face_depth(
    a: &WallLine,
    at_start: bool,
    va: f64,
    face: &Curve,
    fallback: (DVec2, DVec2),
    p: DVec2,
    da: DVec2,
) -> Option<f64> {
    if let Some(x) = meet(&a.face(va, p), face, p) {
        return Some(a.depth(at_start, x));
    }
    // The face of `a` along its tangent at the end, measured along the ray.
    let side = if at_start { va } else { -va };
    line_intersect(p + da.perp() * side, da, fallback.0, fallback.1)
}

/// The end of `walls[me]` (`at_start` selects it) meeting the face of
/// `walls[host]`: a T-join cut along that face.
fn t_join(walls: &[WallLine], me: usize, at_start: bool, host: usize) -> Option<EndJoin> {
    let a = walls.get(me)?;
    let b = walls.get(host)?;
    let (p, da) = a.end_ray(at_start);
    let max_ext = 10.0 * a.half.max(0.05);
    let clamp = |t: f64| t.clamp(-max_ext, max_ext);
    let (ub, _) = b.locate(p);
    let db = b.tangent_at(ub);
    let nb = db.perp();
    // The face on the side this wall comes from.
    let side = if da.dot(nb) >= 0.0 { 1.0 } else { -1.0 };
    let face = b.face(side * b.half, p);
    let fallback = (b.locate_point(ub, side * b.half), db);
    let (vl, vr) = a.ray_faces(at_start);
    let left = face_depth(a, at_start, vl, &face, fallback, p, da)?;
    let right = face_depth(a, at_start, vr, &face, fallback, p, da)?;
    Some(EndJoin { ray_left: clamp(left), ray_right: clamp(right), host: Some(host), ..Default::default() })
}

/// Layer cleanup at a T: the end of `walls[me]` (core faces at offsets
/// `core`) runs its core on through the outer layers of `walls[host]` on its
/// side, to the host's core (faces at `host_core`). Returns the `u` of the
/// core's left and right faces' ends and the host's gap (`merge` unset).
pub(crate) fn core_through(
    walls: &[WallLine],
    me: usize,
    at_start: bool,
    host: usize,
    core: (f64, f64),
    host_core: (f64, f64),
) -> Option<((f64, f64), LayerGap)> {
    let a = walls.get(me)?;
    let b = walls.get(host)?;
    let (p, da) = a.end_ray(at_start);
    let max_ext = 10.0 * a.half.max(0.05);
    let (ub, _) = b.locate(p);
    let db = b.tangent_at(ub);
    let side = if da.dot(db.perp()) >= 0.0 { 1.0 } else { -1.0 };
    let v_face = side * b.half;
    let v_core = if side > 0.0 { host_core.0 } else { host_core.1 };
    if (v_face - v_core).abs() < 1e-6 {
        return None;
    }
    let depth = |va: f64, vb: f64| {
        let fallback = (b.locate_point(ub, vb), db);
        face_depth(a, at_start, va, &b.face(vb, p), fallback, p, da).filter(|d| d.abs() <= max_ext)
    };
    let (core_l, core_r) = (depth(core.0, v_core)?, depth(core.1, v_core)?);
    let (face_l, face_r) = (depth(core.0, v_face)?, depth(core.1, v_face)?);
    // Seen from this wall, the host's core lies beyond its face.
    if core_l > face_l - 1e-6 || core_r > face_r - 1e-6 {
        return None;
    }
    let to_u = |d: f64| if at_start { d } else { a.length() - d };
    let along = |d: f64, v: f64| b.locate(a.locate_point(to_u(d), v)).0;
    let sorted = |x: f64, y: f64| (x.min(y), x.max(y));
    let gap = LayerGap {
        v_face,
        v_core,
        at_face: sorted(along(face_l, core.0), along(face_r, core.1)),
        at_core: sorted(along(core_l, core.0), along(core_r, core.1)),
        merge: false,
    };
    Some(((to_u(core_l), to_u(core_r)), gap))
}

impl WallLine {
    /// The point `u` along the centerline and `v` to its left.
    fn locate_point(&self, u: f64, v: f64) -> DVec2 {
        if let Some(path) = &self.path {
            return path.at(u, v);
        }
        match self.arc() {
            Some(a) => a.at(u, v),
            None => {
                let d = self.chord_dir();
                self.start + d * u + d.perp() * v
            }
        }
    }
}

/// Where a straight wall (a curtain wall) lies inside another straight
/// wall `host`, parallel to it and within its faces: the span `(u0, u1)`
/// along the host it takes up.
pub(crate) fn embedded_in(wall: &WallLine, host: &WallLine) -> Option<(f64, f64)> {
    if wall.is_curved() || host.is_curved() || wall.chord_dir().perp_dot(host.chord_dir()).abs() > 1e-6 {
        return None;
    }
    let (a, b) = (host.locate(wall.start), host.locate(wall.end));
    let (lo, hi) = (a.0.min(b.0), a.0.max(b.0));
    let tol = 1e-6;
    let inside = a.1.abs().max(b.1.abs()) <= host.half + tol && lo >= -tol && hi <= host.length() + tol;
    (inside && hi - lo > tol).then_some((lo, hi))
}

/// Distance into wall `a` (its end selected by the flag) where its
/// ray-left face (`left`) or its ray-right face meets the facing face of
/// wall `b` at an L: this wall's ray-left face with `b`'s ray-right face,
/// and the other way round.
fn miter_depth(
    walls: &[WallLine],
    (a, a_start): (usize, bool),
    (b, b_start): (usize, bool),
    left: bool,
) -> Option<f64> {
    let (wa, wb) = (walls.get(a)?, walls.get(b)?);
    let (p, da) = wa.end_ray(a_start);
    // The neighbor's body end: away from `p` when the location lines are off center.
    let (pb, db) = wb.end_ray(b_start);
    let nb = db.perp();
    let (vl, vr) = wa.ray_faces(a_start);
    let (bl, br) = wb.ray_faces(b_start);
    if left {
        face_depth(wa, a_start, vl, &wb.face(br, p), (pb - nb * wb.half, db), p, da)
    } else {
        face_depth(wa, a_start, vr, &wb.face(bl, p), (pb + nb * wb.half, db), p, da)
    }
}

/// The least angle between neighbouring walls at a junction for their
/// faces to be mitered, radians.
const MIN_JUNCTION_ANGLE: f64 = 0.01;

/// Three or more ends meeting at one point with no pair running through:
/// around the point, each end's ray-left face is mitered against the
/// ray-right face of the next end counter-clockwise (as at an L-join), so
/// the walls meet face to face. Those corners bound a convex polygon in the
/// middle that no wall covers; the thickest wall (the first of them in
/// `walls`) carries it as the tip of its end, so the walls fill the joint
/// with no overlap and no gap. `None` (every end square) when two walls run
/// along each other or the corners do not make such a polygon.
fn junction(walls: &[WallLine], me: usize, at_start: bool, ends: &[(usize, DVec2, bool)]) -> Option<EndJoin> {
    let mut around: Vec<(usize, bool, f64)> = Vec::with_capacity(ends.len() + 1);
    for (i, s) in std::iter::once((me, at_start)).chain(ends.iter().map(|&(i, _, s)| (i, s))) {
        let d = walls.get(i)?.end_ray(s).1;
        around.push((i, s, d.y.atan2(d.x)));
    }
    around.sort_by(|x, y| x.2.total_cmp(&y.2).then(x.0.cmp(&y.0)));
    let n = around.len();
    // corners[k]: where the ray-left face of around[k] meets the ray-right face of around[k + 1].
    let mut corners = Vec::with_capacity(n);
    let mut depths = vec![(0.0, 0.0); n];
    for k in 0..n {
        let (a, a_start, angle) = around[k];
        let (b, b_start, next) = around[(k + 1) % n];
        let gap = if k + 1 == n { next + std::f64::consts::TAU - angle } else { next - angle };
        // (A NaN angle fails here too.)
        if !(gap > MIN_JUNCTION_ANGLE && gap < std::f64::consts::TAU - MIN_JUNCTION_ANGLE) {
            return None;
        }
        let (wa, wb) = (walls.get(a)?, walls.get(b)?);
        let left = miter_depth(walls, (a, a_start), (b, b_start), true)?;
        let right = miter_depth(walls, (b, b_start), (a, a_start), false)?;
        let reach = |w: &WallLine, d: f64| d.is_finite() && d.abs() <= 10.0 * w.half.max(0.05);
        if !reach(wa, left) || !reach(wb, right) {
            return None;
        }
        depths[k].0 = left;
        depths[(k + 1) % n].1 = right;
        let u = if a_start { left } else { wa.length() - left };
        corners.push(wa.locate_point(u, wa.ray_faces(a_start).0));
    }
    // The polygon between the cuts: convex and counter-clockwise, or the walls do not meet cleanly.
    let turns = (0..n).all(|k| {
        let (p, q, r) = (corners[k], corners[(k + 1) % n], corners[(k + 2) % n]);
        (q - p).perp_dot(r - q) >= -1e-9
    });
    let area = crate::polygon::signed_area(&corners);
    if !turns || area < -1e-9 {
        return None;
    }
    let k = around.iter().position(|&(i, s, _)| i == me && s == at_start)?;
    let half = |x: usize| around.get(x).and_then(|t| walls.get(t.0)).map_or(0.0, |w| w.half);
    let index = |x: usize| around.get(x).map_or(usize::MAX, |t| t.0);
    let primary = (0..n).max_by(|&x, &y| half(x).total_cmp(&half(y)).then(index(y).cmp(&index(x))))?;
    // Its tip: the other corners of the polygon, in order around the point.
    let tip = if k == primary && area > 1e-9 { (1..n - 1).map(|t| corners[(k + t) % n]).collect() } else { Vec::new() };
    let (ray_left, ray_right) = depths[k];
    Some(EndJoin { ray_left, ray_right, host: None, junction: true, tip })
}

/// Resolve the join at one end of `walls[me]` (`at_start` selects the end).
/// Faces of arc walls are their true circles; where two faces do not cross
/// the end is cut along the tangent of the arc at the end instead.
pub(crate) fn resolve_join(walls: &[WallLine], me: usize, at_start: bool) -> Option<EndJoin> {
    let a = walls.get(me)?;
    if !(if at_start { a.join_start } else { a.join_end }) {
        return None;
    }
    let (p, da) = a.end_ray(at_start);
    let max_ext = 10.0 * a.half.max(0.05);
    let clamp = |t: f64| t.clamp(-max_ext, max_ext);
    let square = || Some(EndJoin::default());

    // Other wall ends at the same drawn point (that allow joining), as rays into each wall.
    let q = a.drawn[if at_start { 0 } else { 1 }];
    let ends: Vec<(usize, DVec2, bool)> = walls
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != me)
        .filter_map(|(i, b)| {
            if b.drawn[0].distance(q) < JOIN_TOL && b.join_start {
                Some((i, b.end_ray(true).1, true))
            } else if b.drawn[1].distance(q) < JOIN_TOL && b.join_end {
                Some((i, b.end_ray(false).1, false))
            } else {
                None
            }
        })
        .collect();

    // L-join: exactly one other wall ends here.
    if ends.len() == 1 {
        let (bi, db, b_start) = ends[0];
        let b = walls.get(bi)?;
        if da.perp_dot(db).abs() < 1e-6 {
            // Collinear (or tangent): a seamless butt when the thicknesses match.
            return if (a.half - b.half).abs() < 1e-4 && da.dot(db) < 0.0 { square() } else { None };
        }
        let left = miter_depth(walls, (me, at_start), (bi, b_start), true)?;
        let right = miter_depth(walls, (me, at_start), (bi, b_start), false)?;
        return Some(EndJoin { ray_left: clamp(left), ray_right: clamp(right), ..Default::default() });
    }

    // Three or more ends: the thickest collinear pair runs through, the
    // others meet its face.
    if ends.len() >= 2 {
        let mut all: Vec<(usize, DVec2)> = vec![(me, da)];
        all.extend(ends.iter().map(|&(i, d, _)| (i, d)));
        let mut through: Option<(usize, usize, f64)> = None;
        for (x, &(i, di)) in all.iter().enumerate() {
            for &(j, dj) in all.iter().skip(x + 1) {
                if di.dot(dj) < -0.9999 {
                    let weight = walls[i].half + walls[j].half;
                    if through.is_none_or(|t| weight > t.2 + 1e-9) {
                        through = Some((i, j, weight));
                    }
                }
            }
        }
        // No pair runs through: every end is mitered against its neighbours.
        let Some((i, j, _)) = through else {
            return junction(walls, me, at_start, &ends);
        };
        if me == i || me == j {
            return square();
        }
        return t_join(walls, me, at_start, i);
    }

    // T-join: the end lies on (or within a few centimeters of) another wall,
    // away from its ends.
    let mut best: Option<(usize, f64)> = None;
    for (i, b) in walls.iter().enumerate() {
        if i == me {
            continue;
        }
        let len = b.length();
        let (along, v) = b.locate(p);
        let off = v.abs();
        let db = b.tangent_at(along);
        if along <= JOIN_TOL || along >= len - JOIN_TOL || off > b.half + GAP_TOL || da.perp_dot(db).abs() < 1e-6 {
            continue;
        }
        if best.is_none_or(|(_, o)| off < o) {
            best = Some((i, off));
        }
    }
    best.and_then(|(i, _)| t_join(walls, me, at_start, i))
}

/// Exact plan area of the band `half` either side of the arc `a` whose left
/// side spans `left` and right side `right` along the arc, its ends cut
/// straight across.
pub(crate) fn arc_band_area(a: &Arc, half: f64, left: (f64, f64), right: (f64, f64)) -> f64 {
    let h = half;
    // Green's theorem: an arc of radius r from p0 to p1 turning by dφ adds
    // (r² dφ + c × (p1 - p0)) / 2; a segment p → q adds (p × q) / 2.
    let arc_part = |u0: f64, u1: f64, v: f64| {
        let r = a.radius_at(v);
        let (p0, p1) = (a.at(u0, v), a.at(u1, v));
        (r * r * (a.angle_at(u1) - a.angle_at(u0)) + a.center.perp_dot(p1 - p0)) * 0.5
    };
    let seg = |p: DVec2, q: DVec2| p.perp_dot(q) * 0.5;
    let sum = arc_part(right.0, right.1, -h)
        + seg(a.at(right.1, -h), a.at(left.1, h))
        + arc_part(left.1, left.0, h)
        + seg(a.at(left.0, h), a.at(right.0, -h));
    sum.abs()
}

/// The height of the segment of `chain` (`(u0, u1, z0, z1)` pieces) that
/// holds `mid`, carried on to `u`: the first or last one before or past
/// them; `None` for an empty chain.
fn chain_at(chain: &[(f64, f64, f64, f64)], mid: f64, u: f64) -> Option<f64> {
    let (u0, u1, z0, z1) = *chain
        .iter()
        .find(|s| s.0 - 1e-9 <= mid && mid <= s.1 + 1e-9)
        .or_else(|| if mid < chain.first()?.0 { chain.first() } else { chain.last() })?;
    let t = if (u1 - u0).abs() > 1e-12 { (u - u0) / (u1 - u0) } else { 0.0 };
    Some(z0 + (z1 - z0) * t)
}

/// Column `c` split at the `cuts` (sorted) that lie inside the stretch
/// where both its faces run (not in a mitered end).
fn split_column(c: Column, cuts: &[f64]) -> Vec<Column> {
    let mut out = Vec::new();
    let mut c = c;
    for &u in cuts {
        let (lo, hi) = (c.left.0.max(c.right.0), c.left.1.min(c.right.1));
        if u > lo + 1e-6 && u < hi - 1e-6 {
            out.push(Column { left: (c.left.0, u), right: (c.right.0, u), solid: c.solid.clone() });
            c = Column { left: (u, c.left.1), right: (u, c.right.1), solid: c.solid };
        }
    }
    out.push(c);
    out
}

/// Subtract `cut` from the sorted disjoint `intervals`.
fn subtract(intervals: &[(f64, f64)], cut: (f64, f64)) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for &(a, b) in intervals {
        if cut.1 <= a || cut.0 >= b {
            out.push((a, b));
            continue;
        }
        if cut.0 > a + 1e-9 {
            out.push((a, cut.0));
        }
        if cut.1 < b - 1e-9 {
            out.push((cut.1, b));
        }
    }
    out
}

impl WallGeom {
    pub(crate) fn new(
        element: ElementId,
        line: WallLine,
        base_z: f64,
        top_z: f64,
        start: Option<EndJoin>,
        end: Option<EndJoin>,
        layers: Vec<(f64, f64, String)>,
    ) -> Self {
        let arc = line.arc();
        let spline = line.path.clone();
        let (_, dir) = line.end_ray(true);
        let length = line.length();
        // At the start the ray runs along +u and ray-left is the wall's left;
        // at the end the ray runs along -u and ray-left is the wall's right.
        let start_ext = start.as_ref().map_or((0.0, 0.0), |j| (j.ray_left, j.ray_right));
        let end_ext = end.as_ref().map_or((length, length), |j| (length - j.ray_right, length - j.ray_left));
        // A tip runs from the ray-left face's corner to the ray-right face's: the outline's order at either end.
        let tip = |j: &Option<EndJoin>| -> Vec<DVec2> {
            let Some(j) = j else { return Vec::new() };
            j.tip.iter().map(|p| line.locate(*p)).map(|(u, v)| DVec2::new(u, v)).collect()
        };
        let (start_tip, end_tip) = (tip(&start), tip(&end));
        Self {
            start_tip,
            end_tip,
            element,
            origin: line.start,
            dir,
            normal: dir.perp(),
            length,
            half: line.half,
            base_z,
            top_z,
            start_ext,
            end_ext,
            start_joined: start.is_some(),
            end_joined: end.is_some(),
            openings: Vec::new(),
            recesses: Vec::new(),
            columns: Vec::new(),
            layers,
            face_gaps: Vec::new(),
            core: None,
            core_ends: [None, None],
            layer_gaps: Vec::new(),
            arc,
            spline,
            top_profile: Vec::new(),
            bottom_profile: Vec::new(),
            profile: None,
            curtain: None,
            layer_extents: Vec::new(),
            slant: 0.0,
            end_pull: [EndPull::default(); 2],
        }
    }

    /// Whether an end follows the lean of a wall it is joined to (see [`EndPull`]).
    pub fn is_pulled(&self) -> bool {
        self.end_pull.iter().any(|p| !p.is_none())
    }

    /// How far the start and the end have slid along the wall at height `z`.
    fn pulls_at(&self, z: f64) -> (f64, f64) {
        (self.end_pull[0].at(z, self.base_z), self.end_pull[1].at(z, self.base_z))
    }

    /// How far a slanted wall's body has moved in plan at height `z`
    /// (zero for an upright wall).
    pub fn lean_at(&self, z: f64) -> DVec2 {
        if self.slant == 0.0 { DVec2::ZERO } else { self.normal * (self.slant * (z - self.base_z)) }
    }

    /// The wall as it stands at height `z`, for plans: a slanted wall's
    /// upright description moved by [`Self::lean_at`], and the ends that
    /// follow a leaning wall where they have slid to (see [`EndPull`]);
    /// itself when upright with no such end.
    pub fn at_height(&self, z: f64) -> std::borrow::Cow<'_, Self> {
        let (start, end) = self.pulls_at(z);
        if self.slant == 0.0 && start == 0.0 && end == 0.0 {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut g = self.clone();
        g.origin += self.lean_at(z);
        // The cut of each end, its tip and where its core ends move along the wall together.
        (g.start_ext.0, g.start_ext.1) = (g.start_ext.0 + start, g.start_ext.1 + start);
        (g.end_ext.0, g.end_ext.1) = (g.end_ext.0 + end, g.end_ext.1 + end);
        g.start_tip.iter_mut().for_each(|p| p.x += start);
        g.end_tip.iter_mut().for_each(|p| p.x += end);
        for (core, slide) in g.core_ends.iter_mut().zip([start, end]) {
            if let Some((left, right)) = core {
                (*left, *right) = (*left + slide, *right + slide);
            }
        }
        std::borrow::Cow::Owned(g)
    }

    /// The top of the profile segment that holds `mid`, carried on to `u`
    /// (the corners of a mitered end lie a little beyond); `None` with a
    /// flat top.
    pub fn profile_top(&self, mid: f64, u: f64) -> Option<f64> {
        chain_at(&self.top_profile, mid, u)
    }

    /// The bottom of an elevation profile at `u`, like [`Self::profile_top`];
    /// `None` with a flat base.
    pub fn profile_bottom(&self, mid: f64, u: f64) -> Option<f64> {
        chain_at(&self.bottom_profile, mid, u)
    }

    /// Follow an elevation profile (absolute elevations; call after
    /// [`Self::set_openings`], with openings that lie inside it): the
    /// columns split at the points of its chains, so each one's base and top
    /// are single planes, their solid heights measured at their middles.
    pub(crate) fn set_elevation(&mut self, chains: Chains) {
        let mut cuts: Vec<f64> = chains.bottom.iter().chain(&chains.top).map(|p| p.x).collect();
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        let mut columns = Vec::with_capacity(self.columns.len() + cuts.len());
        for c in std::mem::take(&mut self.columns) {
            columns.extend(split_column(c, &cuts));
        }
        self.bottom_profile = Chains::segments(&chains.bottom);
        self.top_profile = Chains::segments(&chains.top);
        self.profile = Some(chains);
        // Each column from its base to its top, less the openings through it.
        for c in &mut columns {
            let mid = (c.left.0.max(c.right.0) + c.left.1.min(c.right.1)) * 0.5;
            let base = chain_at(&self.bottom_profile, mid, mid).unwrap_or(self.base_z);
            let top = chain_at(&self.top_profile, mid, mid).unwrap_or(self.top_z).max(base);
            let mut solid = vec![(base, top)];
            for o in self.openings.iter().filter(|o| o.u0 <= mid && mid <= o.u1) {
                solid = subtract(&solid, (o.z0, o.z1));
            }
            c.solid = solid;
        }
        self.columns = columns;
    }

    /// Whether the wall follows an elevation profile.
    pub fn is_profiled(&self) -> bool {
        self.profile.is_some()
    }

    /// The columns as a level plane at `z` cuts them: with an elevation
    /// profile, split where its chains cross `z`, each piece's solid
    /// heights those at its middle, so whether it is solid at `z` holds
    /// across it; otherwise the columns themselves. A banded wall's are split
    /// where any layer's bottom or top crosses `z`, their solid heights the
    /// layers' union.
    pub fn cut_columns(&self, z: f64) -> Vec<Column> {
        if self.is_banded() {
            return self.banded_cut_columns(z);
        }
        if !self.is_profiled() {
            return self.columns.clone();
        }
        let mut out = Vec::with_capacity(self.columns.len());
        for c in &self.columns {
            let (lo, hi) = (c.left.0.max(c.right.0), c.left.1.min(c.right.1));
            let mid = (lo + hi) * 0.5;
            let mut cuts = Vec::new();
            for line in [&self.bottom_profile, &self.top_profile] {
                let (Some(a), Some(b)) = (chain_at(line, mid, lo), chain_at(line, mid, hi)) else { continue };
                if (a - z) * (b - z) < 0.0 {
                    cuts.push(lo + (hi - lo) * (z - a) / (b - a));
                }
            }
            cuts.sort_by(f64::total_cmp);
            for piece in split_column(c.clone(), &cuts) {
                let at = (piece.left.0.max(piece.right.0) + piece.left.1.min(piece.right.1)) * 0.5;
                // Heights from the whole column's planes, taken at the piece's middle.
                let solid = self.intervals_at(c, at);
                out.push(Column { solid, ..piece });
            }
        }
        out
    }

    /// Whether the body is solid at `z` at `u` along the centerline.
    pub fn solid_at(&self, u: f64, z: f64) -> bool {
        self.column_at(u).is_some_and(|c| self.intervals_at(c, u).iter().any(|&(a, b)| a <= z && z <= b))
    }

    /// The outline of an elevation profile in the wall's frame (`u` along
    /// the centerline, absolute `z`), counter-clockwise, carried on past
    /// its ends to the corners of mitered ends as the body is: where the
    /// body runs from `u0` to `u1`.
    pub fn profile_outline(&self) -> Option<Vec<DVec2>> {
        let chains = self.profile.as_ref()?;
        let (u0, u1) = (
            self.start_ext.0.min(self.start_ext.1).min(chains.span().0),
            self.end_ext.0.max(self.end_ext.1).max(chains.span().1),
        );
        let (first, last) = (chains.span().0, chains.span().1);
        let mut bottom = chains.bottom.clone();
        let mut top = chains.top.clone();
        // Carried on along the first and last pieces of each chain.
        if u0 < first - 1e-9 {
            let at = |line: &[(f64, f64, f64, f64)], fallback: f64| chain_at(line, first, u0).unwrap_or(fallback);
            bottom.insert(0, DVec2::new(u0, at(&self.bottom_profile, self.base_z)));
            top.insert(0, DVec2::new(u0, at(&self.top_profile, self.top_z)));
        }
        if u1 > last + 1e-9 {
            let at = |line: &[(f64, f64, f64, f64)], fallback: f64| chain_at(line, last, u1).unwrap_or(fallback);
            bottom.push(DVec2::new(u1, at(&self.bottom_profile, self.base_z)));
            top.push(DVec2::new(u1, at(&self.top_profile, self.top_z)));
        }
        let mut outline = bottom;
        outline.extend(top.into_iter().rev());
        outline.dedup_by(|a, b| a.distance(*b) < 1e-9);
        if outline.first().zip(outline.last()).is_some_and(|(a, b)| a.distance(*b) < 1e-9) {
            outline.pop();
        }
        Some(outline)
    }

    /// Follow a top profile: the columns split where its segments meet, so
    /// each one's top is a single plane.
    pub(crate) fn set_top_profile(&mut self, profile: Vec<(f64, f64, f64, f64)>) {
        let cuts: Vec<f64> = profile.iter().skip(1).map(|s| s.0).collect();
        let mut columns = Vec::with_capacity(self.columns.len() + cuts.len());
        for c in std::mem::take(&mut self.columns) {
            columns.extend(split_column(c, &cuts));
        }
        self.columns = columns;
        self.top_profile = profile;
    }

    /// The solid intervals of column `c` at `u`, its top following the
    /// profile (and, with an elevation profile, its base too: the lowest
    /// interval's bottom and the highest's top where they are the chains'
    /// rather than an opening's). A banded wall's are the union of its
    /// layers' (see [`Self::layer_intervals`] for one layer's).
    pub fn intervals_at(&self, c: &Column, u: f64) -> Vec<(f64, f64)> {
        if self.is_banded() {
            return self.union_at(c, u);
        }
        let mut out = c.solid.clone();
        let mid = (c.left.0.max(c.right.0) + c.left.1.min(c.right.1)) * 0.5;
        if !self.is_profiled() {
            if let (Some(last), Some(z)) = (out.last_mut(), self.profile_top(mid, u)) {
                last.1 = z.max(last.0 + 0.01);
            }
            return out;
        }
        if let (Some(last), Some(at_mid), Some(z)) =
            (out.last_mut(), self.profile_top(mid, mid), self.profile_top(mid, u))
            && last.1 >= at_mid - 1e-9
        {
            last.1 = z;
        }
        if let (Some(first), Some(at_mid), Some(z)) =
            (out.first_mut(), self.profile_bottom(mid, mid), self.profile_bottom(mid, u))
            && first.0 <= at_mid + 1e-9
        {
            first.0 = z;
        }
        for iv in &mut out {
            iv.1 = iv.1.max(iv.0);
        }
        out
    }

    /// Whether the centerline is an arc or a spline: its faces are curved.
    pub fn is_curved(&self) -> bool {
        self.arc.is_some() || self.spline.is_some()
    }

    /// World plan position of wall-local `(u, v)`.
    pub fn world(&self, u: f64, v: f64) -> DVec2 {
        match (&self.spline, &self.arc) {
            (Some(p), _) => p.at(u, v),
            (None, Some(a)) => a.at(u, v),
            (None, None) => self.origin + self.dir * u + self.normal * v,
        }
    }

    /// Wall-local `(u, v)` of a plan point (arc walls: along the arc, the
    /// distance from its start measured to the nearer side of its gap).
    pub fn local(&self, p: DVec2) -> (f64, f64) {
        match (&self.spline, &self.arc) {
            (Some(path), _) => path.locate(p),
            (None, Some(a)) => a.locate(p),
            (None, None) => ((p - self.origin).dot(self.dir), (p - self.origin).dot(self.normal)),
        }
    }

    /// Direction of the centerline at `u`.
    pub fn tangent(&self, u: f64) -> DVec2 {
        if let Some(path) = &self.spline {
            return path.tangent(u);
        }
        self.arc.map_or(self.dir, |a| a.tangent(u))
    }

    /// Left normal of the centerline at `u`.
    pub fn normal_at(&self, u: f64) -> DVec2 {
        self.tangent(u).perp()
    }

    /// A straight frame `(origin, dir, normal)` matching the wall at `u`:
    /// `origin + dir * x + normal * y` is the wall point `(x, y)` for `x`
    /// near `u` (exact for straight walls; the tangent frame for arcs and splines).
    pub fn frame_at(&self, u: f64) -> (DVec2, DVec2, DVec2) {
        if !self.is_curved() {
            return (self.origin, self.dir, self.normal);
        }
        let t = self.tangent(u);
        (self.world(u, 0.0) - t * u, t, t.perp())
    }

    /// The line `v` to the left of the centerline between `u0` and `u1`,
    /// as a polyline (two points for straight walls, short chords of the
    /// arc, the chords of a spline wall through its stations).
    pub fn path(&self, u0: f64, u1: f64, v: f64) -> Vec<DVec2> {
        match (&self.spline, &self.arc) {
            (Some(p), _) => p.line(u0, u1, v),
            (None, Some(a)) => a.points(u0, u1, v, ARC_STEP),
            (None, None) => vec![self.world(u0, v), self.world(u1, v)],
        }
    }

    /// The corners of opening `o`'s hole on the face at `v` (`half` on the
    /// left face, `-half` on the right), as the wall stands (a slanted
    /// wall's lean applied): from the bottom at `u0` round to the top at `u0`.
    pub fn hole_face(&self, o: &Opening, v: f64) -> [DVec3; 4] {
        let at = |u: f64, z: f64| {
            let p = self.world(u, v) + self.lean_at(z);
            DVec3::new(p.x, p.y, z)
        };
        [at(o.u0, o.z0), at(o.u1, o.z0), at(o.u1, o.z1), at(o.u0, o.z1)]
    }

    /// The box opening `o` empties through the wall: its faces on both
    /// faces of the wall, its jambs, sill and head. Nothing is drawn with it;
    /// a plain wall opening, which has no solid of its own, is picked by it.
    pub fn hole_solid(&self, o: &Opening) -> Solid {
        let (a, b) = (self.hole_face(o, self.half), self.hole_face(o, -self.half));
        let mut s = Solid::new(o.element, Category::WallOpening, [0, 0, 0]);
        let quad = |i: usize, j: usize| vec![a[i], a[j], b[j], b[i]];
        s.add_polygons([a.to_vec(), b.iter().rev().copied().collect(), quad(0, 1), quad(1, 2), quad(2, 3), quad(3, 0)]);
        s
    }

    fn world3(&self, u: f64, v: f64, z: f64) -> DVec3 {
        let p = self.world(u, v);
        DVec3::new(p.x, p.y, z)
    }

    /// Range of u where both faces exist (where openings may be placed).
    pub fn inner_range(&self) -> (f64, f64) {
        (self.start_ext.0.max(self.start_ext.1), self.end_ext.0.min(self.end_ext.1))
    }

    /// The parts of the face on `side` (+1 left, -1 right) between `u0` and
    /// `u1` that no T-joined wall covers.
    pub fn face_segments(&self, side: f64, u0: f64, u1: f64) -> Vec<(f64, f64)> {
        let (lo, hi) = (u0.min(u1), u0.max(u1));
        let mut parts = vec![(lo, hi)];
        for &(s, g0, g1) in &self.face_gaps {
            if s == side {
                parts = subtract(&parts, (g0, g1));
            }
        }
        parts.retain(|(a, b)| b - a > 1e-6);
        parts
    }

    /// [`Self::face_segments`] of the wall cut at height `z`: also open where
    /// a recess in that face is cut.
    pub fn face_segments_at(&self, side: f64, u0: f64, u1: f64, z: f64) -> Vec<(f64, f64)> {
        let mut parts = self.face_segments(side, u0, u1);
        for r in self.recesses_at(z).filter(|r| r.side == side) {
            parts = subtract(&parts, (r.u0, r.u1));
        }
        parts.retain(|(a, b)| b - a > 1e-6);
        parts
    }

    /// The parts from `u0` to `u1` of the layer boundary at offset `v` that
    /// no joining core passes through.
    pub fn boundary_segments(&self, v: f64, u0: f64, u1: f64) -> Vec<(f64, f64)> {
        let mut parts = vec![(u0.min(u1), u0.max(u1))];
        for gap in &self.layer_gaps {
            // Cores of different materials keep the line between them.
            if (v - gap.v_core).abs() < 1e-9 && !gap.merge {
                continue;
            }
            if let Some(cut) = gap.at(v) {
                parts = subtract(&parts, cut);
            }
        }
        parts.retain(|(a, b)| b - a > 1e-6);
        parts
    }

    /// The ends along the wall of the layer offset `v` in column `i` (of
    /// `count`): the column's edges interpolated across the wall, with the
    /// core reaching on through a T-joined wall's outer layers at the ends.
    pub fn layer_span(&self, c: &Column, i: usize, count: usize, v: f64) -> (f64, f64) {
        let h = self.half;
        let s = if h > 1e-12 { (v + h) / (2.0 * h) } else { 0.5 };
        let mut span = (c.right.0 + (c.left.0 - c.right.0) * s, c.right.1 + (c.left.1 - c.right.1) * s);
        if let Some((cl, cr)) = self.core
            && v <= cl + 1e-9
            && v >= cr - 1e-9
            && cl - cr > 1e-9
        {
            let t = (v - cr) / (cl - cr);
            let across = |(ul, ur): (f64, f64)| ur + (ul - ur) * t;
            if let (0, Some(ends)) = (i, self.core_ends[0]) {
                span.0 = across(ends);
            }
            if let (true, Some(ends)) = (i + 1 == count, self.core_ends[1]) {
                span.1 = across(ends);
            }
        }
        span
    }

    /// A layer strip from `v0` to `v1`, spanning `a` along the wall at `v0`
    /// and `b` at `v1`, split where joining cores pass through it: the
    /// pieces as `(a, b)` pairs.
    pub fn layer_pieces(&self, v0: f64, v1: f64, a: (f64, f64), b: (f64, f64)) -> Vec<((f64, f64), (f64, f64))> {
        let mut pieces = vec![(a, b)];
        for gap in &self.layer_gaps {
            let (Some(x), Some(y)) = (gap.at(v0), gap.at(v1)) else { continue };
            let mut next = Vec::with_capacity(pieces.len() + 1);
            for (pa, pb) in pieces {
                if (x.1 <= pa.0 && y.1 <= pb.0) || (x.0 >= pa.1 && y.0 >= pb.1) {
                    next.push((pa, pb));
                    continue;
                }
                let before = ((pa.0, pa.1.min(x.0)), (pb.0, pb.1.min(y.0)));
                let after = ((pa.0.max(x.1), pa.1), (pb.0.max(y.1), pb.1));
                for piece in [before, after] {
                    let (w0, w1) = (piece.0.1 - piece.0.0, piece.1.1 - piece.1.0);
                    if w0 > -1e-9 && w1 > -1e-9 && w0.max(w1) > 1e-6 {
                        next.push(piece);
                    }
                }
            }
            pieces = next;
        }
        pieces
    }

    /// Plan outline, counter-clockwise, of the part of the wall whose left
    /// face spans `left` and right face spans `right`.
    pub fn outline(&self, left: (f64, f64), right: (f64, f64)) -> Vec<DVec2> {
        let h = self.half;
        let mut pts = self.path(right.0, right.1, -h);
        pts.extend(self.path(left.1, left.0, h));
        pts
    }

    /// Exact plan area of [`Self::outline`] (arcs included; a spline wall's
    /// is that of its chords).
    pub fn outline_area(&self, left: (f64, f64), right: (f64, f64)) -> f64 {
        match &self.arc {
            Some(a) if self.spline.is_none() => arc_band_area(a, self.half, left, right),
            _ => crate::polygon::area(&self.outline(left, right)),
        }
    }

    /// Plan footprint of a column, counter-clockwise (with the tip of an
    /// end it reaches, see [`Self::start_tip`]).
    pub fn column_polygon(&self, c: &Column) -> Vec<DVec2> {
        self.outline_with_tips(c.left, c.right, (self.reaches_end(c, true), self.reaches_end(c, false)))
    }

    /// Full plan footprint of the wall.
    pub fn footprint(&self) -> Vec<DVec2> {
        self.outline_with_tips((self.start_ext.0, self.end_ext.0), (self.start_ext.1, self.end_ext.1), (true, true))
    }

    /// [`Self::outline`] with the tips of the start and of the end where asked.
    fn outline_with_tips(&self, left: (f64, f64), right: (f64, f64), (start, end): (bool, bool)) -> Vec<DVec2> {
        let h = self.half;
        let world = |t: &DVec2| self.world(t.x, t.y);
        let mut pts = self.path(right.0, right.1, -h);
        if end {
            pts.extend(self.end_tip.iter().map(world));
        }
        pts.extend(self.path(left.1, left.0, h));
        if start {
            pts.extend(self.start_tip.iter().map(world));
        }
        pts
    }

    /// Whether column `c` runs to the wall's start (`at_start`) or end, cut as the wall's end is.
    pub fn reaches_end(&self, c: &Column, at_start: bool) -> bool {
        let (ext, l, r) =
            if at_start { (self.start_ext, c.left.0, c.right.0) } else { (self.end_ext, c.left.1, c.right.1) };
        (ext.0 - l).abs() < 1e-9 && (ext.1 - r).abs() < 1e-9
    }

    /// The tip of the start (`at_start`) or of the end (see
    /// [`Self::start_tip`]) as a plan polygon, counter-clockwise: the end's
    /// cut and the tip beyond it. `None` without one.
    pub fn tip_polygon(&self, at_start: bool) -> Option<Vec<DVec2>> {
        let h = self.half;
        let (tip, first, last) = if at_start {
            (&self.start_tip, self.world(self.start_ext.0, h), self.world(self.start_ext.1, -h))
        } else {
            (&self.end_tip, self.world(self.end_ext.1, -h), self.world(self.end_ext.0, h))
        };
        if tip.is_empty() {
            return None;
        }
        let mut pts = vec![first];
        pts.extend(tip.iter().map(|t| self.world(t.x, t.y)));
        pts.push(last);
        Some(pts)
    }

    /// The solid intervals of the tip of an end that column `c` reaches:
    /// level, the column's at the middle of the end's cut.
    fn tip_heights(&self, c: &Column, at_start: bool) -> Vec<(f64, f64)> {
        let (l, r) = if at_start { self.start_ext } else { self.end_ext };
        self.intervals_at(c, (l + r) * 0.5)
    }

    /// The tips of the ends column `c` reaches, as [`Self::tip_polygon`]s.
    pub fn column_tips(&self, c: &Column) -> Vec<Vec<DVec2>> {
        [true, false].into_iter().filter(|&s| self.reaches_end(c, s)).filter_map(|s| self.tip_polygon(s)).collect()
    }

    /// Cut openings and split the wall into columns.
    pub(crate) fn set_openings(&mut self, mut openings: Vec<Opening>) {
        let (lo, hi) = self.inner_range();
        let eps = 1e-4;
        for o in &mut openings {
            o.u0 = o.u0.max(lo + eps);
            o.u1 = o.u1.min(hi - eps);
            o.z0 = o.z0.max(self.base_z);
            o.z1 = o.z1.min(self.top_z);
        }
        openings.retain(|o| o.u1 - o.u0 > eps && o.z1 - o.z0 > eps);

        let mut bounds: Vec<f64> = openings.iter().flat_map(|o| [o.u0, o.u1]).collect();
        bounds.sort_by(f64::total_cmp);
        bounds.dedup_by(|a, b| (*a - *b).abs() < 1e-6);

        let mut cols = Vec::with_capacity(bounds.len() + 1);
        for i in 0..=bounds.len() {
            let left = (
                if i == 0 { self.start_ext.0 } else { bounds[i - 1] },
                if i == bounds.len() { self.end_ext.0 } else { bounds[i] },
            );
            let right = (
                if i == 0 { self.start_ext.1 } else { bounds[i - 1] },
                if i == bounds.len() { self.end_ext.1 } else { bounds[i] },
            );
            let mid = (left.0.max(right.0) + left.1.min(right.1)) * 0.5;
            let mut solid = vec![(self.base_z, self.top_z)];
            for o in openings.iter().filter(|o| o.u0 <= mid && mid <= o.u1) {
                solid = subtract(&solid, (o.z0, o.z1));
            }
            cols.push(Column { left, right, solid });
        }
        self.columns = cols;
        self.openings = openings;
    }

    /// Recess the faces (niches): each is kept inside the wall's faces and
    /// height and no deeper than leaves [`RECESS_MIN_BACK`] behind it; one
    /// that overlaps an opening or an earlier recess is left out. Call after
    /// [`Self::set_openings`].
    pub(crate) fn set_recesses(&mut self, recesses: Vec<Recess>) {
        let (lo, hi) = self.inner_range();
        let eps = 1e-4;
        let mut kept: Vec<Recess> = Vec::new();
        for mut r in recesses {
            if !(r.u0.is_finite() && r.u1.is_finite() && r.z0.is_finite() && r.z1.is_finite() && r.depth.is_finite()) {
                continue;
            }
            r.u0 = r.u0.max(lo + eps);
            r.u1 = r.u1.min(hi - eps);
            r.z0 = r.z0.max(self.base_z);
            r.z1 = r.z1.min(self.top_z);
            r.depth = r.depth.min(2.0 * self.half - RECESS_MIN_BACK);
            r.side = if r.side < 0.0 { -1.0 } else { 1.0 };
            if r.u1 - r.u0 <= eps || r.z1 - r.z0 <= eps || r.depth <= eps {
                continue;
            }
            let (u, z) = ((r.u0, r.u1), (r.z0, r.z1));
            let taken = self.openings.iter().any(|o| o.u0 < u.1 && u.0 < o.u1 && o.z0 < z.1 && z.0 < o.z1)
                || kept.iter().any(|k| k.overlaps(u, z));
            if !taken {
                kept.push(r);
            }
        }
        self.recesses = kept;
    }

    /// Exact plan area of a recess (between its face and its back).
    pub fn recess_area(&self, r: &Recess) -> f64 {
        let (face, back) = r.across(self.half);
        match &self.arc {
            Some(a) if a.radius > 1e-9 => {
                let turn = (r.u1 - r.u0) / a.radius;
                ((a.radius_at(face).powi(2) - a.radius_at(back).powi(2)) * 0.5 * turn).abs()
            }
            _ => (r.u1 - r.u0) * r.depth,
        }
    }

    /// The volume a recess takes out of the wall.
    pub fn recess_volume(&self, r: &Recess) -> f64 {
        self.recess_area(r) * (r.z1 - r.z0)
    }

    /// The recess of `element`, if it made one.
    pub fn recess_of(&self, element: ElementId) -> Option<&Recess> {
        self.recesses.iter().find(|r| r.element == element)
    }

    /// The recesses cut by a horizontal plane at `z`.
    pub fn recesses_at(&self, z: f64) -> impl Iterator<Item = &Recess> {
        self.recesses.iter().filter(move |r| r.z0 <= z && z <= r.z1)
    }

    /// Net volume: each column's plan area times its solid height, less the
    /// recesses. Computed analytically because the body solid omits end caps
    /// at joins (and meshes arcs with chords). A banded wall's is the sum of
    /// its layers' ([`Self::layer_volumes`]). Ends that follow a leaning
    /// wall (see [`EndPull`]) add or take what they slide over.
    pub fn volume(&self) -> f64 {
        if self.is_banded() {
            return (self.layer_volumes().iter().sum::<f64>() + self.pulled_volume()).max(0.0);
        }
        let body: f64 = self
            .columns
            .iter()
            .map(|c| {
                // Heights that vary along the wall are planes: their mean over the
                // footprint is their height at its centroid.
                let at = self.centroid_u(c);
                let height: f64 = self.intervals_at(c, at).iter().map(|(z0, z1)| z1 - z0).sum();
                let tips: f64 = [true, false]
                    .into_iter()
                    .filter(|&s| self.reaches_end(c, s))
                    .filter_map(|s| {
                        let height: f64 = self.tip_heights(c, s).iter().map(|(z0, z1)| z1 - z0).sum();
                        Some(crate::polygon::area(&self.tip_polygon(s)?) * height)
                    })
                    .sum();
                self.outline_area(c.left, c.right) * height + tips
            })
            .sum();
        let recessed: f64 = self.recesses.iter().map(|r| self.recess_volume(r)).sum();
        (body - recessed + self.pulled_volume()).max(0.0)
    }

    /// What the ends that follow a leaning wall add to the body (negative
    /// when they take from it): the wall's thickness times how far each end
    /// slides, summed over its height. The end grows the wall when it slides
    /// forward, the start when it slides back.
    pub fn pulled_volume(&self) -> f64 {
        if !self.is_pulled() || self.is_curved() {
            return 0.0;
        }
        let [start, end] = self.end_pull;
        2.0 * self.half * (end.over(self.base_z, self.top_z) - start.over(self.base_z, self.top_z))
    }

    /// The pieces `[u0, u1, bottom at u0, bottom at u1, top at u0, top at
    /// u1]` of the face on `side` from `ua` to `ub`, from a bottom running
    /// from `ba` to `bb` up to a top running from `za` to `zb`, that no
    /// recess opens.
    fn face_pieces(
        &self,
        side: f64,
        (ua, ub): (f64, f64),
        (ba, bb): (f64, f64),
        (za, zb): (f64, f64),
    ) -> Vec<[f64; 6]> {
        let (lo, hi) = (ua.min(ub), ua.max(ub));
        let lerp =
            |a: f64, b: f64, u: f64| if (ub - ua).abs() > 1e-12 { a + (b - a) * (u - ua) / (ub - ua) } else { a };
        let (bottom, top) = (|u: f64| lerp(ba, bb, u), |u: f64| lerp(za, zb, u));
        let (zmin, zmax) = (ba.min(bb), za.max(zb));
        let holes: Vec<&Recess> =
            self.recesses.iter().filter(|r| r.side == side && r.overlaps((lo, hi), (zmin, zmax))).collect();
        if holes.is_empty() {
            return vec![[lo, hi, bottom(lo), bottom(hi), top(lo), top(hi)]];
        }
        let mut cuts = vec![lo, hi];
        cuts.extend(holes.iter().flat_map(|r| [r.u0, r.u1]).filter(|u| *u > lo + 1e-9 && *u < hi - 1e-9));
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        let mut out = Vec::new();
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let mid = (a + b) * 0.5;
            let mut over: Vec<(f64, f64)> =
                holes.iter().filter(|r| r.u0 <= mid && mid <= r.u1).map(|r| (r.z0, r.z1)).collect();
            over.sort_by(|x, y| x.0.total_cmp(&y.0));
            let mut from = (bottom(a), bottom(b));
            for (h0, h1) in over {
                if h0 > from.0.min(from.1) + 1e-9 {
                    out.push([a, b, from.0.min(h0), from.1.min(h0), h0, h0]);
                }
                from = (from.0.max(h1), from.1.max(h1));
            }
            if top(a) > from.0 + 1e-9 || top(b) > from.1 + 1e-9 {
                out.push([a, b, from.0, from.1, top(a).max(from.0), top(b).max(from.1)]);
            }
        }
        out
    }

    /// Where along the centerline the centroid of a column's footprint lies
    /// (its middle in an arc wall, whose heights are level).
    fn centroid_u(&self, c: &Column) -> f64 {
        let mid = (c.left.0.max(c.right.0) + c.left.1.min(c.right.1)) * 0.5;
        if self.is_curved() || (self.top_profile.is_empty() && self.bottom_profile.is_empty()) {
            return mid;
        }
        let h = self.half;
        let quad =
            [DVec2::new(c.right.0, -h), DVec2::new(c.right.1, -h), DVec2::new(c.left.1, h), DVec2::new(c.left.0, h)];
        let (mut area, mut moment) = (0.0, 0.0);
        for i in 0..4 {
            let (a, b) = (quad[i], quad[(i + 1) % 4]);
            let cross = a.perp_dot(b);
            area += cross;
            moment += (a.x + b.x) * cross;
        }
        if area.abs() < 1e-15 { mid } else { moment / (3.0 * area) }
    }

    pub fn column_at(&self, u: f64) -> Option<&Column> {
        self.columns.iter().find(|c| c.left.0.max(c.right.0) <= u && u <= c.left.1.min(c.right.1))
    }

    /// Number of mesh segments along a column: one for straight walls.
    fn segments(&self, c: &Column) -> usize {
        match &self.arc {
            Some(a) => {
                let du = (c.left.1 - c.left.0).abs().max((c.right.1 - c.right.0).abs());
                segments(du / a.radius.max(1e-9), ARC_STEP)
            }
            None => 1,
        }
    }

    /// The left normal of the facet of the line `v` to the left of the
    /// centerline between `u0` and `u1`: the wall's normal at its middle (a
    /// chord of an arc is square to it), or the chord's own in a spline
    /// wall, whose chords are not.
    pub(crate) fn facet_normal(&self, u0: f64, u1: f64, v: f64) -> DVec2 {
        if self.spline.is_some()
            && let Some(d) = (self.world(u1, v) - self.world(u0, v)).try_normalize()
        {
            return if u1 >= u0 { d.perp() } else { -d.perp() };
        }
        self.normal_at((u0 + u1) * 0.5)
    }

    /// Where a column is split along the wall to mesh it, as fractions
    /// `(numerator, denominator)` of the way along it, from 0 to 1: its two
    /// ends for a straight wall, even steps of an arc, and for a spline
    /// wall every station of its centerline on either face (an end column's
    /// faces span different stretches when its end is mitered, so each
    /// station is taken on both).
    pub(crate) fn steps(&self, c: &Column) -> Vec<(f64, f64)> {
        let Some(path) = &self.spline else {
            let n = self.segments(c);
            return (0..=n).map(|i| (i as f64, n as f64)).collect();
        };
        let mut fractions = vec![0.0, 1.0];
        for (u0, u1) in [c.left, c.right] {
            let span = u1 - u0;
            if span > 1e-9 {
                fractions.extend(path.stations_between(u0, u1).map(|u| (u - u0) / span));
            }
        }
        fractions.sort_by(f64::total_cmp);
        fractions.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        fractions.into_iter().map(|f| (f, 1.0)).collect()
    }

    /// Exterior faces of the wall body (arc faces as smooth facets). A
    /// banded wall's is stepped across it (see [`Self::bands`]).
    pub fn to_solid(&self, color: [u8; 3]) -> Solid {
        let mut s = self.upright_solid(color);
        self.pull_ends(&mut s);
        if self.slant != 0.0 {
            s.shear(self.base_z, self.normal * self.slant);
        }
        s
    }

    /// Slides the ends of the upright body `s` that follow a leaning wall
    /// (see [`EndPull`]): the points of each end's cut, and whatever lies
    /// beyond it (its tip, a core run on into the other wall), move along
    /// the wall by the pull at their height. Faces stay flat: the side
    /// faces only grow or shrink, and the end's cut tilts as one plane.
    fn pull_ends(&self, s: &mut Solid) {
        if !self.is_pulled() || self.is_curved() {
            return;
        }
        let h = self.half.max(1e-9);
        let dir = self.dir.extend(0.0);
        let [start, end] = self.end_pull;
        s.slide(|p| {
            let (u, v) = self.local(p.truncate());
            // Across the wall, from the right face (0) to the left (1): the cut runs between their corners.
            let f = ((v + h) / (2.0 * h)).clamp(0.0, 1.0);
            let cut = |(left, right): (f64, f64)| right + (left - right) * f;
            if !end.is_none() && u >= cut(self.end_ext) - 1e-6 {
                p + dir * end.at(p.z, self.base_z)
            } else if !start.is_none() && u <= cut(self.start_ext) + 1e-6 {
                p + dir * start.at(p.z, self.base_z)
            } else {
                p
            }
        });
    }

    /// The body of the wall standing upright (before a slanted wall's shear).
    fn upright_solid(&self, color: [u8; 3]) -> Solid {
        if self.is_banded() {
            return self.banded_solid(color);
        }
        let mut s = Solid::new(self.element, Category::Wall, color);
        let h = self.half;
        let curved = self.is_curved();
        let flat = |v: DVec2| DVec3::new(v.x, v.y, 0.0);
        let quad = |u0: f64, v0: f64, u1: f64, v1: f64, z0: f64, z1: f64, n: DVec3| {
            let verts = vec![
                self.world3(u0, v0, z0),
                self.world3(u1, v1, z0),
                self.world3(u1, v1, z1),
                self.world3(u0, v0, z1),
            ];
            Face::new(verts, n)
        };
        // Faces of an arc or a spline are facets of one smooth surface.
        let side = |mut f: Face| {
            f.smooth = curved;
            f
        };
        // A quad whose bottom runs from `ba` to `bb` and top from `za` to `zb`
        // (at u0 and u1); corners where they meet are kept once, and one
        // with no area is left out.
        let slanted = |u0: f64, v0: f64, u1: f64, v1: f64, (ba, bb): (f64, f64), (za, zb): (f64, f64), n: DVec3| {
            let mut verts = vec![
                self.world3(u0, v0, ba),
                self.world3(u1, v1, bb),
                self.world3(u1, v1, zb),
                self.world3(u0, v0, za),
            ];
            verts.dedup_by(|a, b| a.distance(*b) < 1e-12);
            if verts.len() > 1 && verts.first().zip(verts.last()).is_some_and(|(a, b)| a.distance(*b) < 1e-12) {
                verts.pop();
            }
            (verts.len() >= 3).then(|| Face::new(verts, n))
        };
        for (ci, c) in self.columns.iter().enumerate() {
            let steps = self.steps(c);
            let at = |range: (f64, f64), (num, den): (f64, f64)| range.0 + (range.1 - range.0) * num / den;
            let last = c.solid.len().saturating_sub(1);
            for (k, &(z0, z1)) in c.solid.iter().enumerate() {
                // The top interval follows the profile, the bottom one an elevation profile's base; others are level.
                let top = |u: f64| if k == last { self.intervals_at(c, u).last().map_or(z1, |iv| iv.1) } else { z1 };
                let bottom = |u: f64| if k == 0 { self.intervals_at(c, u).first().map_or(z0, |iv| iv.0) } else { z0 };
                for step in steps.windows(2) {
                    let (l0, l1) = (at(c.left, step[0]), at(c.left, step[1]));
                    let (r0, r1) = (at(c.right, step[0]), at(c.right, step[1]));
                    let poly = [self.world(r0, -h), self.world(r1, -h), self.world(l1, h), self.world(l0, h)];
                    let tops = [top(r0), top(r1), top(l1), top(l0)];
                    let bottoms = [bottom(r0), bottom(r1), bottom(l1), bottom(l0)];
                    let upper: Vec<DVec3> = poly.iter().zip(tops).map(|(p, z)| DVec3::new(p.x, p.y, z)).collect();
                    let up = (upper[1] - upper[0]).cross(upper[2] - upper[0]).try_normalize().unwrap_or(DVec3::Z);
                    s.faces.push(Face::new(upper, up));
                    let lower: Vec<DVec3> =
                        poly.iter().zip(bottoms).rev().map(|(p, z)| DVec3::new(p.x, p.y, z)).collect();
                    let down = (lower[1] - lower[0]).cross(lower[2] - lower[0]).try_normalize().unwrap_or(-DVec3::Z);
                    s.faces.push(Face::new(lower, down));
                    let right_n = -flat(self.facet_normal(r0, r1, -h));
                    let left_n = flat(self.facet_normal(l0, l1, h));
                    // The faces, open where a recess is.
                    let right = self.face_pieces(-1.0, (r0, r1), (bottoms[0], bottoms[1]), (tops[0], tops[1]));
                    for [a, b, ba, bb, ta, tb] in right {
                        s.faces.extend(slanted(a, -h, b, -h, (ba, bb), (ta, tb), right_n).map(side));
                    }
                    let left = self.face_pieces(1.0, (l0, l1), (bottoms[3], bottoms[2]), (tops[3], tops[2]));
                    for [a, b, ba, bb, ta, tb] in left {
                        s.faces.extend(slanted(b, h, a, h, (bb, ba), (tb, ta), left_n).map(side));
                    }
                }
            }
            // Faces on the boundary with the next column where only one side is solid.
            if let Some(next) = self.columns.get(ci + 1) {
                let u = c.left.1;
                let along = flat(self.tangent(u));
                let (mine, theirs) = (self.intervals_at(c, u), self.intervals_at(next, u));
                for &iv in &mine {
                    let exposed = theirs
                        .iter()
                        .fold(vec![iv], |acc, &cut| acc.iter().flat_map(|&i| subtract(&[i], cut)).collect());
                    for (z0, z1) in exposed {
                        s.faces.push(quad(u, -h, u, h, z0, z1, along));
                    }
                }
                for &iv in &theirs {
                    let exposed =
                        mine.iter().fold(vec![iv], |acc, &cut| acc.iter().flat_map(|&i| subtract(&[i], cut)).collect());
                    for (z0, z1) in exposed {
                        s.faces.push(quad(u, h, u, -h, z0, z1, -along));
                    }
                }
            }
        }
        self.recess_faces(&mut s);
        // The tip an end carries at a junction: its top and bottom, and its
        // sides where no other wall closes the joint (instead of the cap).
        let ends = [(true, self.columns.first(), self.start_joined), (false, self.columns.last(), self.end_joined)];
        let mut tipped = [false, false];
        for (k, (at_start, col, joined)) in ends.into_iter().enumerate() {
            let (Some(col), Some(tip)) = (col, self.tip_polygon(at_start)) else { continue };
            tipped[k] = true;
            for (z0, z1) in self.tip_heights(col, at_start) {
                s.faces.push(Face::new(tip.iter().map(|p| DVec3::new(p.x, p.y, z1)).collect(), DVec3::Z));
                s.faces.push(Face::new(tip.iter().rev().map(|p| DVec3::new(p.x, p.y, z0)).collect(), -DVec3::Z));
                if joined {
                    continue;
                }
                for w in tip.windows(2) {
                    let (a, b) = (w[0], w[1]);
                    let n = (b - a).perp().normalize_or_zero();
                    let verts = vec![
                        DVec3::new(a.x, a.y, z0),
                        DVec3::new(b.x, b.y, z0),
                        DVec3::new(b.x, b.y, z1),
                        DVec3::new(a.x, a.y, z1),
                    ];
                    s.faces.push(Face::new(verts, -DVec3::new(n.x, n.y, 0.0)));
                }
            }
        }
        // End caps, omitted where another wall closes the joint.
        let cap = |s: &mut Solid, col: &Column, (ul, ur): (f64, f64), outward: f64| {
            let e = self.world(ul, h) - self.world(ur, -h);
            let mut n = e.perp().normalize_or_zero();
            if n.dot(self.tangent((ul + ur) * 0.5) * outward) < 0.0 {
                n = -n;
            }
            let n3 = DVec3::new(n.x, n.y, 0.0);
            let (at_r, at_l) = (self.intervals_at(col, ur), self.intervals_at(col, ul));
            for (&(br, tr), &(bl, tl)) in at_r.iter().zip(&at_l) {
                s.faces.extend(slanted(ur, -h, ul, h, (br, bl), (tr, tl), n3));
            }
        };
        if !self.start_joined
            && !tipped[0]
            && let Some(c) = self.columns.first()
        {
            cap(&mut s, c, self.start_ext, -1.0);
        }
        if !self.end_joined
            && !tipped[1]
            && let Some(c) = self.columns.last()
        {
            cap(&mut s, c, self.end_ext, 1.0);
        }
        s
    }

    /// Inside each recess: its back, its two sides, its bottom and its top.
    fn recess_faces(&self, s: &mut Solid) {
        let h = self.half;
        let curved = self.is_curved();
        let flat = |v: DVec2| DVec3::new(v.x, v.y, 0.0);
        let quad = |u0: f64, v0: f64, u1: f64, v1: f64, z0: f64, z1: f64, n: DVec3| {
            let verts = vec![
                self.world3(u0, v0, z0),
                self.world3(u1, v1, z0),
                self.world3(u1, v1, z1),
                self.world3(u0, v0, z1),
            ];
            Face::new(verts, n)
        };
        // Faces of an arc are facets of one smooth surface.
        let side = |mut f: Face| {
            f.smooth = curved;
            f
        };
        for r in &self.recesses {
            let (face, back) = r.across(h);
            let (lo, hi) = (face.min(back), face.max(back));
            let n = match &self.arc {
                Some(a) => segments((r.u1 - r.u0) / a.radius.max(1e-9), ARC_STEP),
                None => 1,
            };
            for i in 0..n {
                let at = |i: usize| r.u0 + (r.u1 - r.u0) * i as f64 / n as f64;
                let (a, b) = (at(i), at(i + 1));
                let out = flat(self.normal_at((a + b) * 0.5)) * r.side;
                // Seen from the open side the back runs the way that face of the wall does.
                let (from, to) = if r.side > 0.0 { (b, a) } else { (a, b) };
                s.faces.push(side(quad(from, back, to, back, r.z0, r.z1, out)));
            }
            s.faces.push(quad(r.u0, lo, r.u0, hi, r.z0, r.z1, flat(self.tangent(r.u0))));
            s.faces.push(quad(r.u1, hi, r.u1, lo, r.z0, r.z1, -flat(self.tangent(r.u1))));
            let mut floor = self.path(r.u0, r.u1, lo);
            floor.extend(self.path(r.u1, r.u0, hi));
            s.faces.push(Face::new(floor.iter().map(|p| DVec3::new(p.x, p.y, r.z0)).collect(), DVec3::Z));
            s.faces.push(Face::new(floor.iter().rev().map(|p| DVec3::new(p.x, p.y, r.z1)).collect(), -DVec3::Z));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn line(a: (f64, f64), b: (f64, f64)) -> WallLine {
        WallLine {
            start: DVec2::new(a.0, a.1),
            end: DVec2::new(b.0, b.1),
            half: 0.1,
            join_start: true,
            join_end: true,
            bulge: 0.0,
            drawn: [DVec2::new(a.0, a.1), DVec2::new(b.0, b.1)],
            path: None,
        }
    }

    fn geom(walls: &[WallLine], i: usize) -> WallGeom {
        let s = resolve_join(walls, i, true);
        let e = resolve_join(walls, i, false);
        let mut g = WallGeom::new(ElementId(i as u64), walls[i].clone(), 0.0, 3.0, s, e, vec![]);
        g.set_openings(vec![]);
        g
    }

    #[test]
    fn free_wall_volume() {
        let g = geom(&[line((0.0, 0.0), (5.0, 0.0))], 0);
        assert!((g.to_solid([0; 3]).volume() - 5.0 * 0.2 * 3.0).abs() < 1e-9);
    }

    #[test]
    fn l_join_miters_both_walls() {
        let walls = [line((0.0, 0.0), (4.0, 0.0)), line((4.0, 0.0), (4.0, 3.0))];
        let a = geom(&walls, 0);
        // Wall A runs +X with left face towards +Y (the inside of the corner).
        assert!((a.end_ext.0 - 3.9).abs() < 1e-9, "{:?}", a.end_ext);
        assert!((a.end_ext.1 - 4.1).abs() < 1e-9, "{:?}", a.end_ext);
        assert!(a.end_joined && !a.start_joined);
        let b = geom(&walls, 1);
        // Wall B runs +Y with its left face towards -X (also the inside).
        assert!((b.start_ext.0 - 0.1).abs() < 1e-9 && (b.start_ext.1 - (-0.1)).abs() < 1e-9, "{:?}", b.start_ext);
    }

    #[test]
    fn t_join_stops_at_face() {
        let walls = [line((0.0, 0.0), (6.0, 0.0)), line((3.0, 0.0), (3.0, 4.0))];
        let b = geom(&walls, 1);
        assert!((b.start_ext.0 - 0.1).abs() < 1e-9 && (b.start_ext.1 - 0.1).abs() < 1e-9);
        let a = geom(&walls, 0);
        assert!(!a.start_joined && !a.end_joined);
    }

    /// A niche: the wall keeps its columns, loses the recess's volume and
    /// gets an open face with the recess's five faces behind it.
    #[test]
    fn a_recess_opens_one_face_and_takes_its_volume() {
        let walls = [line((0.0, 0.0), (4.0, 0.0))];
        let mut g = geom(&walls, 0);
        g.set_openings(Vec::new());
        let whole = g.volume();
        let plain = g.to_solid([200; 3]).faces.len();
        let niche = |u0: f64, side: f64, depth: f64| Recess {
            element: ElementId(9),
            u0,
            u1: u0 + 1.0,
            z0: 0.5,
            z1: 1.5,
            side,
            depth,
        };
        g.set_recesses(vec![
            niche(1.0, 1.0, 0.1),
            // Overlapping the first: left out. Deeper than the wall: stops short of its other face.
            niche(1.5, -1.0, 0.1),
            niche(2.5, -1.0, 9.0),
        ]);
        assert_eq!(g.recesses.len(), 2);
        assert_eq!(g.columns.len(), 1, "the wall is not split");
        let deep = 2.0 * g.half - RECESS_MIN_BACK;
        assert!((g.recesses[1].depth - deep).abs() < 1e-12);
        assert!((whole - g.volume() - (0.1 + deep)).abs() < 1e-9, "1 m x 1 m recesses");
        let solid = g.to_solid([200; 3]);
        // Each recess: its face in four pieces instead of one, and five faces inside.
        assert_eq!(solid.faces.len(), plain + 2 * (3 + 5));
        // The back of the first one stands 10 cm inside the left face, facing left.
        let back = solid
            .faces
            .iter()
            .find(|f| f.normal.y > 0.9 && f.verts.iter().all(|v| (v.y - (g.half - 0.1)).abs() < 1e-9))
            .expect("the back of the recess");
        let (min, max) = back.verts.iter().fold((DVec3::MAX, DVec3::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        assert!((min.x - 1.0).abs() < 1e-9 && (max.x - 2.0).abs() < 1e-9 && (min.z - 0.5).abs() < 1e-9);
        // The mesh is closed and wound outward: its volume is the wall's less the recesses.
        assert!((solid.volume() - g.volume()).abs() < 1e-9, "{} vs {}", solid.volume(), g.volume());
    }

    /// In an arc wall the recess follows the arc: its exact volume, and a
    /// closed mesh whose chords come within a part in a thousand of it.
    #[test]
    fn a_recess_follows_an_arc_wall() {
        let walls = [arc((0.0, 0.0), (6.0, 0.0), quarter())];
        let mut g = geom(&walls, 0);
        g.set_openings(Vec::new());
        let whole = g.volume();
        for side in [1.0, -1.0] {
            let r = Recess { element: ElementId(9), u0: 1.0, u1: 2.5, z0: 0.3, z1: 1.3, side, depth: 0.08 };
            g.set_recesses(vec![r]);
            let r = &g.recesses[0];
            let a = g.arc.unwrap();
            // A ring sector: the mean radius of the band, its width, its angle.
            let (face, back) = r.across(g.half);
            let mean = (a.radius_at(face) + a.radius_at(back)) * 0.5;
            let expected = mean * 0.08 * (1.5 / a.radius);
            assert!((g.recess_area(r) - expected).abs() < 1e-9, "{} vs {expected}", g.recess_area(r));
            assert!((whole - g.volume() - expected).abs() < 1e-9);
            let mesh = g.to_solid([0; 3]).volume();
            assert!((mesh - g.volume()).abs() < g.volume() * 1e-3, "{mesh} vs {}", g.volume());
        }
    }

    #[test]
    fn opening_removes_volume() {
        let walls = [line((0.0, 0.0), (5.0, 0.0))];
        let mut g = geom(&walls, 0);
        g.set_openings(vec![Opening { element: ElementId(9), u0: 1.0, u1: 2.0, z0: 1.0, z1: 2.0, plain: false }]);
        assert_eq!(g.columns.len(), 3);
        assert_eq!(g.columns[1].solid, vec![(0.0, 1.0), (2.0, 3.0)]);
        let v = g.to_solid([0; 3]).volume();
        assert!((v - (3.0 - 0.2)).abs() < 1e-9, "{v}");
    }

    #[test]
    fn disallowed_ends_stay_square_and_neighbors_ignore_them() {
        // An L corner at (4, 0).
        let mut walls = [line((0.0, 0.0), (4.0, 0.0)), line((4.0, 0.0), (4.0, 3.0))];
        assert!(resolve_join(&walls, 0, false).is_some());
        assert!(resolve_join(&walls, 1, true).is_some());
        walls[0].join_end = false;
        assert!(resolve_join(&walls, 0, false).is_none());
        // The neighbor no longer miters against it either.
        assert!(resolve_join(&walls, 1, true).is_none());
    }

    #[test]
    fn ends_at_the_face_or_slightly_short_join_in_a_t() {
        // Half thickness 0.1: an end at the face (0.1) and one 3 cm short (0.13) both join.
        for y in [0.0, 0.1, 0.13] {
            let walls = [line((0.0, 0.0), (6.0, 0.0)), line((3.0, y), (3.0, 2.0))];
            let j = resolve_join(&walls, 1, true).unwrap_or_else(|| panic!("no join at {y}"));
            assert_eq!(j.host, Some(0));
            // Cut along the face y = 0.1, measured from the end along the wall.
            assert!((j.ray_left - (0.1 - y)).abs() < 1e-9 && (j.ray_right - (0.1 - y)).abs() < 1e-9, "{y}: {j:?}");
        }
        // Too far away: no join.
        let walls = [line((0.0, 0.0), (6.0, 0.0)), line((3.0, 0.3), (3.0, 2.0))];
        assert!(resolve_join(&walls, 1, true).is_none());
    }

    #[test]
    fn junctions_of_three_or_four_walls_run_one_pair_through() {
        // Collinear pair meeting at (2, 0) plus a wall going up.
        let walls = [line((0.0, 0.0), (2.0, 0.0)), line((2.0, 0.0), (4.0, 0.0)), line((2.0, 0.0), (2.0, 2.0))];
        let a = resolve_join(&walls, 0, false).unwrap();
        let b = resolve_join(&walls, 1, true).unwrap();
        assert_eq!((a.ray_left, a.ray_right, a.host), (0.0, 0.0, None));
        assert_eq!((b.ray_left, b.ray_right, b.host), (0.0, 0.0, None));
        let c = resolve_join(&walls, 2, true).unwrap();
        assert!(c.host.is_some());
        assert!((c.ray_left - 0.1).abs() < 1e-9 && (c.ray_right - 0.1).abs() < 1e-9);
        // A plus: the thicker pair runs through.
        let mut plus = [
            line((0.0, 0.0), (2.0, 0.0)),
            line((2.0, 0.0), (4.0, 0.0)),
            line((2.0, -2.0), (2.0, 0.0)),
            line((2.0, 0.0), (2.0, 2.0)),
        ];
        plus[2].half = 0.15;
        plus[3].half = 0.15;
        assert_eq!(resolve_join(&plus, 2, false).map(|j| j.host), Some(None));
        assert_eq!(resolve_join(&plus, 0, false).and_then(|j| j.host), Some(2));
        // Collinear walls of the same thickness meet without a seam; different ones keep it.
        let pair = [line((0.0, 0.0), (2.0, 0.0)), line((2.0, 0.0), (4.0, 0.0))];
        assert!(resolve_join(&pair, 0, false).is_some());
        let mut pair = pair;
        pair[1].half = 0.2;
        assert!(resolve_join(&pair, 0, false).is_none());
    }

    /// Walls ending at the origin with no pair running through (issue #601):
    /// their footprints fill the joint with no overlap and no gap, and nothing
    /// of them lies outside the walls' bands.
    fn assert_junction_fills_the_joint(walls: &[WallLine]) {
        let geoms: Vec<WallGeom> = (0..walls.len()).map(|i| geom(walls, i)).collect();
        for g in &geoms {
            let at_origin = g.origin.length() < 1e-9;
            assert!(if at_origin { g.start_joined } else { g.end_joined }, "every wall joins at the point");
        }
        assert_eq!(geoms.iter().filter(|g| !g.start_tip.is_empty() || !g.end_tip.is_empty()).count(), 1);
        let prints: Vec<Vec<DVec2>> = geoms.iter().map(|g| g.footprint()).collect();
        // The half-band of each wall from the point outward (`margin` inside its edges).
        let band = |g: &WallGeom, p: DVec2, margin: f64| {
            let (u, v) = g.local(p);
            let from_point = if g.origin.length() < 1e-9 { u } else { g.length - u };
            v.abs() < g.half - margin && from_point > margin
        };
        let step = 0.0047;
        for i in 0..256 {
            for j in 0..256 {
                let p = DVec2::new(-0.6 + step * i as f64, -0.6 + step * j as f64);
                let count = prints.iter().filter(|f| crate::polygon::contains(f, p)).count();
                assert!(count <= 1, "{p} lies in {count} walls");
                if geoms.iter().any(|g| band(g, p, 1e-3)) {
                    assert_eq!(count, 1, "{p} is in a wall's band but in no footprint");
                }
                // Within a wall's band carried on past the point (so nothing sticks out).
                if count == 1 {
                    assert!(geoms.iter().any(|g| band(g, p, -1e-3 - g.length)), "{p} lies outside every band");
                }
            }
        }
        // The mesh of each wall, closed, holds its volume (a tip's included).
        for g in &geoms {
            let mut closed = g.clone();
            (closed.start_joined, closed.end_joined) = (false, false);
            let (mesh, volume) = (closed.to_solid([0; 3]).volume(), g.volume());
            let area = crate::polygon::area(&g.footprint());
            assert!((mesh - volume).abs() < 1e-9 && (volume - area * 3.0).abs() < 1e-9, "{mesh} {volume} {area}");
        }
    }

    #[test]
    fn three_walls_at_a_point_with_no_pair_through_meet_cleanly() {
        // Down to the point, along to it and off at 45° (the issue's corner).
        let walls = [line((0.0, 2.0), (0.0, 0.0)), line((-2.0, 0.0), (0.0, 0.0)), line((0.0, 0.0), (1.5, -1.5))];
        assert_junction_fills_the_joint(&walls);
        // The thickest wall carries the middle.
        let mut thick = walls.clone();
        thick[1].half = 0.15;
        assert_junction_fills_the_joint(&thick);
        assert!(!geom(&thick, 1).end_tip.is_empty());
        // A Y, a narrow fork, and four walls.
        let at = |deg: f64, out: bool| {
            let p = DVec2::from_angle(deg.to_radians()) * 2.0;
            if out { line((0.0, 0.0), (p.x, p.y)) } else { line((p.x, p.y), (0.0, 0.0)) }
        };
        assert_junction_fills_the_joint(&[at(90.0, true), at(210.0, false), at(330.0, true)]);
        assert_junction_fills_the_joint(&[at(0.0, true), at(30.0, true), at(60.0, false)]);
        assert_junction_fills_the_joint(&[at(10.0, true), at(80.0, false), at(170.0, true), at(250.0, true)]);
        // Two walls along each other: every end stays square (and nothing panics).
        let along = [at(0.0, true), at(0.1, true), at(120.0, true)];
        assert!((0..3).all(|i| resolve_join(&along, i, true).is_none()));
    }

    fn arc(a: (f64, f64), b: (f64, f64), bulge: f64) -> WallLine {
        WallLine { bulge, ..line(a, b) }
    }

    /// Bulge of a quarter circle (sweep 90°).
    fn quarter() -> f64 {
        (std::f64::consts::PI / 8.0).tan()
    }

    #[test]
    fn free_arc_wall_volume_is_exact() {
        // A quarter circle of radius 4: 2π m long, 0.2 thick, 3 high.
        let g = geom(&[arc((4.0, 0.0), (0.0, 4.0), quarter())], 0);
        let expected = 2.0 * std::f64::consts::PI * 0.2 * 3.0;
        assert!((g.length - 2.0 * std::f64::consts::PI).abs() < 1e-9);
        assert!((g.volume() - expected).abs() < 1e-9, "{} vs {expected}", g.volume());
        // The meshed body is close (chords of 3° lose a little).
        let meshed = g.to_solid([0; 3]).volume();
        assert!((meshed - expected).abs() < 2e-3 * expected, "{meshed}");
        // Faces are concentric arcs: every footprint point is 3.9 or 4.1 from the center.
        for p in g.footprint() {
            let r = p.length();
            assert!((r - 3.9).abs() < 1e-9 || (r - 4.1).abs() < 1e-9, "{p}");
        }
        let (u, v) = g.local(DVec2::from_angle(0.3) * 4.05);
        assert!((u - 1.2).abs() < 1e-9 && (v - -0.05).abs() < 1e-9, "{u} {v}");
    }

    #[test]
    fn arc_and_straight_walls_meet_at_shared_corners() {
        // A straight wall along +X ending where a quarter circle (center at the origin) starts.
        let walls = [line((0.0, 0.0), (4.0, 0.0)), arc((4.0, 0.0), (0.0, 4.0), quarter())];
        let (a, b) = (geom(&walls, 0), geom(&walls, 1));
        assert!(a.end_joined && b.start_joined);
        let fa = a.footprint();
        let fb = b.footprint();
        // The end corners of the straight wall are corners of the arc wall's outline.
        let shared = fa.iter().filter(|p| fb.iter().any(|q| q.distance(**p) < 1e-9)).count();
        assert_eq!(shared, 2, "{fa:?} / {fb:?}");
        // Inner corner on the inner circle and the line y = 0.1, outer on y = -0.1, r = 4.1.
        let inner = DVec2::new((3.9f64 * 3.9 - 0.01).sqrt(), 0.1);
        let outer = DVec2::new((4.1f64 * 4.1 - 0.01).sqrt(), -0.1);
        assert!(fa.iter().any(|p| p.distance(inner) < 1e-9) && fa.iter().any(|p| p.distance(outer) < 1e-9));
        // Joined, the two pieces fill the corner exactly: area of each analytic outline.
        let total = a.outline_area((a.start_ext.0, a.end_ext.0), (a.start_ext.1, a.end_ext.1))
            + b.outline_area((b.start_ext.0, b.end_ext.0), (b.start_ext.1, b.end_ext.1));
        assert!(total > 0.2 * (4.0 + 2.0 * std::f64::consts::PI) - 0.05, "{total}");
    }

    #[test]
    fn straight_wall_meets_the_face_of_an_arc_wall() {
        // A half circle of radius 4 through (0, 4) and a wall from the center up to it.
        let walls = [arc((4.0, 0.0), (-4.0, 0.0), 1.0), line((0.0, 0.0), (0.0, 4.0))];
        let j = resolve_join(&walls, 1, false).unwrap();
        assert_eq!(j.host, Some(0));
        let cut = 4.0 - (3.9f64 * 3.9 - 0.01).sqrt();
        assert!((j.ray_left - cut).abs() < 1e-9 && (j.ray_right - cut).abs() < 1e-9, "{j:?}");
        // The arc's inner face opens there.
        let b = geom(&walls, 1);
        assert!((b.end_ext.0 - (4.0 - cut)).abs() < 1e-9);
        // Two arcs continuing each other (a full circle) butt square.
        let ring = [arc((4.0, 0.0), (-4.0, 0.0), 1.0), arc((-4.0, 0.0), (4.0, 0.0), 1.0)];
        let j = resolve_join(&ring, 0, false).unwrap();
        assert_eq!((j.ray_left, j.ray_right), (0.0, 0.0));
        let total: f64 = (0..2).map(|i| geom(&ring, i).volume()).sum();
        let annulus = std::f64::consts::PI * (4.1 * 4.1 - 3.9 * 3.9) * 3.0;
        assert!((total - annulus).abs() < 1e-9, "{total} vs {annulus}");
    }

    #[test]
    fn faces_open_where_walls_meet_them() {
        let walls = [line((0.0, 0.0), (6.0, 0.0)), line((3.0, 0.1), (3.0, 2.0))];
        let mut host = geom(&walls, 0);
        host.face_gaps.push((1.0, 2.9, 3.1));
        assert_eq!(host.face_segments(1.0, 0.0, 6.0), vec![(0.0, 2.9), (3.1, 6.0)]);
        assert_eq!(host.face_segments(-1.0, 0.0, 6.0), vec![(0.0, 6.0)]);
    }
}
