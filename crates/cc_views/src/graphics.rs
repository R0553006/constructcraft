//! View graphics applied to drawings: hidden categories, filters and
//! elements leave the drawing, as do elements the view's phase and phase
//! filter leave out, and the resolved overrides change the pens of lines and
//! the colors and patterns of fills (see [`cc_core::graphics`] and
//! [`cc_core::phase`]).

use crate::{Drawing2D, LineStyle, Pen, Prim, format};
use cc_core::{
    CategoryGraphics, Element, ElementId, FilterParam, GraphicOverride, LineGraphics, Pattern, PhaseDisplay,
    PhaseFilter, PhaseState, Project, TemporaryVisibility, View, ViewFilter, ViewGraphics,
};
use cc_geom::ModelGeometry;
use std::collections::HashMap;

/// Whether `filter` matches the element `e`.
pub fn filter_matches(project: &Project, geom: &ModelGeometry, filter: &ViewFilter, e: &Element) -> bool {
    filter.matches(e.category(), &mut |rule| {
        let actual = match rule.param {
            FilterParam::Field(field) => crate::field_value(project, geom, e, field),
            FilterParam::Elevation => {
                project.level(e.level).map(|l| (format::number(l.elevation, 3), Some(l.elevation)))
            }
        };
        rule.op.test(actual.as_ref().map(|(t, n)| (t.as_str(), *n)), &rule.value)
    })
}

/// The elements `filter` matches, in id order.
pub fn filter_elements(project: &Project, geom: &ModelGeometry, filter: &ViewFilter) -> Vec<ElementId> {
    project.elements.values().filter(|e| filter_matches(project, geom, filter, e)).map(|e| e.id).collect()
}

/// A view's phase (an index into the project's phases) and phase filter.
#[derive(Debug, Clone, Copy)]
pub struct PhaseView<'a> {
    pub index: usize,
    pub filter: Option<&'a PhaseFilter>,
}

impl<'a> PhaseView<'a> {
    /// The phase of `view`, or `None` for views without one (legends,
    /// sheets, diagrams) or projects without phases.
    pub fn of(project: &'a Project, view: &View) -> Option<Self> {
        if !view.kind.is_phased() {
            return None;
        }
        let index = project.view_phase(view).and_then(|ph| project.phase_index(ph))?;
        Some(Self { index, filter: view.phase_filter.and_then(|f| project.phase_filter(f)) })
    }

    /// The phase overrides of `e` in the view, or `None` when the view
    /// does not show it (absent from the phase, or a status the filter does
    /// not display).
    pub fn style(&self, project: &Project, e: &Element) -> Option<GraphicOverride> {
        match project.phase_state_at(e, self.index) {
            PhaseState::Unphased => Some(GraphicOverride::default()),
            PhaseState::Absent => None,
            PhaseState::Status(status) => match self.filter.map_or(PhaseDisplay::ByCategory, |f| f.display(status)) {
                PhaseDisplay::NotDisplayed => None,
                PhaseDisplay::ByCategory => Some(GraphicOverride::default()),
                PhaseDisplay::Overridden => Some(*project.phase_graphics.get(status)),
            },
        }
    }

    /// Whether the view shows `e`.
    pub fn shows(&self, project: &Project, e: &Element) -> bool {
        self.style(project, e).is_some()
    }
}

/// Resolves the graphics of elements in one view (cached per element).
pub struct Resolver<'a> {
    project: &'a Project,
    geom: &'a ModelGeometry,
    graphics: &'a ViewGraphics,
    temporary: Option<&'a TemporaryVisibility>,
    cache: HashMap<ElementId, Option<(GraphicOverride, CategoryGraphics)>>,
    phase: Option<PhaseView<'a>>,
    /// Every element of the view shows by category (or not at all) in its phase.
    phase_trivial: bool,
    /// The design options the view shows, when it leaves any element out.
    options: Option<std::collections::BTreeSet<cc_core::OptionId>>,
}

impl<'a> Resolver<'a> {
    pub fn new(
        project: &'a Project,
        geom: &'a ModelGeometry,
        view: &'a View,
        temporary: Option<&'a TemporaryVisibility>,
    ) -> Self {
        let phase = PhaseView::of(project, view);
        let phase_trivial = phase
            .is_none_or(|ph| project.elements.values().all(|e| ph.style(project, e).is_some_and(|g| g.is_empty())));
        let options = view
            .kind
            .is_phased()
            .then(|| project.shown_options(Some(view)))
            .filter(|shown| project.options_hide_any(shown));
        Self {
            project,
            geom,
            graphics: &view.graphics,
            temporary,
            cache: HashMap::new(),
            phase,
            phase_trivial,
            options,
        }
    }

    /// Whether the view draws everything as generated.
    pub fn is_trivial(&self) -> bool {
        self.graphics.is_empty()
            && self.temporary.is_none_or(|t| t.is_empty())
            && self.phase_trivial
            && self.options.is_none()
    }

    /// The overrides of an element, or `None` when it is hidden. Ids that
    /// are not elements are drawn as they are.
    pub fn style(&mut self, id: ElementId) -> Option<GraphicOverride> {
        self.style_split(id).map(|(above, cat)| above.or(&cat.overrides))
    }

    /// [`Self::style`] in two parts: the element's own override, filters
    /// and phase, and its category's graphics (with its layers' lines).
    pub fn style_split(&mut self, id: ElementId) -> Option<(GraphicOverride, CategoryGraphics)> {
        if let Some(s) = self.cache.get(&id) {
            return *s;
        }
        let s = match self.project.element(id) {
            None => Some((GraphicOverride::default(), CategoryGraphics::default())),
            Some(e) if self.temporary.is_some_and(|t| !t.shows(id, e.category())) => None,
            Some(e) if self.options.as_ref().is_some_and(|shown| !self.project.option_shows(e, shown)) => None,
            Some(e) => {
                let (project, geom) = (self.project, self.geom);
                match self.phase.map_or(Some(GraphicOverride::default()), |ph| ph.style(project, e)) {
                    None => None,
                    Some(phase) => {
                        let mut matches =
                            |f| project.filter(f).is_some_and(|filter| filter_matches(project, geom, filter, e));
                        if self.temporary.is_some_and(|t| t.reveal_hidden) {
                            // Reveal Hidden: what is hidden in the view shows in its color, the rest faint.
                            let hidden = self.graphics.hidden.contains(&id);
                            let shown = self.graphics.resolve_revealed(id, e.category(), &mut matches, &phase);
                            shown.map(|(above, cat)| match hidden {
                                true => (revealed(), cat),
                                false => (GraphicOverride { halftone: Some(true), ..above }, cat),
                            })
                        } else {
                            self.graphics.resolve_split(id, e.category(), &mut matches, &phase)
                        }
                    }
                }
            }
        };
        self.cache.insert(id, s);
        s
    }
}

/// How Reveal Hidden draws an element hidden in the view.
fn revealed() -> GraphicOverride {
    let lines = LineGraphics { color: Some(cc_core::REVEALED), ..Default::default() };
    GraphicOverride {
        projection_lines: lines,
        cut_lines: lines,
        surface_fill: cc_core::FillGraphics { color: Some(cc_core::REVEALED), pattern: None },
        cut_fill: cc_core::FillGraphics { color: Some(cc_core::REVEALED), pattern: None },
        halftone: Some(false),
        transparency: None,
    }
}

fn pen(lines: &LineGraphics, halftone: bool) -> Option<Pen> {
    (!lines.is_empty() || halftone).then_some(Pen {
        color: lines.color,
        weight: lines.weight,
        pattern: lines.pattern,
        halftone,
        layer: None,
    })
}

/// `over` on top of `own`, attribute by attribute.
fn merge(own: Option<Pen>, over: Option<Pen>) -> Option<Pen> {
    match (own, over) {
        (Some(o), Some(n)) => Some(Pen {
            color: n.color.or(o.color),
            weight: n.weight.or(o.weight),
            pattern: n.pattern.or(o.pattern),
            halftone: n.halftone || o.halftone,
            layer: n.layer.or(o.layer),
        }),
        (o, n) => n.or(o),
    }
}

fn rgb(c: [u8; 4]) -> [u8; 3] {
    [c[0], c[1], c[2]]
}

fn rgba(c: [u8; 3], a: u8) -> [u8; 4] {
    [c[0], c[1], c[2], a]
}

/// Apply the view's graphics to a generated drawing at `1:scale`.
pub fn apply(d: &mut Drawing2D, resolver: &mut Resolver, scale: u32) {
    if resolver.is_trivial() {
        return;
    }
    let spacing = crate::cut::spacing(scale);
    let prims = std::mem::take(&mut d.prims);
    let project = resolver.project;
    let patterns = &project.fill_patterns;
    for prim in prims {
        let Some(id) = prim.element() else {
            d.prims.push(prim);
            continue;
        };
        let Some((above, cat)) = resolver.style_split(id) else { continue };
        let g = above.or(&cat.overrides);
        if g.is_empty() && cat.layers.is_empty() {
            d.prims.push(prim);
            continue;
        }
        let halftone = g.halftone == Some(true);
        match prim {
            Prim::Image { origin, u, v, image, element, faded } => {
                d.prims.push(Prim::Image { origin, u, v, image, element, faded: faded || halftone });
            }
            Prim::Line { a, b, style, element, pen: own } => {
                let layer = own.and_then(|p| p.layer).map(|f| cat.layers.get(f));
                let lines = match (style, layer) {
                    (LineStyle::Hatch, _) if g.cut_fill.pattern.is_some() => continue,
                    (LineStyle::Hatch, _) => LineGraphics { color: g.cut_fill.color, ..Default::default() },
                    // A layer's line: its subcategory's lines rank between the element's and the category's.
                    (LineStyle::Cut, Some(l)) => above.cut_lines.or(&l).or(&cat.overrides.cut_lines),
                    (LineStyle::Thin, Some(l)) => above.projection_lines.or(&l).or(&cat.overrides.projection_lines),
                    (LineStyle::Cut, None) => g.cut_lines,
                    _ => g.projection_lines,
                };
                // Overrides replace what they set; a line's own pen (imported drawings) keeps the rest.
                d.prims.push(Prim::Line { a, b, style, element, pen: merge(own, pen(&lines, halftone)) });
            }
            Prim::Fill { pts, color, element, cut } => {
                // Invisible fills (pick areas, highlight-only regions) stay as they are.
                if color[3] <= 1 {
                    d.prims.push(Prim::Fill { pts, color, element, cut });
                    continue;
                }
                let fill = if cut { g.cut_fill } else { g.surface_fill };
                let mut alpha = color[3];
                if !cut && let Some(t) = g.transparency {
                    alpha = ((1.0 - t.clamp(0.0, 1.0)) * 255.0).round().clamp(1.0, 255.0) as u8;
                }
                let white = [255, 255, 255];
                let mut hatch = None;
                let mut c = match fill.pattern {
                    None => match fill.color {
                        // A white background (under pattern lines) stays white.
                        Some(over) if rgb(color) != white => over,
                        _ => rgb(color),
                    },
                    Some(Pattern::None) => white,
                    Some(Pattern::Solid) => fill.color.unwrap_or(rgb(color)),
                    Some(p) => {
                        hatch = Some(p);
                        white
                    }
                };
                if halftone {
                    c = crate::drawing::halftone(c);
                }
                let lines = hatch.map(|p| crate::hatch::hatch_in(patterns, p, &pts, spacing)).unwrap_or_default();
                d.prims.push(Prim::Fill { pts, color: rgba(c, alpha), element, cut });
                let hatch_pen = pen(&LineGraphics { color: fill.color, ..Default::default() }, halftone);
                for (a, b) in lines {
                    d.prims.push(Prim::Line { a, b, style: LineStyle::Hatch, element, pen: hatch_pen });
                }
            }
            text @ Prim::Text { .. } => d.prims.push(text),
        }
    }
}
