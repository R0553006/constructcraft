//! View breaks (a split crop region): a strip of a view is left out
//! where the view is placed on a sheet, and what lies beyond it moves back,
//! leaving [`cc_core::callout::BREAK_GAP_MM`] on paper between the parts.
//! The view itself is drawn whole (so what is picked in it is where it is
//! in the model); the application shows the strips it leaves out.

use crate::{Drawing2D, Prim};
use cc_core::{CropBox, CropBreak};
use glam::DVec2;

/// How far what lies beyond `b` moves back, meters on the view: the strip
/// less the gap left on paper at 1:`scale` (never forward).
pub fn shift(b: &CropBreak, scale: u32) -> f64 {
    let gap = cc_core::callout::BREAK_GAP_MM * f64::from(scale.max(1)) / 1000.0;
    (b.end - b.start - gap).max(0.0)
}

/// The breaks that apply, outermost first along each axis (so moving the
/// far side of an inner one carries the outer ones' parts along).
fn ordered(breaks: &[CropBreak]) -> Vec<CropBreak> {
    let mut v: Vec<CropBreak> = breaks.iter().copied().filter(CropBreak::is_valid).collect();
    v.sort_by(|a, b| b.start.total_cmp(&a.start));
    v
}

/// Where point `p` goes with `breaks` (in the strip it stays at the strip's start).
pub fn map_point(breaks: &[CropBreak], scale: u32, p: DVec2) -> DVec2 {
    ordered(breaks).iter().fold(p, |p, b| {
        let at = b.along(p);
        if at >= b.end {
            p - b.dir() * shift(b, scale)
        } else if at > b.start {
            p - b.dir() * (at - b.start)
        } else {
            p
        }
    })
}

/// `d`'s primitives with the strips of `breaks` left out and the parts
/// beyond them moved back. With `crop`, lines along the strips' sides close
/// the crop outline at each break (for a boundary drawn through it).
pub fn apply(d: &Drawing2D, breaks: &[CropBreak], scale: u32) -> Drawing2D {
    let mut out = d.clone();
    out.extents = d.extents.and_then(|(a, b)| {
        let mut across = Drawing2D::default();
        across.line(a, b, crate::LineStyle::Thin, None);
        apply(&across, breaks, scale).bounds()
    });
    for b in ordered(breaks) {
        let s = shift(&b, scale);
        let mut prims = Vec::with_capacity(out.prims.len());
        let mut under = 0;
        for (i, prim) in std::mem::take(&mut out.prims).into_iter().enumerate() {
            let before = prims.len();
            split(prim, &b, s, &mut prims);
            if i < out.underlay {
                under += prims.len() - before;
            }
        }
        out.prims = prims;
        out.underlay = under;
    }
    out
}

/// The sides of the strips of `breaks` within `crop`, as segments (to close
/// a crop outline drawn through [`apply`]).
pub fn strip_sides(breaks: &[CropBreak], crop: CropBox) -> Vec<(DVec2, DVec2)> {
    breaks
        .iter()
        .filter(|b| b.is_valid())
        .flat_map(|b| {
            [b.start, b.end].map(|v| match b.axis {
                cc_core::BreakAxis::Vertical => (DVec2::new(v, crop.min.y), DVec2::new(v, crop.max.y)),
                cc_core::BreakAxis::Horizontal => (DVec2::new(crop.min.x, v), DVec2::new(crop.max.x, v)),
            })
        })
        .collect()
}

/// Tolerance on the strip's sides, meters (a line along a side stays).
const EPS: f64 = 1e-9;

/// One primitive split at break `b`: its part before the strip as it is,
/// its part beyond moved back by `s`; nothing of it in the strip.
fn split(prim: Prim, b: &CropBreak, s: f64, out: &mut Vec<Prim>) {
    let back = -b.dir() * s;
    let (lo, hi) = (b.start + EPS, b.end - EPS);
    match prim {
        Prim::Line { a, b: e, style, element, pen } => {
            let (ta, te) = (b.along(a), b.along(e));
            if let Some((p, q)) = clip_segment(a, e, ta, te, |t| t <= lo, b.start) {
                out.push(Prim::Line { a: p, b: q, style, element, pen });
            }
            if let Some((p, q)) = clip_segment(a, e, ta, te, |t| t >= hi, b.end) {
                out.push(Prim::Line { a: p + back, b: q + back, style, element, pen });
            }
        }
        Prim::Fill { pts, color, element, cut } => {
            let below = clip_half(&pts, |p| lo - b.along(p));
            if below.len() >= 3 {
                out.push(Prim::Fill { pts: below, color, element, cut });
            }
            let beyond = clip_half(&pts, |p| b.along(p) - hi);
            if beyond.len() >= 3 {
                out.push(Prim::Fill { pts: beyond.into_iter().map(|p| p + back).collect(), color, element, cut });
            }
        }
        Prim::Text { pos, .. } => {
            let t = b.along(pos);
            if t <= lo {
                out.push(prim);
            } else if t >= hi {
                out.push(prim.mapped(|p| p + back));
            }
        }
        Prim::Image { origin, u, v, .. } => {
            let t = b.along(origin + (u + v) * 0.5);
            if t <= lo {
                out.push(prim);
            } else if t >= hi {
                out.push(prim.mapped(|p| p + back));
            }
        }
    }
}

/// The part of segment `a`–`e` (at `ta`, `te` across the strip) that
/// `keep` keeps, cut where it crosses `at`.
fn clip_segment(a: DVec2, e: DVec2, ta: f64, te: f64, keep: impl Fn(f64) -> bool, at: f64) -> Option<(DVec2, DVec2)> {
    match (keep(ta), keep(te)) {
        (true, true) => Some((a, e)),
        (false, false) => None,
        (ka, _) => {
            let p = a + (e - a) * ((at - ta) / (te - ta));
            let seg = if ka { (a, p) } else { (p, e) };
            (seg.0.distance_squared(seg.1) > 1e-14).then_some(seg)
        }
    }
}

/// The part of a polygon where `inside` is not negative.
fn clip_half(pts: &[DVec2], inside: impl Fn(DVec2) -> f64) -> Vec<DVec2> {
    let mut out = Vec::with_capacity(pts.len() + 2);
    for i in 0..pts.len() {
        let (cur, prev) = (pts[i], pts[(i + pts.len() - 1) % pts.len()]);
        let (dc, dp) = (inside(cur), inside(prev));
        if dc >= 0.0 {
            if dp < 0.0 {
                out.push(prev + (cur - prev) * (dp / (dp - dc)));
            }
            out.push(cur);
        } else if dp >= 0.0 {
            out.push(prev + (cur - prev) * (dp / (dp - dc)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LineStyle;
    use cc_core::BreakAxis;

    #[test]
    fn a_break_leaves_out_its_strip_and_closes_the_gap() {
        // A 20 m line across a break from 5 to 15 m at 1:100: 10 m out, 0.6 m left.
        let mut d = Drawing2D::default();
        d.line(DVec2::ZERO, DVec2::new(20.0, 0.0), LineStyle::Cut, None);
        d.fill(
            vec![DVec2::new(0.0, 1.0), DVec2::new(20.0, 1.0), DVec2::new(20.0, 2.0), DVec2::new(0.0, 2.0)],
            [0, 0, 0, 255],
            None,
        );
        let b = CropBreak { axis: BreakAxis::Vertical, start: 5.0, end: 15.0 };
        let out = apply(&d, &[b], 100);
        let lines: Vec<(DVec2, DVec2)> = out
            .prims
            .iter()
            .filter_map(|p| match p {
                Prim::Line { a, b, .. } => Some((*a, *b)),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].1.distance(DVec2::new(5.0, 0.0)) < 1e-9);
        assert!(lines[1].0.distance(DVec2::new(5.6, 0.0)) < 1e-9 && lines[1].1.distance(DVec2::new(10.6, 0.0)) < 1e-9);
        let fills = out.prims.iter().filter(|p| matches!(p, Prim::Fill { .. })).count();
        assert_eq!(fills, 2);
        let (lo, hi) = out.bounds().unwrap();
        assert!((hi.x - lo.x - 10.6).abs() < 1e-9);
        assert!(map_point(&[b], 100, DVec2::new(18.0, 3.0)).distance(DVec2::new(8.6, 3.0)) < 1e-9);
        assert!(map_point(&[b], 100, DVec2::new(10.0, 3.0)).distance(DVec2::new(5.0, 3.0)) < 1e-9);
    }

    #[test]
    fn breaks_on_one_axis_add_up() {
        let mut d = Drawing2D::default();
        d.line(DVec2::new(0.0, 0.0), DVec2::new(0.0, 30.0), LineStyle::Cut, None);
        let breaks = [
            CropBreak { axis: BreakAxis::Horizontal, start: 5.0, end: 10.0 },
            CropBreak { axis: BreakAxis::Horizontal, start: 20.0, end: 25.0 },
        ];
        let out = apply(&d, &breaks, 50);
        let (lo, hi) = out.bounds().unwrap();
        // 30 m less two strips of 5 m, each leaving 0.3 m.
        assert!((hi.y - lo.y - 20.6).abs() < 1e-9, "{}", hi.y - lo.y);
    }
}
