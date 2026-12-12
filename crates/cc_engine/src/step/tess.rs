//! Triangles of one face of a boundary representation: its bounding loops
//! are found in the parameters of its surface, closed where they wrap
//! around a periodic surface, and triangulated there (constrained
//! Delaunay) with points inside on a grid fine enough for the tolerance;
//! each triangle then faces the way the face does.

use super::geom::{Frame, Surface};
use glam::{DVec2, DVec3};
use spade::{ConstrainedDelaunayTriangulation, HasPosition, Point2, Triangulation};

/// Most grid points inside one face.
const MAX_GRID: f64 = 20_000.0;

/// A bounding loop of a face: its points in order (the last joins the first).
pub struct Loop {
    pub points: Vec<DVec3>,
    /// The bound runs the way its edges do (FACE_BOUND's orientation).
    pub forward: bool,
}

/// A point of a ring in the surface's parameters; `p` is its exact place
/// when known (points of edges), else the surface gives it.
#[derive(Debug, Clone, Copy)]
struct Pt {
    uv: DVec2,
    p: Option<DVec3>,
}

type Ring = Vec<Pt>;

#[derive(Debug, Clone, Copy)]
struct V {
    position: Point2<f64>,
    p: Option<DVec3>,
}

impl HasPosition for V {
    type Scalar = f64;
    fn position(&self) -> Point2<f64> {
        self.position
    }
}

/// A plane through a loop (Newell's method), for faces without a surface.
pub fn fitted_plane(points: &[DVec3]) -> Option<Surface> {
    let mut n = DVec3::ZERO;
    let mut c = DVec3::ZERO;
    for (i, a) in points.iter().enumerate() {
        let b = points.get((i + 1) % points.len())?;
        n += DVec3::new((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
        c += *a;
    }
    let n = n.try_normalize()?;
    let c = c / points.len() as f64;
    Some(Surface::Plane(Frame::new(c, n, n.any_orthonormal_vector())))
}

/// The triangles of a face on `surface`, bounded by `loops`, facing along
/// the surface's normal (against it when `sense` is false), within `tol`
/// of the surface; none when the loops cannot be laid out on it.
pub fn face(surface: &Surface, loops: &[Loop], sense: bool, tol: f64) -> Option<Vec<[DVec3; 3]>> {
    let periods = surface.periods();
    // Each loop in parameters, unwrapped along periodic ones, with how many periods it winds.
    let mut plain: Vec<Ring> = Vec::new();
    let mut wrapped: Vec<(Ring, usize, i64, bool)> = Vec::new();
    for l in loops {
        let (ring, winds) = unwrap(surface, &l.points, periods);
        if ring.len() < 3 {
            continue;
        }
        match winds {
            (0, 0) => plain.push(ring),
            (k, 0) => wrapped.push((ring, 0, k, l.forward)),
            (0, k) => wrapped.push((ring, 1, k, l.forward)),
            _ => return None,
        }
    }
    let rings: Vec<Ring> = match wrapped.len() {
        0 => {
            let outer = plain.iter().enumerate().max_by(|a, b| extent(a.1).total_cmp(&extent(b.1)))?.0;
            let anchor = centroid(plain.get(outer)?);
            plain.iter().map(|r| shifted_near(r, anchor, periods)).collect()
        }
        1 => {
            let (ring, axis, winds, forward) = wrapped.pop()?;
            // The far side closes in a point: the face lies left of the loop in the parameters, which
            // are right-handed about the surface's normal (swapped axes turn that over).
            let along = winds.signum() * if forward { 1 } else { -1 } * if sense { 1 } else { -1 };
            let up = if axis == 0 { along > 0 } else { along < 0 };
            if axis != 0 {
                return None;
            }
            let (lo, hi) = surface.v_ends()?;
            let period = periods.0?;
            let chain = increasing(&ring, axis, winds, period);
            let far = if up { hi } else { lo };
            let (s, e) = (chain.first()?.uv.x, chain.last()?.uv.x);
            let mut cap = chain;
            cap.push(Pt { uv: DVec2::new(e, far), p: None });
            cap.push(Pt { uv: DVec2::new(s, far), p: None });
            let anchor = centroid(&cap);
            let mut out = vec![cap];
            out.extend(plain.iter().map(|r| shifted_near(r, anchor, periods)));
            out
        }
        2 => {
            let (b, axis_b, winds_b, _) = wrapped.pop()?;
            let (a, axis, winds_a, _) = wrapped.pop()?;
            if axis != axis_b {
                return None;
            }
            let period = if axis == 0 { periods.0? } else { periods.1? };
            let band = band(&a, winds_a, &b, winds_b, axis, period)?;
            let anchor = centroid(&band);
            let mut out = vec![band];
            out.extend(plain.iter().map(|r| shifted_near(r, anchor, periods)));
            out
        }
        _ => return None,
    };
    triangulate(surface, &rings, sense, tol)
}

/// A loop's points in the surface's parameters, each periodic one kept
/// continuous, and how many periods the loop winds along each. Points where
/// the first parameter is undefined (an apex, a pole) take those of their
/// neighbours, one on each side.
fn unwrap(surface: &Surface, points: &[DVec3], (pu, pv): (Option<f64>, Option<f64>)) -> (Ring, (i64, i64)) {
    let projected: Vec<(Pt, bool)> = points
        .iter()
        .map(|p| {
            let q = surface.project(*p);
            (Pt { uv: DVec2::new(q.u, q.v), p: Some(*p) }, q.singular)
        })
        .filter(|(pt, _)| pt.uv.is_finite())
        .collect();
    let n = projected.len();
    let mut ring: Ring = Vec::with_capacity(n + 4);
    let near = |x: f64, to: f64, period: Option<f64>| match period {
        Some(p) if p > 0.0 => x + ((to - x) / p).round() * p,
        _ => x,
    };
    for i in 0..n {
        let Some(&(pt, singular)) = projected.get(i) else { continue };
        if singular && pu.is_some() {
            // One point at the u of the point before, one at that of the point after.
            let before = (1..n).map(|k| (i + n - k) % n).find_map(|k| projected.get(k).filter(|q| !q.1));
            let after = (1..n).map(|k| (i + k) % n).find_map(|k| projected.get(k).filter(|q| !q.1));
            for q in [before, after].into_iter().flatten() {
                ring.push(Pt { uv: DVec2::new(q.0.uv.x, pt.uv.y), p: pt.p });
            }
            continue;
        }
        ring.push(pt);
    }
    // Continuous along the periodic parameters.
    for i in 1..ring.len() {
        let prev = ring[i - 1].uv;
        let uv = &mut ring[i].uv;
        uv.x = near(uv.x, prev.x, pu);
        uv.y = near(uv.y, prev.y, pv);
    }
    let winds = match (ring.first(), ring.last()) {
        (Some(first), Some(last)) => {
            let count = |a: f64, b: f64, period: Option<f64>| match period {
                Some(p) if p > 0.0 => ((b - a) / p).round() as i64,
                _ => 0,
            };
            let (cu, cv) = (near(first.uv.x, last.uv.x, pu), near(first.uv.y, last.uv.y, pv));
            (count(first.uv.x, cu, pu), count(first.uv.y, cv, pv))
        }
        _ => (0, 0),
    };
    ring.dedup_by(|a, b| a.uv.distance_squared(b.uv) < 1e-24);
    (ring, winds)
}

fn centroid(ring: &[Pt]) -> DVec2 {
    ring.iter().map(|p| p.uv).sum::<DVec2>() / ring.len().max(1) as f64
}

fn extent(ring: &Ring) -> f64 {
    let (lo, hi) = ring.iter().fold((DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)), |(lo, hi), p| {
        (lo.min(p.uv), hi.max(p.uv))
    });
    (hi - lo).length()
}

/// `ring` moved by whole periods to lie nearest `anchor`.
fn shifted_near(ring: &Ring, anchor: DVec2, (pu, pv): (Option<f64>, Option<f64>)) -> Ring {
    let c = centroid(ring);
    let shift = |d: f64, period: Option<f64>| period.filter(|p| *p > 0.0).map_or(0.0, |p| (d / p).round() * p);
    let by = DVec2::new(shift(anchor.x - c.x, pu), shift(anchor.y - c.y, pv));
    ring.iter().map(|p| Pt { uv: p.uv + by, p: p.p }).collect()
}

/// The coordinate along `axis` and across it.
fn along(uv: DVec2, axis: usize) -> (f64, f64) {
    if axis == 0 { (uv.x, uv.y) } else { (uv.y, uv.x) }
}

fn from_along(a: f64, b: f64, axis: usize) -> DVec2 {
    if axis == 0 { DVec2::new(a, b) } else { DVec2::new(b, a) }
}

/// A loop winding once along `axis`, run so that coordinate grows, from its
/// first point to that point one period on.
fn increasing(ring: &Ring, axis: usize, winds: i64, period: f64) -> Ring {
    let mut chain: Ring = ring.clone();
    if winds < 0 {
        chain.reverse();
        // Reversed, it is no longer continuous from the old last point back to the first.
        for i in 1..chain.len() {
            let (prev, _) = along(chain[i - 1].uv, axis);
            let (a, b) = along(chain[i].uv, axis);
            let a = a + ((prev - a) / period).round() * period;
            chain[i].uv = from_along(a, b, axis);
        }
    }
    if let Some(first) = chain.first().copied() {
        let (a, b) = along(first.uv, axis);
        chain.push(Pt { uv: from_along(a + period, b, axis), p: first.p });
    }
    chain
}

/// The part of the chain (growing along `axis`, one period long) from `s` to
/// `s + period`, the ends found between its points.
fn cut(chain: &Ring, axis: usize, s: f64, period: f64) -> Option<Ring> {
    let (c0, _) = along(chain.first()?.uv, axis);
    // The start, moved by whole periods to fall within the chain.
    let s = s + ((c0 - s) / period).ceil() * period;
    // Two turns, so any start has a full period after it.
    let mut twice = chain.clone();
    twice.extend(chain.iter().skip(1).map(|p| {
        let (a, b) = along(p.uv, axis);
        Pt { uv: from_along(a + period, b, axis), p: p.p }
    }));
    let at = |x: f64| -> Option<Pt> {
        let w = twice.windows(2).find(|w| along(w[0].uv, axis).0 <= x && x <= along(w[1].uv, axis).0)?;
        let (a0, a1) = (along(w[0].uv, axis).0, along(w[1].uv, axis).0);
        let t = if a1 > a0 { (x - a0) / (a1 - a0) } else { 0.0 };
        Some(Pt { uv: w[0].uv.lerp(w[1].uv, t), p: None })
    };
    let mut out = vec![at(s)?];
    out.extend(twice.iter().filter(|p| {
        let a = along(p.uv, axis).0;
        a > s && a < s + period
    }));
    out.push(at(s + period)?);
    Some(out)
}

/// The ring of a face between two loops that each wind once around a
/// periodic parameter (a cylinder's side between two circles).
fn band(a: &Ring, winds_a: i64, b: &Ring, winds_b: i64, axis: usize, period: f64) -> Option<Ring> {
    let a = increasing(a, axis, winds_a, period);
    let b = increasing(b, axis, winds_b, period);
    let s = along(a.first()?.uv, axis).0;
    let mut b = cut(&b, axis, s, period)?;
    // Back to the window of `a`.
    let shift = s - along(b.first()?.uv, axis).0;
    for p in &mut b {
        let (x, y) = along(p.uv, axis);
        p.uv = from_along(x + shift, y, axis);
    }
    let mut ring = a;
    ring.extend(b.into_iter().rev());
    Some(ring)
}

/// Whether `p` is inside the rings (even-odd).
fn inside(rings: &[Vec<DVec2>], p: DVec2) -> bool {
    let mut odd = false;
    for ring in rings {
        let n = ring.len();
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                odd = !odd;
            }
        }
    }
    odd
}

/// Constrained Delaunay triangles of the rings, with grid points inside
/// curved surfaces, back on the surface and facing its way.
fn triangulate(surface: &Surface, rings: &[Ring], sense: bool, tol: f64) -> Option<Vec<[DVec3; 3]>> {
    let all: Vec<DVec2> = rings.iter().flatten().map(|p| p.uv).collect();
    let lo = all.iter().copied().fold(DVec2::splat(f64::INFINITY), DVec2::min);
    let hi = all.iter().copied().fold(DVec2::splat(f64::NEG_INFINITY), DVec2::max);
    if !(lo.is_finite() && hi.is_finite()) {
        return None;
    }
    let size = hi - lo;
    // Parameters scaled to lengths at the middle, so triangles are not stretched.
    let mid = (lo + hi) / 2.0;
    let h = (size.max_element() * 1e-3).max(1e-9);
    let metric = |d: DVec2| (surface.eval(mid.x + d.x, mid.y + d.y) - surface.eval(mid.x - d.x, mid.y - d.y)).length();
    let scale_of = |m: f64, h: f64| if m.is_finite() && m > 1e-12 { m / (2.0 * h) } else { 1.0 };
    let scale = DVec2::new(scale_of(metric(DVec2::new(h, 0.0)), h), scale_of(metric(DVec2::new(0.0, h)), h));
    let to = |uv: DVec2| (uv - lo) * scale;
    let scaled: Vec<Vec<DVec2>> = rings.iter().map(|r| r.iter().map(|p| to(p.uv)).collect()).collect();

    let mut cdt = ConstrainedDelaunayTriangulation::<V>::new();
    for ring in rings {
        let mut handles = Vec::with_capacity(ring.len());
        for p in ring {
            let q = to(p.uv);
            if let Ok(h) = cdt.insert(V { position: Point2::new(q.x, q.y), p: p.p }) {
                handles.push(h);
            }
        }
        for i in 0..handles.len() {
            let (a, b) = (handles[i], handles[(i + 1) % handles.len()]);
            if a == b || cdt.exists_constraint(a, b) {
                continue;
            }
            if cdt.try_add_constraint(a, b).is_empty() && !cdt.exists_constraint(a, b) {
                cdt.add_constraint_and_split(a, b, |p| V { position: p, p: None });
            }
        }
    }
    if !matches!(surface, Surface::Plane(_)) {
        let reach = surface_reach(surface, rings);
        let (mut du, mut dv) = surface.steps(tol, reach, (size.x, size.y), (lo.x, lo.y));
        let count = (size.x / du) * (size.y / dv);
        if !count.is_finite() {
            return None;
        }
        if count > MAX_GRID {
            let k = (count / MAX_GRID).sqrt();
            (du, dv) = (du * k, dv * k);
        }
        let (nu, nv) = ((size.x / du).floor() as usize, (size.y / dv).floor() as usize);
        for i in 1..=nu {
            for j in 1..=nv {
                let uv = lo + DVec2::new(size.x * i as f64 / (nu + 1) as f64, size.y * j as f64 / (nv + 1) as f64);
                let q = to(uv);
                if inside(&scaled, q) {
                    let _ = cdt.insert(V { position: Point2::new(q.x, q.y), p: None });
                }
            }
        }
    }

    let back = |v: &V| -> (DVec3, DVec2) {
        let uv = lo + DVec2::new(v.position.x, v.position.y) / scale;
        (v.p.unwrap_or_else(|| surface.eval(uv.x, uv.y)), uv)
    };
    let mut out = Vec::new();
    for f in cdt.inner_faces() {
        let [a, b, c] = f.vertices().map(|v| *v.data());
        let centre =
            DVec2::new(a.position.x + b.position.x + c.position.x, a.position.y + b.position.y + c.position.y) / 3.0;
        if !inside(&scaled, centre) {
            continue;
        }
        let ((pa, ua), (pb, ub), (pc, uc)) = (back(&a), back(&b), back(&c));
        let n = (pb - pa).cross(pc - pa);
        if !n.is_finite() || n.length_squared() <= 0.0 {
            continue;
        }
        let m = (ua + ub + uc) / 3.0;
        let facing = surface.normal(m.x, m.y) * if sense { 1.0 } else { -1.0 };
        out.push(if n.dot(facing) < 0.0 { [pa, pc, pb] } else { [pa, pb, pc] });
    }
    Some(out)
}

/// How far the face's points lie from the axis of a surface of revolution.
fn surface_reach(surface: &Surface, rings: &[Ring]) -> f64 {
    let frame = match surface {
        Surface::Cone(f, ..) | Surface::Revolution(f, _) => f,
        _ => return 0.0,
    };
    rings
        .iter()
        .flatten()
        .map(|p| {
            let l = frame.local(p.p.unwrap_or_else(|| surface.eval(p.uv.x, p.uv.y)));
            l.x.hypot(l.y)
        })
        .fold(0.0, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn circle(r: f64, z: f64, n: usize) -> Vec<DVec3> {
        (0..n)
            .map(|k| DVec3::new(r * (TAU * k as f64 / n as f64).cos(), r * (TAU * k as f64 / n as f64).sin(), z))
            .collect()
    }

    fn area(t: &[[DVec3; 3]]) -> f64 {
        t.iter().map(|[a, b, c]| (*b - *a).cross(*c - *a).length() / 2.0).sum()
    }

    #[test]
    fn a_cylinder_between_two_circles_is_a_band() {
        let s = Surface::Cylinder(Frame::IDENTITY, 1.0);
        let loops = [
            Loop { points: circle(1.0, 0.0, 64), forward: true },
            Loop { points: circle(1.0, 2.0, 64).into_iter().rev().collect(), forward: true },
        ];
        let t = face(&s, &loops, true, 0.001).unwrap();
        assert!((area(&t) - TAU * 2.0).abs() < 0.05, "{}", area(&t));
        // Facing out.
        for [a, b, c] in &t {
            let n = (*b - *a).cross(*c - *a);
            let m = (*a + *b + *c) / 3.0;
            assert!(n.dot(DVec3::new(m.x, m.y, 0.0)) > 0.0);
        }
    }

    #[test]
    fn a_cone_closes_at_its_apex() {
        // Radius 1 at v = 0, closing at v = -1 (45 degrees).
        let s = Surface::Cone(Frame::IDENTITY, 1.0, 1.0);
        let t = face(&s, &[Loop { points: circle(1.0, 0.0, 64), forward: false }], true, 0.001).unwrap();
        let slant = TAU * 1.0 * 2f64.sqrt() / 2.0;
        assert!((area(&t) - slant).abs() < 0.05, "{} {}", area(&t), slant);
    }

    #[test]
    fn a_plane_keeps_its_holes() {
        let s = Surface::Plane(Frame::IDENTITY);
        let outer = Loop { points: circle(2.0, 0.0, 64), forward: true };
        let hole = Loop { points: circle(1.0, 0.0, 64).into_iter().rev().collect(), forward: true };
        let t = face(&s, &[outer, hole], false, 0.001).unwrap();
        let ring = std::f64::consts::PI * 3.0;
        assert!((area(&t) - ring).abs() < 0.05);
        assert!(t.iter().all(|[a, b, c]| (*b - *a).cross(*c - *a).z < 0.0));
    }
}
