//! The curves and surfaces of STEP boundary representations, in the file's
//! length unit: evaluation, the parameter of a point on them and how finely
//! to sample them for a chord tolerance.

use glam::{DVec3, DVec4};
use std::f64::consts::{FRAC_PI_2, TAU};

/// Largest angle between two samples of a circle, however coarse the tolerance.
const MAX_STEP: f64 = TAU / 16.0;
/// Smallest angle between two samples, however fine the tolerance.
const MIN_STEP: f64 = TAU / 720.0;
/// Most samples of one span of a spline.
const MAX_SPAN_SAMPLES: usize = 64;
/// Most control points of a curve, and rows or columns of a surface.
pub const MAX_CONTROL: usize = 100_000;

/// A right-handed frame: origin and unit axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub o: DVec3,
    pub x: DVec3,
    pub y: DVec3,
    pub z: DVec3,
}

impl Frame {
    #[cfg(test)]
    pub const IDENTITY: Frame = Frame { o: DVec3::ZERO, x: DVec3::X, y: DVec3::Y, z: DVec3::Z };

    /// The frame at `o` with `z` along `axis` and `x` towards `reference` (made perpendicular).
    pub fn new(o: DVec3, axis: DVec3, reference: DVec3) -> Frame {
        let z = axis.try_normalize().unwrap_or(DVec3::Z);
        let x = (reference - z * reference.dot(z)).try_normalize().unwrap_or_else(|| z.any_orthonormal_vector());
        Frame { o, x, y: z.cross(x), z }
    }

    pub fn point(&self, l: DVec3) -> DVec3 {
        self.o + self.x * l.x + self.y * l.y + self.z * l.z
    }

    pub fn local(&self, p: DVec3) -> DVec3 {
        let d = p - self.o;
        DVec3::new(d.dot(self.x), d.dot(self.y), d.dot(self.z))
    }
}

/// The angle step that keeps a circle of `radius` within `tol` of its chords.
pub fn angle_step(radius: f64, tol: f64) -> f64 {
    if !(radius > tol && tol > 0.0) {
        return MAX_STEP;
    }
    (2.0 * (1.0 - tol / radius).clamp(-1.0, 1.0).acos()).clamp(MIN_STEP, MAX_STEP)
}

/// A non-uniform rational B-spline: control points, their weights (none
/// when all are 1) and the full knot vector.
#[derive(Debug, Clone)]
pub struct Spline {
    pub degree: usize,
    pub points: Vec<DVec3>,
    pub weights: Option<Vec<f64>>,
    pub knots: Vec<f64>,
    pub closed: bool,
}

impl Spline {
    /// The spline, if its sizes agree and its numbers are finite.
    pub fn new(
        degree: usize,
        points: Vec<DVec3>,
        weights: Option<Vec<f64>>,
        mults: &[usize],
        knots: &[f64],
        closed: bool,
    ) -> Option<Spline> {
        let knots = expand(mults, knots, points.len() + degree + 1)?;
        let weights = weights.filter(|w| w.len() == points.len() && w.iter().all(|w| w.is_finite() && *w > 0.0));
        let ok = (1..=25).contains(&degree) && points.len() > degree && points.iter().all(|p| p.is_finite());
        ok.then_some(Spline { degree, points, weights, knots, closed })
    }

    pub fn domain(&self) -> (f64, f64) {
        let n = self.points.len();
        (self.knots.get(self.degree).copied().unwrap_or(0.0), self.knots.get(n).copied().unwrap_or(1.0))
    }

    fn homogeneous(&self, i: usize) -> DVec4 {
        let p = self.points.get(i).copied().unwrap_or(DVec3::ZERO);
        let w = self.weights.as_ref().and_then(|w| w.get(i)).copied().unwrap_or(1.0);
        (p * w).extend(w)
    }

    pub fn eval(&self, t: f64) -> DVec3 {
        project(self.eval_h(t, &|i| self.homogeneous(i)))
    }

    /// De Boor's algorithm over the homogeneous points `at`.
    fn eval_h(&self, t: f64, at: &dyn Fn(usize) -> DVec4) -> DVec4 {
        let (lo, hi) = self.domain();
        let t = if self.closed && hi > lo { lo + (t - lo).rem_euclid(hi - lo) } else { t.clamp(lo, hi) };
        de_boor(self.degree, &self.knots, self.points.len(), t, at)
    }

    /// The knots inside the domain, the ends included, without repeats.
    pub fn breaks(&self) -> Vec<f64> {
        breaks(&self.knots, self.degree, self.points.len())
    }
}

fn breaks(knots: &[f64], degree: usize, n: usize) -> Vec<f64> {
    let mut out: Vec<f64> = knots.get(degree..=n).unwrap_or_default().to_vec();
    out.dedup_by(|a, b| (*a - *b).abs() <= 1e-12 * (1.0 + b.abs()));
    out
}

fn project(h: DVec4) -> DVec3 {
    if h.w.abs() > 1e-300 { h.truncate() / h.w } else { h.truncate() }
}

/// The knot vector from distinct knots and their multiplicities, if it has `len` entries and never decreases.
fn expand(mults: &[usize], knots: &[f64], len: usize) -> Option<Vec<f64>> {
    if mults.len() != knots.len() || len > MAX_CONTROL * 2 {
        return None;
    }
    let mut out = Vec::with_capacity(len);
    for (m, k) in mults.iter().zip(knots) {
        if out.len() + m > len || !k.is_finite() {
            return None;
        }
        out.extend(std::iter::repeat_n(*k, *m));
    }
    (out.len() == len && out.windows(2).all(|w| w[0] <= w[1])).then_some(out)
}

/// The point at `t` of the B-spline of `degree` with `n` control points (`at`, homogeneous).
fn de_boor(degree: usize, knots: &[f64], n: usize, t: f64, at: &dyn Fn(usize) -> DVec4) -> DVec4 {
    let knot = |i: usize| knots.get(i).copied().unwrap_or(0.0);
    // The span: degree <= k < n with knot(k) <= t < knot(k + 1) (the last span holds the end).
    let mut k = degree;
    while k + 1 < n && knot(k + 1) <= t {
        k += 1;
    }
    let mut d: Vec<DVec4> = (0..=degree).map(|j| at(j + k - degree)).collect();
    for r in 1..=degree {
        for j in (r..=degree).rev() {
            let (a, b) = (knot(j + k - degree), knot(j + 1 + k - r));
            let alpha = if b - a > 0.0 { (t - a) / (b - a) } else { 0.0 };
            d[j] = d[j - 1] * (1.0 - alpha) + d[j] * alpha;
        }
    }
    d[degree]
}

/// A curve of an edge or of a swept surface.
#[derive(Debug, Clone)]
pub enum Curve {
    /// Through `o` along the unit `d`; the parameter is the distance.
    Line {
        o: DVec3,
        d: DVec3,
    },
    Circle {
        f: Frame,
        r: f64,
    },
    Ellipse {
        f: Frame,
        a: f64,
        b: f64,
    },
    Spline(Spline),
    /// The parameter runs from 0 at the first point to `len - 1` at the last.
    Polyline(Vec<DVec3>),
}

impl Curve {
    pub fn eval(&self, t: f64) -> DVec3 {
        match self {
            Curve::Line { o, d } => *o + *d * t,
            Curve::Circle { f, r } => f.point(DVec3::new(r * t.cos(), r * t.sin(), 0.0)),
            Curve::Ellipse { f, a, b } => f.point(DVec3::new(a * t.cos(), b * t.sin(), 0.0)),
            Curve::Spline(s) => s.eval(t),
            Curve::Polyline(p) => {
                let last = p.len().saturating_sub(1);
                let t = t.clamp(0.0, last as f64);
                let i = (t.floor() as usize).min(last.saturating_sub(1));
                let (a, b) = (p.get(i).copied().unwrap_or_default(), p.get(i + 1).copied().unwrap_or_default());
                a.lerp(b, t - i as f64)
            }
        }
    }

    /// The period of a closed curve.
    pub fn period(&self) -> Option<f64> {
        match self {
            Curve::Circle { .. } | Curve::Ellipse { .. } => Some(TAU),
            Curve::Spline(s) if s.closed => Some(s.domain().1 - s.domain().0).filter(|p| *p > 0.0),
            _ => None,
        }
    }

    /// The parameter range (lines: none).
    pub fn domain(&self) -> Option<(f64, f64)> {
        match self {
            Curve::Line { .. } => None,
            Curve::Circle { .. } | Curve::Ellipse { .. } => Some((0.0, TAU)),
            Curve::Spline(s) => Some(s.domain()),
            Curve::Polyline(p) => Some((0.0, p.len().saturating_sub(1) as f64)),
        }
    }

    /// The parameter of the point of the curve closest to `p`.
    pub fn param(&self, p: DVec3) -> f64 {
        match self {
            Curve::Line { o, d } => (p - *o).dot(*d),
            Curve::Circle { f, .. } => {
                let l = f.local(p);
                l.y.atan2(l.x).rem_euclid(TAU)
            }
            Curve::Ellipse { f, a, b } => {
                let l = f.local(p);
                (l.y / b.max(1e-300)).atan2(l.x / a.max(1e-300)).rem_euclid(TAU)
            }
            _ => self.closest(|q| q.distance_squared(p)),
        }
    }

    /// The parameter where `cost` of the curve's point is least: the best
    /// of samples, then refined around it.
    pub fn closest(&self, cost: impl Fn(DVec3) -> f64) -> f64 {
        let Some((lo, hi)) = self.domain() else { return 0.0 };
        let samples = self.sample_params(lo, hi, 0.0);
        let mut best = (f64::INFINITY, lo);
        for t in &samples {
            let c = cost(self.eval(*t));
            if c < best.0 {
                best = (c, *t);
            }
        }
        let step = samples.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
        refine1(best.1, step, lo, hi, |t| cost(self.eval(t)))
    }

    /// Parameters from `t0` to `t1` (both included) close enough together
    /// for chords within `tol` (0: a fixed fine sampling).
    pub fn sample_params(&self, t0: f64, t1: f64, tol: f64) -> Vec<f64> {
        let even = |n: usize| -> Vec<f64> {
            let n = n.max(1);
            (0..=n).map(|k| t0 + (t1 - t0) * k as f64 / n as f64).collect()
        };
        match self {
            Curve::Line { .. } => vec![t0, t1],
            Curve::Circle { r, .. } => even(((t1 - t0).abs() / angle_step(*r, tol.max(r * 1e-4))).ceil() as usize),
            Curve::Ellipse { a, b, .. } => {
                let r = a.max(*b);
                even(((t1 - t0).abs() / angle_step(r, tol.max(r * 1e-4))).ceil() as usize)
            }
            Curve::Polyline(_) => {
                let mut out = vec![t0];
                let (lo, hi) = (t0.min(t1), t0.max(t1));
                let mut inner: Vec<f64> = ((lo.floor() as i64 + 1)..=(hi.ceil() as i64 - 1))
                    .map(|i| i as f64)
                    .filter(|i| *i > lo && *i < hi)
                    .collect();
                if t1 < t0 {
                    inner.reverse();
                }
                out.extend(inner);
                out.push(t1);
                out
            }
            Curve::Spline(s) => {
                // Each span of the domain the range covers, sampled by how far it bends.
                let (lo, hi) = s.domain();
                let period = hi - lo;
                let mut cuts = vec![t0, t1];
                for b in s.breaks() {
                    for k in -2..=2 {
                        let b = if s.closed { b + k as f64 * period } else { b };
                        if b > t0.min(t1) && b < t0.max(t1) {
                            cuts.push(b);
                        }
                    }
                }
                cuts.sort_by(f64::total_cmp);
                cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
                let mut out = vec![cuts.first().copied().unwrap_or(t0)];
                for w in cuts.windows(2) {
                    let n = span_samples(s.degree, tol, |t| self.eval(t), w[0], w[1]);
                    out.extend((1..=n).map(|k| w[0] + (w[1] - w[0]) * k as f64 / n as f64));
                }
                if t1 < t0 {
                    out.reverse();
                }
                out
            }
        }
    }
}

/// How many pieces a span of a curve of `degree` from `a` to `b` needs for
/// chords within `tol` (0: a fixed number), by how far its middle strays from the chord.
fn span_samples(degree: usize, tol: f64, at: impl Fn(f64) -> DVec3, a: f64, b: f64) -> usize {
    if degree <= 1 {
        return 1;
    }
    if tol <= 0.0 {
        return 8;
    }
    let (pa, pm, pb) = (at(a), at((a + b) / 2.0), at(b));
    let quarter = at(a + (b - a) * 0.25).distance((pa + pm) / 2.0);
    let dev = pm.distance((pa + pb) / 2.0).max(quarter * 4.0);
    // A parabola's deviation falls with the square of the pieces.
    ((dev / tol).sqrt().ceil() as usize).clamp(2, MAX_SPAN_SAMPLES)
}

/// Refine a minimum of `f` near `t` (samples `step` apart) by golden-section search, within `lo..hi`.
fn refine1(t: f64, step: f64, lo: f64, hi: f64, f: impl Fn(f64) -> f64) -> f64 {
    let (mut a, mut b) = ((t - step).max(lo), (t + step).min(hi));
    if b.partial_cmp(&a) != Some(std::cmp::Ordering::Greater) {
        return t;
    }
    let g = 0.618_033_988_749_894_9;
    let (mut c, mut d) = (b - g * (b - a), a + g * (b - a));
    let (mut fc, mut fd) = (f(c), f(d));
    for _ in 0..60 {
        if fc < fd {
            (b, d, fd) = (d, c, fc);
            c = b - g * (b - a);
            fc = f(c);
        } else {
            (a, c, fc) = (c, d, fd);
            d = a + g * (b - a);
            fd = f(d);
        }
    }
    (a + b) / 2.0
}

/// A B-spline surface: rows of control points along u, each along v.
#[derive(Debug, Clone)]
pub struct SplineSurface {
    pub du: usize,
    pub dv: usize,
    pub points: Vec<Vec<DVec3>>,
    pub weights: Option<Vec<Vec<f64>>>,
    pub ku: Vec<f64>,
    pub kv: Vec<f64>,
    pub closed_u: bool,
    pub closed_v: bool,
}

impl SplineSurface {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        (du, dv): (usize, usize),
        points: Vec<Vec<DVec3>>,
        weights: Option<Vec<Vec<f64>>>,
        (mu, mv): (&[usize], &[usize]),
        (ku, kv): (&[f64], &[f64]),
        (closed_u, closed_v): (bool, bool),
    ) -> Option<SplineSurface> {
        let rows = points.len();
        let cols = points.first().map_or(0, Vec::len);
        let square = points.iter().all(|r| r.len() == cols && r.iter().all(|p| p.is_finite()));
        if !(square && (1..=25).contains(&du) && (1..=25).contains(&dv) && rows > du && cols > dv)
            || rows.saturating_mul(cols) > MAX_CONTROL
        {
            return None;
        }
        let weights = weights.filter(|w| {
            w.len() == rows && w.iter().all(|r| r.len() == cols && r.iter().all(|x| x.is_finite() && *x > 0.0))
        });
        let ku = expand(mu, ku, rows + du + 1)?;
        let kv = expand(mv, kv, cols + dv + 1)?;
        Some(SplineSurface { du, dv, points, weights, ku, kv, closed_u, closed_v })
    }

    pub fn domain(&self) -> ((f64, f64), (f64, f64)) {
        let (rows, cols) = (self.points.len(), self.points.first().map_or(0, Vec::len));
        let k = |v: &[f64], i: usize| v.get(i).copied().unwrap_or(0.0);
        ((k(&self.ku, self.du), k(&self.ku, rows)), (k(&self.kv, self.dv), k(&self.kv, cols)))
    }

    pub fn eval(&self, u: f64, v: f64) -> DVec3 {
        let ((u0, u1), (v0, v1)) = self.domain();
        let wrap = |t: f64, lo: f64, hi: f64, closed: bool| {
            if closed && hi > lo { lo + (t - lo).rem_euclid(hi - lo) } else { t.clamp(lo, hi) }
        };
        let (u, v) = (wrap(u, u0, u1, self.closed_u), wrap(v, v0, v1, self.closed_v));
        let rows = self.points.len();
        let cols = self.points.first().map_or(0, Vec::len);
        let row = |i: usize| -> DVec4 {
            let at = |j: usize| {
                let p = self.points.get(i).and_then(|r| r.get(j)).copied().unwrap_or_default();
                let w = self.weights.as_ref().and_then(|w| w.get(i)?.get(j).copied()).unwrap_or(1.0);
                (p * w).extend(w)
            };
            de_boor(self.dv, &self.kv, cols, v, &at)
        };
        project(de_boor(self.du, &self.ku, rows, u, &row))
    }

    pub fn breaks_u(&self) -> Vec<f64> {
        breaks(&self.ku, self.du, self.points.len())
    }

    pub fn breaks_v(&self) -> Vec<f64> {
        breaks(&self.kv, self.dv, self.points.first().map_or(0, Vec::len))
    }
}

/// The surface of a face.
#[derive(Debug, Clone)]
pub enum Surface {
    Plane(Frame),
    /// Radius about the frame's z; u the angle, v the height.
    Cylinder(Frame, f64),
    /// Radius at v = 0 and the tangent of the half angle.
    Cone(Frame, f64, f64),
    /// u the longitude, v the latitude.
    Sphere(Frame, f64),
    /// Major and minor radius; u about z, v about the tube.
    Torus(Frame, f64, f64),
    /// `curve` turned about the frame's z by u; v the curve's parameter.
    Revolution(Frame, Curve),
    /// `curve` (parameter u) moved along the unit `dir` by v.
    Extrusion(Curve, DVec3),
    Spline(Box<SplineSurface>),
}

/// Where a point projects on a surface: its parameters, and whether the
/// surface's first parameter is undefined there (a cone's apex, a pole).
#[derive(Debug, Clone, Copy)]
pub struct Projected {
    pub u: f64,
    pub v: f64,
    pub singular: bool,
}

impl Surface {
    pub fn eval(&self, u: f64, v: f64) -> DVec3 {
        match self {
            Surface::Plane(f) => f.point(DVec3::new(u, v, 0.0)),
            Surface::Cylinder(f, r) => f.point(DVec3::new(r * u.cos(), r * u.sin(), v)),
            Surface::Cone(f, r, t) => {
                let rho = r + v * t;
                f.point(DVec3::new(rho * u.cos(), rho * u.sin(), v))
            }
            Surface::Sphere(f, r) => f.point(DVec3::new(r * v.cos() * u.cos(), r * v.cos() * u.sin(), r * v.sin())),
            Surface::Torus(f, big, small) => {
                let rho = big + small * v.cos();
                f.point(DVec3::new(rho * u.cos(), rho * u.sin(), small * v.sin()))
            }
            Surface::Revolution(f, c) => {
                let l = f.local(c.eval(v));
                let (s, co) = u.sin_cos();
                f.point(DVec3::new(l.x * co - l.y * s, l.x * s + l.y * co, l.z))
            }
            Surface::Extrusion(c, d) => c.eval(u) + *d * v,
            Surface::Spline(s) => s.eval(u, v),
        }
    }

    /// The parameters of the point of the surface closest to `p` (for
    /// points on it; analytic surfaces read them off directly).
    pub fn project(&self, p: DVec3) -> Projected {
        let plain = |u: f64, v: f64| Projected { u, v, singular: false };
        match self {
            Surface::Plane(f) => {
                let l = f.local(p);
                plain(l.x, l.y)
            }
            Surface::Cylinder(f, _) => {
                let l = f.local(p);
                Projected { u: l.y.atan2(l.x), v: l.z, singular: l.x.hypot(l.y) < 1e-12 }
            }
            Surface::Cone(f, r, t) => {
                let l = f.local(p);
                let rho = r + l.z * t;
                Projected { u: l.y.atan2(l.x), v: l.z, singular: rho.abs() < 1e-9 * (1.0 + r.abs()) }
            }
            Surface::Sphere(f, r) => {
                let l = f.local(p);
                let h = l.x.hypot(l.y);
                Projected { u: l.y.atan2(l.x), v: l.z.atan2(h), singular: h < 1e-9 * (1.0 + r.abs()) }
            }
            Surface::Torus(f, big, _) => {
                let l = f.local(p);
                let h = l.x.hypot(l.y);
                plain(l.y.atan2(l.x), l.z.atan2(h - big))
            }
            Surface::Revolution(f, c) => {
                let l = f.local(p);
                let h = l.x.hypot(l.y);
                // Turned back into the plane of the curve's start, then found on the curve by its distance
                // from the axis and its height.
                let v = c.closest(|q| {
                    let m = f.local(q);
                    (m.x.hypot(m.y) - h).powi(2) + (m.z - l.z).powi(2)
                });
                let m = f.local(c.eval(v));
                let u = l.y.atan2(l.x) - m.y.atan2(m.x);
                Projected { u, v, singular: h < 1e-9 }
            }
            Surface::Extrusion(c, d) => {
                let u = c.closest(|q| {
                    let e = p - q;
                    (e - *d * e.dot(*d)).length_squared()
                });
                plain(u, (p - c.eval(u)).dot(*d))
            }
            Surface::Spline(s) => {
                let (u, v) = spline_project(s, p);
                plain(u, v)
            }
        }
    }

    /// The periods of the parameters (u, v) that wrap around.
    pub fn periods(&self) -> (Option<f64>, Option<f64>) {
        match self {
            Surface::Plane(_) => (None, None),
            Surface::Cylinder(..) | Surface::Cone(..) | Surface::Sphere(..) | Surface::Revolution(..) => {
                (Some(TAU), None)
            }
            Surface::Torus(..) => (Some(TAU), Some(TAU)),
            Surface::Extrusion(c, _) => (c.period(), None),
            Surface::Spline(s) => {
                let ((u0, u1), (v0, v1)) = s.domain();
                (s.closed_u.then_some(u1 - u0), s.closed_v.then_some(v1 - v0))
            }
        }
    }

    /// The range of v up to where the surface closes in a point (a
    /// cone's apex, a sphere's poles), for faces bounded by one loop around it.
    pub fn v_ends(&self) -> Option<(f64, f64)> {
        match self {
            Surface::Cone(_, r, t) if t.abs() > 1e-12 => {
                let apex = -r / t;
                Some((apex, apex))
            }
            Surface::Sphere(..) => Some((-FRAC_PI_2, FRAC_PI_2)),
            Surface::Revolution(_, c) => c.domain(),
            Surface::Spline(s) => Some(s.domain().1),
            _ => None,
        }
    }

    /// The surface's unit normal at (u, v), by its parametrization (zero where it has none).
    pub fn normal(&self, u: f64, v: f64) -> DVec3 {
        if let Surface::Plane(f) = self {
            return f.z;
        }
        let h = 1e-6;
        let pu = self.eval(u + h, v) - self.eval(u - h, v);
        let pv = self.eval(u, v + h) - self.eval(u, v - h);
        pu.cross(pv).try_normalize().unwrap_or(DVec3::ZERO)
    }

    /// Parameter steps between the points inside a face that keep its
    /// triangles within `tol`, for a face whose parameters span `size` and
    /// whose points lie at most `reach` from the axis.
    pub fn steps(&self, tol: f64, reach: f64, size: (f64, f64), at: (f64, f64)) -> (f64, f64) {
        let coarse = (size.0.max(1e-12), size.1.max(1e-12));
        match self {
            Surface::Plane(_) => coarse,
            Surface::Cylinder(_, r) => {
                let du = angle_step(*r, tol);
                (du, (r * du).max(1e-12))
            }
            Surface::Cone(..) => {
                let du = angle_step(reach, tol);
                (du, (reach * du).max(1e-12))
            }
            Surface::Sphere(_, r) => (angle_step(*r, tol), angle_step(*r, tol)),
            Surface::Torus(_, big, small) => (angle_step(big + small, tol), angle_step(*small, tol)),
            Surface::Revolution(_, c) => {
                let samples = c.sample_params(at.1, at.1 + size.1, tol).len().max(2) - 1;
                (angle_step(reach, tol), size.1.max(1e-12) / samples as f64)
            }
            Surface::Extrusion(c, _) => {
                let samples = c.sample_params(at.0, at.0 + size.0, tol).len().max(2) - 1;
                let du = size.0.max(1e-12) / samples as f64;
                let metric = self.eval(at.0 + du, at.1).distance(self.eval(at.0, at.1));
                (du, metric.max(1e-12))
            }
            Surface::Spline(s) => {
                let along = |breaks: Vec<f64>, lo: f64, hi: f64, degree: usize, at: &dyn Fn(f64) -> DVec3| {
                    let mut finest = hi - lo;
                    for w in breaks.windows(2) {
                        if w[1] < lo || w[0] > hi {
                            continue;
                        }
                        let n = span_samples(degree, tol, at, w[0], w[1]);
                        finest = finest.min((w[1] - w[0]) / n as f64);
                    }
                    finest.max(1e-12)
                };
                let mid = (at.0 + size.0 / 2.0, at.1 + size.1 / 2.0);
                let du = along(s.breaks_u(), at.0, at.0 + size.0, s.du, &|u| s.eval(u, mid.1));
                let dv = along(s.breaks_v(), at.1, at.1 + size.1, s.dv, &|v| s.eval(mid.0, v));
                (du, dv)
            }
        }
    }
}

/// The parameters of the point of a spline surface closest to `p`: the
/// best of a grid of samples, then Gauss-Newton steps.
fn spline_project(s: &SplineSurface, p: DVec3) -> (f64, f64) {
    let ((u0, u1), (v0, v1)) = s.domain();
    let grid = |breaks: Vec<f64>| -> Vec<f64> {
        let mut out = Vec::new();
        for w in breaks.windows(2) {
            out.extend((0..4).map(|k| w[0] + (w[1] - w[0]) * k as f64 / 4.0));
        }
        out.extend(breaks.last());
        // Very fine knot vectors are sampled more sparsely.
        let keep = out.len().div_ceil(64).max(1);
        out.into_iter().step_by(keep).collect()
    };
    let (us, vs) = (grid(s.breaks_u()), grid(s.breaks_v()));
    let mut best = (f64::INFINITY, u0, v0);
    for u in &us {
        for v in &vs {
            let d = s.eval(*u, *v).distance_squared(p);
            if d < best.0 {
                best = (d, *u, *v);
            }
        }
    }
    let (_, mut u, mut v) = best;
    let (hu, hv) = ((u1 - u0).abs().max(1e-9) * 1e-6, (v1 - v0).abs().max(1e-9) * 1e-6);
    for _ in 0..20 {
        let q = s.eval(u, v);
        let su = (s.eval(u + hu, v) - s.eval(u - hu, v)) / (2.0 * hu);
        let sv = (s.eval(u, v + hv) - s.eval(u, v - hv)) / (2.0 * hv);
        let r = p - q;
        let (a, b, c) = (su.dot(su), su.dot(sv), sv.dot(sv));
        let det = a * c - b * b;
        if det.abs().is_nan() || det.abs() <= 1e-300 {
            break;
        }
        let (gu, gv) = (su.dot(r), sv.dot(r));
        let (du, dv) = ((c * gu - b * gv) / det, (a * gv - b * gu) / det);
        if !(du.is_finite() && dv.is_finite()) {
            break;
        }
        let clamp = |t: f64, lo: f64, hi: f64, closed: bool| if closed { t } else { t.clamp(lo, hi) };
        u = clamp(u + du, u0, u1, s.closed_u);
        v = clamp(v + dv, v0, v1, s.closed_v);
        if du.abs() < hu && dv.abs() < hv {
            break;
        }
    }
    (u, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quadratic_rational_spline_draws_a_quarter_circle() {
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let points = vec![DVec3::X, DVec3::new(1.0, 1.0, 0.0), DVec3::Y];
        let s = Spline::new(2, points, Some(vec![1.0, w, 1.0]), &[3, 3], &[0.0, 1.0], false).unwrap();
        for k in 0..=10 {
            let p = s.eval(k as f64 / 10.0);
            assert!((p.length() - 1.0).abs() < 1e-12, "{p}");
        }
        let c = Curve::Spline(s);
        let t = c.param(DVec3::new(w, w, 0.0));
        assert!((c.eval(t) - DVec3::new(w, w, 0.0)).length() < 1e-9);
    }

    #[test]
    fn mismatched_knots_are_refused() {
        assert!(Spline::new(2, vec![DVec3::X, DVec3::Y, DVec3::Z], None, &[3, 2], &[0.0, 1.0], false).is_none());
        assert!(Spline::new(2, vec![DVec3::X, DVec3::Y, DVec3::Z], None, &[3, 3], &[1.0, 0.0], false).is_none());
    }

    #[test]
    fn bilinear_spline_surface_projects_back() {
        let points = vec![vec![DVec3::ZERO, DVec3::Y], vec![DVec3::X, DVec3::new(1.0, 1.0, 1.0)]];
        let s =
            SplineSurface::new((1, 1), points, None, (&[2, 2], &[2, 2]), (&[0.0, 1.0], &[0.0, 1.0]), (false, false))
                .unwrap();
        let p = s.eval(0.3, 0.7);
        let (u, v) = spline_project(&s, p);
        assert!((u - 0.3).abs() < 1e-6 && (v - 0.7).abs() < 1e-6, "{u} {v}");
    }

    #[test]
    fn circle_steps_follow_the_tolerance() {
        assert!((angle_step(1.0, 0.0) - MAX_STEP).abs() < 1e-12);
        let fine = angle_step(0.025, 0.0002);
        assert!(fine < MAX_STEP && fine > MIN_STEP);
        // The chord of the step strays tol from the arc.
        assert!((0.025 * (1.0 - (fine / 2.0).cos()) - 0.0002).abs() < 1e-9);
    }
}
