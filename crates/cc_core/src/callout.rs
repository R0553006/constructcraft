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

    /// The offset of one side, paper millimeters.
    pub fn side_mut(&mut self, edge: CropEdge) -> &mut f64 {
        match edge {
            CropEdge::Left => &mut self.left,
            CropEdge::Bottom => &mut self.bottom,
            CropEdge::Right => &mut self.right,
            CropEdge::Top => &mut self.top,
        }
    }

    /// Every side a number from 0 to [`MAX_ANNOTATION_OFFSET`].
    pub fn is_valid(&self) -> bool {
        [self.left, self.bottom, self.right, self.top].iter().all(|v| (0.0..=MAX_ANNOTATION_OFFSET).contains(v))
    }
}

/// How a view uses its crop ([`View::crop`]) through Clip to Crop, Crop
/// Region Visible and Annotation Margin: whether it clips the model, whether
/// its boundary shows on screen, and whether annotations are clipped at a
/// second boundary outside it. The boundary is drawn over the view in the
/// application only, so it never reaches sheets, prints or exports unless
/// `printed` asks for it. None of it moves the view's marks in other views
/// (a section's line, an elevation's marker, a callout): those follow the
/// view's own definition, not its crop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CropSettings {
    /// Clip to Crop: nothing of the model is drawn outside the crop. Off, the
    /// crop is kept (and may show) but clips nothing.
    pub active: bool,
    /// Show Crop Outline: the crop's boundary is drawn in the view (with
    /// its grips when picked); it never clips by itself.
    pub visible: bool,
    /// Annotation Margin: annotations (texts, tags, dimensions, notes, marks,
    /// grid bubbles, level heads) are kept when they lie within a second
    /// boundary `offsets` outside the crop, and dropped whole otherwise,
    /// instead of being cut at the crop.
    pub annotation: bool,
    /// How far the annotation crop lies outside the crop.
    pub offsets: CropOffsets,
    /// Draw the boundary on sheets, prints and exports too (by default it is
    /// left off them, even while it shows on screen).
    pub printed: bool,
    /// Depth Limit of an elevation: nothing farther than this from its
    /// marker in plan (as the lowest floor plan that moved it shows it), meters, is drawn;
    /// `None` draws all of it. (A section's far clip is its `depth`.)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub far_clip: Option<f64>,
    /// The view turned, degrees: the crop rectangle is turned this far
    /// counter-clockwise about its center on the model, and the view is
    /// drawn turned the other way (on screen, on sheets and in exports), so
    /// the crop stays upright and the model shows turned. Breaks and the
    /// annotation crop are measured in the turned view (see [`Self::frame`]).
    #[serde(skip_serializing_if = "is_zero")]
    pub rotation: f64,
    /// Edit Crop Shape: a polygon in the view's coordinates the view is clipped to
    /// instead of the rectangle (the view's `crop` is then its bounds).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<Vec<DVec2>>,
    /// View breaks: strips of the view left out where it is placed on
    /// sheets, the parts on either side drawn closer together.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub breaks: Vec<CropBreak>,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Shortest far clip offset, meters.
pub const MIN_FAR_CLIP: f64 = 0.1;
/// Longest far clip offset, meters.
pub const MAX_FAR_CLIP: f64 = 10_000.0;
/// Most corners of an edited crop.
pub const MAX_SHAPE_POINTS: usize = 256;
/// Most breaks of a view.
pub const MAX_BREAKS: usize = 8;
/// The gap a view break leaves between the parts it joins, paper millimeters.
pub const BREAK_GAP_MM: f64 = 6.0;

/// Which way a view break's strip runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BreakAxis {
    /// A vertical strip, between two x coordinates: the parts left and right
    /// of it come together.
    #[default]
    Vertical,
    /// A horizontal strip, between two y coordinates: the parts below and
    /// above it come together.
    Horizontal,
}

/// A view break: the strip from `start` to `end` (coordinates of the turned
/// view, see [`CropSettings::frame`], across
/// `axis`) is left out on sheets and what lies beyond `end` moves back to
/// leave [`BREAK_GAP_MM`] on paper.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CropBreak {
    pub axis: BreakAxis,
    pub start: f64,
    pub end: f64,
}

impl CropBreak {
    pub fn is_valid(&self) -> bool {
        self.start.is_finite()
            && self.end.is_finite()
            && self.end - self.start >= MIN_CROP
            && self.start.abs().max(self.end.abs()) <= MAX_CROP
    }

    /// The coordinate a point is measured on across the strip.
    pub fn along(&self, p: DVec2) -> f64 {
        match self.axis {
            BreakAxis::Vertical => p.x,
            BreakAxis::Horizontal => p.y,
        }
    }

    /// The direction the far part moves back along (unit).
    pub fn dir(&self) -> DVec2 {
        match self.axis {
            BreakAxis::Vertical => DVec2::X,
            BreakAxis::Horizontal => DVec2::Y,
        }
    }
}

/// A simple polygon (no two non-adjacent sides meet), with some area.
pub fn is_simple_polygon(pts: &[DVec2]) -> bool {
    let n = pts.len();
    if n < 3 || pts.iter().any(|p| !p.is_finite()) {
        return false;
    }
    let area = (0..n).map(|i| pts[i].perp_dot(pts[(i + 1) % n])).sum::<f64>() * 0.5;
    if area.abs() < MIN_CROP * MIN_CROP {
        return false;
    }
    let cross = |a: DVec2, b: DVec2, c: DVec2, d: DVec2| {
        let (r, s) = (b - a, d - c);
        let den = r.perp_dot(s);
        if den.abs() < 1e-15 {
            return false;
        }
        let t = (c - a).perp_dot(s) / den;
        let u = (c - a).perp_dot(r) / den;
        (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)
    };
    for i in 0..n {
        for j in i + 1..n {
            // Neighbors share a corner.
            if j == i + 1 || (i == 0 && j == n - 1) {
                continue;
            }
            if cross(pts[i], pts[(i + 1) % n], pts[j], pts[(j + 1) % n]) {
                return false;
            }
        }
    }
    true
}

impl Default for CropSettings {
    fn default() -> Self {
        CropSettings {
            active: true,
            visible: false,
            annotation: false,
            offsets: CropOffsets::default(),
            printed: false,
            far_clip: None,
            rotation: 0.0,
            shape: None,
            breaks: Vec::new(),
        }
    }
}

impl CropSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid(&self) -> bool {
        self.offsets.is_valid()
            && self.far_clip.is_none_or(|f| (MIN_FAR_CLIP..=MAX_FAR_CLIP).contains(&f))
            && self.rotation.is_finite()
            && (-180.0..=180.0).contains(&self.rotation)
            && self.shape.as_ref().is_none_or(|s| s.len() <= MAX_SHAPE_POINTS && is_simple_polygon(s) && in_range(s))
            && self.breaks.len() <= MAX_BREAKS
            && self.breaks.iter().all(CropBreak::is_valid)
    }

    /// Bring the settings into range (the offsets to their default when not
    /// a number; a bad shape, far clip or break goes); returns how many it fixed.
    pub fn repair(&mut self) -> usize {
        let mut n = 0;
        for v in self.offsets.sides_mut() {
            let fixed = if v.is_nan() { DEFAULT_ANNOTATION_OFFSET } else { v.clamp(0.0, MAX_ANNOTATION_OFFSET) };
            n += usize::from(std::mem::replace(v, fixed) != fixed);
        }
        if let Some(f) = self.far_clip
            && !(MIN_FAR_CLIP..=MAX_FAR_CLIP).contains(&f)
        {
            self.far_clip = f.is_finite().then(|| f.clamp(MIN_FAR_CLIP, MAX_FAR_CLIP));
            n += 1;
        }
        if !self.rotation.is_finite() || !(-180.0..=180.0).contains(&self.rotation) {
            self.rotation = if self.rotation.is_finite() { wrap_degrees(self.rotation) } else { 0.0 };
            n += 1;
        }
        if self.shape.as_ref().is_some_and(|s| s.len() > MAX_SHAPE_POINTS || !is_simple_polygon(s) || !in_range(s)) {
            self.shape = None;
            n += 1;
        }
        let before = self.breaks.len();
        self.breaks.retain(CropBreak::is_valid);
        self.breaks.truncate(MAX_BREAKS);
        n += before - self.breaks.len();
        n
    }

    /// The region the view is clipped to, when it is not the crop rectangle
    /// itself: the edited shape, or the rectangle turned.
    pub fn region(&self, crop: CropBox) -> Option<Vec<DVec2>> {
        if let Some(s) = self.shape.as_ref().filter(|s| is_simple_polygon(s)) {
            return Some(s.clone());
        }
        (self.rotation.is_finite() && self.rotation != 0.0).then(|| {
            let (c, turn) = (crop.center(), DVec2::from_angle(self.rotation.to_radians()));
            crop.corners().map(|p| c + turn.rotate(p - c)).to_vec()
        })
    }

    /// The outline of what the view shows: the region, or the rectangle's corners.
    pub fn outline(&self, crop: CropBox) -> Vec<DVec2> {
        self.region(crop).unwrap_or_else(|| crop.corners().to_vec())
    }

    /// A model point as the turned view has it: turned by -`rotation`
    /// about the origin (the point itself when the view is not turned).
    pub fn frame(&self, p: DVec2) -> DVec2 {
        self.turn().rotate(p)
    }

    /// A point of the turned view back on the model (see [`Self::frame`]).
    pub fn unframe(&self, p: DVec2) -> DVec2 {
        let t = self.turn();
        DVec2::new(t.x, -t.y).rotate(p)
    }

    /// The turn from the model to the view, as a unit vector (cos, sin).
    pub fn turn(&self) -> DVec2 {
        if self.rotation.is_finite() && self.rotation != 0.0 {
            DVec2::from_angle(-self.rotation.to_radians())
        } else {
            DVec2::X
        }
    }

    /// Whether the view is turned.
    pub fn is_turned(&self) -> bool {
        self.turn() != DVec2::X
    }

    /// The rectangle around what the view shows, in the turned view: the
    /// crop rectangle itself, upright (the shape's bounds with Edit Crop Shape).
    pub fn frame_bounds(&self, crop: CropBox) -> CropBox {
        if let Some(s) = self.shape.as_ref().filter(|s| is_simple_polygon(s)) {
            let f: Vec<DVec2> = s.iter().map(|p| self.frame(*p)).collect();
            let (lo, hi) = f.iter().fold((f[0], f[0]), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
            return CropBox { min: lo, max: hi };
        }
        let (c, h) = (self.frame(crop.center()), crop.size() * 0.5);
        CropBox { min: c - h, max: c + h }
    }

    /// The rectangle around the outline, on the model.
    pub fn bounds(&self, crop: CropBox) -> CropBox {
        let o = self.outline(crop);
        let (lo, hi) = o.iter().fold((o[0], o[0]), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
        CropBox { min: lo, max: hi }
    }

    /// The annotation crop's offset on `edge` (paper millimeters) that puts
    /// that side through `p` (in the turned view), at 1:`scale`: how far `p`
    /// lies outside the crop's side, from 0 to [`MAX_ANNOTATION_OFFSET`].
    pub fn offset_through(&self, crop: CropBox, edge: CropEdge, p: DVec2, scale: u32) -> f64 {
        let f = self.frame_bounds(crop);
        let out = match edge {
            CropEdge::Left => f.min.x - p.x,
            CropEdge::Bottom => f.min.y - p.y,
            CropEdge::Right => p.x - f.max.x,
            CropEdge::Top => p.y - f.max.y,
        };
        let mm = out * 1000.0 / f64::from(scale.max(1));
        if mm.is_finite() { mm.clamp(0.0, MAX_ANNOTATION_OFFSET) } else { 0.0 }
    }

    /// The annotation crop on the model: [`Self::annotation_rect`]'s corners.
    pub fn annotation_region(&self, crop: CropBox, scale: u32) -> Option<Vec<DVec2>> {
        self.annotation_rect(crop, scale).map(|a| a.corners().map(|p| self.unframe(p)).to_vec())
    }

    /// The annotation crop around `crop` in a view at 1:`scale` (meters, in
    /// the turned view), when the annotation crop is on.
    pub fn annotation_rect(&self, crop: CropBox, scale: u32) -> Option<CropBox> {
        if !self.annotation {
            return None;
        }
        let crop = self.frame_bounds(crop);
        let k = f64::from(scale.max(1)) / 1000.0;
        let o = self.offsets;
        let grow = |v: f64| if v.is_finite() { v.clamp(0.0, MAX_ANNOTATION_OFFSET) * k } else { 0.0 };
        Some(CropBox {
            min: crop.min - DVec2::new(grow(o.left), grow(o.bottom)),
            max: crop.max + DVec2::new(grow(o.right), grow(o.top)),
        })
    }
}

/// All points within [`MAX_CROP`] of the origin.
fn in_range(pts: &[DVec2]) -> bool {
    pts.iter().all(|p| p.abs().max_element() <= MAX_CROP)
}

/// An angle in degrees brought into -180..=180.
pub fn wrap_degrees(a: f64) -> f64 {
    let a = a.rem_euclid(360.0);
    if a > 180.0 { a - 360.0 } else { a }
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
    /// Whether views of this kind hold callouts: floor and ceiling plans,
    /// sections and elevations.
    pub fn holds_callouts(&self) -> bool {
        matches!(
            self,
            ViewKind::FloorPlan { .. }
                | ViewKind::CeilingPlan { .. }
                | ViewKind::Section { .. }
                | ViewKind::Elevation { .. }
                | ViewKind::InteriorElevation { .. }
        )
    }

    /// Whether views of this kind can be cropped: those that hold callouts,
    /// and 3D views (whose crop goes with the camera, see [`View::drawn_crop`]).
    pub fn croppable(&self) -> bool {
        self.holds_callouts() || matches!(self, ViewKind::ThreeD { .. })
    }
}

/// A 3D view's crop turns with nothing but its camera: no rotation, edited
/// shape or breaks.
pub fn crop_settings_fit_3d(s: &CropSettings) -> bool {
    s.rotation == 0.0 && s.shape.is_none() && s.breaks.is_empty()
}

impl View {
    /// Where the view's crop lies on its drawing. A 3D view keeps its crop
    /// with its camera, about the target as the camera sees it (meters
    /// across and up the screen), so it stays where it is on screen as the
    /// camera orbits and pans; its drawing has the model projected along
    /// the camera about the origin, where the crop moves to here.
    pub fn drawn_crop(&self) -> Option<CropBox> {
        let crop = self.crop?;
        match &self.kind {
            ViewKind::ThreeD { camera, .. } => Some(crop.translated(camera_screen_origin(camera))),
            _ => Some(crop),
        }
    }
}

/// The camera's screen axes on the model, right and up (as 3D views
/// draw: see `cc_views::projected`).
pub fn camera_axes(camera: &crate::CameraState) -> (glam::DVec3, glam::DVec3) {
    let forward = camera.forward().normalize();
    let right = forward.cross(glam::DVec3::Z).try_normalize().unwrap_or(glam::DVec3::X);
    (right, right.cross(forward))
}

/// Where a 3D view's target lies on its drawing.
pub fn camera_screen_origin(camera: &crate::CameraState) -> DVec2 {
    let (right, up) = camera_axes(camera);
    DVec2::new(camera.target.dot(right), camera.target.dot(up))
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
            let parent = kinds.get(&c.parent).filter(|k| k.holds_callouts() && c.parent != view.id);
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
    fn an_annotation_side_dragged_to_a_point_sets_its_offset_on_paper() {
        let rect = CropBox::new(DVec2::ZERO, DVec2::new(4.0, 2.0));
        let s = CropSettings { annotation: true, ..Default::default() };
        // 1 m left of the crop at 1:100 is 10 mm on paper; inside it, none.
        assert!((s.offset_through(rect, CropEdge::Left, DVec2::new(-1.0, 1.0), 100) - 10.0).abs() < 1e-9);
        assert_eq!(s.offset_through(rect, CropEdge::Top, DVec2::new(2.0, 1.0), 100), 0.0);
        assert_eq!(s.offset_through(rect, CropEdge::Right, DVec2::new(1e6, 1.0), 100), MAX_ANNOTATION_OFFSET);
        let mut o = s.offsets;
        *o.side_mut(CropEdge::Bottom) = 25.0;
        assert_eq!((o.bottom, o.left), (25.0, DEFAULT_ANNOTATION_OFFSET));
    }

    #[test]
    fn crop_settings_take_a_shape_a_turn_breaks_and_a_far_clip() {
        let rect = CropBox::new(DVec2::ZERO, DVec2::new(4.0, 2.0));
        let mut s = CropSettings::default();
        assert!(s.region(rect).is_none(), "a plain rectangle clips as one");
        assert_eq!(s.bounds(rect), rect);
        s.rotation = 90.0;
        let b = s.bounds(rect);
        assert!((b.size() - DVec2::new(2.0, 4.0)).abs().max_element() < 1e-9, "{b:?}");
        // In the turned view the crop is upright again, the model turned the other way.
        let f = s.frame_bounds(rect);
        assert!((f.size() - rect.size()).abs().max_element() < 1e-9, "{f:?}");
        assert!(s.frame(DVec2::X).distance(DVec2::new(0.0, -1.0)) < 1e-12);
        assert!(s.unframe(s.frame(DVec2::new(3.0, 1.0))).distance(DVec2::new(3.0, 1.0)) < 1e-12);
        let outline: Vec<DVec2> = s.outline(rect).iter().map(|p| s.frame(*p)).collect();
        assert!(outline.iter().all(|p| (p.x - f.min.x).abs() < 1e-9 || (p.x - f.max.x).abs() < 1e-9));
        // A bow tie is no shape; a triangle is.
        s.shape = Some(vec![DVec2::ZERO, DVec2::new(1.0, 1.0), DVec2::new(1.0, 0.0), DVec2::new(0.0, 1.0)]);
        assert!(!s.is_valid());
        s.shape = Some(vec![DVec2::ZERO, DVec2::new(3.0, 0.0), DVec2::new(0.0, 3.0)]);
        assert!(s.is_valid());
        assert_eq!(s.bounds(rect), CropBox::new(DVec2::ZERO, DVec2::splat(3.0)), "the shape wins over the turn");
        s.far_clip = Some(0.0);
        s.breaks = vec![CropBreak { axis: BreakAxis::Vertical, start: 2.0, end: 1.0 }];
        s.rotation = 400.0;
        assert!(!s.is_valid());
        assert_eq!(s.repair(), 3);
        assert!(s.is_valid());
        assert_eq!(s.far_clip, Some(MIN_FAR_CLIP));
        assert!((s.rotation - 40.0).abs() < 1e-9);
        assert!(s.breaks.is_empty());
        // Defaults are not written.
        let ron = ron::to_string(&CropSettings::default()).unwrap();
        assert!(!ron.contains("rotation") && !ron.contains("breaks") && !ron.contains("shape"), "{ron}");
    }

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
