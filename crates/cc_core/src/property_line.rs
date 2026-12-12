//! Property lines: the legal boundary of a lot on the site, as a surveyor
//! describes it.
//!
//! A [`PropertyLine`] is a chain of straight and circular segments in plan,
//! through its vertices in order (an arc segment by its bulge, see
//! [`crate::arc`]). It is made either by sketching it, or from a table of
//! **courses** (a traverse): from a start point, each course runs a
//! distance on a bearing measured from true north (see [`crate::bearing`]),
//! a curve by its chord's bearing and length, its radius and the way it
//! turns.
//!
//! The chain keeps its place in plan; its table is read back from it, the
//! bearings from the project's true north as Site Location sets it
//! ([`true_north`]), so changing true north later changes the bearings the
//! line reports, not where it lies.
//!
//! A traverse is kept as entered: when its end does not come back to its
//! start, the gap is the **misclosure** (its length and the bearing from the
//! end back to the start), and the line is drawn open. It is closed (and
//! has an area) when it ends within [`CLOSE_TOL`] of its start.

use crate::arc::{Arc, MAX_BULGE};
use crate::bearing;
use crate::sketch::{JOIN_TOL, SketchCurve};
use crate::transform::PlanTransform;
use glam::DVec2;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Most segments of a property line (a guard against crafted files).
pub const MAX_SEGMENTS: usize = 1000;
/// A traverse ending this close to its start (meters) is closed.
pub const CLOSE_TOL: f64 = 0.01;
/// Shortest segment kept, meters.
pub const MIN_SEGMENT: f64 = 1e-3;

fn yes() -> bool {
    true
}

/// A vertex of a property line, and the bulge of the segment from it to the next.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Vertex {
    pub point: DVec2,
    /// Bulge of the segment that starts here (0 straight; the last vertex's is unused).
    #[serde(default)]
    pub bulge: f64,
}

/// The boundary of a lot: a chain of segments in plan on its level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertyLine {
    /// The chain's vertices in order, at least two.
    pub vertices: Vec<Vertex>,
    /// Plans write each segment's bearing and distance along it.
    #[serde(default = "yes")]
    pub labels: bool,
}

/// The way a curve turns, seen travelling along the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Turn {
    /// Counter-clockwise.
    Left,
    /// Clockwise.
    #[default]
    Right,
}

/// A curve of a course: its radius, the way it turns, and whether it is
/// the longer of the two arcs of that radius between the course's ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CourseArc {
    pub radius: f64,
    pub turn: Turn,
    /// More than a half circle (the shorter arc otherwise).
    pub long: bool,
}

/// A row of a traverse: a distance on a bearing (of the chord, for a curve).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Course {
    /// Length of the course (of the chord, for a curve), meters.
    pub distance: f64,
    /// Azimuth of the course (of the chord), degrees clockwise from north.
    pub azimuth: f64,
    /// A curve between the course's ends; `None` straight.
    pub arc: Option<CourseArc>,
}

/// A segment of a property line as a surveyor reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leg {
    pub start: DVec2,
    pub end: DVec2,
    /// The course (chord distance and bearing, radius and turn).
    pub course: Course,
    /// Length along the segment (the arc's, for a curve).
    pub length: f64,
}

/// The gap between a traverse's end and its start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Closure {
    /// Length of the gap, meters.
    pub distance: f64,
    /// Azimuth from the end back to the start (`None` when they meet).
    pub azimuth: Option<f64>,
    /// Whether the line is closed (within [`CLOSE_TOL`]).
    pub closed: bool,
    /// Perimeter over misclosure (the survey's precision, 1 : N); `None` when it closes exactly.
    pub precision: Option<f64>,
}

/// Why a property line could not be made.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TraverseError {
    /// No courses or curves.
    Empty,
    /// More than [`MAX_SEGMENTS`].
    TooMany,
    /// Course `n` (from 0) has no valid distance.
    Distance(usize),
    /// Course `n` has no valid bearing.
    Bearing(usize),
    /// Course `n`'s radius is not positive or shorter than half its chord.
    Radius(usize),
    /// Curve `n` is neither a line nor an arc.
    Curve(usize),
    /// Curves branch at the point.
    Branch(DVec2),
    /// Curves do not make one chain: one stands apart at the point.
    Apart(DVec2),
}

impl fmt::Display for TraverseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TraverseError::Empty => write!(f, "a property line needs at least one segment"),
            TraverseError::TooMany => write!(f, "a property line has at most {MAX_SEGMENTS} segments"),
            TraverseError::Distance(i) => {
                write!(f, "course {}: the distance must be a number of at least {MIN_SEGMENT} m", i + 1)
            }
            TraverseError::Bearing(i) => write!(f, "course {}: the bearing is not valid", i + 1),
            TraverseError::Radius(i) => {
                write!(f, "course {}: the radius must be positive and at least half the distance", i + 1)
            }
            TraverseError::Curve(i) => write!(f, "curve {}: a property line is made of lines and arcs", i + 1),
            TraverseError::Branch(p) => write!(f, "the curves branch at ({:.3}, {:.3})", p.x, p.y),
            TraverseError::Apart(p) => {
                write!(f, "the curves do not make one chain (apart at ({:.3}, {:.3}))", p.x, p.y)
            }
        }
    }
}

impl std::error::Error for TraverseError {}

/// The project's true north: degrees counter-clockwise from +Y, as Site
/// Location sets it (0, the project's north, without a site).
pub fn true_north(project: &crate::Project) -> f64 {
    project.info.site.as_ref().map(|s| s.true_north).filter(|n| n.is_finite()).unwrap_or(0.0)
}

impl PropertyLine {
    /// The line from `start` along `courses`, their bearings measured from
    /// the north turned `north_deg` counter-clockwise from +Y.
    pub fn from_courses(start: DVec2, courses: &[Course], north_deg: f64) -> Result<Self, TraverseError> {
        if courses.is_empty() {
            return Err(TraverseError::Empty);
        }
        if courses.len() > MAX_SEGMENTS {
            return Err(TraverseError::TooMany);
        }
        if !start.is_finite() || !north_deg.is_finite() {
            return Err(TraverseError::Distance(0));
        }
        let mut vertices = Vec::with_capacity(courses.len() + 1);
        let mut at = start;
        for (i, c) in courses.iter().enumerate() {
            if !c.distance.is_finite() || c.distance < MIN_SEGMENT {
                return Err(TraverseError::Distance(i));
            }
            let azimuth = bearing::normalize(c.azimuth).ok_or(TraverseError::Bearing(i))?;
            let end = at + bearing::direction(azimuth, north_deg) * c.distance;
            let bulge = match c.arc {
                None => 0.0,
                Some(arc) => Arc::bulge_radius(at, end, arc.radius, arc.turn == Turn::Left, arc.long)
                    .ok_or(TraverseError::Radius(i))?,
            };
            vertices.push(Vertex { point: at, bulge });
            at = end;
        }
        vertices.push(Vertex { point: at, bulge: 0.0 });
        Ok(PropertyLine { vertices, labels: true })
    }

    /// The line through sketched `curves` (lines and arcs) chained end to
    /// end in any order and direction, open or closed.
    pub fn from_curves(curves: &[SketchCurve]) -> Result<Self, TraverseError> {
        if curves.is_empty() {
            return Err(TraverseError::Empty);
        }
        if curves.len() > MAX_SEGMENTS {
            return Err(TraverseError::TooMany);
        }
        let mut pieces = Vec::with_capacity(curves.len());
        for (i, c) in curves.iter().enumerate() {
            let piece = match *c {
                SketchCurve::Line { a, b } => (a, b, 0.0),
                SketchCurve::Arc { a, b, bulge } => (a, b, bulge),
                _ => return Err(TraverseError::Curve(i)),
            };
            if !piece.0.is_finite()
                || !piece.1.is_finite()
                || !piece.2.is_finite()
                || piece.0.distance(piece.1) < MIN_SEGMENT
            {
                return Err(TraverseError::Curve(i));
            }
            pieces.push(piece);
        }
        let near = |p: DVec2, q: DVec2| p.distance(q) <= JOIN_TOL;
        // How many ends meet each end.
        let meets =
            |p: DVec2| pieces.iter().map(|&(a, b, _)| usize::from(near(a, p)) + usize::from(near(b, p))).sum::<usize>();
        // Start at a free end, if there is one (an open chain).
        let mut first = None;
        for (i, &(a, b, _)) in pieces.iter().enumerate() {
            for (p, reversed) in [(a, false), (b, true)] {
                match meets(p) {
                    // The first free end in the order given: a chain drawn from its start keeps it.
                    1 => {
                        first = first.or(Some((i, reversed)));
                    }
                    2 => {}
                    _ => return Err(TraverseError::Branch(p)),
                }
            }
        }
        let oriented = |(a, b, bulge): (DVec2, DVec2, f64), reversed: bool| {
            if reversed { (b, a, -bulge) } else { (a, b, bulge) }
        };
        let mut used = vec![false; pieces.len()];
        let mut vertices = Vec::with_capacity(pieces.len() + 1);
        let (i, reversed) = first.unwrap_or((0, false));
        used[i] = true;
        let (a, mut end, bulge) = oriented(pieces[i], reversed);
        vertices.push(Vertex { point: a, bulge: bulge.clamp(-MAX_BULGE, MAX_BULGE) });
        for _ in 1..pieces.len() {
            let next = pieces.iter().enumerate().find_map(|(j, &(a, b, _))| {
                if used[j] {
                    None
                } else if near(a, end) {
                    Some((j, false))
                } else if near(b, end) {
                    Some((j, true))
                } else {
                    None
                }
            });
            let Some((j, reversed)) = next else {
                let apart = pieces.iter().zip(&used).find(|(_, u)| !**u).map_or(end, |(p, _)| p.0);
                return Err(TraverseError::Apart(apart));
            };
            used[j] = true;
            let (_, b, bulge) = oriented(pieces[j], reversed);
            // The next segment starts exactly where this one ends.
            vertices.push(Vertex { point: end, bulge: bulge.clamp(-MAX_BULGE, MAX_BULGE) });
            end = b;
        }
        let start = vertices.first().map_or(end, |v| v.point);
        vertices.push(Vertex { point: if near(start, end) { start } else { end }, bulge: 0.0 });
        Ok(PropertyLine { vertices, labels: true })
    }

    /// Whether the line is usable: 2 to [`MAX_SEGMENTS`] + 1 finite
    /// vertices, bulges in range, no segment shorter than [`MIN_SEGMENT`].
    pub fn is_valid(&self) -> bool {
        (2..=MAX_SEGMENTS + 1).contains(&self.vertices.len())
            && self.vertices.iter().all(|v| v.point.is_finite() && v.bulge.is_finite() && v.bulge.abs() <= MAX_BULGE)
            && self.vertices.windows(2).all(|w| w[0].point.distance(w[1].point) >= MIN_SEGMENT)
    }

    /// The first vertex.
    pub fn start(&self) -> DVec2 {
        self.vertices.first().map_or(DVec2::ZERO, |v| v.point)
    }

    /// The last vertex.
    pub fn end(&self) -> DVec2 {
        self.vertices.last().map_or(DVec2::ZERO, |v| v.point)
    }

    /// The segments in order, as sketch curves (lines and arcs).
    pub fn segments(&self) -> impl Iterator<Item = SketchCurve> + '_ {
        self.vertices.windows(2).map(|w| {
            let (a, b) = (w[0].point, w[1].point);
            if Arc::from_bulge(a, b, w[0].bulge).is_some() {
                SketchCurve::Arc { a, b, bulge: w[0].bulge }
            } else {
                SketchCurve::Line { a, b }
            }
        })
    }

    /// The segments as courses, bearings from the north turned `north_deg`
    /// counter-clockwise from +Y.
    pub fn legs(&self, north_deg: f64) -> Vec<Leg> {
        self.vertices
            .windows(2)
            .map(|w| {
                let (start, end, bulge) = (w[0].point, w[1].point, w[0].bulge);
                let arc = Arc::from_bulge(start, end, bulge);
                let course = Course {
                    distance: start.distance(end),
                    azimuth: bearing::azimuth_of(end - start, north_deg).unwrap_or(0.0),
                    arc: arc.map(|a| CourseArc {
                        radius: a.radius,
                        turn: if a.sweep >= 0.0 { Turn::Left } else { Turn::Right },
                        long: a.sweep.abs() > std::f64::consts::PI,
                    }),
                };
                Leg { start, end, course, length: arc.map_or(course.distance, |a| a.length()) }
            })
            .collect()
    }

    /// Length along all the segments.
    pub fn perimeter(&self) -> f64 {
        self.legs(0.0).iter().map(|l| l.length).sum()
    }

    /// The gap from the end back to the start, bearing from the north
    /// turned `north_deg` counter-clockwise from +Y.
    pub fn closure(&self, north_deg: f64) -> Closure {
        let gap = self.start() - self.end();
        let distance = gap.length();
        let closed = self.vertices.len() >= 3 && distance <= CLOSE_TOL;
        let precision = (distance > 1e-9).then(|| self.perimeter() / distance).filter(|p| p.is_finite());
        Closure {
            distance,
            azimuth: bearing::azimuth_of(gap, north_deg).filter(|_| distance > 1e-9),
            closed,
            precision,
        }
    }

    /// Whether the line comes back to its start (within [`CLOSE_TOL`]).
    pub fn is_closed(&self) -> bool {
        self.closure(0.0).closed
    }

    /// The area the closed line encloses (arcs as true curves, the
    /// misclosure as a straight line back to the start); `None` when the line is open.
    pub fn area(&self) -> Option<f64> {
        if !self.is_closed() {
            return None;
        }
        let swept: f64 = self.segments().map(|s| s.swept_area()).sum();
        let gap = SketchCurve::Line { a: self.end(), b: self.start() }.swept_area();
        Some((swept + gap).abs()).filter(|a| a.is_finite())
    }

    /// The line as a polyline in plan, arcs split every [`crate::arc::ARC_STEP`].
    pub fn points(&self) -> Vec<DVec2> {
        let mut out = vec![self.start()];
        for s in self.segments() {
            out.extend(s.points().into_iter().skip(1));
        }
        out
    }

    /// Move, rotate or mirror the line.
    pub fn transform(&mut self, t: &PlanTransform) {
        for v in &mut self.vertices {
            v.point = t.apply(v.point);
            // A mirror turns each arc the other way between the same ends.
            if t.mirror {
                v.bulge = -v.bulge;
            }
        }
    }

    /// Move the line by `delta`.
    pub fn translate(&mut self, delta: DVec2) {
        self.vertices.iter_mut().for_each(|v| v.point += delta);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn course(distance: f64, bearing: &str) -> Course {
        Course { distance, azimuth: bearing::parse(bearing).unwrap(), arc: None }
    }

    fn rectangle() -> Vec<Course> {
        vec![course(30.0, "N 0 E"), course(20.0, "N 90 E"), course(30.0, "S 0 E"), course(20.0, "S 90 W")]
    }

    #[test]
    fn a_closed_rectangle_has_its_area_and_no_misclosure() {
        let line = PropertyLine::from_courses(DVec2::new(5.0, 5.0), &rectangle(), 0.0).unwrap();
        assert!(line.is_valid());
        assert_eq!(line.vertices.len(), 5);
        let closure = line.closure(0.0);
        assert!(closure.distance < 1e-9 && closure.closed && closure.azimuth.is_none() && closure.precision.is_none());
        assert!((line.area().unwrap() - 600.0).abs() < 1e-9);
        assert!((line.perimeter() - 100.0).abs() < 1e-9);
        assert!(line.vertices[1].point.distance(DVec2::new(5.0, 35.0)) < 1e-9);
        assert!(line.vertices[2].point.distance(DVec2::new(25.0, 35.0)) < 1e-9);
    }

    #[test]
    fn a_traverse_that_does_not_close_reports_its_misclosure() {
        let mut courses = rectangle();
        // The last course falls 0.3 m short.
        courses[3].distance = 19.7;
        let line = PropertyLine::from_courses(DVec2::ZERO, &courses, 0.0).unwrap();
        let closure = line.closure(0.0);
        assert!((closure.distance - 0.3).abs() < 1e-9);
        // From the end back to the start: due west.
        assert!((closure.azimuth.unwrap() - 270.0).abs() < 1e-9);
        assert!(!closure.closed);
        assert!((closure.precision.unwrap() - 99.7 / 0.3).abs() < 1e-6);
        assert_eq!(line.area(), None);
        // Within the tolerance it closes, the gap a straight line back.
        courses[3].distance = 19.995;
        let line = PropertyLine::from_courses(DVec2::ZERO, &courses, 0.0).unwrap();
        assert!(line.is_closed());
        assert!((line.area().unwrap() - 600.0).abs() < 1e-9);
    }

    #[test]
    fn bearings_follow_true_north() {
        // True north turned 90° counter-clockwise: north is -X.
        let line = PropertyLine::from_courses(DVec2::ZERO, &[course(10.0, "N 0 E")], 90.0).unwrap();
        assert!(line.end().distance(DVec2::new(-10.0, 0.0)) < 1e-9);
        let line = PropertyLine::from_courses(DVec2::ZERO, &[course(10.0, "N 30 E")], 30.0).unwrap();
        assert!(line.end().distance(DVec2::new(0.0, 10.0)) < 1e-9);
        // Read back from the same north, the courses are those entered.
        let legs = line.legs(30.0);
        assert!((legs[0].course.azimuth - 30.0).abs() < 1e-9);
        assert_eq!(bearing::format_quadrant(legs[0].course.azimuth), "N 30°00'00\" E");
        // From the project's north it is due north.
        assert!(line.legs(0.0)[0].course.azimuth.abs() < 1e-9);
    }

    #[test]
    fn curves_have_their_exact_area() {
        // A 20 × 20 square whose south side is a half circle of radius 10
        // bulging out of it: area 400 + π 10² / 2.
        let r = 10.0;
        let courses = [
            course(20.0, "N 0 E"),
            course(20.0, "N 90 E"),
            course(20.0, "S 0 E"),
            // West along the chord turning right (clockwise): it bulges south, out of the square.
            Course {
                distance: 20.0,
                azimuth: 270.0,
                arc: Some(CourseArc { radius: r, turn: Turn::Right, long: false }),
            },
        ];
        let line = PropertyLine::from_courses(DVec2::ZERO, &courses, 0.0).unwrap();
        assert!(line.is_closed());
        let expected = 400.0 + PI * r * r / 2.0;
        assert!((line.area().unwrap() - expected).abs() < 1e-6, "{:?}", line.area());
        assert!((line.perimeter() - (60.0 + PI * r)).abs() < 1e-6);
        let legs = line.legs(0.0);
        let arc = legs[3].course.arc.unwrap();
        assert!((arc.radius - r).abs() < 1e-9 && arc.turn == Turn::Right);
        // The arc dips below the square.
        assert!(line.points().iter().any(|p| p.y < -9.9));
        // Turning left it cuts into the square.
        let mut inward = courses;
        inward[3].arc = Some(CourseArc { radius: r, turn: Turn::Left, long: false });
        let line = PropertyLine::from_courses(DVec2::ZERO, &inward, 0.0).unwrap();
        assert!((line.area().unwrap() - (400.0 - PI * r * r / 2.0)).abs() < 1e-6);
    }

    #[test]
    fn bad_courses_are_refused() {
        assert_eq!(PropertyLine::from_courses(DVec2::ZERO, &[], 0.0), Err(TraverseError::Empty));
        let mut c = rectangle();
        c[1].distance = f64::NAN;
        assert_eq!(PropertyLine::from_courses(DVec2::ZERO, &c, 0.0), Err(TraverseError::Distance(1)));
        c[1].distance = 0.0;
        assert_eq!(PropertyLine::from_courses(DVec2::ZERO, &c, 0.0), Err(TraverseError::Distance(1)));
        let mut c = rectangle();
        c[2].azimuth = f64::INFINITY;
        assert_eq!(PropertyLine::from_courses(DVec2::ZERO, &c, 0.0), Err(TraverseError::Bearing(2)));
        let mut c = rectangle();
        c[0].arc = Some(CourseArc { radius: 14.0, turn: Turn::Left, long: false });
        assert_eq!(PropertyLine::from_courses(DVec2::ZERO, &c, 0.0), Err(TraverseError::Radius(0)));
        let many = vec![course(1.0, "N 0 E"); MAX_SEGMENTS + 1];
        assert_eq!(PropertyLine::from_courses(DVec2::ZERO, &many, 0.0), Err(TraverseError::TooMany));
    }

    #[test]
    fn sketched_curves_chain_in_any_order() {
        let (a, b, c, d) = (DVec2::ZERO, DVec2::new(10.0, 0.0), DVec2::new(10.0, 10.0), DVec2::new(0.0, 10.0));
        // Closed, shuffled and some reversed.
        let curves = [
            SketchCurve::Line { a: c, b },
            SketchCurve::Line { a, b },
            SketchCurve::Line { a: d, b: a },
            SketchCurve::Line { a: c, b: d },
        ];
        let line = PropertyLine::from_curves(&curves).unwrap();
        assert_eq!(line.vertices.len(), 5);
        assert!(line.is_closed() && line.closure(0.0).distance == 0.0);
        assert!((line.area().unwrap() - 100.0).abs() < 1e-9);
        // Open: starts at a free end.
        let open = [SketchCurve::Line { a: c, b }, SketchCurve::Arc { a, b, bulge: 0.5 }];
        let line = PropertyLine::from_curves(&open).unwrap();
        assert!(!line.is_closed() && line.area().is_none());
        assert!(line.start() == c || line.start() == a);
        // An arc reversed keeps its shape.
        let arc = PropertyLine::from_curves(&[SketchCurve::Arc { a, b, bulge: 0.5 }]).unwrap();
        let rev = PropertyLine::from_curves(&[SketchCurve::Arc { a: b, b: a, bulge: -0.5 }]).unwrap();
        assert!((arc.perimeter() - rev.perimeter()).abs() < 1e-12);
        // Branches, gaps and other curves are refused.
        let e = DVec2::new(20.0, 0.0);
        let branch = [SketchCurve::Line { a, b }, SketchCurve::Line { a: b, b: c }, SketchCurve::Line { a: b, b: e }];
        assert!(matches!(PropertyLine::from_curves(&branch), Err(TraverseError::Branch(_))));
        let apart = [SketchCurve::Line { a, b }, SketchCurve::Line { a: c, b: d }];
        assert!(matches!(PropertyLine::from_curves(&apart), Err(TraverseError::Apart(_))));
        let circle = [SketchCurve::Circle { center: a, radius: 2.0 }];
        assert_eq!(PropertyLine::from_curves(&circle), Err(TraverseError::Curve(0)));
        assert_eq!(PropertyLine::from_curves(&[]), Err(TraverseError::Empty));
    }

    #[test]
    fn courses_read_back_as_entered() {
        let courses = [
            course(25.123, "N 45°30'15\" E"),
            Course {
                distance: 12.0,
                azimuth: 120.0,
                arc: Some(CourseArc { radius: 9.0, turn: Turn::Right, long: false }),
            },
            course(18.5, "S 80°00'00\" W"),
        ];
        let line = PropertyLine::from_courses(DVec2::new(3.0, -2.0), &courses, 12.5).unwrap();
        for (leg, c) in line.legs(12.5).iter().zip(&courses) {
            assert!((leg.course.distance - c.distance).abs() < 1e-9);
            assert!((leg.course.azimuth - c.azimuth).abs() < 1e-9);
            assert_eq!(leg.course.arc.map(|a| a.turn), c.arc.map(|a| a.turn));
            if let (Some(x), Some(y)) = (leg.course.arc, c.arc) {
                assert!((x.radius - y.radius).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn mirroring_keeps_the_area() {
        let courses = [
            course(20.0, "N 0 E"),
            course(20.0, "N 90 E"),
            course(20.0, "S 0 E"),
            Course {
                distance: 20.0,
                azimuth: 270.0,
                arc: Some(CourseArc { radius: 10.0, turn: Turn::Left, long: false }),
            },
        ];
        let mut line = PropertyLine::from_courses(DVec2::ZERO, &courses, 0.0).unwrap();
        let area = line.area().unwrap();
        line.transform(&PlanTransform::mirror_across(DVec2::new(30.0, 0.0), DVec2::Y));
        assert!((line.area().unwrap() - area).abs() < 1e-6);
        line.translate(DVec2::new(1.0, 1.0));
        assert!((line.area().unwrap() - area).abs() < 1e-6);
    }

    #[test]
    fn invalid_lines_are_told() {
        let mut line = PropertyLine::from_courses(DVec2::ZERO, &rectangle(), 0.0).unwrap();
        assert!(line.is_valid());
        line.vertices[1].bulge = f64::NAN;
        assert!(!line.is_valid());
        line.vertices[1].bulge = 0.0;
        line.vertices[2].point = line.vertices[1].point;
        assert!(!line.is_valid());
        line.vertices.truncate(1);
        assert!(!line.is_valid());
    }
}
