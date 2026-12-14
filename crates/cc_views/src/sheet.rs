//! Sheet composition: the title block and the placed viewports, as one
//! drawing in paper millimeters (origin at the bottom-left corner). The
//! title block is a component type (`ComponentKind::TitleBlock`) whose 2D
//! pieces draw the border and the block; its texts' `{fields}` are filled
//! in from the sheet and the project. The application paints the result
//! and the exporters write it, so the screen and the PDF/SVG files match.

use crate::drawing::{Anchor, Pen};
use crate::{Drawing2D, LineStyle, Prim};
use cc_core::title_block::{SheetPieces, TextAnchor};
use cc_core::{CropBox, Project, TypeData, View, ViewId, ViewKind, Viewport};
use glam::DVec2;
use std::rc::Rc;

/// The margin of the standard title block's border, millimeters.
pub const MARGIN: f64 = 10.0;

/// What a sheet's fields read besides the model.
#[derive(Debug, Clone)]
pub struct SheetEnv {
    /// Today's date (year, month, day), for `{date}` without an issue date.
    pub today: (i32, u32, u32),
    /// Writes a date the way the interface language does.
    pub format_date: fn(i32, u32, u32) -> String,
    /// "As indicated", translated (`{sheet_scale}` with several scales).
    pub as_indicated: String,
}

/// A viewport resolved on the sheet (for selection and dragging).
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedViewport {
    pub index: usize,
    pub view: ViewId,
    /// Center and half extents of the drawing on the sheet, in millimeters.
    pub center: DVec2,
    pub half: DVec2,
    /// Its title as drawn (schedules, whose title is a row, have none).
    pub title: Option<PlacedTitle>,
    /// The crop its sides are dragged by on the sheet (issue #655), when
    /// the view is cropped by a plain rectangle (not turned, edited into a
    /// polygon or broken; not a 3D view or a schedule).
    pub crop: Option<PlacedCrop>,
}

/// The crop of a placed view, as its sides are dragged on the sheet: the
/// view's crop, or for a view without one the extents of its drawing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedCrop {
    /// In the view's coordinates, meters.
    pub model: CropBox,
    /// On the sheet, millimeters.
    pub paper: CropBox,
}

impl PlacedCrop {
    /// Millimeters on the sheet per meter of the view.
    pub fn k(&self) -> f64 {
        let (m, p) = (self.model.size(), self.paper.size());
        if m.x > 1e-12 { p.x / m.x } else { 1.0 }
    }

    /// Where a point of the view lands on the sheet.
    pub fn to_paper(&self, p: DVec2) -> DVec2 {
        self.paper.min + (p - self.model.min) * self.k()
    }
}

/// A viewport's title on the sheet, millimeters: where it is picked and dragged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedTitle {
    /// The left end of the line under the title (where the name starts).
    pub origin: DVec2,
    /// The right end of that line: its length grip.
    pub line_end: DVec2,
    /// The box around the name, the scale and the line.
    pub min: DVec2,
    pub max: DVec2,
}

impl PlacedTitle {
    pub fn contains(&self, p: DVec2) -> bool {
        p.cmpge(self.min).all() && p.cmple(self.max).all()
    }
}

impl PlacedViewport {
    /// The box around the drawing and its title, millimeters (what a
    /// selected or hovered viewport is outlined by).
    pub fn outline(&self) -> (DVec2, DVec2) {
        let (lo, hi) = (self.center - self.half, self.center + self.half);
        match &self.title {
            Some(t) => (lo.min(t.min), hi.max(t.max)),
            None => (lo, hi),
        }
    }
}

/// Paper height of a viewport title's name and scale, millimeters.
const TITLE_MM: f64 = 3.0;
const TITLE_SCALE_MM: f64 = 2.2;
/// Pen of the crop boundary drawn on a sheet, millimeters.
const SHEET_CROP_PEN_MM: f64 = 0.18;

/// A composed sheet.
#[derive(Debug, Clone, Default)]
pub struct Sheet {
    pub paper: DVec2,
    pub drawing: Drawing2D,
    pub viewports: Vec<PlacedViewport>,
}

/// Compose `sheet`; `drawing_of` returns the drawing of a placed view as
/// its viewport shows it, as printed: a turned view turned (see
/// [`crate::turned`]), a schedule split into columns (see
/// [`crate::schedule_on_sheet`]). A viewport's extent is its whole drawing,
/// every column of a split schedule.
pub fn compose(
    project: &Project,
    sheet: &View,
    env: &SheetEnv,
    mut drawing_of: impl FnMut(&Viewport) -> Option<Rc<Drawing2D>>,
) -> Option<Sheet> {
    let ViewKind::Sheet { viewports, title_block, .. } = &sheet.kind else { return None };
    let paper = sheet.paper_mm()?;
    let mut d = Drawing2D::default();
    let def = title_block.and_then(|t| match project.element_type(t).map(|t| &t.data) {
        Some(TypeData::Component { def, .. }) => Some(def),
        _ => None,
    });
    if let Some(def) = def {
        let ctx = crate::sheet_fields::FieldCtx {
            project,
            sheet,
            def: Some(def),
            today: env.today,
            format_date: env.format_date,
            as_indicated: &env.as_indicated,
            sheets: Default::default(),
        };
        draw_title_block(&mut d, &def.resolve_sheet(paper), &|t| crate::sheet_fields::expand(t, &ctx));
    }

    let mut placed = Vec::new();
    for (index, vp) in viewports.iter().enumerate() {
        let Some(view) = project.view(vp.view) else { continue };
        let Some(drawing) = drawing_of(vp) else { continue };
        // View breaks leave their strips out here.
        let breaks: &[cc_core::CropBreak] =
            if view.kind.croppable() && view.crop.is_some() { &view.crop_settings.breaks } else { &[] };
        let drawing =
            if breaks.is_empty() { drawing } else { Rc::new(crate::breaks::apply(&drawing, breaks, view.scale)) };
        let (lo, hi) = drawing.extents.or_else(|| drawing.bounds()).unwrap_or((DVec2::ZERO, DVec2::ONE));
        let k = 1000.0 / view.scale.max(1) as f64;
        let anchor = (lo + hi) * 0.5;
        let map = |p: DVec2| vp.center + (p - anchor) * k;
        d.prims.extend(drawing.prims.iter().map(|prim| prim.mapped(map)));
        let half = (hi - lo) * 0.5 * k;
        let plain = view.kind.croppable()
            && !matches!(view.kind, ViewKind::ThreeD { .. })
            && breaks.is_empty()
            && view.crop_settings.rotation == 0.0
            && view.crop_settings.shape.is_none();
        let crop = plain
            .then(|| view.crop.filter(CropBox::is_valid).unwrap_or(CropBox { min: lo, max: hi }))
            .filter(CropBox::is_valid)
            .map(|model| PlacedCrop { model, paper: CropBox { min: map(model.min), max: map(model.max) } });
        // The view's crop, when this sheet shows it (and the view's own
        // drawing does not carry it already).
        let settings = &view.crop_settings;
        if vp.show_crop
            && !(settings.visible && settings.printed)
            && view.kind.croppable()
            && let Some(rect) = view.drawn_crop().filter(cc_core::CropBox::is_valid)
        {
            let solid = crate::Pen { weight: Some(SHEET_CROP_PEN_MM), ..Default::default() };
            let dashed = crate::Pen { pattern: Some(cc_core::LinePattern::Dash), ..solid };
            let mut outline = Drawing2D::default();
            let mut ring = |c: &[DVec2], pen: crate::Pen| {
                for i in 0..c.len() {
                    let (a, b) = (c[i], c[(i + 1) % c.len()]);
                    outline.prims.push(Prim::Line {
                        a,
                        b,
                        style: LineStyle::Annotation,
                        element: None,
                        pen: Some(pen),
                    });
                }
            };
            // In the turned view, as the drawing is.
            let framed: Vec<DVec2> = settings.outline(rect).iter().map(|p| settings.frame(*p)).collect();
            ring(&framed, solid);
            if let Some(a) = settings.annotation_rect(rect, view.scale) {
                ring(&a.corners(), dashed);
            }
            // Each part of a broken view is closed at its strip's sides.
            for (a, b) in crate::breaks::strip_sides(breaks, settings.frame_bounds(rect)) {
                outline.prims.push(Prim::Line { a, b, style: LineStyle::Annotation, element: None, pen: Some(solid) });
            }
            let outline = if breaks.is_empty() { outline } else { crate::breaks::apply(&outline, breaks, view.scale) };
            d.prims.extend(outline.prims.iter().map(|prim| prim.mapped(map)));
        }
        // A schedule's title is in its first row.
        if matches!(view.kind, ViewKind::Schedule { .. }) {
            placed.push(PlacedViewport { index, view: vp.view, center: vp.center, half, title: None, crop: None });
            continue;
        }
        // Viewport title: name, scale (not for 3D views) and an underline,
        // under the drawing's lower left corner unless moved.
        let title = vp.center + DVec2::new(-half.x, -half.y - 7.0) + vp.title_offset;
        d.text(title, &view.name, TITLE_MM);
        let scale = !matches!(view.kind, ViewKind::ThreeD { .. });
        if scale {
            d.text(title - DVec2::new(0.0, 4.0), crate::format::scale_with(&project.units, view.scale), TITLE_SCALE_MM);
        }
        let line = vp.title_line_mm(half.x);
        let (start, end) = (title + DVec2::new(0.0, -0.8), title + DVec2::new(line, -0.8));
        d.line(start, end, LineStyle::Cut, None);
        // The name's width, roughly (glyphs about 0.6 of the height across).
        let name_w = view.name.chars().count() as f64 * TITLE_MM * 0.6;
        let min = title + DVec2::new(-1.0, if scale { -5.0 } else { -2.0 });
        let max = title + DVec2::new(name_w.max(line) + 1.0, TITLE_MM + 1.0);
        let placed_title = PlacedTitle { origin: start, line_end: end, min, max };
        placed.push(PlacedViewport { index, view: vp.view, center: vp.center, half, title: Some(placed_title), crop });
    }
    Some(Sheet { paper, drawing: d, viewports: placed })
}

/// The drawing of a title block's resolved pieces (paper millimeters),
/// each text passed through `expand` (the editor fills fields or shows them raw).
pub fn title_block_drawing(pieces: &SheetPieces, expand: &dyn Fn(&str) -> String) -> Drawing2D {
    let mut d = Drawing2D::default();
    draw_title_block(&mut d, pieces, expand);
    d
}

/// Draws the resolved pieces of a title block: pictures first, then the
/// strokes (each fill under its own lines), then the texts with their
/// fields filled in.
fn draw_title_block(d: &mut Drawing2D, pieces: &SheetPieces, expand: &dyn Fn(&str) -> String) {
    for img in &pieces.images {
        d.prims.push(Prim::Image {
            origin: img.corner,
            u: DVec2::new(img.size.x, 0.0),
            v: DVec2::new(0.0, img.size.y),
            image: img.image.clone(),
            element: None,
            faded: false,
        });
    }
    for s in &pieces.strokes {
        if let Some([r, g, b]) = s.fill {
            d.fill(s.points.clone(), [r, g, b, 255], None);
        }
        let pen = Pen { color: Some(s.color), weight: Some(s.weight), ..Default::default() };
        let n = s.points.len();
        let segments = if s.closed && n > 2 { n } else { n.saturating_sub(1) };
        for k in 0..segments {
            let (Some(&a), Some(&b)) = (s.points.get(k), s.points.get((k + 1) % n)) else { continue };
            d.prims.push(Prim::Line { a, b, style: LineStyle::Cut, element: None, pen: Some(pen) });
        }
    }
    for t in &pieces.texts {
        let text = expand(&t.text);
        let angle = t.rotation_deg.to_radians();
        let (anchor, mid) = match t.anchor {
            TextAnchor::Left => (Anchor::LeftBottom, false),
            TextAnchor::Center => (Anchor::CenterBottom, false),
            TextAnchor::Right => (Anchor::RightBottom, false),
            TextAnchor::Middle => (Anchor::Center, true),
        };
        let lines: Vec<&str> = text.lines().collect();
        // One line down, 1.5 text heights, across the text's direction.
        let step = DVec2::from_angle(angle).perp() * (-1.5 * t.size);
        // Centered text is centered as a block; the others hang down from the first line.
        let first = if mid { -step * ((lines.len() as f64 - 1.0) / 2.0) } else { DVec2::ZERO };
        for (i, line) in lines.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
            d.styled_text(t.position + first + step * i as f64, *line, t.size, (anchor, angle), None, (None, &t.font));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cc_core::title_block::{SheetItem, SheetShape, TextAnchor};
    use cc_core::{ComponentDef, ComponentKind, ElementType, ElementTypeId, TypeData};

    fn env() -> SheetEnv {
        SheetEnv {
            today: (2026, 11, 6),
            format_date: |y, m, d| format!("{d:02}/{m:02}/{y}"),
            as_indicated: "Ind.".into(),
        }
    }

    #[test]
    fn the_title_block_is_drawn_with_its_fields() {
        let mut p = Project::from_template();
        let def = ComponentDef {
            kind: ComponentKind::TitleBlock,
            sheet: vec![
                SheetItem {
                    name: "Border".into(),
                    shape: SheetShape::Stroke {
                        points: ["10", "SheetWidth - 10"]
                            .iter()
                            .flat_map(|x| [cc_core::profile::ProfilePoint::new(*x, "10")])
                            .collect(),
                        closed: false,
                        weight: "0.7".into(),
                        color: None,
                        fill: None,
                        pattern: Default::default(),
                        hatch: None,
                    },
                },
                SheetItem {
                    name: "Number".into(),
                    shape: SheetShape::Text {
                        x: "SheetWidth - 12".into(),
                        y: "14".into(),
                        text: "{sheet_number}\n{date}".into(),
                        size: "5".into(),
                        anchor: TextAnchor::Right,
                        rotation: String::new(),
                        font: Default::default(),
                    },
                },
            ],
            ..Default::default()
        };
        let tb = ElementTypeId(77_000);
        p.types.insert(
            tb,
            ElementType {
                id: tb,
                name: "TB".into(),
                data: TypeData::Component { component: "TB".into(), def },
                info: Default::default(),
                uid: Default::default(),
            },
        );
        let sheet = p.views.values_mut().find(|v| matches!(v.kind, ViewKind::Sheet { .. })).unwrap();
        if let ViewKind::Sheet { title_block, number, .. } = &mut sheet.kind {
            *title_block = Some(tb);
            *number = "A7".into();
        }
        let sheet = sheet.clone();
        let s = compose(&p, &sheet, &env(), |_| None).unwrap();
        let paper = s.paper;
        let texts: Vec<(&str, DVec2, Anchor)> = s
            .drawing
            .prims
            .iter()
            .filter_map(|q| match q {
                Prim::Text { text, pos, anchor, .. } => Some((text.as_str(), *pos, *anchor)),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&("A7", DVec2::new(paper.x - 12.0, 14.0), Anchor::RightBottom)), "{texts:?}");
        assert!(texts.iter().any(|t| t.0 == "06/11/2026" && t.1.y < 14.0), "second line below: {texts:?}");
        assert!(s.drawing.prims.iter().any(|q| matches!(q,
            Prim::Line { a, b, pen: Some(pen), .. }
                if *a == DVec2::new(10.0, 10.0) && *b == DVec2::new(paper.x - 10.0, 10.0) && pen.weight == Some(0.7))));
    }

    #[test]
    fn viewport_titles_write_the_scale_as_the_project_does() {
        use cc_core::MeasurementSystem;
        for (system, expected) in [(MeasurementSystem::Metric, "1:50"), (MeasurementSystem::Imperial, "1/4\" = 1'-0\"")]
        {
            let p = Project::from_template_system(system, &|_| None);
            let plan = p.views.values().find(|v| matches!(v.kind, ViewKind::FloorPlan { .. })).unwrap();
            let mut sheet = p.views.values().find(|v| matches!(v.kind, ViewKind::Sheet { .. })).unwrap().clone();
            if let ViewKind::Sheet { viewports, title_block, .. } = &mut sheet.kind {
                *title_block = None;
                *viewports = vec![Viewport::new(plan.id, DVec2::new(200.0, 150.0))];
            }
            let s = compose(&p, &sheet, &env(), |_| Some(Rc::new(Drawing2D::default()))).unwrap();
            let texts: Vec<&str> = s
                .drawing
                .prims
                .iter()
                .filter_map(|q| match q {
                    Prim::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert!(texts.contains(&expected), "{system:?}: {texts:?}");
        }
    }

    #[test]
    fn a_viewport_title_moves_and_stretches_on_its_own_and_the_crop_shows_on_request() {
        use cc_core::{CropBox, Viewport};
        let mut p = Project::from_template();
        let plan_id = p.views.values().find(|v| matches!(v.kind, ViewKind::FloorPlan { .. })).unwrap().id;
        let plan = p.views.get_mut(&plan_id).unwrap();
        plan.scale = 100;
        plan.crop = Some(CropBox::new(DVec2::ZERO, DVec2::new(10.0, 5.0)));
        let name = plan.name.clone();
        let mut sheet = p.views.values().find(|v| matches!(v.kind, ViewKind::Sheet { .. })).unwrap().clone();
        let center = DVec2::new(200.0, 150.0);
        let mut vp = Viewport::new(plan_id, center);
        // 10 x 5 m at 1:100 is 100 x 50 mm: the title sits 7 mm under the
        // lower left corner, here moved 20 mm right and 10 mm down.
        vp.title_offset = DVec2::new(20.0, -10.0);
        vp.title_line = Some(30.0);
        vp.show_crop = true;
        let set = |sheet: &mut View, vp: Viewport| {
            if let ViewKind::Sheet { viewports, title_block, .. } = &mut sheet.kind {
                *title_block = None;
                *viewports = vec![vp];
            }
        };
        set(&mut sheet, vp.clone());
        let mut drawing = Drawing2D::default();
        drawing.line(DVec2::ZERO, DVec2::new(10.0, 5.0), LineStyle::Cut, None);
        let drawing = Rc::new(drawing);
        let s = compose(&p, &sheet, &env(), |_| Some(drawing.clone())).unwrap();
        let title = center + DVec2::new(-50.0, -25.0 - 7.0) + DVec2::new(20.0, -10.0);
        assert!(
            s.drawing.prims.iter().any(|q| matches!(q, Prim::Text { text, pos, .. } if *text == name && *pos == title))
        );
        let placed = s.viewports[0].title.unwrap();
        assert_eq!(placed.line_end - placed.origin, DVec2::new(30.0, 0.0));
        assert!(placed.contains(title + DVec2::new(1.0, 1.0)));
        let (lo, hi) = s.viewports[0].outline();
        assert!(lo.y <= title.y - 4.0 && hi.y >= center.y + 25.0);
        // The crop: four thin lines around the drawing.
        let crop_lines = |s: &Sheet| {
            s.drawing
                .prims
                .iter()
                .filter(|q| matches!(q, Prim::Line { pen: Some(pen), .. } if pen.weight == Some(SHEET_CROP_PEN_MM)))
                .count()
        };
        assert_eq!(crop_lines(&s), 4);
        assert!(
            s.drawing.prims.iter().any(|q| matches!(q, Prim::Line { a, .. } if *a == center - DVec2::new(50.0, 25.0)))
        );
        // Off by default.
        set(&mut sheet, Viewport::new(plan_id, center));
        let s = compose(&p, &sheet, &env(), |_| Some(drawing.clone())).unwrap();
        assert_eq!(crop_lines(&s), 0);
        let placed = s.viewports[0].title.unwrap();
        assert_eq!(placed.line_end.x - placed.origin.x, 50.0, "half the width, at most 60 mm");
    }

    #[test]
    fn no_title_block_draws_the_blank_paper() {
        let p = Project::from_template();
        let mut sheet = p.views.values().find(|v| matches!(v.kind, ViewKind::Sheet { .. })).unwrap().clone();
        if let ViewKind::Sheet { title_block, .. } = &mut sheet.kind {
            *title_block = None;
        }
        let s = compose(&p, &sheet, &env(), |_| None).unwrap();
        assert!(s.drawing.prims.is_empty());
    }
}
