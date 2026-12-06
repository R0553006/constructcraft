//! Crop regions and callouts.
//!
//! A view of the model drawn in 2D (a floor or ceiling plan, a section or
//! an elevation) may have a `crop`: a rectangle in its own drawing
//! coordinates (meters on the view plane) outside which nothing of the
//! model is drawn. A *callout* is a mark in a parent view standing for a
//! detail view of a region of it: the detail view keeps the parent's kind
//! (so it stays live with the model) and its crop is the callout's
//! rectangle, or the callout points to a drafting view and keeps its own
//! rectangle. The callout lives on the detail view ([`crate::View::callout`]),
//! so deleting that view removes its mark, and moving the mark is editing
//! the detail view's crop.

use crate::{Project, View, ViewId, ViewKind};
use glam::DVec2;
use serde::{Deserialize, Serialize};

/// Smallest side of a crop rectangle, meters.
pub const MIN_CROP: f64 = 0.01;
/// Largest coordinate of a crop rectangle, meters from the view's origin.
pub const MAX_CROP: f64 = 100_000.0;
/// How many parent links [`Project::sync_callouts`] follows (details of details).
pub const MAX_CHAIN: usize = 16;

/// A rectangle in a view's drawing coordinates, `min` below and left of `max`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CropBox {
    pub min: DVec2,
    pub max: DVec2,
}

impl CropBox {
    /// The rectangle with corners `a` and `b` (any two opposite corners).
    pub fn new(a: DVec2, b: DVec2) -> Self {
        CropBox { min: a.min(b), max: a.max(b) }
    }

    /// Finite, ordered, at least [`MIN_CROP`] on each side and within [`MAX_CROP`].
    pub fn is_valid(&self) -> bool {
        self.min.is_finite()
            && self.max.is_finite()
            && (self.max - self.min).cmpge(DVec2::splat(MIN_CROP)).all()
            && self.min.abs().max(self.max.abs()).max_element() <= MAX_CROP
    }

    pub fn contains(&self, p: DVec2) -> bool {
        p.cmpge(self.min).all() && p.cmple(self.max).all()
    }

    pub fn size(&self) -> DVec2 {
        self.max - self.min
    }

    pub fn center(&self) -> DVec2 {
        (self.min + self.max) * 0.5
    }

    /// The corners, counter-clockwise from `min`.
    pub fn corners(&self) -> [DVec2; 4] {
        [self.min, DVec2::new(self.max.x, self.min.y), self.max, DVec2::new(self.min.x, self.max.y)]
    }

    pub fn translated(&self, d: DVec2) -> Self {
        CropBox { min: self.min + d, max: self.max + d }
    }
}

/// Largest offset of an annotation crop from the crop, paper millimeters.
pub const MAX_ANNOTATION_OFFSET: f64 = 200.0;
/// Offset of a new annotation crop from the crop on each side, paper millimeters.
pub const DEFAULT_ANNOTATION_OFFSET: f64 = 10.0;

/// How far the annotation crop lies outside the crop on each side, paper
/// millimeters (so it keeps its size on paper at any scale).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CropOffsets {
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
    pub top: f64,
}

impl Default for CropOffsets {
    fn default() -> Self {
        CropOffsets::all(DEFAULT_ANNOTATION_OFFSET)
    }
}

impl CropOffsets {
    /// The same offset on every side.
    pub fn all(v: f64) -> Self {
        CropOffsets { left: v, bottom: v, right: v, top: v }
    }

    fn sides_mut(&mut self) -> [&mut f64; 4] {
        [&mut self.left, &mut self.bottom, &mut self.right, &mut self.top]
    }

    /// Every side a number from 0 to [`MAX_ANNOTATION_OFFSET`].
    pub fn is_valid(&self) -> bool {
        [self.left, self.bottom, self.right, self.top].iter().all(|v| (0.0..=MAX_ANNOTATION_OFFSET).contains(v))
    }
}

/// How a view uses its crop ([`View::crop`]), as Revit's Crop View, Crop
/// Region Visible and Annotation Crop: whether it clips the model, whether
/// its boundary shows on screen, and whether annotations are clipped at a
/// second boundary outside it. The boundary is drawn over the view in the
/// application only, so it never reaches sheets, prints or exports unless
/// `printed` asks for it. None of it moves the view's marks in other views
/// (a section's line, an elevation's marker, a callout): those follow the
/// view's own definition, not its crop.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CropSettings {
    /// Crop View: nothing of the model is drawn outside the crop. Off, the
    /// crop is kept (and may show) but clips nothing.
    pub active: bool,
    /// Crop Region Visible: the crop's boundary is drawn in the view (with
    /// its grips when picked); it never clips by itself.
    pub visible: bool,
    /// Annotation Crop: annotations (texts, tags, dimensions, notes, marks,
    /// grid bubbles, level heads) are kept when they lie within a second
    /// boundary `offsets` outside the crop, and dropped whole otherwise,
    /// instead of being cut at the crop.
    pub annotation: bool,
    /// How far the annotation crop lies outside the crop.
    pub offsets: CropOffsets,
    /// Draw the boundary on sheets, prints and exports too (by default it is
    /// left off them, even while it shows on screen).
    pub printed: bool,
}

impl Default for CropSettings {
    fn default() -> Self {
        CropSettings {
            active: true,
            visible: false,
            annotation: false,
            offsets: CropOffsets::default(),
            printed: false,
        }
    }
}

impl CropSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid(&self) -> bool {
        self.offsets.is_valid()
    }

    /// Bring the offsets into range (the default when not a number);
    /// returns how many it fixed.
    pub fn repair(&mut self) -> usize {
        let mut n = 0;
        for v in self.offsets.sides_mut() {
            let fixed = if v.is_nan() { DEFAULT_ANNOTATION_OFFSET } else { v.clamp(0.0, MAX_ANNOTATION_OFFSET) };
            n += usize::from(std::mem::replace(v, fixed) != fixed);
        }
        n
    }

    /// The annotation crop around `crop` in a view at 1:`scale` (meters on
    /// the view), when the annotation crop is on.
    pub fn annotation_rect(&self, crop: CropBox, scale: u32) -> Option<CropBox> {
        if !self.annotation {
            return None;
        }
        let k = f64::from(scale.max(1)) / 1000.0;
        let o = self.offsets;
        let grow = |v: f64| if v.is_finite() { v.clamp(0.0, MAX_ANNOTATION_OFFSET) * k } else { 0.0 };
        Some(CropBox {
            min: crop.min - DVec2::new(grow(o.left), grow(o.bottom)),
            max: crop.max + DVec2::new(grow(o.right), grow(o.top)),
        })
    }
}

/// Which side of a crop an edge grip moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CropEdge {
    Left,
    Bottom,
    Right,
    Top,
}

impl CropEdge {
    pub const ALL: [CropEdge; 4] = [CropEdge::Left, CropEdge::Bottom, CropEdge::Right, CropEdge::Top];
}

impl CropBox {
    /// The midpoint of an edge, where its grip sits.
    pub fn edge_mid(&self, edge: CropEdge) -> DVec2 {
        let c = self.center();
        match edge {
            CropEdge::Left => DVec2::new(self.min.x, c.y),
            CropEdge::Right => DVec2::new(self.max.x, c.y),
            CropEdge::Bottom => DVec2::new(c.x, self.min.y),
            CropEdge::Top => DVec2::new(c.x, self.max.y),
        }
    }

    /// The rectangle with one edge moved square to itself to pass through
    /// `p` (the other edges stay); it stays at least [`MIN_CROP`] across,
    /// the edge stopping short of the opposite one.
    pub fn with_edge(&self, edge: CropEdge, p: DVec2) -> CropBox {
        let mut r = *self;
        match edge {
            CropEdge::Left => r.min.x = p.x.min(self.max.x - MIN_CROP),
            CropEdge::Right => r.max.x = p.x.max(self.min.x + MIN_CROP),
            CropEdge::Bottom => r.min.y = p.y.min(self.max.y - MIN_CROP),
            CropEdge::Top => r.max.y = p.y.max(self.min.y + MIN_CROP),
        }
        r
    }
}

/// A callout: the mark in `parent` standing for the view that holds it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Callout {
    /// The view the mark is drawn in.
    pub parent: ViewId,
    /// The mark's rectangle in the parent, for a callout pointing to a
    /// drafting view (which has no crop). A detail view of the model has
    /// none: its crop is the rectangle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<CropBox>,
}

impl ViewKind {
    /// Whether views of this kind can be cropped and hold callouts: floor
    /// and ceiling plans, sections and elevations.
    pub fn croppable(&self) -> bool {
        matches!(
            self,
            ViewKind::FloorPlan { .. }
                | ViewKind::CeilingPlan { .. }
                | ViewKind::Section { .. }
                | ViewKind::Elevation { .. }
                | ViewKind::InteriorElevation { .. }
        )
    }
}

impl View {
    /// The rectangle of the view's callout in its parent: the crop of a
    /// detail view, the callout's own rectangle for a drafting view.
    pub fn callout_rect(&self) -> Option<CropBox> {
        let c = self.callout?;
        if self.is_drafting() { c.rect } else { self.crop }
    }

    /// Move or resize the view's callout (the crop of a detail view);
    /// `false` when it has none.
    pub fn set_callout_rect(&mut self, rect: CropBox) -> bool {
        let drafting = self.is_drafting();
        let Some(c) = &mut self.callout else { return false };
        if drafting {
            c.rect = Some(rect);
        } else {
            self.crop = Some(rect);
        }
        true
    }

    /// A detail view of the model made from a callout (not a drafting view).
    pub fn is_detail(&self) -> bool {
        self.callout.is_some() && !self.is_drafting()
    }

    /// The view-graphics category of the mark other views draw of this one:
    /// its callout in its parent, else a section's mark or an elevation's
    /// marker in plans; `None` for views no other view marks.
    pub fn mark_category(&self) -> Option<crate::Category> {
        if self.callout.is_some() {
            return Some(crate::Category::CalloutMark);
        }
        match self.kind {
            ViewKind::Section { .. } => Some(crate::Category::SectionMark),
            ViewKind::Elevation { .. } => Some(crate::Category::ElevationMark),
            _ => None,
        }
    }
}

impl Project {
    /// The views whose callouts are drawn in `parent`, in id order.
    pub fn callouts_in(&self, parent: ViewId) -> impl Iterator<Item = &View> {
        self.views.values().filter(move |v| v.callout.is_some_and(|c| c.parent == parent) && v.id != parent)
    }

    /// The parent view of the view's callout, if it has one.
    pub fn callout_parent(&self, view: ViewId) -> Option<&View> {
        self.view(self.view(view)?.callout?.parent)
    }

    /// The kind a detail view takes from its parent: a section's or
    /// elevation's whole kind (its drawing coordinates are the parent's),
    /// a plan's level (cut height, underlay and the rest stay its own).
    /// `None` when nothing changes.
    pub fn detail_kind(&self, view: &View) -> Option<ViewKind> {
        if !view.is_detail() {
            return None;
        }
        let parent = self.view(view.callout?.parent)?;
        let mut kind = view.kind.clone();
        match (&mut kind, &parent.kind) {
            (ViewKind::Section { .. }, ViewKind::Section { .. })
            | (ViewKind::Elevation { .. }, ViewKind::Elevation { .. }) => kind = parent.kind.clone(),
            // A detail of an interior elevation keeps its own crop.
            (ViewKind::InteriorElevation { .. }, ViewKind::InteriorElevation { .. }) => {
                kind = parent.kind.clone();
                if let ViewKind::InteriorElevation { auto_extents, .. } = &mut kind {
                    *auto_extents = false;
                }
            }
            (ViewKind::FloorPlan { level, .. }, ViewKind::FloorPlan { level: l, .. })
            | (ViewKind::CeilingPlan { level, .. }, ViewKind::CeilingPlan { level: l, .. }) => *level = *l,
            _ => return None,
        }
        (kind != view.kind).then_some(kind)
    }

    /// Repair crops and callouts: drop invalid crops and crops of views
    /// that cannot have one, and callouts whose parent is missing, is the
    /// view itself or cannot hold them, of another kind than a detail view,
    /// or with no valid rectangle. Returns how many were fixed.
    pub fn repair_callouts(&mut self) -> usize {
        let kinds: std::collections::BTreeMap<ViewId, ViewKind> =
            self.views.values().map(|v| (v.id, v.kind.clone())).collect();
        let mut repairs = 0;
        for view in self.views.values_mut() {
            repairs += view.crop_settings.repair();
            if let ViewKind::Sheet { viewports, .. } = &mut view.kind {
                repairs += viewports.iter_mut().map(crate::Viewport::repair).sum::<usize>();
            }
            if view.crop.is_some_and(|c| !c.is_valid() || !view.kind.croppable()) {
                view.crop = None;
                repairs += 1;
            }
            let Some(c) = view.callout else { continue };
            let parent = kinds.get(&c.parent).filter(|k| k.croppable() && c.parent != view.id);
            let ok = match parent {
                None => false,
                Some(_) if view.is_drafting() => c.rect.is_some_and(|r| r.is_valid()),
                Some(k) => {
                    std::mem::discriminant(k) == std::mem::discriminant(&view.kind)
                        && c.rect.is_none()
                        && view.crop.is_some()
                }
            };
            if !ok {
                view.callout = None;
                repairs += 1;
            }
        }
        repairs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LevelId;

    #[test]
    fn crop_boxes_are_ordered_and_bounded() {
        let b = CropBox::new(DVec2::new(3.0, 1.0), DVec2::new(1.0, 2.0));
        assert_eq!(b.min, DVec2::new(1.0, 1.0));
        assert_eq!(b.max, DVec2::new(3.0, 2.0));
        assert!(b.is_valid());
        assert!(b.contains(DVec2::new(2.0, 1.5)));
        assert!(!b.contains(DVec2::new(0.0, 1.5)));
        assert!(!CropBox::new(DVec2::ZERO, DVec2::new(1.0, 0.0)).is_valid());
        assert!(!CropBox::new(DVec2::ZERO, DVec2::new(f64::NAN, 1.0)).is_valid());
        assert!(!CropBox::new(DVec2::ZERO, DVec2::splat(1e9)).is_valid());
    }

    #[test]
    fn crop_settings_default_to_clipping_without_a_boundary() {
        let s = CropSettings::default();
        assert!(s.active && !s.visible && !s.annotation && !s.printed);
        assert!(s.is_default() && s.is_valid());
        // A view with the default settings writes none, and an old file reads them.
        let view = View::new(ViewId(1), "P", 50, ViewKind::floor_plan(LevelId(1)));
        let text = ron::to_string(&view).unwrap();
        assert!(!text.contains("crop_settings"));
        let back: View = ron::from_str(&text).unwrap();
        assert_eq!(back.crop_settings, s);
        // Settings written with only some fields fill in the rest.
        let partial: CropSettings = ron::from_str("(visible: true)").unwrap();
        assert_eq!(partial, CropSettings { visible: true, ..s });
    }

    #[test]
    fn annotation_crop_grows_on_paper() {
        let crop = CropBox::new(DVec2::ZERO, DVec2::new(10.0, 5.0));
        let off = CropSettings::default();
        assert_eq!(off.annotation_rect(crop, 100), None);
        let on = CropSettings {
            annotation: true,
            offsets: CropOffsets { left: 10.0, bottom: 5.0, right: 0.0, top: 20.0 },
            ..off
        };
        // 10 mm on paper at 1:100 is a meter on the view.
        let r = on.annotation_rect(crop, 100).unwrap();
        assert!((r.min - DVec2::new(-1.0, -0.5)).length() < 1e-12);
        assert!((r.max - DVec2::new(10.0, 7.0)).length() < 1e-12);
        let mut bad =
            CropSettings { offsets: CropOffsets { left: f64::NAN, right: -3.0, top: 1e9, ..on.offsets }, ..on };
        assert!(!bad.is_valid());
        assert_eq!(bad.repair(), 3);
        assert_eq!(bad.offsets.left, DEFAULT_ANNOTATION_OFFSET);
        assert_eq!((bad.offsets.right, bad.offsets.top), (0.0, MAX_ANNOTATION_OFFSET));
        assert!(bad.is_valid());
    }

    #[test]
    fn edge_grips_move_one_side_only() {
        let r = CropBox::new(DVec2::ZERO, DVec2::new(4.0, 2.0));
        assert_eq!(r.edge_mid(CropEdge::Top), DVec2::new(2.0, 2.0));
        assert_eq!(r.edge_mid(CropEdge::Left), DVec2::new(0.0, 1.0));
        let wider = r.with_edge(CropEdge::Right, DVec2::new(6.0, 99.0));
        assert_eq!(wider, CropBox::new(DVec2::ZERO, DVec2::new(6.0, 2.0)));
        let lower = r.with_edge(CropEdge::Bottom, DVec2::new(-5.0, -1.0));
        assert_eq!(lower, CropBox::new(DVec2::new(0.0, -1.0), DVec2::new(4.0, 2.0)));
        // An edge dragged past the opposite one stops just short of it.
        let squashed = r.with_edge(CropEdge::Top, DVec2::new(0.0, -3.0));
        assert!(squashed.is_valid());
        assert!((squashed.size().y - MIN_CROP).abs() < 1e-12);
    }

    #[test]
    fn repair_drops_dangling_callouts() {
        let mut p = Project::empty();
        let level = LevelId(1);
        let plan = View::new(ViewId(10), "P", 50, ViewKind::floor_plan(level));
        let mut detail = View::new(ViewId(11), "D", 10, ViewKind::floor_plan(level));
        detail.crop = Some(CropBox::new(DVec2::ZERO, DVec2::ONE));
        detail.callout = Some(Callout { parent: ViewId(10), rect: None });
        let mut drafting = View::new(ViewId(12), "R", 10, ViewKind::Drafting {});
        drafting.callout = Some(Callout { parent: ViewId(99), rect: Some(CropBox::new(DVec2::ZERO, DVec2::ONE)) });
        for v in [plan, detail, drafting] {
            p.views.insert(v.id, v);
        }
        assert_eq!(p.repair_callouts(), 1, "the missing parent");
        assert!(p.views[&ViewId(11)].callout.is_some());
        assert!(p.views[&ViewId(12)].callout.is_none());
        // A detail view with no crop loses its callout too.
        if let Some(v) = p.views.get_mut(&ViewId(11)) {
            v.crop = None;
        }
        assert_eq!(p.repair_callouts(), 1);
        assert!(p.views[&ViewId(11)].callout.is_none());
    }
}
