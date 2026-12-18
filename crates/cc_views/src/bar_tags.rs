//! Bar tags in plans, elevations and sections (see `cc_core::bar_tag`):
//! the text `2x 25 N1 Ø12.5 c/12 C=500` derived from the tagged set, with an
//! optional leader, and the set's bars drawn in that view as
//! [`crate::rebar_view`] draws them, within the view's range (cut bars and
//! bars seen end-on are dots), so a tag always points at its bars; a view
//! that shows all the reinforcement has drawn them already. Sizes are paper
//! millimeters at the view scale.

use crate::{Anchor, Drawing2D, LineStyle, format};
use cc_core::bar_tag::{BarTag, DEFAULT_TEXT_SIZE, TagMarks};
use cc_core::{ElementId, ElementKind, Project, RebarLayout, TextFont, TypeData, View};
use cc_geom::ModelGeometry;
use cc_geom::bar_marks::BarMarks;
use glam::DVec2;
use std::collections::BTreeSet;

/// Nearly invisible fill that makes the text clickable.
const PICK_AREA: [u8; 4] = [255, 255, 255, 1];
/// Fill of leader dots.
const DOT_FILL: [u8; 4] = crate::rebar_view::DOT_FILL;

/// The spacing of a set's bars: one, or several (zones of different spacings).
enum Spacing {
    One(f64),
    Varied,
}

/// The spacing of the set's bars, when its layout has one.
fn spacing(project: &Project, set: ElementId) -> Option<Spacing> {
    let ElementKind::Rebar(r) = &project.element(set)?.kind else { return None };
    match &r.layout {
        RebarLayout::Stirrups { spacing, .. }
        | RebarLayout::Ties { spacing, .. }
        | RebarLayout::WallVertical { spacing, .. }
        | RebarLayout::SlabStraight { spacing, .. }
        | RebarLayout::SlabRing { spacing, .. }
        | RebarLayout::StripTransverse { spacing, .. }
        | RebarLayout::StripLongitudinal { spacing, .. }
        | RebarLayout::CapTop { spacing, .. }
        | RebarLayout::PileTies { spacing, .. }
        | RebarLayout::PileSpiral { pitch: spacing, .. } => Some(Spacing::One(*spacing)),
        RebarLayout::SlabTrim { spacing, count, .. } if *count > 1 => Some(Spacing::One(*spacing)),
        RebarLayout::WallHorizontal { zones, .. } => {
            let first = zones.first()?.spacing;
            if zones.iter().all(|z| (z.spacing - first).abs() < 1e-9) {
                Some(Spacing::One(first))
            } else {
                Some(Spacing::Varied)
            }
        }
        _ => None,
    }
}

/// A spacing in centimeters (the project's length format in imperial projects).
fn spacing_text(meters: f64) -> String {
    if format::imperial() { format::meters(meters) } else { format::trimmed(meters * 100.0, 1) }
}

/// A mark split into its text and its trailing number (`N12` → (`N`, 12)).
fn numbered(mark: &str) -> Option<(&str, u64)> {
    let digits = mark.len() - mark.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return None;
    }
    let (text, number) = mark.split_at(mark.len() - digits);
    Some((text, number.parse().ok()?))
}

/// Marks in natural order, runs of three or more consecutive numbers with
/// the same text joined by an en dash: `N25, N35–N48`; two in a row stay
/// apart (`N3, N4`).
pub fn mark_list(marks: &[&str]) -> String {
    let mut sorted: Vec<&str> = marks.to_vec();
    sorted.sort_by(|a, b| cc_geom::bar_marks::natural(a, b));
    sorted.dedup();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let mut j = i;
        while let (Some(a), Some(b)) =
            (sorted.get(j).and_then(|m| numbered(m)), sorted.get(j + 1).and_then(|m| numbered(m)))
        {
            if a.0 != b.0 || a.1.checked_add(1) != Some(b.1) {
                break;
            }
            j += 1;
        }
        match j - i {
            0 => out.push(sorted[i].to_string()),
            1 => out.extend([sorted[i].to_string(), sorted[j].to_string()]),
            _ => out.push(format!("{}–{}", sorted[i], sorted[j])),
        }
        i = j + 1;
    }
    out.join(", ")
}

/// The text of `tag`: its parts, from the tagged set's bars (in `geom`)
/// and their `marks`; `None` when the set has no bars there.
pub fn text(project: &Project, geom: &ModelGeometry, marks: &BarMarks, tag: &BarTag) -> Option<String> {
    let set = geom.rebar.get(&tag.set)?;
    let parts = tag.parts;
    let mut out: Vec<String> = Vec::new();
    if !tag.prefix.is_empty() {
        out.push(tag.prefix.clone());
    }
    let mut lead = String::new();
    if tag.multiplier > 1 {
        lead = format!("{}x", tag.multiplier);
    }
    if parts.count {
        lead = if lead.is_empty() { set.count().to_string() } else { format!("{lead} {}", set.count()) };
    }
    if !lead.is_empty() {
        out.push(lead);
    }
    if parts.mark {
        let of_set = marks.of_set(tag.set);
        match (tag.marks, of_set.first()) {
            (_, None) => {}
            (TagMarks::All, Some(_)) if of_set.len() > 1 => {
                out.push(mark_list(&of_set.iter().map(|m| m.mark.as_str()).collect::<Vec<_>>()))
            }
            (_, Some(first)) => {
                out.push(if of_set.len() > 1 { format!("{}+", first.mark) } else { first.mark.clone() })
            }
        }
    }
    if parts.diameter {
        out.push(format::bar_diameter(set.diameter));
    }
    if parts.spacing {
        match spacing(project, tag.set) {
            Some(Spacing::One(s)) => out.push(format!("c/{}", spacing_text(s))),
            Some(Spacing::Varied) => out.push("c/var".into()),
            None => {}
        }
    }
    if parts.length {
        let mut lengths: BTreeSet<String> = set.bars.iter().map(|b| format::bar_length(b.length())).collect();
        match (lengths.len(), lengths.pop_first()) {
            (1, Some(l)) => out.push(format!("C={l}")),
            (0, _) => {}
            _ => out.push("C=var".into()),
        }
    }
    if !tag.suffix.is_empty() {
        out.push(tag.suffix.clone());
    }
    Some(out.join(" "))
}

/// Whether `view` takes bar tags: plans, elevations and sections.
pub fn takes_tags(view: &View) -> bool {
    view.is_plan() || view.projection().is_some()
}

/// The bar tags of `view`, with the bars of the sets they tag.
pub fn bar_tags(d: &mut Drawing2D, project: &Project, geom: &ModelGeometry, view: &View) {
    let tags: Vec<(ElementId, cc_core::ElementTypeId, &BarTag)> = project
        .elements
        .values()
        .filter_map(|e| match &e.kind {
            ElementKind::BarTag(t) if t.view == view.id => Some((e.id, e.type_id, t.as_ref())),
            _ => None,
        })
        .collect();
    if tags.is_empty() {
        return;
    }
    // The view's range; a view that shows the reinforcement drew the bars already.
    let range = if view.shows_rebar() { None } else { crate::rebar_view::BarRange::of(project, view) };
    let marks = cc_geom::bar_marks::resolve(project, &geom.rebar);
    let k = view.scale.max(1) as f64 / 1000.0;
    let mut drawn = BTreeSet::new();
    for (id, type_id, tag) in tags {
        // The set's bars, once per view.
        if drawn.insert(tag.set)
            && let (Some(set), Some(range)) = (geom.rebar.get(&tag.set), range.as_ref())
        {
            crate::rebar_view::draw_set(d, set, range, k, tag.set);
        }
        let Some(line) = text(project, geom, &marks, tag) else { continue };
        let plain = cc_core::TextFont::default();
        let (size, font) = match project.element_type(type_id).map(|t| &t.data) {
            Some(TypeData::BarTag { text_size, font }) => (*text_size, font),
            _ => (DEFAULT_TEXT_SIZE, &plain),
        };
        draw_tag(d, Some(id), tag, &line, (size, font), k);
    }
}

/// Where a tag written `line` at `size` (paper millimeters, in `font`) lies
/// in a view of `k` meters per paper millimeter: the outline of its text,
/// and its leader's line from the nearer end of the text's baseline.
pub fn shape(tag: &BarTag, line: &str, (size, font): (f64, &TextFont), k: f64) -> ([DVec2; 4], Option<(DVec2, DVec2)>) {
    let angle = tag.rotation_deg.to_radians();
    let (u, v) = (DVec2::from_angle(angle), DVec2::from_angle(angle).perp());
    let (w, h) = (crate::text_fonts::width(line, size, font) * k, size * k);
    let at = tag.position;
    let leader =
        tag.leader.map(|end| (if end.distance(at) <= end.distance(at + u * w) { at } else { at + u * w }, end));
    ([at, at + u * w, at + u * w + v * h, at + v * h], leader)
}

/// The tag `id` written `line`: its text and its leader (see [`shape`]).
pub fn draw_tag(
    d: &mut Drawing2D,
    id: Option<ElementId>,
    tag: &BarTag,
    line: &str,
    (size, font): (f64, &TextFont),
    k: f64,
) {
    let (outline, leader) = shape(tag, line, (size, font), k);
    d.fill(outline.to_vec(), PICK_AREA, id);
    d.styled_text(tag.position, line, size, (Anchor::LeftBottom, tag.rotation_deg.to_radians()), id, (None, font));
    if let Some((from, end)) = leader {
        // In the ink of its text, like its dot.
        d.line_pen(from, end, LineStyle::Annotation, Some(crate::notes::text_pen(None)), id);
        let r = 0.5 * k;
        let dot = (0..16).map(|i| end + DVec2::from_angle(i as f64 / 16.0 * std::f64::consts::TAU) * r);
        d.fill(dot.collect(), DOT_FILL, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The leader's line is in the ink of the tag's text, like its dot.
    #[test]
    fn a_leader_is_in_the_ink_of_its_text() {
        let tag = BarTag {
            view: cc_core::ViewId(1),
            set: ElementId(1),
            position: DVec2::ZERO,
            leader: Some(DVec2::new(-1.0, -1.0)),
            rotation_deg: 0.0,
            multiplier: 1,
            parts: Default::default(),
            marks: Default::default(),
            prefix: String::new(),
            suffix: String::new(),
        };
        let mut d = Drawing2D::default();
        draw_tag(&mut d, None, &tag, "N1", (2.5, &TextFont::default()), 0.05);
        let lines = d.prims.iter().filter_map(|p| match p {
            crate::Prim::Line { style, pen, .. } => Some(style.resolve(pen.as_ref()).color),
            _ => None,
        });
        assert_eq!(lines.collect::<Vec<_>>(), [[20, 20, 20]]);
    }

    #[test]
    fn mark_lists_join_runs_of_three_or_more() {
        assert_eq!(mark_list(&["N48", "N36", "N35", "N25", "N37"]), "N25, N35–N37, N48");
        assert_eq!(mark_list(&["N4", "N3"]), "N3, N4");
        assert_eq!(mark_list(&["N10", "N9", "N11", "A1", "N9"]), "A1, N9–N11");
        assert_eq!(mark_list(&["X", "N1"]), "N1, X");
    }
}
