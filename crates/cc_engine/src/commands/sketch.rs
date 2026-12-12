//! Sketched outlines: the curves of floors, ceilings, roofs and masses
//! (see [`cc_core::sketch`]), given to the commands that create them as
//! `curves`, read with `sketch_get` and drawn again with `sketch_set`.

use super::create::{check_openings, check_roof_holes};
use super::edit;
use crate::error::{EngineError, Result};
use crate::refs::{self, Point, finite, point};
use crate::registry::{Command, CommandKind};
use crate::session::Session;
use crate::t;
use cc_core::ElementKind;
use cc_core::sketch::{Profile, Sketch, SketchCurve, SketchError};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A curve of a sketch. Rectangles and polygons become their sides (lines).
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CurveArg {
    /// A straight line.
    Line {
        /// Start point `[x, y]`.
        start: Point,
        /// End point `[x, y]`.
        end: Point,
    },
    /// A circular arc between two points: by its `bulge` (tan of a quarter of
    /// the turn, positive counter-clockwise, 1 for a half circle) or a point
    /// it passes `through`.
    Arc {
        /// Start point `[x, y]`.
        start: Point,
        /// End point `[x, y]`.
        end: Point,
        /// Bulge: tan(sweep / 4), positive turning counter-clockwise.
        #[serde(default)]
        bulge: Option<f64>,
        /// A point on the arc between its ends.
        #[serde(default)]
        through: Option<Point>,
    },
    /// A whole circle.
    Circle {
        /// Center `[x, y]`.
        center: Point,
        /// Radius, meters.
        radius: f64,
    },
    /// An ellipse, or a part of it from `start` turning by `sweep` degrees
    /// (of its parameter angle).
    Ellipse {
        /// Center `[x, y]`.
        center: Point,
        /// Semi-axes `[along its x, along its y]`, meters.
        radii: Point,
        /// Angle of its x axis from the plan's, degrees (default 0).
        #[serde(default)]
        rotation: f64,
        /// Parameter angle where a partial ellipse starts, degrees (default 0).
        #[serde(default)]
        start: f64,
        /// Turn of a partial ellipse, degrees (default 360: the whole ellipse).
        #[serde(default)]
        sweep: Option<f64>,
    },
    /// A rectangle from a corner to the opposite one, turned `rotation`
    /// degrees about the first corner: four lines.
    Rectangle {
        /// First corner `[x, y]`.
        corner: Point,
        /// Opposite corner `[x, y]`, before the rotation.
        opposite: Point,
        /// Rotation about the first corner, degrees (default 0).
        #[serde(default)]
        rotation: f64,
    },
    /// A regular polygon: its sides as lines.
    Polygon {
        /// Center `[x, y]`.
        center: Point,
        /// Distance from the center to the corners (`inscribed`, the default)
        /// or to the middle of the sides.
        radius: f64,
        /// Number of sides, 3 to 64.
        sides: usize,
        /// Whether `radius` reaches the corners (true) or the sides (false).
        #[serde(default = "yes")]
        inscribed: bool,
        /// Angle of the first corner from the plan's x axis, degrees (default 0).
        #[serde(default)]
        rotation: f64,
    },
    /// A smooth curve: `through` the points given (at least 2), or by the
    /// `control` points of its cubic Bézier segments (`p0, c1, c2, p1, c1,
    /// c2, p2…`, 3n + 1 of them, as `sketch_get` gives it); closed back to
    /// its first point with `closed` (through points only).
    Spline {
        /// Points the curve passes through, in order.
        #[serde(default)]
        through: Option<Vec<Point>>,
        /// The control points of its Bézier segments.
        #[serde(default)]
        control: Option<Vec<Point>>,
        /// Closed back to the first point (default false).
        #[serde(default)]
        closed: bool,
    },
}

fn yes() -> bool {
    true
}

impl CurveArg {
    /// The sketch curves this argument draws.
    pub fn curves(&self) -> Result<Vec<SketchCurve>> {
        let curves = match *self {
            CurveArg::Spline { ref through, ref control, closed } => {
                let pts = |list: &[Point]| list.iter().map(|p| point(*p)).collect::<Result<Vec<DVec2>>>();
                let points = match (through, control) {
                    (Some(t), None) => cc_core::spline::interpolate(&pts(t)?, closed),
                    (None, Some(c)) if !closed => pts(c)?,
                    _ => {
                        return Err(EngineError::invalid(
                            "give a spline's `through` points (optionally `closed`) or its `control` points",
                        ));
                    }
                };
                if !cc_core::spline::is_valid(&points) {
                    return Err(EngineError::invalid(format!(
                        "a spline needs 2 or more distinct points through, or 3n + 1 control points, at most {} segments",
                        cc_core::spline::MAX_SEGMENTS
                    )));
                }
                vec![SketchCurve::Spline { points }]
            }
            CurveArg::Line { start, end } => vec![SketchCurve::Line { a: point(start)?, b: point(end)? }],
            CurveArg::Arc { start, end, bulge, through } => {
                let (a, b) = (point(start)?, point(end)?);
                let bulge = match (bulge, through) {
                    (Some(v), None) => finite(v, "bulge")?,
                    (None, Some(m)) => cc_core::arc::Arc::bulge_through(a, point(m)?, b)
                        .ok_or_else(|| EngineError::invalid("the arc's three points are in line"))?,
                    _ => return Err(EngineError::invalid("give an arc's bulge or a point it passes through")),
                };
                vec![SketchCurve::Arc { a, b, bulge }]
            }
            CurveArg::Circle { center, radius } => {
                vec![SketchCurve::Circle { center: point(center)?, radius: finite(radius, "radius")? }]
            }
            CurveArg::Ellipse { center, radii, rotation, start, sweep } => vec![SketchCurve::Ellipse {
                center: point(center)?,
                radii: point(radii)?,
                rotation_deg: finite(rotation, "rotation")?,
                start_deg: finite(start, "start")?,
                sweep_deg: finite(sweep.unwrap_or(360.0), "sweep")?.clamp(-360.0, 360.0),
            }],
            CurveArg::Rectangle { corner, opposite, rotation } => {
                let (a, c) = (point(corner)?, point(opposite)?);
                let turn = DVec2::from_angle(finite(rotation, "rotation")?.to_radians());
                let at = |p: DVec2| a + turn.rotate(p - a);
                let pts = [a, at(DVec2::new(c.x, a.y)), at(c), at(DVec2::new(a.x, c.y))];
                lines(&pts)
            }
            CurveArg::Polygon { center, radius, sides, inscribed, rotation } => {
                if !(3..=64).contains(&sides) {
                    return Err(EngineError::invalid("a polygon has 3 to 64 sides"));
                }
                let c = point(center)?;
                let step = std::f64::consts::TAU / sides as f64;
                // Circumscribed about a circle: its corners lie farther out.
                let r = finite(radius, "radius")? / if inscribed { 1.0 } else { (step / 2.0).cos() };
                let start = finite(rotation, "rotation")?.to_radians();
                let pts: Vec<DVec2> = (0..sides).map(|i| c + DVec2::from_angle(start + step * i as f64) * r).collect();
                lines(&pts)
            }
        };
        match curves.iter().position(|c| !c.is_valid()) {
            Some(_) => Err(EngineError::invalid("a curve has no size")),
            None => Ok(curves),
        }
    }

    /// The argument that gives back `curve`.
    pub fn of(curve: &SketchCurve) -> Self {
        let p = |v: DVec2| v.to_array();
        match *curve {
            SketchCurve::Spline { ref points } => {
                CurveArg::Spline { through: None, control: Some(points.iter().map(|v| p(*v)).collect()), closed: false }
            }
            SketchCurve::Line { a, b } => CurveArg::Line { start: p(a), end: p(b) },
            SketchCurve::Arc { a, b, bulge } => {
                CurveArg::Arc { start: p(a), end: p(b), bulge: Some(bulge), through: None }
            }
            SketchCurve::Circle { center, radius } => CurveArg::Circle { center: p(center), radius },
            SketchCurve::Ellipse { center, radii, rotation_deg, start_deg, sweep_deg } => CurveArg::Ellipse {
                center: p(center),
                radii: p(radii),
                rotation: rotation_deg,
                start: start_deg,
                sweep: Some(sweep_deg),
            },
        }
    }
}

/// The sides of a closed polygon as lines.
fn lines(pts: &[DVec2]) -> Vec<SketchCurve> {
    let n = pts.len();
    (0..n).map(|i| SketchCurve::Line { a: pts[i], b: pts[(i + 1) % n] }).collect()
}

/// The sketch the arguments draw.
pub fn sketch_of(args: &[CurveArg]) -> Result<Sketch> {
    let mut curves = Vec::new();
    for a in args {
        curves.extend(a.curves()?);
        if curves.len() > cc_core::sketch::MAX_CURVES {
            return Err(EngineError::invalid("the sketch has too many curves"));
        }
    }
    Ok(Sketch { curves })
}

/// A sketch's error as a command error.
pub fn sketch_error(e: SketchError) -> EngineError {
    EngineError::invalid(e.to_string())
}

/// The outline and openings of a sketch.
pub fn profile(sketch: &Sketch) -> Result<Profile> {
    sketch.profile().map_err(sketch_error)
}

/// The outline of a sketch that takes no openings.
pub fn outline(sketch: &Sketch) -> Result<Vec<DVec2>> {
    sketch.outline().map_err(sketch_error)
}

/// The curves an element's outline is drawn with: its sketch, or lines along
/// its outline and openings when it has none (floors, ceilings, roofs,
/// masses and the other sketched elements, regions among them). For a wall,
/// its elevation profile in the wall's elevation frame (`[u, z]`: meters
/// along its location line from its start and above its base; `frame` is
/// `wall_elevation`), or the rectangle of its length and height when it has
/// none (`profile` false). For a property line, its segments in order
/// (lines and arcs, open or closed).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SketchGet {
    /// Element id.
    pub id: u64,
}

impl Command for SketchGet {
    const NAME: &'static str = "sketch_get";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let id = refs::element(p, self.id)?;
        let e = p.element(id).ok_or_else(|| EngineError::not_found(format!("no element {}", self.id)))?;
        // A wall's elevation profile, in its elevation frame: its curves, else its nominal box.
        if let Some(w) = e.as_wall() {
            let (sketch, drawn) = match &w.profile {
                Some(profile) => (profile.curves(), profile.sketch.is_some()),
                None => {
                    let (length, height) = (w.length(), p.wall_height(e, w));
                    let rect =
                        [DVec2::ZERO, DVec2::new(length, 0.0), DVec2::new(length, height), DVec2::new(0.0, height)];
                    (Sketch::from_polygons(&rect, &[]), false)
                }
            };
            let curves: Vec<CurveArg> = sketch.curves.iter().map(CurveArg::of).collect();
            return Ok(json!({
                "id": id.0,
                "curves": curves,
                "drawn": drawn,
                "frame": "wall_elevation",
                "profile": w.profile.is_some(),
            }));
        }
        if let ElementKind::PropertyLine(l) = &e.kind {
            let curves: Vec<CurveArg> = l.segments().map(|c| CurveArg::of(&c)).collect();
            return Ok(json!({ "id": id.0, "curves": curves, "drawn": true }));
        }
        let (outline, openings) =
            e.sketched_profile().ok_or_else(|| EngineError::invalid("the element has no sketched outline"))?;
        let (sketch, drawn) = match e.drawn_sketch() {
            Some(s) => (s.clone(), true),
            None => (Sketch::from_polygons(outline, openings), false),
        };
        let curves: Vec<CurveArg> = sketch.curves.iter().map(CurveArg::of).collect();
        Ok(json!({ "id": id.0, "curves": curves, "drawn": drawn }))
    }
}

/// Draw an element's outline again from curves (edit its boundary): floors,
/// roofs and regions take the loops inside the outline as their openings; ceilings
/// and masses take one loop. The element keeps the curves, so `sketch_get`
/// gives them back. A terrain's measured points can change in the same
/// step (`points`). A wall takes the curves as its elevation profile, in its
/// elevation frame (as `wall_profile_set` does). A property line takes
/// the curves as its chain of segments, open or closed.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SketchSet {
    /// Element id (a floor, ceiling, roof, mass, shaft, terrain, pad, a
    /// filled or masking region, a property line, or a wall).
    pub id: u64,
    /// The curves, closed into loops.
    pub curves: Vec<CurveArg>,
    /// Terrain only: measured points `[[x, y, z], …]` replacing the current
    /// ones (points that repeat another in plan are dropped).
    #[serde(default)]
    pub points: Option<Vec<super::topography::Point3>>,
}

impl Command for SketchSet {
    const NAME: &'static str = "sketch_set";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::element(s.project(), self.id)?;
        let sketch = sketch_of(&self.curves)?;
        if self.points.is_some()
            && !matches!(s.project().element(id).map(|e| &e.kind), Some(ElementKind::Topography(_)))
        {
            return Err(EngineError::invalid("only terrain has points"));
        }
        // A wall's elevation profile.
        if let Some(e) = s.project().element(id)
            && let Some(w) = e.as_wall()
        {
            super::wall_profile::check_takes_profile(s.project(), e, w)?;
            let profile = cc_core::wall_profile::WallProfile::from_sketch(sketch, w.length())
                .map_err(super::wall_profile::profile_error)?;
            super::wall_profile::set_profile(s, id, Some(profile))?;
            return Ok(json!({ "id": id.0 }));
        }
        let mut kind =
            s.project().element(id).map(|e| e.kind.clone()).ok_or_else(|| EngineError::not_found("element"))?;
        match &mut kind {
            ElementKind::Floor(f) => {
                let p = profile(&sketch)?;
                check_openings(&p.outline, &p.openings)?;
                (f.boundary, f.openings) = (p.outline, p.openings);
                f.sketch = Some(sketch);
            }
            ElementKind::Roof(r) => {
                let p = profile(&sketch)?;
                if p.outline.len() != r.footprint.len() {
                    r.edge_slopes.clear();
                    r.edge_overhangs.clear();
                }
                (r.footprint, r.holes) = (p.outline, p.openings);
                check_roof_holes(r)?;
                r.sketch = Some(sketch);
            }
            ElementKind::Ceiling(c) => {
                c.boundary = outline(&sketch)?;
                c.sketch = Some(sketch);
            }
            ElementKind::Mass(m) => {
                m.outline = outline(&sketch)?;
                m.sketch = Some(sketch);
            }
            ElementKind::Shaft(sh) => {
                sh.outline = outline(&sketch)?;
                sh.sketch = Some(sketch);
            }
            ElementKind::Pad(pad) => {
                pad.outline = outline(&sketch)?;
                pad.sketch = Some(sketch);
            }
            ElementKind::FilledRegion(r) | ElementKind::MaskingRegion(r) => super::region::redraw(r, sketch)?,
            ElementKind::PropertyLine(l) => {
                let labels = l.labels;
                *l = cc_core::property_line::PropertyLine::from_curves(&sketch.curves)
                    .map_err(|e| EngineError::invalid(e.to_string()))?;
                l.labels = labels;
            }
            ElementKind::Topography(t) => {
                t.boundary = outline(&sketch)?;
                t.sketch = Some(sketch);
                if let Some(points) = &self.points {
                    t.points = super::topography::checked_points(points)?;
                }
            }
            _ => {
                return Err(EngineError::invalid(
                    "only floors, ceilings, roofs, masses, shafts, terrain, pads, regions, property lines and walls have a sketched outline",
                ));
            }
        }
        edit(s, t!("tx-modify"), |e| {
            let el = e.element_mut(id).ok_or_else(|| EngineError::not_found("element"))?;
            el.kind = kind;
            Ok(())
        })?;
        Ok(json!({ "id": id.0 }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_become_curves() {
        let rect = CurveArg::Rectangle { corner: [0.0, 0.0], opposite: [4.0, 2.0], rotation: 90.0 };
        let curves = rect.curves().unwrap();
        assert_eq!(curves.len(), 4);
        let p = Sketch { curves }.outline().unwrap();
        assert!(p.iter().any(|q| q.distance(DVec2::new(-2.0, 4.0)) < 1e-9), "{p:?}");
        let hex = CurveArg::Polygon { center: [0.0, 0.0], radius: 1.0, sides: 6, inscribed: false, rotation: 0.0 };
        let p = Sketch { curves: hex.curves().unwrap() }.outline().unwrap();
        // Circumscribed about the unit circle: its sides are 1 from the center.
        let mid = (p[0] + p[1]) / 2.0;
        assert!((mid.length() - 1.0).abs() < 1e-9);
        let arc = CurveArg::Arc { start: [1.0, 0.0], end: [-1.0, 0.0], bulge: None, through: Some([0.0, 1.0]) };
        let Ok(curves) = arc.curves() else { panic!("an arc") };
        assert!(matches!(curves[0], SketchCurve::Arc { bulge, .. } if (bulge - 1.0).abs() < 1e-9));
        assert!(
            CurveArg::Polygon { center: [0.0, 0.0], radius: 1.0, sides: 2, inscribed: true, rotation: 0.0 }
                .curves()
                .is_err()
        );
        assert!(CurveArg::Circle { center: [0.0, 0.0], radius: 0.0 }.curves().is_err());
    }
}
