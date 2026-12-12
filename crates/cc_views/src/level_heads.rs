//! The levels of an elevation or a section: a line across the drawing per
//! level with a head (a triangle down to the line, the level's name above
//! and its elevation below) at the ends the view asks for. The view's
//! graphics hide them by category ([`Category::Level`]) or one by one
//! ([`cc_core::level_head::LevelHead::hidden`]) and give them the category's
//! projection lines; [`Drawing2D::levels`] keeps where each was drawn, so
//! the app picks and moves them.

use crate::projected::Frame;
use crate::{Anchor, Drawing2D, LineStyle, Pen, format};
use crate::{LevelHandle, LevelHeadHandle};
use cc_core::level_head::LevelHeadStyle;
use cc_core::tag::TagSymbol;
use cc_core::{Category, Project, View};
use glam::{DVec2, DVec3};

/// How far the line runs past the drawing on each side, paper millimeters.
const OVERRUN_MM: f64 = 15.0;
/// How far back along the line from a head its elbow reaches the head's
/// height by default, and how far its kink slants, paper millimeters.
const ELBOW_AT_MM: f64 = 4.0;
const SLANT_MM: f64 = 3.0;
/// Shortest line a level is drawn with when its ends are dragged, paper millimeters.
const MIN_LENGTH_MM: f64 = 10.0;

fn mm(scale: u32) -> f64 {
    f64::from(scale.max(1)) / 1000.0
}

/// Draw the levels of `view` (an elevation or a section seen through
/// `frame`) across what is drawn so far; before anything is modelled they
/// span the grids, or a few meters from the origin.
pub fn draw(d: &mut Drawing2D, project: &Project, view: &View, frame: &Frame) {
    let category = view.graphics.category(Category::Level);
    if !category.visible {
        return;
    }
    let mm = mm(view.scale);
    let grid_xs: Vec<f64> = project
        .elements
        .values()
        .filter_map(|e| match &e.kind {
            cc_core::ElementKind::Grid(g) => Some([g.start, g.end]),
            _ => None,
        })
        .flatten()
        .map(|p| frame.project(DVec3::new(p.x, p.y, 0.0)).x)
        .filter(|x| x.is_finite())
        .collect();
    let span = match d.bounds() {
        Some((lo, hi)) => (lo.x, hi.x),
        None if !grid_xs.is_empty() => grid_xs.iter().fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(*x), b.max(*x))),
        None => (0.0, 10.0),
    };
    let (x0, x1) = (span.0 - OVERRUN_MM * mm, span.1 + OVERRUN_MM * mm);
    if !(x0.is_finite() && x1.is_finite()) {
        return;
    }
    let o = &category.overrides;
    let halftone = o.halftone == Some(true);
    let lines = &o.projection_lines;
    for level in &project.levels {
        let head = view.level_heads.get(&level.id).copied().unwrap_or_default();
        if head.hidden {
            continue;
        }
        let y = frame.project(DVec3::new(0.0, 0.0, level.elevation)).y;
        if !y.is_finite() {
            continue;
        }
        // The view's *Levels* graphics win over the level's head type.
        let style = project.level_head_style(level.id);
        let color = lines.color.or(style.color);
        let weight = lines.weight.or(style.line_weight);
        let pen = (color.is_some() || weight.is_some() || !lines.is_empty() || halftone).then_some(Pen {
            color,
            weight,
            pattern: lines.pattern,
            halftone,
            layer: None,
        });
        // Texts take the lines' color, faint with them.
        let ink = match (color, halftone) {
            (Some(c), true) => Some(crate::drawing::halftone(c)),
            (None, true) => Some(crate::drawing::halftone([0, 0, 0])),
            (c, false) => c,
        };
        // Where the line ends: dragged there, else past what the view draws.
        let (mut sx, mut ex) = (head.start.unwrap_or(x0), head.end.unwrap_or(x1));
        if !(sx.is_finite() && ex.is_finite() && ex - sx > MIN_LENGTH_MM * mm) {
            (sx, ex) = (x0, x1);
        }
        let (a, b) = (DVec2::new(sx, y), DVec2::new(ex, y));
        let mut handle = LevelHandle { level: level.id, a, b, heads: Vec::new() };
        let ends = [
            (true, head.heads.at_start(), a, -1.0, (head.start_elbow, head.start_elbow_at)),
            (false, head.heads.at_end(), b, 1.0, (head.elbow, head.elbow_at)),
        ];
        // The line runs between the kinks of the ends with an elbow.
        let mut line = (a, b);
        let length = ex - sx;
        let fields = |template: &str| {
            crate::tag::fill_fields(template, &|key| match key {
                "Name" => Some(level.name.clone()),
                "Elevation" => Some(format::elevation(level.elevation)),
                _ => None,
            })
        };
        for (start, shown, tip, out, (elbow, at)) in ends {
            if !shown {
                continue;
            }
            let elbow = Some(elbow).filter(|e| e.is_finite()).unwrap_or(0.0);
            let mut point = tip;
            let mut kink = None;
            if elbow != 0.0 {
                // Along the line to the kink, slanting to the head's height,
                // then level to the head above (or below) the line's end.
                let slant = SLANT_MM * mm;
                let at =
                    at.filter(|a| a.is_finite() && *a >= 0.0).unwrap_or(ELBOW_AT_MM * mm).min(length - slant).max(0.0);
                let foot = tip - DVec2::new(out * (at + slant), 0.0);
                let knee = tip + DVec2::new(-out * at, elbow);
                point = tip + DVec2::new(0.0, elbow);
                d.polyline_pen(&[foot, knee, point], false, LineStyle::Annotation, pen, None);
                if start {
                    line.0 = foot;
                } else {
                    line.1 = foot;
                }
                kink = Some(knee);
            }
            let texts = (fields(&style.name.text), fields(&style.elevation.text));
            let mut h = draw_head(d, project, &style, (point, out, start, mm, view.scale), texts, (pen, ink), &fields);
            h.tip = tip;
            h.elbow = elbow;
            h.kink = kink;
            handle.heads.push(h);
        }
        d.line_pen(line.0, line.1, LineStyle::Annotation, pen, None);
        d.levels.push(handle);
    }
}

/// One head at `point` (a line's end, or past its elbow), outward along
/// `out` (±1 in x), as the level's head type `style` draws it.
fn draw_head(
    d: &mut Drawing2D,
    project: &Project,
    style: &LevelHeadStyle,
    (point, out, start, mm, scale): (DVec2, f64, bool, f64, u32),
    (name, elevation): (String, String),
    (pen, ink): (Option<Pen>, Option<[u8; 3]>),
    fields: &dyn Fn(&str) -> String,
) -> LevelHeadHandle {
    let size = style.size.max(0.0) * mm;
    // How far the symbol reaches out from the point, on paper.
    let reach = match style.symbol {
        TagSymbol::None => 0.0,
        TagSymbol::Component(t) => {
            crate::tag::draw_symbol_component(d, project, t, (point, 0.0, scale), None, fields);
            0.0
        }
        TagSymbol::Circle => {
            // A datum target: a circle on the line's end, two opposite quarters filled.
            let r = size / 2.0;
            d.arc(point, r, 0.0, std::f64::consts::TAU, LineStyle::Annotation, None);
            let fill = ink.map_or([0, 0, 0, 255], |c| [c[0], c[1], c[2], 255]);
            for q in [0.0, std::f64::consts::PI] {
                let mut pts = vec![point];
                pts.extend(
                    (0..=8)
                        .map(|i| point + DVec2::from_angle(q + f64::from(i) * (std::f64::consts::FRAC_PI_8 / 2.0)) * r),
                );
                d.fill(pts, fill, None);
            }
            r
        }
        TagSymbol::Diamond => {
            let r = size / 2.0;
            let pts = [point + DVec2::X * r, point + DVec2::Y * r, point - DVec2::X * r, point - DVec2::Y * r];
            d.polyline_pen(&pts, true, LineStyle::Annotation, pen, None);
            r
        }
        // A triangle pointing down to the line, as levels have always had.
        _ => {
            let (w, h) = (0.75 * size, size);
            let triangle = [point, point + DVec2::new(w, h), point + DVec2::new(-w, h)];
            d.polyline_pen(&triangle, true, LineStyle::Annotation, pen, None);
            w
        }
    };
    let component = matches!(style.symbol, TagSymbol::Component(_));
    let anchor = if start { Anchor::RightBottom } else { Anchor::LeftBottom };
    let gap = out * (reach + 1.5 * mm);
    let (name_size, elevation_size) = (style.name.size, style.elevation.size);
    let name_at = point + DVec2::new(gap, 1.2 * mm);
    let elevation_at = point + DVec2::new(gap, -1.8 * mm - elevation_size * mm);
    if !component {
        let look = (ink, &style.font);
        d.styled_text(name_at, name.clone(), name_size, (anchor, 0.0), None, look);
        d.styled_text(elevation_at, elevation.clone(), elevation_size, (anchor, 0.0), None, look);
    }
    // The box the head takes on paper: symbol and texts.
    let texts =
        crate::text_fonts::widest([name.as_str(), elevation.as_str()], name_size.max(elevation_size), &style.font);
    let width = reach.max(0.75 * mm) + 1.5 * mm + texts * mm;
    let (lo_y, hi_y) = (elevation_at.y - 0.5 * mm, name_at.y + name_size * mm);
    let back = point.x - out * reach.max(0.75 * mm);
    let far = point.x + out * width;
    let lo = DVec2::new(back.min(far), lo_y.min(point.y - size));
    let hi = DVec2::new(back.max(far), hi_y.max(point.y + size));
    LevelHeadHandle { start, tip: point, point, center: (lo + hi) / 2.0, half: (hi - lo) / 2.0, elbow: 0.0, kink: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Prim;
    use cc_core::graphics::{CategoryGraphics, GraphicOverride, LineGraphics};
    use cc_core::level_head::{LevelHead, LevelHeads};
    use cc_core::{Direction, ViewId, ViewKind};
    use cc_geom::ModelGeometry;

    fn south() -> View {
        View::new(ViewId(900), "South", 100, ViewKind::Elevation { direction: Direction::South })
    }

    fn drawn(project: &Project, view: &View) -> Drawing2D {
        crate::generate(project, &ModelGeometry::build(project), view).unwrap()
    }

    fn texts(d: &Drawing2D) -> Vec<&str> {
        d.prims
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_empty_elevation_shows_the_levels() {
        let project = Project::from_template();
        let d = drawn(&project, &south());
        for level in &project.levels {
            assert!(texts(&d).contains(&level.name.as_str()), "{}", level.name);
        }
        assert_eq!(d.levels.len(), project.levels.len());
        assert!(d.levels.iter().all(|l| l.heads.len() == 1 && !l.heads[0].start), "one head, at the end");
    }

    /// Switching the category off in the view's graphics hides every level.
    #[test]
    fn the_category_hides_the_levels() {
        let project = Project::from_template();
        let mut view = south();
        view.graphics.set_category(Category::Level, CategoryGraphics { visible: false, ..Default::default() });
        let d = drawn(&project, &view);
        assert!(d.levels.is_empty());
        assert!(project.levels.iter().all(|l| !texts(&d).contains(&l.name.as_str())));
    }

    /// A level hidden in the view goes, line and head; the others stay.
    #[test]
    fn one_level_hides_in_one_view() {
        let project = Project::from_template();
        let [first, rest @ ..] = project.levels.as_slice() else { panic!("levels") };
        let mut view = south();
        view.level_heads.insert(first.id, LevelHead { hidden: true, ..Default::default() });
        let d = drawn(&project, &view);
        assert!(!texts(&d).contains(&first.name.as_str()));
        assert!(rest.iter().all(|l| texts(&d).contains(&l.name.as_str())));
        assert!(d.levels.iter().all(|l| l.level != first.id));
        // Other views still show it.
        assert!(texts(&drawn(&project, &south())).contains(&first.name.as_str()));
    }

    /// Heads at both ends, at the start only or none; an elbow moves the
    /// head up above the line's end, with a kink back
    /// along the line, and the handles find level and head.
    #[test]
    fn heads_go_where_the_view_says() {
        let project = Project::from_template();
        let level = project.levels[0].id;
        let mut view = south();
        let mut with = |head: LevelHead| {
            view.level_heads.insert(level, head);
            let d = drawn(&project, &view);
            d.levels.iter().find(|l| l.level == level).cloned().unwrap()
        };
        let both = with(LevelHead { heads: LevelHeads::Both, ..Default::default() });
        assert_eq!(both.heads.iter().map(|h| h.start).collect::<Vec<_>>(), [true, false]);
        assert!(with(LevelHead { heads: LevelHeads::None, ..Default::default() }).heads.is_empty());
        let start = with(LevelHead { heads: LevelHeads::Start, ..Default::default() });
        assert!(start.heads[0].start && start.heads[0].tip == start.a);
        let moved = with(LevelHead { elbow: 0.8, ..Default::default() });
        let h = moved.heads[0];
        assert!((h.point.y - h.tip.y - 0.8).abs() < 1e-9 && h.point.x == h.tip.x, "{h:?}");
        let kink = h.kink.expect("an elbow has a kink");
        assert!(kink.x < h.tip.x && (kink.y - h.point.y).abs() < 1e-9, "{h:?}");
        // The line stops where the kink slants down to it.
        assert!(moved.b.x == h.tip.x);
        let d = drawn(&project, &view);
        assert_eq!(d.level_at(h.point + DVec2::new(0.1, 0.1), 0.05), Some((level, Some(false))));
        let mid = (moved.a + moved.b) / 2.0;
        assert_eq!(d.level_at(mid + DVec2::new(0.0, 0.01), 0.05), Some((level, None)));
    }

    /// The kink of an elbow is where the level says, back along the line.
    #[test]
    fn the_kink_slides_along_the_line() {
        let project = Project::from_template();
        let level = project.levels[0].id;
        let mut view = south();
        view.level_heads.insert(level, LevelHead { elbow: 0.8, elbow_at: Some(2.0), ..Default::default() });
        let d = drawn(&project, &view);
        let h = d.levels.iter().find(|l| l.level == level).unwrap().heads[0];
        assert!((h.tip.x - h.kink.unwrap().x - 2.0).abs() < 1e-9, "{h:?}");
    }

    /// Dragged line ends stay where they were put; the others run past
    /// what the view draws.
    #[test]
    fn line_ends_stretch() {
        let project = Project::from_template();
        let [a, b, ..] = project.levels.as_slice() else { panic!("levels") };
        let mut view = south();
        let before = drawn(&project, &view);
        let line = |d: &Drawing2D, id| d.levels.iter().find(|l| l.level == id).cloned().unwrap();
        let start = line(&before, a.id).a.x;
        view.level_heads.insert(a.id, LevelHead { end: Some(40.0), start: Some(start - 3.0), ..Default::default() });
        let d = drawn(&project, &view);
        let (la, lb) = (line(&d, a.id), line(&d, b.id));
        assert_eq!((la.a.x, la.b.x), (start - 3.0, 40.0));
        assert_eq!(la.heads.last().unwrap().tip.x, 40.0);
        assert_eq!(lb.b.x, line(&before, b.id).b.x);
        // Ends crossed over fall back to the view's.
        view.level_heads.insert(a.id, LevelHead { end: Some(start - 10.0), ..Default::default() });
        assert_eq!(line(&drawn(&project, &view), a.id).b.x, line(&before, a.id).b.x);
    }

    /// A level head type draws its symbol and its texts' templates, the
    /// level's own type before the project's first.
    #[test]
    fn level_head_types_draw_the_head() {
        use cc_core::level_head::LevelHeadStyle;
        use cc_core::tag::TagSymbol;
        use cc_core::view_mark::MarkText;
        use cc_core::{ElementType, ElementTypeId, TypeData};
        let mut project = Project::from_template();
        let first = project.ensure_level_head_type("Level head");
        assert_eq!(project.ensure_level_head_type("Again"), first);
        let style = LevelHeadStyle {
            symbol: TagSymbol::Circle,
            name: MarkText { text: "LVL {Name}".into(), size: 3.0 },
            elevation: MarkText { text: "FFL {Elevation}".into(), size: 2.0 },
            ..Default::default()
        };
        let own = ElementTypeId(project.alloc_id());
        let data = TypeData::LevelHead { style };
        project.types.insert(
            own,
            ElementType { id: own, name: "Target".into(), data, info: Default::default(), uid: Default::default() },
        );
        let level = project.levels[0].clone();
        project.levels[0].head_type = Some(own);
        let d = drawn(&project, &south());
        let texts = texts(&d);
        assert!(texts.contains(&format!("LVL {}", level.name).as_str()), "{texts:?}");
        assert!(texts.iter().any(|t| t.starts_with("FFL ")));
        // The other levels keep the project's first: the default head.
        let other = &project.levels[1].name;
        assert!(texts.contains(&other.as_str()));
        // The target's quarters are filled.
        assert!(d.prims.iter().any(|p| matches!(p, Prim::Fill { .. })));
    }

    /// The category's projection lines draw the levels' lines, and their
    /// color the texts.
    #[test]
    fn the_category_overrides_the_pen() {
        let project = Project::from_template();
        let mut view = south();
        let lines = LineGraphics { color: Some([200, 0, 0]), weight: Some(0.5), ..Default::default() };
        let overrides = GraphicOverride { projection_lines: lines, ..Default::default() };
        view.graphics
            .set_category(Category::Level, CategoryGraphics { visible: true, overrides, ..Default::default() });
        let d = drawn(&project, &view);
        let red_lines = d
            .prims
            .iter()
            .filter(|p| matches!(p, Prim::Line { pen: Some(pen), .. } if pen.color == Some([200, 0, 0])))
            .count();
        assert!(red_lines >= project.levels.len() * 4, "line and triangle of each level: {red_lines}");
        let name = project.levels[0].name.as_str();
        assert!(d.prims.iter().any(|p| matches!(p, Prim::Text { text, color: Some([200, 0, 0]), .. } if text == name)));
    }

    /// The head and its texts grow with the scale: the same on paper.
    #[test]
    fn heads_keep_their_size_on_paper() {
        let project = Project::from_template();
        let mut view = south();
        let size = |view: &View| drawn(&project, view).levels[0].heads[0].half;
        let at_100 = size(&view);
        view.scale = 50;
        let at_50 = size(&view);
        assert!((at_100 - at_50 * 2.0).length() < 1e-9, "{at_100} vs {at_50}");
    }
}
