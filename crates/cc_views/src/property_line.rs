//! Property lines in floor plans: the chain in a dash-dot-dot boundary
//! line, and each segment's bearing (from true north) above it and its
//! distance below (for a curve, its arc length and radius), when the line
//! shows labels.

use crate::drawing::{Anchor, Drawing2D, LineStyle, Pen};
use crate::format;
use cc_core::bearing;
use cc_core::property_line::PropertyLine;
use cc_core::{ElementId, LinePattern};
use glam::DVec2;

/// Width of a property line on paper, millimeters.
const WEIGHT_MM: f64 = 0.35;
/// Height of the labels on paper, millimeters.
const TEXT_MM: f64 = 2.0;
/// Gap between a segment and its labels on paper, millimeters.
const GAP_MM: f64 = 1.0;

/// The pen of property lines: a heavier dash-dot-dot line.
pub fn pen() -> Pen {
    Pen { weight: Some(WEIGHT_MM), pattern: Some(LinePattern::DashDotDot), ..Default::default() }
}

/// Draws `line` (element `id`) at `scale`, bearings from the true north
/// `north_deg` degrees counter-clockwise from +Y.
pub(crate) fn draw(d: &mut Drawing2D, line: &PropertyLine, id: ElementId, scale: u32, north_deg: f64) {
    let points = line.points();
    for w in points.windows(2) {
        d.line_pen(w[0], w[1], LineStyle::Projection, Some(pen()), Some(id));
    }
    if !line.labels {
        return;
    }
    let paper = f64::from(scale.max(1)) / 1000.0;
    for (leg, segment) in line.legs(north_deg).iter().zip(line.segments()) {
        let chord = leg.end - leg.start;
        let Some(dir) = chord.try_normalize() else { continue };
        let (angle, up) = upright(dir);
        // The labels sit at the middle of the segment (of the arc, for a curve).
        let curve = segment.points();
        let mid =
            curve.get(curve.len() / 2).copied().filter(|_| curve.len() > 2).unwrap_or((leg.start + leg.end) * 0.5);
        let gap = GAP_MM * paper;
        let above = mid + up * gap;
        let below = mid - up * (gap + TEXT_MM * paper);
        let text = bearing::format_quadrant(leg.course.azimuth);
        d.tag_text(above, text, TEXT_MM, Anchor::CenterBottom, angle, Some(id));
        let distance = match leg.course.arc {
            Some(arc) => format!("L {}  R {}", format::length(leg.length), format::length(arc.radius)),
            None => format::length(leg.course.distance),
        };
        d.tag_text(below, distance, TEXT_MM, Anchor::CenterBottom, angle, Some(id));
    }
}

/// Text angle that keeps text along `u` upright, and the side "above" it.
fn upright(u: DVec2) -> (f64, DVec2) {
    let mut angle = u.y.atan2(u.x);
    let mut up = u.perp();
    if angle > std::f64::consts::FRAC_PI_2 + 1e-9 || angle <= -std::f64::consts::FRAC_PI_2 + 1e-9 {
        angle += std::f64::consts::PI;
        up = -up;
    }
    (angle, up)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawing::Prim;
    use cc_core::property_line::{Course, CourseArc, Turn};

    fn lot() -> PropertyLine {
        let c = |distance: f64, azimuth: f64| Course { distance, azimuth, arc: None };
        let courses = [
            c(30.0, 0.0),
            c(20.0, 90.0),
            c(30.0, 180.0),
            Course {
                distance: 20.0,
                azimuth: 270.0,
                arc: Some(CourseArc { radius: 10.0, turn: Turn::Right, long: false }),
            },
        ];
        PropertyLine::from_courses(DVec2::ZERO, &courses, 0.0).unwrap()
    }

    #[test]
    fn draws_dash_dot_dot_lines_and_labels() {
        let mut d = Drawing2D::default();
        draw(&mut d, &lot(), ElementId(7), 100, 0.0);
        let lines: Vec<_> = d.prims.iter().filter(|p| matches!(p, Prim::Line { .. })).collect();
        // Three sides and the half circle split into chords.
        assert!(lines.len() > 10);
        assert!(lines.iter().all(|p| matches!(
            p,
            Prim::Line {
                pen: Some(Pen { pattern: Some(LinePattern::DashDotDot), .. }),
                element: Some(ElementId(7)),
                ..
            }
        )));
        let texts: Vec<&str> = d
            .prims
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 8);
        assert!(texts.contains(&"N 0°00'00\" E"));
        assert!(texts.contains(&"N 90°00'00\" E"));
        assert!(texts.contains(&"S 90°00'00\" W"));
        assert!(texts.iter().any(|t| t.starts_with("L ") && t.contains("R ")));
    }

    #[test]
    fn labels_turn_with_true_north_and_can_be_hidden() {
        let mut d = Drawing2D::default();
        draw(&mut d, &lot(), ElementId(7), 100, 90.0);
        // The first side runs along +Y: with true north towards -X it heads east.
        assert!(d.prims.iter().any(|p| matches!(p, Prim::Text { text, .. } if text == "N 90°00'00\" E")));
        let mut quiet = lot();
        quiet.labels = false;
        let mut d = Drawing2D::default();
        draw(&mut d, &quiet, ElementId(7), 100, 0.0);
        assert!(!d.prims.iter().any(|p| matches!(p, Prim::Text { .. })));
    }
}
