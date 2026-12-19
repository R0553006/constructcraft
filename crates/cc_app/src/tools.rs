//! Modeling tools: selection, walls, hosted openings, sketches, sections,
//! rooms, grids and dimensions.

use crate::paint::{HIGHLIGHT, PREVIEW, PaintOptions, PlanScreen, Xf, paint_drawing};
use crate::state::AppState;
use crate::t;
use cc_core::{
    Category, DimensionKind, ElementId, ElementKind, ElementTypeId, LevelId, Project, View, ViewId, ViewKind,
};
use cc_engine::Ref;
use cc_engine::commands::{create, modify as modify_cmd, views};
use cc_engine::default_top;
use cc_geom::{ModelGeometry, polygon};
use cc_views::{Drawing2D, format};
use egui::{Color32, Key, Painter, Pos2, Response, Stroke, Ui};
use glam::DVec2;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq)]
pub enum Tool {
    Select,
    Wall {
        type_id: ElementTypeId,
    },
    Hosted {
        category: Category,
        type_id: ElementTypeId,
    },
    Sketch {
        category: Category,
        type_id: ElementTypeId,
    },
    Section,
    /// Draw a callout's rectangle in a plan, section or elevation.
    Callout,
    /// Place an interior elevation marker in a space of a floor plan (see
    /// [`crate::interior_ui`]).
    InteriorElevation,
    /// Draw detail lines in the active 2D view (mode and style in
    /// `AppState::detail`, see [`crate::detail_ui`]).
    DetailLine,
    Room {
        type_id: ElementTypeId,
    },
    /// Room separation lines, drawn by two clicks (their type is made by the engine).
    RoomSeparator,
    Grid {
        type_id: ElementTypeId,
    },
    Dimension {
        type_id: ElementTypeId,
        mode: DimensionMode,
    },
    Column {
        type_id: ElementTypeId,
        /// Started from the Structure tab: its type list keeps to this material.
        material: Option<cc_core::StructuralMaterial>,
    },
    Beam {
        type_id: ElementTypeId,
        material: Option<cc_core::StructuralMaterial>,
    },
    /// Click to place a pad footing; Space turns it by 90°. With a strip
    /// type, draw strip footings as walls are drawn (lines or arcs).
    Footing {
        type_id: ElementTypeId,
    },
    /// Click the two ends of a truss (options in `AppState::truss`) of the Structure tab's material.
    Truss {
        material: cc_core::StructuralMaterial,
    },
    /// Click the two column axes of a braced bay (options in `AppState::bracing`).
    Bracing {
        material: cc_core::StructuralMaterial,
    },
    Stair {
        type_id: ElementTypeId,
    },
    Ramp {
        type_id: ElementTypeId,
    },
    Railing {
        type_id: ElementTypeId,
    },
    /// Click the points of a swept profile's path (options in `AppState::sweep`).
    Sweep {
        type_id: ElementTypeId,
    },
    Component {
        type_id: ElementTypeId,
    },
    /// Click the ends of pipe runs, one after the other (options in `AppState::mep`).
    Pipe {
        type_id: ElementTypeId,
    },
    /// Click the ends of conduit runs, one after the other.
    Conduit {
        type_id: ElementTypeId,
    },
    /// Click the ends of cable tray runs, one after the other.
    CableTray {
        type_id: ElementTypeId,
    },
    /// Click the ends of lightning protection conductors, one after the other.
    LightningConductor {
        type_id: ElementTypeId,
    },
    /// Click a pipe to place a valve on it.
    Valve {
        type_id: ElementTypeId,
    },
    Move,
    Copy,
    Rotate,
    /// Mirror across a picked line (`draw: false`) or a drawn axis.
    Mirror {
        draw: bool,
    },
    Array,
    TrimCorner,
    TrimExtend,
    Split,
    Offset,
    Align,
    /// Push or pull a face of a mass in a 3D view.
    PushPull,
    /// Click near a wall end to allow or disallow its join.
    ToggleJoin,
    /// Measure between two points; the result stays until the next pick.
    Measure,
    /// Pick an element, then others to join (or unjoin) their geometry with it.
    JoinGeometry {
        unjoin: bool,
    },
    /// Pick a roof (a wing or bay), then the roof it meets, to join them
    /// (the first pick is kept in `interaction.targets`).
    JoinRoof,
    /// Click the roof, ceiling or floor the selected walls' tops attach to
    /// (the walls are kept in `interaction.targets`).
    AttachTop,
    /// Place the clipboard with a click.
    Paste,
    /// Place copies of a group with clicks (see [`crate::group_ui`]).
    PlaceGroup {
        group: cc_core::GroupId,
    },
    /// Pick an element, then click others to give them its type.
    MatchType,
    /// Place text notes (options in `AppState::text_options`).
    Text {
        type_id: ElementTypeId,
    },
    /// Place level marks in plans, elevations and sections.
    LevelMark {
        type_id: ElementTypeId,
    },
    /// Place detail components in 2D views (options in `AppState::detail_component`).
    DetailComponent {
        type_id: ElementTypeId,
    },
    /// Add a leader to the text note `id`.
    AddLeader {
        id: ElementId,
    },
    /// Sketch an opening in `host`: a courtyard in a roof, or a shaft or
    /// stairwell in a floor (`floor`).
    Opening {
        host: ElementId,
        floor: bool,
    },
    /// Click elements to demolish them in the view's phase.
    Demolish,
    /// Click placed components to run their actions (see [`crate::interact`]).
    Interact,
    /// Click curtain walls to edit their grids and panels (options in `AppState::curtain`).
    CurtainGrid,
    /// Click faces in a 3D view to paint them with `AppState::paint_material`
    /// (or to take their paint off).
    Paint {
        remove: bool,
    },
    /// Pick an element (or, with `point`, a point in a plan) for a field of
    /// a plugin command's form, hidden meanwhile (see [`crate::plugin_form`]).
    Pick {
        point: bool,
    },
}

impl Tool {
    /// Translation key of the tool's name as the options bar shows it: the
    /// footing tool drawing a strip type is named for strips, the component
    /// tool for the plumbing fixtures or devices it places.
    pub fn name_key(&self, project: &Project) -> &'static str {
        match self {
            Tool::Footing { type_id } if is_strip(project, *type_id) => "tool-strip-footing",
            Tool::Component { type_id } => match component_group(project, *type_id) {
                ComponentGroup::Generic => self.key(),
                ComponentGroup::Fixture => "tool-fixture",
                ComponentGroup::Device => "tool-device",
                ComponentGroup::Own(device) => device.key(),
            },
            tool => tool.key(),
        }
    }

    /// Translation key of the tool name.
    pub fn key(&self) -> &'static str {
        match self {
            Tool::Select => "tool-select",
            Tool::Wall { .. } => "tool-wall",
            Tool::Hosted { category: Category::Door, .. } => "tool-door",
            Tool::Hosted { category: Category::Niche, .. } => "tool-niche",
            Tool::Hosted { category: Category::WallOpening, .. } => "tool-wall-opening",
            Tool::Hosted { .. } => "tool-window",
            Tool::Sketch { category: Category::Ceiling, .. } => "tool-ceiling",
            Tool::Sketch { category: Category::Roof, .. } => "tool-roof",
            Tool::Sketch { category: Category::Foundation, .. } => "tool-foundation-slab",
            Tool::Sketch { category: Category::Mass, .. } => "tool-mass",
            Tool::Sketch { category: Category::Shaft, .. } => "tool-shaft",
            Tool::Sketch { category: Category::FilledRegion, .. } => "tool-filled-region",
            Tool::Sketch { category: Category::MaskingRegion, .. } => "tool-masking-region",
            Tool::Sketch { .. } => "tool-floor",
            Tool::Section => "tool-section",
            Tool::Callout => "tool-callout",
            Tool::InteriorElevation => "tool-interior-elevation",
            Tool::Room { .. } => "tool-room",
            Tool::RoomSeparator => "tool-room-separator",
            Tool::Grid { .. } => "tool-grid",
            Tool::Dimension { mode, .. } => mode.key(),
            Tool::Column { .. } => "tool-column",
            Tool::Beam { .. } => "tool-beam",
            Tool::Footing { .. } => "tool-footing",
            Tool::Truss { .. } => "tool-truss",
            Tool::Bracing { .. } => "action-bracing",
            Tool::Stair { .. } => "tool-stair",
            Tool::Ramp { .. } => "tool-ramp",
            Tool::Railing { .. } => "tool-railing",
            Tool::Sweep { .. } => "tool-sweep",
            Tool::Component { .. } => "tool-component",
            Tool::Pipe { .. } => "tool-pipe",
            Tool::Conduit { .. } => "tool-conduit",
            Tool::CableTray { .. } => "tool-cable-tray",
            Tool::LightningConductor { .. } => "tool-lightning-conductor",
            Tool::Valve { .. } => "tool-valve",
            Tool::Move => "tool-move",
            Tool::Copy => "tool-copy",
            Tool::Rotate => "tool-rotate",
            Tool::Mirror { draw: false } => "tool-mirror-pick",
            Tool::Mirror { draw: true } => "tool-mirror-draw",
            Tool::Array => "tool-array",
            Tool::TrimCorner => "tool-trim-corner",
            Tool::TrimExtend => "tool-trim-extend",
            Tool::Split => "tool-split",
            Tool::Offset => "tool-offset",
            Tool::Align => "tool-align",
            Tool::PushPull => "tool-push-pull",
            Tool::ToggleJoin => "tool-toggle-join",
            Tool::Measure => "tool-measure",
            Tool::JoinGeometry { unjoin: false } => "tool-join-geometry",
            Tool::JoinGeometry { unjoin: true } => "tool-unjoin-geometry",
            Tool::JoinRoof => "tool-join-roof",
            Tool::AttachTop => "tool-attach-top",
            Tool::Paste => "action-paste",
            Tool::PlaceGroup { .. } => "action-place-group",
            Tool::MatchType => "tool-match-type",
            Tool::Demolish => "tool-demolish",
            Tool::Interact => "tool-interact",
            Tool::CurtainGrid => "tool-curtain-grid",
            Tool::Paint { remove: false } => "tool-paint",
            Tool::Paint { remove: true } => "tool-remove-paint",
            Tool::Pick { point: false } => "tool-pick-element",
            Tool::Pick { point: true } => "tool-pick-point",
            Tool::Text { .. } => "tool-text",
            Tool::DetailLine => "tool-detail-line",
            Tool::LevelMark { .. } => "tool-level-mark",
            Tool::DetailComponent { .. } => "tool-detail-component",
            Tool::AddLeader { .. } => "tool-add-leader",
            Tool::Opening { floor: false, .. } => "tool-roof-opening",
            Tool::Opening { floor: true, .. } => "tool-floor-opening",
        }
    }

    pub fn type_id(&self) -> Option<ElementTypeId> {
        match self {
            Tool::Wall { type_id }
            | Tool::Hosted { type_id, .. }
            | Tool::Sketch { type_id, .. }
            | Tool::Room { type_id }
            | Tool::Grid { type_id }
            | Tool::Dimension { type_id, .. }
            | Tool::Column { type_id, .. }
            | Tool::Beam { type_id, .. }
            | Tool::Footing { type_id }
            | Tool::Stair { type_id }
            | Tool::Ramp { type_id }
            | Tool::Railing { type_id }
            | Tool::Sweep { type_id }
            | Tool::Component { type_id }
            | Tool::Pipe { type_id }
            | Tool::Conduit { type_id }
            | Tool::CableTray { type_id }
            | Tool::LightningConductor { type_id }
            | Tool::Valve { type_id }
            | Tool::Text { type_id }
            | Tool::LevelMark { type_id }
            | Tool::DetailComponent { type_id } => Some(*type_id),
            _ => None,
        }
    }

    /// The structural material a column or beam tool's types keep to.
    pub fn material(&self) -> Option<cc_core::StructuralMaterial> {
        match self {
            Tool::Column { material, .. } | Tool::Beam { material, .. } => *material,
            _ => None,
        }
    }

    pub fn category(&self) -> Option<Category> {
        match self {
            Tool::Wall { .. } => Some(Category::Wall),
            Tool::Hosted { category, .. } | Tool::Sketch { category, .. } => Some(*category),
            Tool::Room { .. } => Some(Category::Room),
            Tool::RoomSeparator => Some(Category::RoomSeparator),
            Tool::Grid { .. } => Some(Category::Grid),
            Tool::Dimension { .. } => Some(Category::Dimension),
            Tool::Column { .. } => Some(Category::Column),
            Tool::Beam { .. } => Some(Category::Beam),
            Tool::Footing { .. } => Some(Category::Foundation),
            Tool::Stair { .. } => Some(Category::Stair),
            Tool::Ramp { .. } => Some(Category::Ramp),
            Tool::Railing { .. } => Some(Category::Railing),
            Tool::Sweep { .. } => Some(Category::Sweep),
            Tool::Component { .. } => Some(Category::Component),
            Tool::Pipe { .. } => Some(Category::Pipe),
            Tool::Conduit { .. } => Some(Category::Conduit),
            Tool::CableTray { .. } => Some(Category::CableTray),
            Tool::LightningConductor { .. } => Some(Category::LightningConductor),
            Tool::Valve { .. } => Some(Category::Valve),
            Tool::Text { .. } => Some(Category::Text),
            Tool::DetailLine => Some(Category::DetailLine),
            Tool::LevelMark { .. } => Some(Category::LevelMark),
            Tool::DetailComponent { .. } => Some(Category::DetailComponent),
            _ => None,
        }
    }

    pub fn with_type(&self, id: ElementTypeId) -> Tool {
        match self.clone() {
            Tool::Wall { .. } => Tool::Wall { type_id: id },
            Tool::Hosted { category, .. } => Tool::Hosted { category, type_id: id },
            Tool::Sketch { category, .. } => Tool::Sketch { category, type_id: id },
            Tool::Room { .. } => Tool::Room { type_id: id },
            Tool::Grid { .. } => Tool::Grid { type_id: id },
            Tool::Dimension { mode, .. } => Tool::Dimension { type_id: id, mode },
            Tool::Column { material, .. } => Tool::Column { type_id: id, material },
            Tool::Beam { material, .. } => Tool::Beam { type_id: id, material },
            Tool::Footing { .. } => Tool::Footing { type_id: id },
            Tool::Truss { material } => Tool::Truss { material },
            Tool::Bracing { material } => Tool::Bracing { material },
            Tool::Stair { .. } => Tool::Stair { type_id: id },
            Tool::Ramp { .. } => Tool::Ramp { type_id: id },
            Tool::Railing { .. } => Tool::Railing { type_id: id },
            Tool::Sweep { .. } => Tool::Sweep { type_id: id },
            Tool::Component { .. } => Tool::Component { type_id: id },
            Tool::Pipe { .. } => Tool::Pipe { type_id: id },
            Tool::Conduit { .. } => Tool::Conduit { type_id: id },
            Tool::CableTray { .. } => Tool::CableTray { type_id: id },
            Tool::LightningConductor { .. } => Tool::LightningConductor { type_id: id },
            Tool::Valve { .. } => Tool::Valve { type_id: id },
            Tool::Text { .. } => Tool::Text { type_id: id },
            Tool::LevelMark { .. } => Tool::LevelMark { type_id: id },
            Tool::DetailComponent { .. } => Tool::DetailComponent { type_id: id },
            t => t,
        }
    }

    /// The tool that draws another element like `e` (*Create Similar*,
    /// #405): its category's tool with its type (a foundation slab's
    /// sketch, a dimension's kind). `None` for elements that are not drawn
    /// with a tool.
    pub fn similar(project: &Project, e: &cc_core::Element) -> Option<Tool> {
        use cc_core::{DimensionKind, ElementKind, FoundationKind, TypeData};
        let category = e.category();
        let type_id = e.type_id;
        project.element_type(type_id)?;
        let tool = match (&e.kind, category) {
            (ElementKind::Foundation(_), _) => match project.element_type(type_id).map(|t| &t.data) {
                Some(TypeData::Foundation { kind: FoundationKind::Slab, .. }) => {
                    Tool::Sketch { category: Category::Foundation, type_id }
                }
                Some(TypeData::Foundation { .. }) => Tool::Footing { type_id },
                _ => return None,
            },
            (ElementKind::Dimension(d), _) => {
                let mode = match d.kind {
                    DimensionKind::Aligned => DimensionMode::Aligned,
                    DimensionKind::Linear { .. } => DimensionMode::Linear,
                    DimensionKind::Ordinate { .. } => DimensionMode::Ordinate,
                    DimensionKind::Angular { .. } => DimensionMode::Angular,
                    DimensionKind::Radial => DimensionMode::Radial,
                    DimensionKind::Diameter => DimensionMode::Diameter,
                };
                Tool::Dimension { type_id, mode }
            }
            _ => Tool::for_category(project, category)?.with_type(type_id),
        };
        // A tool of another category is no match.
        tool.category().is_none_or(|c| c == category).then_some(tool)
    }

    /// Tool for creating elements of `category` with its default type
    /// (foundations: a pad footing with the first pad type).
    pub fn for_category(project: &Project, category: Category) -> Option<Tool> {
        if category == Category::Foundation {
            return foundation_type(project, cc_core::FoundationKind::Pad).map(|type_id| Tool::Footing { type_id });
        }
        if category == Category::Rebar {
            // Bars are added to beams and columns, not drawn.
            return None;
        }
        if category == Category::RoomSeparator {
            // The engine makes the type with the first line.
            return Some(Tool::RoomSeparator);
        }
        let type_id = project.default_type(category)?;
        Some(match category {
            Category::Wall => Tool::Wall { type_id },
            Category::Door | Category::Window | Category::Niche | Category::WallOpening => {
                Tool::Hosted { category, type_id }
            }
            Category::Floor
            | Category::Ceiling
            | Category::Roof
            | Category::Mass
            | Category::Shaft
            | Category::Topography
            | Category::Pad
            | Category::PropertyLine
            | Category::FilledRegion
            | Category::MaskingRegion => Tool::Sketch { category, type_id },
            Category::Room => Tool::Room { type_id },
            Category::RoomSeparator => Tool::RoomSeparator,
            Category::Grid => Tool::Grid { type_id },
            Category::Dimension => Tool::Dimension { type_id, mode: DimensionMode::Aligned },
            Category::Column => Tool::Column { type_id, material: None },
            Category::Beam => Tool::Beam { type_id, material: None },
            Category::Foundation | Category::Rebar => Tool::Footing { type_id },
            Category::Stair => Tool::Stair { type_id },
            Category::Ramp => Tool::Ramp { type_id },
            Category::Railing => Tool::Railing { type_id },
            Category::Sweep => Tool::Sweep { type_id },
            Category::Component => Tool::Component { type_id },
            Category::Pipe => Tool::Pipe { type_id },
            Category::Conduit => Tool::Conduit { type_id },
            Category::CableTray => Tool::CableTray { type_id },
            Category::LightningConductor => Tool::LightningConductor { type_id },
            Category::Valve => Tool::Valve { type_id },
            Category::Text => Tool::Text { type_id },
            Category::DetailLine => Tool::DetailLine,
            Category::LevelMark => Tool::LevelMark { type_id },
            Category::DetailComponent => Tool::DetailComponent { type_id },
            // Imported, not drawn; bar tags are placed by their command;
            // levels are made in the levels dialog.
            Category::BarTag
            | Category::Level
            | Category::Tag
            | Category::ViewMark
            | Category::SectionMark
            | Category::ElevationMark
            | Category::CalloutMark
            | Category::CadImport
            | Category::TitleBlock
            | Category::SteelBuilding
            | Category::Truss
            | Category::Bracing
            | Category::Connection
            | Category::InteriorMarker
            | Category::WallFraming => return None,
            // Made with their caps or by commands.
            Category::Pile => return None,
        })
    }
}

/// What the dimension tool places.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DimensionMode {
    #[default]
    Aligned,
    /// Horizontal or vertical, chosen by where the line is placed.
    Linear,
    /// Running dimensions from an origin, horizontal or vertical.
    Ordinate,
    Angular,
    Radial,
    Diameter,
}

impl DimensionMode {
    pub const ALL: [DimensionMode; 6] = [
        DimensionMode::Aligned,
        DimensionMode::Linear,
        DimensionMode::Ordinate,
        DimensionMode::Angular,
        DimensionMode::Radial,
        DimensionMode::Diameter,
    ];

    pub fn key(self) -> &'static str {
        match self {
            DimensionMode::Aligned => "tool-dimension",
            DimensionMode::Linear => "tool-dim-linear",
            DimensionMode::Ordinate => "tool-dim-ordinate",
            DimensionMode::Angular => "tool-dim-angular",
            DimensionMode::Radial => "tool-dim-radial",
            DimensionMode::Diameter => "tool-dim-diameter",
        }
    }

    pub fn hint_key(self) -> &'static str {
        match self {
            DimensionMode::Aligned => "hint-dimension",
            DimensionMode::Linear => "hint-dim-linear",
            DimensionMode::Ordinate => "hint-dim-ordinate",
            DimensionMode::Angular => "hint-dim-angular",
            DimensionMode::Radial | DimensionMode::Diameter => "hint-dim-radial",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Drag {
    Box {
        start: Pos2,
    },
    /// An end handle of a wall, beam or grid; `fixed` is the other end.
    Grip {
        id: ElementId,
        at_start: bool,
        fixed: DVec2,
    },
    /// A grip of a selected detail line (see [`crate::sketch_mode::moved`] for `which`).
    DetailGrip {
        id: ElementId,
        which: u8,
    },
    /// A part of a text note, grabbed at `start` (see [`crate::leader_ui`]).
    Note {
        id: ElementId,
        part: crate::leader_ui::Part,
        start: DVec2,
    },
    /// A point a spline wall passes through (its `knot`-th, between its
    /// ends): it moves with its handles.
    Knot {
        id: ElementId,
        knot: usize,
    },
    /// The curvature handle of an arc wall from `a` to `b`: the arc passes through the cursor.
    Bend {
        id: ElementId,
        a: DVec2,
        b: DVec2,
    },
    Move {
        start: DVec2,
        ids: Vec<ElementId>,
        copy: bool,
    },
    /// The tag of an element, as drawn when the drag started.
    Tag {
        tag: cc_views::TagHandle,
        start: DVec2,
    },
    /// The grip that turns the tag of a selected element.
    TagRotate {
        tag: cc_views::TagHandle,
    },
    /// The label of a fitting in a services plan, as drawn when the drag started.
    FittingTag {
        tag: cc_views::FittingTagHandle,
        start: DVec2,
    },
    /// A grid's bubble, as drawn when the drag started.
    Bubble {
        bubble: cc_views::BubbleHandle,
        start: DVec2,
    },
    /// A head of a level in an elevation or a section, as drawn when the
    /// drag started (see [`crate::level_head_ui`]).
    LevelHead {
        level: LevelId,
        head: cc_views::LevelHeadHandle,
        /// On its elbow's kink, which slides along the line.
        kink: bool,
        start: DVec2,
    },
    /// The grip of an end of a level's line that carries no head, as drawn
    /// when the drag started (see [`crate::level_head_ui`]).
    LevelEnd {
        grip: crate::level_head_ui::EndGrip,
        start: DVec2,
    },
    /// An elevation's marker in a floor plan, as drawn when the drag started.
    Mark {
        mark: cc_views::MarkHandle,
        start: DVec2,
    },
    /// A section's mark in a plan: the whole mark, an end or a piece of
    /// its split line, grabbed at `start`.
    Section {
        view: ViewId,
        part: crate::section_mark::Part,
        start: DVec2,
    },
    /// A callout's mark: the whole mark or a corner, grabbed at `start`.
    Callout {
        view: ViewId,
        part: crate::callout_ui::Part,
        start: DVec2,
    },
    /// A side of an interior elevation's crop region (as
    /// [`crate::interior_ui::crop_handles`] counts them), dragged from `rect`.
    InteriorCrop {
        view: ViewId,
        side: usize,
        rect: cc_core::CropBox,
    },
    /// A handle of the wall opening selected alone (see [`crate::opening_handles`]).
    Opening(crate::opening_handles::Held),
    /// An edge grip of a view's crop region (see [`crate::crop_ui`]).
    CropEdge {
        view: ViewId,
        edge: cc_core::CropEdge,
    },
    /// A corner of a view's edited crop shape (see [`crate::crop_ui`]).
    CropVertex {
        view: ViewId,
        index: usize,
    },
    /// A side of a view break's strip: its start, or its end with `end`.
    CropBreak {
        view: ViewId,
        index: usize,
        end: bool,
    },
    /// A side grip of a view's annotation crop: sets that side's offset.
    CropAnnotation {
        view: ViewId,
        edge: cc_core::CropEdge,
    },
    /// A hotspot of a scripted component, at elevation `z` (absolute).
    Hotspot {
        id: ElementId,
        name: String,
        z: f64,
        shape: cc_core::HotspotShape,
        color: Color32,
    },
}

/// The hotspots of the selected components: element, name, plan point,
/// absolute elevation, marker shape and color.
fn selected_hotspots(state: &AppState) -> Vec<(ElementId, String, DVec2, f64, cc_core::HotspotShape, Color32)> {
    let p = state.project();
    state
        .selection
        .iter()
        .take(50)
        .filter(|id| !p.is_pinned(**id))
        .filter_map(|id| {
            let e = p.element(*id)?;
            let ElementKind::Component(c) = &e.kind else { return None };
            let cc_core::TypeData::Component { def, .. } = &p.element_type(e.type_id)?.data else { return None };
            let rot = DVec2::from_angle(c.rotation_deg.to_radians());
            let base = p.level_elevation(e.level) + c.base_offset;
            let positions = def.hotspot_positions(&c.hotspots);
            Some(
                def.hotspots
                    .iter()
                    .filter_map(|h| {
                        let at = positions.get(&h.name)?;
                        let [r, g, b, a] = h.color;
                        let color = Color32::from_rgba_unmultiplied(r, g, b, a);
                        Some((*id, h.name.clone(), c.position + rot.rotate(at.truncate()), base + at.z, h.shape, color))
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .flatten()
        .collect()
}

/// Draw a hotspot marker of `shape` centered at `c`.
fn hotspot_marker(painter: &egui::Painter, c: Pos2, shape: cc_core::HotspotShape, color: Color32) {
    use cc_core::HotspotShape as S;
    let r = 5.5;
    let stroke = Stroke::new(1.5, Color32::from_gray(40));
    let poly = |pts: Vec<Pos2>| painter.add(egui::Shape::convex_polygon(pts, color, stroke));
    match shape {
        S::Circle => {
            painter.circle(c, r, color, stroke);
        }
        S::Square => {
            painter.rect(
                egui::Rect::from_center_size(c, egui::vec2(2.0 * r, 2.0 * r)),
                0.0,
                color,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        S::Diamond => {
            poly(vec![
                c + egui::vec2(0.0, -r),
                c + egui::vec2(r, 0.0),
                c + egui::vec2(0.0, r),
                c + egui::vec2(-r, 0.0),
            ]);
        }
        S::Triangle => {
            poly(vec![c + egui::vec2(0.0, -r), c + egui::vec2(r, r * 0.8), c + egui::vec2(-r, r * 0.8)]);
        }
        S::TriangleDown => {
            poly(vec![c + egui::vec2(-r, -r * 0.8), c + egui::vec2(r, -r * 0.8), c + egui::vec2(0.0, r)]);
        }
    }
}

/// Transient state of the active tool.
#[derive(Debug, Clone, Default)]
pub struct Interaction {
    /// Lines under the measuring tool's first pick.
    pub targets_lines: Vec<(glam::DVec2, glam::DVec2)>,
    /// Wall chain anchor or section start.
    pub anchor: Option<DVec2>,
    /// Sketch points.
    pub points: Vec<DVec2>,
    pub flip_hand: bool,
    /// The wall tool draws walls with their sides swapped: the exterior on
    /// the right of the line drawn (Space while drawing).
    pub wall_flip: bool,
    pub drag: Option<Drag>,
    /// Elements a transform tool acts on (the selection when it started).
    pub targets: Vec<ElementId>,
    /// Rotation center.
    pub center: Option<DVec2>,
    /// The next click sets the rotation center.
    pub placing_center: bool,
    /// Points acquired for alignment guides (see `snap`).
    pub tracked: Vec<DVec2>,
    /// Direction back along the previous segment of a chain (angle reference).
    pub prev_dir: Option<DVec2>,
    /// Rotation of the next component, degrees.
    pub rotation: f64,
    /// Height of the working plane of a tool in the 3D view (the first point picked).
    pub plane_z: Option<f64>,
    /// The dimension chain being continued (continuous dimensioning).
    pub dim_chain: Option<DimChain>,
    /// Push/pull: the mass face picked (the mass, the face, a point on it and its outward normal).
    pub push: Option<(ElementId, cc_core::mass::MassFace, glam::DVec3, glam::DVec3)>,
    /// The segments a chain tool placed, latest last (see [`chain_back`]).
    pub chain: Vec<ChainStep>,
    /// Segments taken back, latest last, for redo.
    pub chain_redo: Vec<ChainStep>,
    /// The tag (or grid bubbles) a context menu was opened on: the view and the element.
    pub tag_menu: Option<(ViewId, ElementId)>,
    /// The text note and its leader (by index) the open right-click menu
    /// offers to remove.
    pub leader_menu: Option<(ElementId, usize)>,
    /// The fitting label a context menu was opened on: the view and the fitting's key.
    pub fitting_menu: Option<(ViewId, String)>,
    /// The level a context menu was opened on in an elevation or a section: the view and the level.
    pub level_menu: Option<(ViewId, LevelId)>,
    /// The section heads the view of the last right click hides.
    pub hidden_section_heads: Option<(ViewId, Vec<crate::section_mark::HiddenHead>)>,
    /// The section whose mark a context menu was opened on: the view, the
    /// section, and the head under the pointer (whether the start's), if any.
    pub section_menu: Option<(ViewId, ViewId, Option<bool>)>,
    /// Where the last right click in a 2D view was, in its drawing.
    pub menu_at: Option<DVec2>,
    /// The view whose right-click menu of the selection (or of the view) is open (see [`crate::context_menu`]).
    pub element_menu: Option<ViewId>,
    /// The view whose right-click menu of the active tool is open (see [`crate::context_menu::tool`]).
    pub tool_menu: Option<ViewId>,
    /// Tab cycling the Select tool's pre-selection (issue #406).
    pub tab: crate::preselect::TabCycle,
}

/// Where a chain stands: its anchor, the direction angles are measured
/// from, and the elevation a pipe or conduit run goes on at.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ChainAt {
    anchor: Option<DVec2>,
    prev_dir: Option<DVec2>,
    mep: Option<f64>,
}

/// A segment a chain tool placed: the chain before and after it, its undo
/// steps (a pipe's rise and run are two), and the document revision it left
/// (or, taken back, the revision the undo left), so a step is only taken
/// back or redone when nothing else changed the model meanwhile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChainStep {
    before: ChainAt,
    after: ChainAt,
    steps: usize,
    revision: u64,
}

/// Most segments of a chain remembered.
const MAX_CHAIN: usize = 500;

fn chain_at(state: &AppState) -> ChainAt {
    ChainAt { anchor: state.interaction.anchor, prev_dir: state.interaction.prev_dir, mep: state.mep.chain }
}

fn set_chain_at(state: &mut AppState, at: ChainAt) {
    state.interaction.anchor = at.anchor;
    state.interaction.prev_dir = at.prev_dir;
    state.mep.chain = at.mep;
    state.mep.rise = None;
    state.typed.clear();
}

/// Remember the segment a chain tool just placed, from where the chain
/// stood (`before`) and the undo depth then.
fn chain_placed(state: &mut AppState, before: ChainAt, depth: usize) {
    let steps = state.session.doc.undo_depth().saturating_sub(depth);
    if steps == 0 {
        return;
    }
    let step = ChainStep { before, after: chain_at(state), steps, revision: state.session.doc.revision() };
    let chain = &mut state.interaction.chain;
    chain.push(step);
    if chain.len() > MAX_CHAIN {
        chain.remove(0);
    }
    state.interaction.chain_redo.clear();
}

/// The tools that place chains of segments.
fn chains(tool: &Tool) -> bool {
    matches!(
        tool,
        Tool::Wall { .. }
            | Tool::Beam { .. }
            | Tool::Footing { .. }
            | Tool::Pipe { .. }
            | Tool::Conduit { .. }
            | Tool::CableTray { .. }
            | Tool::LightningConductor { .. }
            | Tool::Railing { .. }
            | Tool::Sweep { .. }
    )
}

/// Backspace or Ctrl+Z while a chain tool is drawing: take back the last
/// segment (undoing it) and go on from where it started, without leaving
/// the tool; with no segment left, drop the start point. A railing's last
/// point and an arc wall's picked end go first. Returns whether it did
/// anything.
pub fn chain_back(state: &mut AppState) -> bool {
    if !chains(&state.tool) {
        return false;
    }
    // Points not placed yet: a railing's path, an arc wall's end.
    if state.interaction.points.pop().is_some() {
        return true;
    }
    if let Some(step) = state.interaction.chain.last().copied() {
        if state.session.doc.revision() == step.revision {
            for _ in 0..step.steps {
                crate::actions::run_command(state, cc_engine::commands::project::Undo {});
            }
            state.interaction.chain.pop();
            state.interaction.chain_redo.push(step);
            chain_synced(state);
            set_chain_at(state, step.before);
            state.selection.clear();
            return true;
        }
        // The model changed some other way: the chain's history no longer applies.
        state.interaction.chain.clear();
        state.interaction.chain_redo.clear();
    }
    if state.interaction.anchor.is_some() {
        set_chain_at(state, ChainAt::default());
        return true;
    }
    false
}

/// After stepping a chain back or forth (which changes the revision), the
/// next step either way is taken from the model as it now is.
fn chain_synced(state: &mut AppState) {
    let revision = state.session.doc.revision();
    let i = &mut state.interaction;
    for step in [i.chain.last_mut(), i.chain_redo.last_mut()].into_iter().flatten() {
        step.revision = revision;
    }
}

/// Ctrl+Y after [`chain_back`]: place the segment again and go on from its end.
pub fn chain_forward(state: &mut AppState) -> bool {
    if !chains(&state.tool) {
        return false;
    }
    let Some(step) = state.interaction.chain_redo.last().copied() else { return false };
    if state.session.doc.revision() != step.revision {
        state.interaction.chain_redo.clear();
        return false;
    }
    for _ in 0..step.steps {
        crate::actions::run_command(state, cc_engine::commands::project::Redo {});
    }
    state.interaction.chain_redo.pop();
    state.interaction.chain.push(step);
    chain_synced(state);
    set_chain_at(state, step.after);
    true
}

impl Interaction {
    pub fn is_idle(&self) -> bool {
        self.anchor.is_none() && self.points.is_empty() && self.drag.is_none() && self.dim_chain.is_none()
    }
}

/// A chain of dimensions being placed: the next one measures from `last`
/// (the origin of ordinate dimensions, which stays) along `dir` and sits on
/// the line through `line`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DimChain {
    pub view: ViewId,
    pub last: DVec2,
    pub dir: DVec2,
    pub line: DVec2,
    /// Linear (horizontal or vertical) rather than aligned dimensions.
    pub linear: bool,
    /// Running dimensions from the origin `last`.
    pub ordinate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SnapKind {
    Endpoint,
    Midpoint,
    /// The center of an arc or circle (imported drawings), a column, a pile or a pad footing.
    Center,
    Nearest,
    /// On a guide from an acquired point.
    Alignment,
    /// Where two guides cross, or two lines or arcs.
    Intersection,
    /// The foot of the perpendicular from the point a segment is drawn from.
    Perpendicular,
    /// Where a line from the point a segment is drawn from touches an arc or circle.
    Tangent,
    Free,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Snap {
    pub(crate) point: DVec2,
    kind: SnapKind,
    /// Dashed guides to draw: from the point that casts them to `point`.
    guides: [Option<(DVec2, DVec2)>; 2],
}

impl Snap {
    fn at(point: DVec2, kind: SnapKind) -> Self {
        Self { point, kind, guides: [None, None] }
    }

    /// A snap to `point`, shown as an end point when `on_point`, else free.
    pub(crate) fn plain(point: DVec2, on_point: bool) -> Self {
        Self::at(point, if on_point { SnapKind::Endpoint } else { SnapKind::Free })
    }

    /// A snap to the nearest point of a line.
    pub(crate) fn nearest(point: DVec2) -> Self {
        Self::at(point, SnapKind::Nearest)
    }

    /// Whether nothing was snapped to.
    pub(crate) fn is_free(&self) -> bool {
        self.kind == SnapKind::Free
    }
}

/// Points acquired for alignment, most recent first.
const MAX_TRACKED: usize = 6;
/// A footing outline with more sides than this is a curve in chords: its
/// corners and sides are not snap points.
const MAX_OUTLINE_SIDES: usize = 64;

/// Snap through [`snap`] with the interaction's acquired points, and
/// acquire the point when it is a model point.
#[allow(clippy::too_many_arguments)]
pub(crate) fn snap_at(
    state: &mut AppState,
    level: Option<LevelId>,
    raw: DVec2,
    anchor: Option<DVec2>,
    extra: &[DVec2],
    scale: f64,
    ortho: bool,
) -> Snap {
    let on = state.prefs.snaps.effective();
    let mut cad = cad_snap(state, raw, SNAP_PX / scale * 1.5);
    // Every element the view draws, by its lines (issue #317).
    if on.elements
        && let Some(drawing) = state.active_view.and_then(|v| state.drawing(v))
    {
        crate::snaps::drawing_snap(&drawing, raw, SNAP_PX / scale * 1.5, &mut cad);
    }
    snap_on_level(state, level, raw, anchor, extra, scale, ortho, &cad)
}

/// [`snap_at`] with the snap features `cad` in place of those of the active
/// view's drawing: what a tool drawing on a level's plane in a 3D view
/// snaps to (the level's model points, the acquired ones, angles and
/// rounded lengths), where the view draws no plan.
#[allow(clippy::too_many_arguments)]
pub(crate) fn snap_on_level(
    state: &mut AppState,
    level: Option<LevelId>,
    raw: DVec2,
    anchor: Option<DVec2>,
    extra: &[DVec2],
    scale: f64,
    ortho: bool,
    cad: &cc_core::cad::CadSnap,
) -> Snap {
    let on = state.prefs.snaps.effective();
    let model = model_snaps_cached(state, level);
    // A turned view guides along the screen (see `cc_views::view_turn`).
    let turn = state.active_view.and_then(|v| state.project().view(v)).map_or(DVec2::X, cc_views::view_turn);
    let s = snap_with(&model, raw, anchor, extra, &state.interaction.tracked, scale, ortho, turn, cad, &on);
    if matches!(s.kind, SnapKind::Endpoint | SnapKind::Midpoint | SnapKind::Center) {
        let tracked = &mut state.interaction.tracked;
        tracked.retain(|p| p.distance(s.point) > 1e-9);
        tracked.insert(0, s.point);
        tracked.truncate(MAX_TRACKED);
    }
    s
}

/// `s` held on the line from `fixed` along the unit `dir`: the foot of the
/// snapped point on it, at a length rounded to `step` unless the snapped
/// point lies on the line already. A guide runs along the line.
pub(crate) fn along_line(s: Snap, fixed: DVec2, dir: DVec2, step: f64) -> Snap {
    let t = (s.point - fixed).dot(dir);
    let foot = fixed + dir * t;
    if foot.distance(s.point) <= 1e-9 && !s.is_free() {
        return s;
    }
    // A snapped point off the line gives its foot; a free one a round length.
    let t = if s.is_free() && step > 0.0 { (t / step).round() * step } else { t };
    let point = fixed + dir * t;
    let kind = if s.is_free() { SnapKind::Free } else { SnapKind::Alignment };
    Snap { point, kind, guides: [Some((fixed, point)), (!s.is_free()).then_some((s.point, point))] }
}

/// `s`, snapped from `raw`, held straight (along one of `axes`, unit vectors)
/// with one of the points `from`: where it is near such a line or, with
/// `hold`, always. What it was snapped to on one of `lines` gives the point
/// where the two cross; a corner or a center it found is kept, unless held.
pub(crate) fn straight_with(
    s: Snap,
    raw: DVec2,
    from: &[DVec2],
    axes: [DVec2; 2],
    (r, step): (f64, f64),
    lines: &[(DVec2, DVec2)],
    hold: bool,
) -> Snap {
    let point = matches!(s.kind, SnapKind::Endpoint | SnapKind::Midpoint | SnapKind::Center | SnapKind::Intersection);
    if point && s.guides[0].is_none() && !hold {
        return s;
    }
    let off = |(o, dir): (DVec2, DVec2)| (raw - o).perp_dot(dir).abs();
    let mut near: Vec<(DVec2, DVec2)> = Vec::new();
    for o in from.iter().filter(|o| hold || o.distance(raw) > r) {
        near.extend(axes.map(|d| (*o, d)).into_iter().filter(|g| off(*g) <= r));
    }
    near.sort_by(|a, b| off(*a).total_cmp(&off(*b)));
    let all = from.iter().flat_map(|o| axes.map(|d| (*o, d)));
    let nearest = || all.clone().min_by(|a, b| off(*a).total_cmp(&off(*b)));
    let Some(g) = near.first().copied().or_else(|| hold.then(nearest).flatten()) else { return s };
    // Straight with two of the points: the corner between them.
    let corner = near.iter().find(|h| h.0.distance(g.0) > 1e-9 && h.1.perp_dot(g.1).abs() > 1e-6);
    if let Some(h) = corner
        && let Some(t) = polygon::line_intersect(g.0, g.1, h.0, h.1)
    {
        let point = g.0 + g.1 * t;
        return Snap { point, kind: SnapKind::Intersection, guides: [Some((g.0, point)), Some((h.0, point))] };
    }
    if s.kind == SnapKind::Nearest {
        let cross = |(a, b): &(DVec2, DVec2)| {
            let q = g.0 + g.1 * polygon::line_intersect(g.0, g.1, *a, *b - *a)?;
            let on = polygon::closest_on_segment(*a, *b, q).0.distance(q) <= 1e-6;
            (on && q.distance(raw) <= r * 1.5).then_some(q)
        };
        let nearer = |a: &DVec2, b: &DVec2| a.distance(raw).total_cmp(&b.distance(raw));
        if let Some(point) = lines.iter().filter_map(cross).min_by(nearer) {
            return Snap { point, kind: SnapKind::Nearest, guides: [Some((g.0, point)), None] };
        }
    }
    let held = along_line(s, g.0, g.1, step);
    let kind = if held.is_free() { SnapKind::Alignment } else { held.kind };
    Snap { kind, ..held }
}

/// `to`, shown as aligned with `from`.
pub(crate) fn aligned(from: DVec2, to: DVec2) -> Snap {
    Snap { point: to, kind: SnapKind::Alignment, guides: [Some((from, to)), None] }
}

/// Snap distance on screen, points.
pub(crate) const SNAP_PX: f64 = 10.0;

/// Snap features of the imported drawings and detail lines shown in the
/// active view near `raw`, and of the lines of its underlay (the other
/// levels' plans drawn under it).
pub(crate) fn cad_snap(state: &mut AppState, raw: DVec2, r: f64) -> cc_core::cad::CadSnap {
    let mut out = cc_core::cad::CadSnap::default();
    let Some(view) = state.active_view else { return out };
    if let Some(drawing) = state.drawing(view) {
        underlay_snap(&drawing, raw, r, &mut out);
    }
    let ids: Vec<ElementId> = state
        .project()
        .elements
        .values()
        .filter(|e| match &e.kind {
            ElementKind::CadImport(c) => c.view == view,
            ElementKind::DetailLine(l) => l.view == view && crate::detail_ui::near(l, raw, r),
            _ => false,
        })
        .map(|e| e.id)
        .collect();
    if ids.is_empty() {
        return out;
    }
    // Only drawings the view shows (not hidden by its graphics or temporarily).
    let Some(drawing) = state.drawing(view) else { return out };
    for id in ids {
        if !drawing.prims.iter().any(|p| p.element() == Some(id)) {
            continue;
        }
        if let Some(ElementKind::DetailLine(l)) = state.project().element(id).map(|e| &e.kind) {
            l.snap_features(&mut out);
        }
        // A copy (its drawing is shared), so that the index cache can change.
        if let Some(ElementKind::CadImport(c)) = state.project().element(id).map(|e| e.kind.clone()) {
            let index = cad_index(&mut state.cad_snap_index, id, &c.drawing);
            let f = c.snap_features_in(&index, raw, r);
            out.ends.extend(f.ends);
            out.mids.extend(f.mids);
            out.centers.extend(f.centers);
            out.lines.extend(f.lines);
            out.arcs.extend(f.arcs);
        }
    }
    out
}

/// An imported drawing and the snap index built from it.
pub type CadIndexEntry = (std::sync::Arc<cc_core::CadDrawing>, std::sync::Arc<cc_core::cad::CadSnapIndex>);

/// The snap index of element `id`'s `drawing`: the one in `cache` while the
/// drawing is the same (an edit that changes it gives a new `Arc`), else a new one.
fn cad_index(
    cache: &mut std::collections::HashMap<ElementId, CadIndexEntry>,
    id: ElementId,
    drawing: &std::sync::Arc<cc_core::CadDrawing>,
) -> std::sync::Arc<cc_core::cad::CadSnapIndex> {
    if let Some((d, index)) = cache.get(&id)
        && std::sync::Arc::ptr_eq(d, drawing)
    {
        return index.clone();
    }
    let index = std::sync::Arc::new(cc_core::cad::CadSnapIndex::new(drawing));
    cache.insert(id, (drawing.clone(), index.clone()));
    index
}

/// Lines of `drawing`'s underlay passing within `r` of `raw`, with their
/// ends and midpoints (the underlay has no arcs: plans draw them as chords).
pub(crate) fn underlay_snap(drawing: &Drawing2D, raw: DVec2, r: f64, out: &mut cc_core::cad::CadSnap) {
    let Some(under) = drawing.prims.get(..drawing.underlay) else { return };
    for prim in under {
        let cc_views::Prim::Line { a, b, .. } = prim else { continue };
        if a.distance(*b) < 1e-9 || polygon::closest_on_segment(*a, *b, raw).0.distance(raw) > r {
            continue;
        }
        out.ends.extend([*a, *b]);
        out.mids.push((*a + *b) * 0.5);
        out.lines.push((*a, *b));
    }
}

/// Increment for rounding free coordinates at the current zoom: 1 cm to
/// 10 m in metric projects, 1/2" to 20'-0" in imperial ones, so drawn
/// lengths land on round values of the project's system.
pub(crate) fn round_step(scale: f64) -> f64 {
    use cc_core::units::{FOOT, INCH};
    let (steps, last): (&[f64], f64) = if format::imperial() {
        (&[INCH / 2.0, INCH, 3.0 * INCH, 6.0 * INCH, FOOT, 2.0 * FOOT, 5.0 * FOOT, 10.0 * FOOT], 20.0 * FOOT)
    } else {
        (&[0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 5.0], 10.0)
    };
    steps.iter().copied().find(|s| s * scale >= 6.0).unwrap_or(last)
}

/// `meters` rounded to a millimeter, or to 1/16" in imperial projects
/// (component reference planes and sketches), to 1e-7 m so it writes short.
pub(crate) fn round_fine(meters: f64) -> f64 {
    let step = if format::imperial() { cc_core::units::INCH / 16.0 } else { 0.001 };
    let v = (meters / step).round() * step;
    (v * 1e7).round() / 1e7
}

/// Snap `raw` to model points, wall lines, alignments and angle/length
/// increments. `tracked` are points acquired by hovering them earlier:
/// with the anchor and `extra` they cast horizontal, vertical and wall-line
/// guides; a crossing of two guides, or of a guide with the current
/// direction from the anchor, is a snap point.
/// The selection rectangle from `start` to `cur`: a window (solid outline)
/// dragged to the right, a crossing (dashed, green) dragged to the left.
pub(crate) fn select_box(painter: &egui::Painter, start: egui::Pos2, cur: egui::Pos2) {
    let rect = egui::Rect::from_two_pos(start, cur);
    let crossing = cur.x < start.x;
    let color = if crossing { Color32::from_rgb(30, 160, 60) } else { HIGHLIGHT };
    painter.rect_filled(rect, 0.0, color.gamma_multiply(0.08));
    if crossing {
        let c = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()];
        painter.extend(egui::Shape::dashed_line(&c, Stroke::new(1.0, color), 5.0, 3.0));
    } else {
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0, color), egui::StrokeKind::Middle);
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn snap(
    project: &Project,
    geom: &ModelGeometry,
    level: Option<LevelId>,
    raw: DVec2,
    anchor: Option<DVec2>,
    extra: &[DVec2],
    tracked: &[DVec2],
    scale: f64,
    ortho: bool,
) -> Snap {
    let cad = cc_core::cad::CadSnap::default();
    let on = crate::snaps::SnapSettings::default();
    snap_with(&model_snaps(project, geom, level), raw, anchor, extra, tracked, scale, ortho, DVec2::X, &cad, &on)
}

/// The model's snap candidates on a level: element ends, midpoints, lines and arcs, outlines,
/// grid lines and crossings, risers. They depend only on the model, so they are gathered once
/// per revision and level (see [`model_snaps_cached`]), not on every pointer move.
#[derive(Debug, Default)]
pub(crate) struct ModelSnaps {
    ends: Vec<DVec2>,
    mids: Vec<DVec2>,
    /// Centers: columns, piles and pad footings.
    centers: Vec<DVec2>,
    lines: Vec<(DVec2, DVec2)>,
    arcs: Vec<cc_core::arc::Arc>,
}

/// The cached [`ModelSnaps`] of `level`, gathered again when the document or the level changes.
fn model_snaps_cached(state: &mut AppState, level: Option<LevelId>) -> std::sync::Arc<ModelSnaps> {
    let revision = state.session.doc.revision();
    if let Some((r, l, snaps)) = &state.snap_cache
        && *r == revision
        && *l == level
    {
        return snaps.clone();
    }
    let (project, geom) = state.session.project_and_geometry();
    let snaps = std::sync::Arc::new(model_snaps(project, geom, level));
    state.snap_cache = Some((revision, level, snaps.clone()));
    snaps
}

/// Gather the model's snap candidates on `level`.
fn model_snaps(project: &Project, geom: &ModelGeometry, level: Option<LevelId>) -> ModelSnaps {
    let mut ends: Vec<DVec2> = Vec::new();
    let mut mids = Vec::new();
    let mut centers = Vec::new();
    let mut lines = Vec::new();
    let mut arcs: Vec<cc_core::arc::Arc> = Vec::new();
    for e in project.elements.values().filter(|e| Some(e.level) == level) {
        if let Some(w) = e.as_wall() {
            ends.extend([w.start, w.end]);
            mids.push(w.point_at(w.length() * 0.5));
            match (w.spline_path(), w.arc()) {
                // A spline wall's location line: its chords.
                (Some(path), _) => lines.extend(path.points().windows(2).map(|c| (c[0], c[1]))),
                (None, Some(a)) => arcs.push(a),
                (None, None) => lines.push((w.start, w.end)),
            }
        } else if let ElementKind::Beam(b) = &e.kind
            && let Some(a) = b.arc()
        {
            // An arc beam's location line: its ends, its middle and the arc itself.
            ends.extend([b.start, b.end]);
            mids.push(a.point(a.length() * 0.5));
            arcs.push(a);
        } else if let ElementKind::Beam(b) = &e.kind {
            // A straight beam's location line (issue #317); its faces come with the outlines.
            ends.extend([b.start, b.end]);
            mids.push((b.start + b.end) * 0.5);
            lines.push((b.start, b.end));
        } else if let ElementKind::Foundation(f) = &e.kind {
            match &f.shape {
                cc_core::FoundationShape::Pad { position, .. } => centers.push(*position),
                cc_core::FoundationShape::Strip { start, end, .. } => {
                    ends.extend([*start, *end]);
                    match f.shape.arc() {
                        Some(a) => {
                            mids.push(a.point(a.length() * 0.5));
                            arcs.push(a);
                        }
                        None => {
                            mids.push((*start + *end) * 0.5);
                            lines.push((*start, *end));
                        }
                    }
                }
                cc_core::FoundationShape::Slab { .. } => {}
            }
        } else if let ElementKind::Column(c) = &e.kind {
            centers.push(c.position);
        } else if let ElementKind::Pile(pile) = &e.kind {
            centers.push(pile.position);
        } else if let Some(s) = e.as_segment() {
            // Pipe and conduit ends, and runs to branch from.
            ends.extend([s.start, s.end]);
            if !s.is_vertical() {
                mids.push((s.start + s.end) * 0.5);
                lines.push((s.start, s.end));
            }
        } else if let cc_core::ElementKind::Component(c) = &e.kind
            && project.mep_data(e).is_some()
        {
            // Fixtures and devices, where their branches start.
            ends.push(c.position);
        } else if let Some(s) = e.sketch() {
            ends.extend_from_slice(s);
            lines.extend(closed_edges(s));
        } else if let ElementKind::Railing(r) = &e.kind {
            ends.extend_from_slice(&r.path);
            lines.extend(r.path.windows(2).map(|w| (w[0], w[1])));
        } else if let ElementKind::Sweep(sw) = &e.kind {
            ends.extend_from_slice(&sw.path);
            // The straight segments (an arc's chord is no line of the path).
            lines.extend(sw.segments().into_iter().filter(|(_, _, arc)| arc.is_none()).map(|(a, b, _)| (a, b)));
        }
        // Outlines as the plan draws them: corners are endpoints, edges lines.
        let outlines: Vec<Vec<DVec2>> = match (&e.kind, project.element_type(e.type_id).map(|t| &t.data)) {
            (ElementKind::Wall(_), _) => geom.walls.get(&e.id).filter(|w| !w.is_curved()).map(|w| vec![w.footprint()]),
            // Corners of the section without its radii (round sections have none).
            (ElementKind::Column(c), Some(data @ cc_core::TypeData::Column { .. })) => {
                project.type_section_without_radii(data).filter(|s| !s.curved).map(|s| {
                    let (outer, holes) = cc_geom::section::column_body(&s.outline, c.position, c.rotation_deg);
                    std::iter::once(outer).chain(holes).collect()
                })
            }
            (ElementKind::Stair(st), _) => cc_geom::stair_geom(project, e, st).map(|g| g.parts),
            (ElementKind::Ramp(r), _) => {
                cc_geom::ramp_geom(project, e, r).map(|g| g.pieces.into_iter().map(|p| p.outline).collect())
            }
            // The faces of a straight beam, and of a footing that is not curved,
            // with the middles of their sides.
            (ElementKind::Beam(_), _) => {
                geom.beams.get(&e.id).filter(|b| b.arc.is_none()).map(|b| vec![b.footprint().to_vec()])
            }
            (ElementKind::Foundation(_), _) => geom
                .foundations
                .get(&e.id)
                .filter(|f| f.arc.is_none() && f.drawn_area.is_none() && f.footprint.len() <= MAX_OUTLINE_SIDES)
                .map(|f| std::iter::once(f.footprint.clone()).chain(f.holes.iter().cloned()).collect()),
            _ => None,
        }
        .unwrap_or_default();
        let sides = matches!(e.kind, ElementKind::Beam(_) | ElementKind::Foundation(_));
        for o in outlines {
            ends.extend_from_slice(&o);
            lines.extend(closed_edges(&o));
            if sides {
                mids.extend(closed_edges(&o).map(|(a, b)| (a + b) * 0.5));
            }
        }
    }
    // Grid lines show on every level; their crossings are endpoints.
    let grids = project.elements.values().filter_map(|e| match &e.kind {
        ElementKind::Grid(g) if g.start.distance(g.end) > 1e-9 => Some((g.start, g.end)),
        _ => None,
    });
    lines.extend(grids);
    ends.extend(grid_crossings(project));
    // Room separation lines of the level: chains start and end on them.
    let separators =
        project.elements.values().filter(|e| level.is_none_or(|l| e.level == l)).filter_map(|e| match &e.kind {
            ElementKind::RoomSeparator(l) if l.is_valid() => Some((l.start, l.end)),
            _ => None,
        });
    for (a, b) in separators {
        lines.push((a, b));
        ends.extend([a, b]);
        mids.push((a + b) * 0.5);
    }
    // Risers of other floors passing through the level.
    if let Some(level) = level {
        let risers = project.segments_at(level).filter(|(e, _)| e.level != level);
        ends.extend(risers.map(|(_, s)| s.start));
    }
    ModelSnaps { ends, mids, centers, lines, arcs }
}

/// [`snap`] over the model's candidates `model` with the snap features of imported drawings too
/// (their endpoints, midpoints, arc centers, lines and arcs).
#[allow(clippy::too_many_arguments)]
fn snap_with(
    model: &ModelSnaps,
    raw: DVec2,
    anchor: Option<DVec2>,
    extra: &[DVec2],
    tracked: &[DVec2],
    scale: f64,
    ortho: bool,
    turn: DVec2,
    cad: &cc_core::cad::CadSnap,
    on: &crate::snaps::SnapSettings,
) -> Snap {
    let r = SNAP_PX / scale;
    // The screen's axes on the model: `turn` takes the model to the screen.
    let unturn = |v: DVec2| DVec2::new(turn.x, -turn.y).rotate(v);
    // In the order they always had: the extra points (the tool's own, always
    // on), the drawings', then the model's.
    let found = cad.ends.iter().chain(&model.ends).filter(|_| on.endpoint);
    let ends: Vec<DVec2> = extra.iter().chain(found).copied().collect();
    let mids: Vec<DVec2> = cad.mids.iter().chain(&model.mids).copied().collect();
    let centers: Vec<DVec2> = cad.centers.iter().chain(&model.centers).copied().collect();
    let lines: Vec<(DVec2, DVec2)> = cad.lines.iter().chain(&model.lines).copied().collect();
    let arcs: Vec<cc_core::arc::Arc> = cad.arcs.iter().chain(&model.arcs).cloned().collect();
    let nearest = |pts: &[DVec2]| {
        pts.iter().map(|p| (*p, p.distance(raw))).filter(|(_, d)| *d <= r).min_by(|a, b| a.1.total_cmp(&b.1))
    };
    if let Some((p, _)) = nearest(&ends) {
        return Snap::at(p, SnapKind::Endpoint);
    }
    if on.center
        && let Some((p, _)) = nearest(&centers)
    {
        return Snap::at(p, SnapKind::Center);
    }
    if on.midpoint
        && let Some((p, _)) = nearest(&mids)
    {
        return Snap::at(p, SnapKind::Midpoint);
    }
    // Where two lines or arcs cross; the perpendicular and tangent from the anchor (issue #159).
    if on.intersection
        && let Some(p) = crate::snap_geom::crossing(&lines, &arcs, raw, r)
    {
        return Snap::at(p, SnapKind::Intersection);
    }
    if let Some(a) = anchor {
        if on.perpendicular
            && let Some(p) = crate::snap_geom::perpendicular(a, &lines, &arcs, raw, r)
        {
            return Snap { point: p, kind: SnapKind::Perpendicular, guides: [Some((a, p)), None] };
        }
        if on.tangent
            && let Some(p) = crate::snap_geom::tangent(a, &arcs, raw, r)
        {
            return Snap { point: p, kind: SnapKind::Tangent, guides: [Some((a, p)), None] };
        }
    }

    // Guides (origin, unit direction) passing near the pointer.
    let mut origins: Vec<DVec2> = tracked.iter().chain(extra).copied().chain(anchor).collect();
    origins.dedup_by(|a, b| a.distance(*b) < 1e-9);
    let mut guides: Vec<(DVec2, DVec2)> = Vec::new();
    for o in &origins {
        guides.push((*o, unturn(DVec2::X)));
        guides.push((*o, unturn(DVec2::Y)));
        for (a, b) in &lines {
            if a.distance(*o) < 1e-9 || b.distance(*o) < 1e-9 {
                let d = (*b - *a).normalize_or_zero();
                let s = turn.rotate(d);
                if s.x.abs() > 1e-6 && s.y.abs() > 1e-6 {
                    guides.push((*o, d));
                }
            }
        }
    }
    let off = |g: &(DVec2, DVec2), q: DVec2| (q - g.0).perp_dot(g.1).abs();
    guides.retain(|g| on.alignment && off(g, raw) <= r && g.0.distance(raw) > r);
    // The nearest point of a line or an arc.
    let (lines, arcs) = if on.nearest { (lines, arcs) } else { Default::default() };
    // Two guides crossing near the pointer.
    let mut best: Option<(Snap, f64)> = None;
    for (i, g) in guides.iter().enumerate() {
        for h in guides.iter().skip(i + 1) {
            if g.1.perp_dot(h.1).abs() < 1e-6 {
                continue;
            }
            let Some(t) = polygon::line_intersect(g.0, g.1, h.0, h.1) else { continue };
            let q = g.0 + g.1 * t;
            let d = q.distance(raw);
            if d <= r * 1.5 && best.is_none_or(|b| d < b.1) {
                let guides = [Some((g.0, q)), Some((h.0, q))];
                best = Some((Snap { point: q, kind: SnapKind::Intersection, guides }, d));
            }
        }
    }
    if let Some((s, _)) = best {
        return s;
    }

    let step = round_step(scale);
    if let Some(a) = anchor {
        let v = raw - a;
        let mut dir = v.normalize_or_zero();
        // Square to the screen, and angles measured on it.
        let s = turn.rotate(v);
        if ortho {
            dir = unturn(if s.x.abs() >= s.y.abs() {
                DVec2::new(s.x.signum(), 0.0)
            } else {
                DVec2::new(0.0, s.y.signum())
            });
        } else {
            let ang = s.y.atan2(s.x).to_degrees();
            let snapped = (ang / 15.0).round() * 15.0;
            if (ang - snapped).abs() < 3.0 {
                dir = unturn(DVec2::from_angle(snapped.to_radians()));
            }
        }
        let len = (v.dot(dir) / step).round() * step;
        let p = a + dir * len;
        // Prefer landing exactly on a wall line when close (T-junctions).
        if let Some(q) = on_lines(&lines, raw, r) {
            return Snap::at(q, SnapKind::Nearest);
        }
        // Or on an arc wall's line.
        let on_arc = arcs.iter().find_map(|arc| {
            let (u, v) = arc.locate(raw);
            (v.abs() <= r && (0.0..=arc.length()).contains(&u)).then(|| arc.point(u))
        });
        if let Some(q) = on_arc {
            return Snap::at(q, SnapKind::Nearest);
        }
        // The current direction meeting a guide from another point.
        let aligned = guides
            .iter()
            .filter(|g| g.0.distance(a) > 1e-9 && dir.perp_dot(g.1).abs() > 1e-6)
            .filter_map(|g| polygon::line_intersect(a, dir, g.0, g.1).map(|t| (a + dir * t, *g)))
            .filter(|(q, _)| (*q - a).dot(dir) > 0.0 && q.distance(raw) <= r * 1.5)
            .min_by(|x, y| x.0.distance(raw).total_cmp(&y.0.distance(raw)));
        if let Some((q, g)) = aligned {
            return Snap { point: q, kind: SnapKind::Alignment, guides: [Some((g.0, q)), None] };
        }
        return Snap::at(p, SnapKind::Free);
    }
    if let Some(q) = on_lines(&lines, raw, r) {
        return Snap::at(q, SnapKind::Nearest);
    }
    if let Some(g) = guides.iter().min_by(|x, y| off(x, raw).total_cmp(&off(y, raw))) {
        let t = ((raw - g.0).dot(g.1) / step).round() * step;
        let q = g.0 + g.1 * t;
        return Snap { point: q, kind: SnapKind::Alignment, guides: [Some((g.0, q)), None] };
    }
    Snap::at(unturn((turn.rotate(raw) / step).round() * step), SnapKind::Free)
}

fn on_lines(lines: &[(DVec2, DVec2)], raw: DVec2, r: f64) -> Option<DVec2> {
    lines
        .iter()
        .map(|(a, b)| polygon::closest_on_segment(*a, *b, raw).0)
        .map(|q| (q, q.distance(raw)))
        .filter(|(_, d)| *d <= r)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(q, _)| q)
}

/// Edges of a closed outline.
fn closed_edges(pts: &[DVec2]) -> impl Iterator<Item = (DVec2, DVec2)> + '_ {
    let n = pts.len();
    (0..if n > 2 { n } else { n.saturating_sub(1) }).filter_map(move |i| Some((*pts.get(i)?, *pts.get((i + 1) % n)?)))
}
pub(crate) fn draw_snap(painter: &Painter, xf: &impl PlanScreen, s: Snap) {
    let Some(c) = xf.screen(s.point) else { return };
    let stroke = Stroke::new(1.5, PREVIEW);
    for (from, to) in s.guides.iter().flatten() {
        // Extend the guide a little past the snapped point.
        let Some((a, b)) = xf.line(*from, *to) else { continue };
        let past = b + (b - a).normalized() * 40.0;
        painter.extend(egui::Shape::dashed_line(&[a, past], Stroke::new(1.0, TEMP_DIM.gamma_multiply(0.7)), 6.0, 4.0));
        painter.circle_stroke(a, 3.0, Stroke::new(1.0, TEMP_DIM));
    }
    match s.kind {
        SnapKind::Intersection => {
            painter.line_segment([c + egui::vec2(-6.0, -6.0), c + egui::vec2(6.0, 6.0)], Stroke::new(2.0, PREVIEW));
            painter.line_segment([c + egui::vec2(-6.0, 6.0), c + egui::vec2(6.0, -6.0)], Stroke::new(2.0, PREVIEW));
        }
        SnapKind::Alignment => {
            painter.circle_stroke(c, 4.0, stroke);
        }
        SnapKind::Perpendicular => {
            // A right angle on its base.
            let (l, r, top) = (c + egui::vec2(-6.0, 6.0), c + egui::vec2(6.0, 6.0), c + egui::vec2(-6.0, -6.0));
            painter.line_segment([l, r], stroke);
            painter.line_segment([l, top], stroke);
            painter.add(egui::Shape::line(vec![c + egui::vec2(-6.0, 0.0), c, c + egui::vec2(0.0, 6.0)], stroke));
        }
        SnapKind::Tangent => {
            // A circle under a line that touches it.
            painter.circle_stroke(c + egui::vec2(0.0, 2.0), 4.5, stroke);
            painter.line_segment([c + egui::vec2(-7.0, -2.5), c + egui::vec2(7.0, -2.5)], stroke);
        }
        SnapKind::Endpoint => {
            painter.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(10.0, 10.0)),
                0.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        SnapKind::Midpoint => {
            let pts = vec![c + egui::vec2(0.0, -6.0), c + egui::vec2(6.0, 5.0), c + egui::vec2(-6.0, 5.0)];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        SnapKind::Center => {
            painter.circle_stroke(c, 6.0, stroke);
            painter.line_segment([c + egui::vec2(-3.0, 0.0), c + egui::vec2(3.0, 0.0)], stroke);
            painter.line_segment([c + egui::vec2(0.0, -3.0), c + egui::vec2(0.0, 3.0)], stroke);
        }
        SnapKind::Nearest => {
            painter.line_segment([c + egui::vec2(-5.0, -5.0), c + egui::vec2(5.0, 5.0)], stroke);
            painter.line_segment([c + egui::vec2(-5.0, 5.0), c + egui::vec2(5.0, -5.0)], stroke);
        }
        SnapKind::Free => {
            painter.circle_stroke(c, 3.0, Stroke::new(1.0, PREVIEW));
        }
    }
}

pub(crate) fn label(painter: &Painter, pos: Pos2, text: String) {
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), Color32::BLACK);
    let rect = egui::Rect::from_min_size(pos + egui::vec2(12.0, -24.0), galley.size()).expand(3.0);
    painter.rect_filled(rect, 3.0, Color32::from_rgba_unmultiplied(255, 250, 225, 235));
    painter.galley(rect.min + egui::vec2(3.0, 3.0), galley, Color32::BLACK);
}

/// Color of temporary dimensions.
pub(crate) const TEMP_DIM: Color32 = Color32::from_rgb(40, 110, 200);

/// Text on a light background, centered at `pos` and rotated by `angle`
/// (radians, screen orientation), kept upright.
pub(crate) fn dim_text(painter: &Painter, pos: Pos2, text: String, angle: f32, strong: bool) {
    let angle =
        if angle.abs() > std::f32::consts::FRAC_PI_2 { angle - angle.signum() * std::f32::consts::PI } else { angle };
    let font =
        if strong { egui::FontId::new(12.5, crate::theme::semibold()) } else { egui::FontId::proportional(12.0) };
    let galley = painter.layout_no_wrap(text, font, TEMP_DIM);
    let size = galley.size();
    let rot = egui::emath::Rot2::from_angle(angle);
    let top_left = pos - rot * (size / 2.0);
    let corners = [
        egui::vec2(-2.0, -1.0),
        egui::vec2(size.x + 2.0, -1.0),
        size + egui::vec2(2.0, 1.0),
        egui::vec2(-2.0, size.y + 1.0),
    ];
    let bg: Vec<Pos2> = corners.iter().map(|c| top_left + rot * *c).collect();
    painter.add(egui::Shape::convex_polygon(bg, Color32::from_rgba_unmultiplied(255, 255, 255, 230), Stroke::NONE));
    painter.add(egui::epaint::TextShape::new(top_left, galley, TEMP_DIM).with_angle(angle));
}

/// Temporary dimension measuring from `a` to `b` (both drawn as small
/// ticks on the measuring line). Returns the screen center, size and
/// rotation of its value, for clicking.
pub(crate) fn temp_measure(painter: &Painter, xf: &Xf, a: DVec2, b: DVec2) -> (Pos2, egui::Vec2, f32) {
    let (sa, sb) = (xf.to_screen(a), xf.to_screen(b));
    painter.line_segment([sa, sb], Stroke::new(1.0, TEMP_DIM));
    let d = (sb - sa).normalized();
    let n = egui::vec2(-d.y, d.x);
    for q in [sa, sb] {
        painter.line_segment([q - (d + n) * 4.0, q + (d + n) * 4.0], Stroke::new(1.5, TEMP_DIM));
    }
    let mut angle = d.y.atan2(d.x);
    if angle.abs() > std::f32::consts::FRAC_PI_2 {
        angle -= angle.signum() * std::f32::consts::PI;
    }
    let text = format::length(a.distance(b));
    let size = painter.layout_no_wrap(text.clone(), egui::FontId::proportional(12.0), TEMP_DIM).size();
    let up = egui::emath::Rot2::from_angle(angle) * egui::vec2(0.0, -(size.y / 2.0 + 3.0));
    let center = sa + (sb - sa) / 2.0 + up;
    dim_text(painter, center, text, angle, false);
    (center, size, angle)
}

/// Temporary dimension of a segment being drawn from `a` to `p`: a
/// dimension line beside it with its length (or the typed value) and an
/// arc with the angle to `reference` (the previous segment, or the X axis).
pub(crate) fn temp_dimension(
    painter: &Painter,
    xf: &impl PlanScreen,
    a: DVec2,
    p: DVec2,
    reference: Option<DVec2>,
    typed: Option<&TypedInput>,
    side: f64,
) {
    let none = TypedInput::default();
    let typed = typed.unwrap_or(&none);
    let len = a.distance(p);
    let Some(dir) = (p - a).try_normalize() else { return };
    let thin = Stroke::new(1.0, TEMP_DIM);
    dimension_line(painter, xf, a, p, &typed.length, !typed.angle_active, side);

    // Angle to the reference direction.
    let reference = reference.and_then(|r| r.try_normalize()).unwrap_or(DVec2::X);
    let angle = reference.angle_to(dir);
    let degrees = angle.to_degrees();
    let scale = xf.ppm().max(1e-9);
    let radius_px = (len * scale * 0.45).clamp(18.0, 70.0);
    if (len * scale < 30.0 || degrees.abs() < 0.5) && !typed.angle_active {
        return;
    }
    let radius = radius_px / scale;
    if let Some((s0, s1)) = xf.line(a, a + reference * radius * 1.25) {
        painter.extend(egui::Shape::dashed_line(&[s0, s1], thin, 4.0, 3.0));
    }
    let steps = 24;
    let arc: Option<Vec<Pos2>> = (0..=steps)
        .map(|i| xf.screen(a + DVec2::from_angle(angle * i as f64 / steps as f64).rotate(reference) * radius))
        .collect();
    if let Some(arc) = arc {
        painter.add(egui::Shape::line(arc, thin));
    }
    let Some(label_at) = xf.screen(a + DVec2::from_angle(angle / 2.0).rotate(reference) * (radius + 14.0 / scale))
    else {
        return;
    };
    let text =
        if typed.angle.is_empty() { format::angle(degrees.abs()) } else { format!("{}\u{b0} \u{23ce}", typed.angle) };
    dim_text(painter, label_at, text, 0.0, typed.angle_active);
}

/// A temporary dimension line beside the segment from `a` to `p` (to its
/// left, `side` further out) with its length, or the `typed` value;
/// `active` marks the field typing goes to.
pub(crate) fn dimension_line(
    painter: &Painter,
    xf: &impl PlanScreen,
    a: DVec2,
    p: DVec2,
    typed: &str,
    active: bool,
    side: f64,
) {
    let len = a.distance(p);
    let Some(dir) = (p - a).try_normalize() else { return };
    let thin = Stroke::new(1.0, TEMP_DIM);
    let scale = xf.ppm().max(1e-9);
    let segment = |q0: DVec2, q1: DVec2, stroke: Stroke| {
        if let Some((s0, s1)) = xf.line(q0, q1) {
            painter.line_segment([s0, s1], stroke);
        }
    };
    // Dimension line, offset to the left of the segment.
    let n = dir.perp();
    let offset = (side + 26.0 / scale) * n;
    let gap = n * (4.0 / scale);
    let over = n * (5.0 / scale);
    let (da, dp) = (a + offset, p + offset);
    for q in [a, p] {
        segment(q + n * side + gap, q + offset + over, thin);
    }
    segment(da, dp, thin);
    // Architectural ticks.
    let tick = (dir + n).normalize_or_zero() * (5.0 / scale);
    for q in [da, dp] {
        segment(q - tick, q + tick, Stroke::new(1.5, TEMP_DIM));
    }
    let unit = format::current().0.length.unit;
    let text = match (typed.is_empty(), unit.is_fractional()) {
        (true, _) => format::length(len),
        // Feet and inches carry their own marks.
        (false, true) => format!("{typed} \u{23ce}"),
        (false, false) => format!("{typed} {} \u{23ce}", format::unit_symbol(unit.symbol())),
    };
    let (Some(sa), Some(sp), Some(sm), Some(sn)) =
        (xf.screen(da), xf.screen(dp), xf.screen((da + dp) * 0.5), xf.screen(da + n))
    else {
        return;
    };
    let screen_dir = sp - sa;
    let mid = sm + (sn - sa).normalized() * 9.0;
    dim_text(painter, mid, text, screen_dir.y.atan2(screen_dir.x), active);
}

/// Values typed while drawing a segment: digits go to the active field
/// (length, or angle after Tab), in the project's length unit and degrees.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TypedInput {
    pub length: String,
    pub angle: String,
    /// Typing goes to the angle.
    pub angle_active: bool,
}

impl TypedInput {
    pub fn is_empty(&self) -> bool {
        self.length.is_empty() && self.angle.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn push(&mut self, ch: char) {
        if self.angle_active { &mut self.angle } else { &mut self.length }.push(ch);
    }

    pub fn pop(&mut self) {
        if self.angle_active { &mut self.angle } else { &mut self.length }.pop();
    }

    pub fn length_value(&self) -> Option<f64> {
        format::parse_length(&self.length).filter(|v| v.is_finite() && *v > 0.0)
    }

    pub fn angle_value(&self) -> Option<f64> {
        format::parse_number(&self.angle).filter(|v| v.is_finite())
    }

    /// The second field read as a length, for tools that take two (a
    /// rectangle's width and depth).
    pub fn second_length(&self) -> Option<f64> {
        format::parse_length(&self.angle).filter(|v| v.is_finite() && *v > 0.0)
    }

    /// Takes a character typed into the active field, if it belongs in a
    /// value: digits and decimal marks, and in feet and inches the marks,
    /// fractions (`12'6 1/2"`) and, inside a length already started, a space
    /// or a dash. `second_is_length` when the second field is a length too.
    pub fn type_char(&mut self, ch: char, second_is_length: bool) -> bool {
        if ch.is_ascii_digit() || ch == ',' || ch == '.' {
            self.push(ch);
            return true;
        }
        let in_length = !self.angle_active || second_is_length;
        let started = !if self.angle_active { &self.angle } else { &self.length }.is_empty();
        if in_length && format::imperial() && (matches!(ch, '\'' | '"' | '/') || (started && matches!(ch, ' ' | '-'))) {
            self.push(ch);
            return true;
        }
        false
    }

    /// The end of a segment from `a` toward the cursor `p`, with the typed
    /// length and the typed angle from `reference` (the X axis by default;
    /// the angle turns to the cursor's side of it).
    pub fn apply(&self, a: DVec2, p: DVec2, reference: Option<DVec2>) -> DVec2 {
        let reference = reference.and_then(|r| r.try_normalize()).unwrap_or(DVec2::X);
        let mut dir = (p - a).normalize_or(reference);
        if let Some(deg) = self.angle_value() {
            let side = if reference.perp_dot(dir) >= 0.0 { 1.0 } else { -1.0 };
            dir = DVec2::from_angle(side * deg.to_radians()).rotate(reference);
        }
        let len = self.length_value().unwrap_or_else(|| (p - a).dot(dir).max(0.0));
        a + dir * len
    }
}

pub fn handle(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    view: &View,
    xf: &Xf,
    drawing: &Drawing2D,
) {
    let is_plan = matches!(view.kind, ViewKind::FloorPlan { .. } | ViewKind::CeilingPlan { .. });
    // A group dragged from the project browser is placed where it is dropped on a plan.
    if let Some(level) = view.level().filter(|_| is_plan)
        && crate::group_ui::browser_drop(ui, resp, painter, state, view.id, level, xf)
    {
        return;
    }
    let tool = state.tool.clone();
    // The crop region shows with any tool and is picked with the Select tool.
    if crate::crop_ui::handle(ui, resp, painter, state, view, xf, tool == Tool::Select) {
        return;
    }
    match (&tool, view.level()) {
        (Tool::Select, _) => select(ui, resp, painter, state, is_plan, xf, drawing, Some(view.id)),
        // Matching types works in any 2D view.
        (Tool::MatchType, _) => crate::clipboard::match_type_tool(resp, painter, state, xf, drawing),
        // Demolishing works in plans, elevations and sections.
        (Tool::Demolish, _) => crate::phases_dialog::demolish_tool(resp, painter, state, view, xf, drawing),
        // Components are clicked wherever they are drawn.
        (Tool::Interact, _) => crate::interact::tool(ui, resp, painter, state, xf, drawing),
        // Curtain grids are edited in plans, elevations and sections.
        (Tool::CurtainGrid, _) => crate::curtain_ui::grid_tool(resp, painter, state, view, xf),
        // Dimensions work in any 2D view.
        (Tool::Dimension { type_id, mode }, _) => {
            dimension_tool(ui, resp, painter, state, view, (*type_id, *mode), xf, drawing)
        }
        // Measuring too.
        (Tool::Measure, _) => measure_tool(ui, resp, painter, state, xf, drawing),
        // Joining geometry too (sections show it best).
        (Tool::JoinGeometry { unjoin }, _) => crate::modify::join_tool(resp, painter, state, xf, drawing, *unjoin),
        (Tool::AttachTop, _) => crate::modify::attach_tool(resp, painter, state, xf, drawing),
        (Tool::JoinRoof, _) => crate::modify::roof_join_tool(resp, painter, state, xf, drawing),
        // Text notes too.
        (Tool::Text { type_id }, _) => {
            let px_per_mm = xf.scale * view.scale.max(1) as f64 / 1000.0;
            crate::text_tool::text_tool(ui, resp, painter, state, view, *type_id, xf, px_per_mm)
        }
        // Level marks go in plans, elevations and sections.
        (Tool::LevelMark { type_id }, _) => {
            crate::level_mark_ui::tool(ui, resp, painter, state, view, *type_id, xf, drawing)
        }
        (Tool::AddLeader { id }, _) => {
            let px_per_mm = xf.scale * view.scale.max(1) as f64 / 1000.0;
            crate::text_tool::add_leader_tool(ui, resp, painter, state, view, *id, xf, px_per_mm)
        }
        // Callouts go in plans, ceiling plans, sections and elevations.
        (Tool::Callout, _) if view.kind.holds_callouts() => crate::callout_ui::tool(ui, resp, painter, state, view, xf),
        // Regions are sketched in any view that holds drawings, in its coordinates.
        (Tool::Sketch { category: Category::FilledRegion | Category::MaskingRegion, .. }, level)
            if cc_views::hosts_cad(&view.kind) =>
        {
            crate::sketch_mode::canvas(ui, resp, painter, state, level, xf);
        }
        // Detail lines go in any view that holds drawings.
        (Tool::DetailLine, _) if cc_views::hosts_cad(&view.kind) => {
            crate::detail_ui::tool(ui, resp, painter, state, view, xf);
        }
        // Detail components too.
        (Tool::DetailComponent { type_id }, _) if cc_views::hosts_cad(&view.kind) => {
            crate::detail_component_ui::tool(ui, resp, painter, state, view, *type_id, xf);
        }
        // Align and joins work by what elevations and sections draw.
        (Tool::Align | Tool::ToggleJoin, _) if crate::modify::level_view(state).is_some() => {
            if let Some(level) = state.project().levels.first().map(|l| l.id) {
                crate::modify::handle(ui, resp, painter, state, level, xf, drawing, &tool);
            }
        }
        // Outside plans the modify tools edit what the view owns (detail
        // lines, texts, dimensions), in its drawing coordinates; in
        // elevations and sections Move, Copy, Array, Rotate and Mirror take
        // the model too.
        (
            Tool::Move
            | Tool::Copy
            | Tool::Rotate
            | Tool::Mirror { .. }
            | Tool::Array
            | Tool::TrimCorner
            | Tool::TrimExtend
            | Tool::Split
            | Tool::Offset,
            _,
        ) if !is_plan && cc_views::hosts_cad(&view.kind) => {
            if crate::detail_ui::view_owned(state, &tool) || crate::modify::as_shown(state, &tool).is_some() {
                let level = view.level().or_else(|| state.project().levels.first().map(|l| l.id));
                if let Some(level) = level {
                    crate::modify::handle(ui, resp, painter, state, level, xf, drawing, &tool);
                }
            } else {
                if resp.clicked() {
                    state.message = t!("msg-plan-only");
                }
                select(ui, resp, painter, state, false, xf, drawing, None);
            }
        }
        // A plugin form's element is picked in any 2D view, its point in plans.
        (Tool::Pick { point }, _) => crate::plugin_form::pick_tool(ui, resp, painter, state, view, *point, xf, drawing),
        // Faces are painted in 3D views.
        (Tool::Paint { .. }, _) => {
            if resp.clicked() {
                state.message = t!("hint-paint-3d");
            }
            select(ui, resp, painter, state, is_plan, xf, drawing, None);
        }
        // Pipes, conduits and cable trays are also drawn in sections and elevations.
        (
            Tool::Pipe { type_id }
            | Tool::Conduit { type_id }
            | Tool::CableTray { type_id }
            | Tool::LightningConductor { type_id },
            _,
        ) if crate::run_section_ui::hosts(view) => {
            let run = match tool {
                Tool::Pipe { .. } => Run::Pipe,
                Tool::Conduit { .. } => Run::Conduit,
                Tool::CableTray { .. } => Run::Tray,
                _ => Run::Conductor,
            };
            crate::run_section_ui::tool(ui, resp, painter, state, view, *type_id, run, xf, drawing);
        }
        (_, None) | (_, Some(_)) if !is_plan => {
            if resp.clicked() {
                state.message = t!("msg-plan-only");
            }
            select(ui, resp, painter, state, false, xf, drawing, None);
        }
        (Tool::Wall { type_id }, Some(level)) if crate::wall_draw_ui::handles(state.wall_mode) => {
            crate::wall_draw_ui::tool(ui, resp, painter, state, level, *type_id, xf, drawing)
        }
        (Tool::Wall { type_id }, Some(level)) => wall_tool(ui, resp, painter, state, level, *type_id, xf),
        (Tool::Hosted { category, type_id }, Some(level)) => {
            hosted_tool(ui, resp, painter, state, level, *category, *type_id, xf)
        }
        (Tool::Sketch { .. }, Some(level)) => crate::sketch_mode::canvas(ui, resp, painter, state, Some(level), xf),
        (Tool::Section, level) => section_tool(ui, resp, painter, state, level, xf),
        (Tool::Opening { host, .. }, Some(level)) => {
            if let Some(pts) = sketch_input(ui, resp, painter, state, level, xf) {
                add_opening(state, *host, pts);
            }
        }
        (Tool::Room { type_id }, Some(level)) => room_tool(resp, painter, state, level, *type_id, xf),
        (Tool::InteriorElevation, Some(level)) => crate::interior_ui::tool(resp, painter, state, level, xf),
        (Tool::RoomSeparator, Some(level)) => room_separator_tool(ui, resp, painter, state, level, xf),
        (Tool::Grid { type_id }, Some(level)) => grid_tool(ui, resp, painter, state, level, *type_id, xf),
        (Tool::Column { type_id, .. }, Some(level)) => column_tool(ui, resp, painter, state, level, *type_id, xf),
        (Tool::Beam { type_id, .. }, Some(level)) => beam_tool(ui, resp, painter, state, level, *type_id, xf),
        (Tool::Footing { type_id }, Some(level)) => footing_tool(ui, resp, painter, state, level, *type_id, xf),
        (Tool::Truss { material }, Some(level)) => truss_tool(ui, resp, painter, state, level, *material, xf),
        (Tool::Bracing { material }, Some(level)) => bracing_tool(ui, resp, painter, state, level, *material, xf),
        (Tool::Stair { type_id }, Some(level)) => stair_tool(ui, resp, painter, state, level, *type_id, xf),
        (Tool::Ramp { type_id }, Some(level)) => ramp_tool(ui, resp, painter, state, level, *type_id, xf),
        (Tool::Railing { type_id }, _) if state.railing_host.on => {
            host_railing_tool(resp, painter, state, *type_id, xf, drawing);
        }
        (Tool::Railing { type_id }, Some(level)) => {
            path_tool(ui, resp, painter, state, level, *type_id, xf, false, finish_railing);
        }
        (Tool::Sweep { type_id }, Some(level)) => {
            let closed = state.sweep.closed;
            path_tool(ui, resp, painter, state, level, *type_id, xf, closed, finish_sweep);
        }
        (
            Tool::Move
            | Tool::Copy
            | Tool::Rotate
            | Tool::Mirror { .. }
            | Tool::Array
            | Tool::TrimCorner
            | Tool::TrimExtend
            | Tool::Split
            | Tool::Offset
            | Tool::Align
            | Tool::ToggleJoin,
            Some(level),
        ) => crate::modify::handle(ui, resp, painter, state, level, xf, drawing, &tool),
        (Tool::Paste, Some(level)) => crate::clipboard::paste_tool(ui, resp, painter, state, view.id, level, xf),
        (Tool::PlaceGroup { group }, Some(level)) => {
            crate::group_ui::place_tool(ui, resp, painter, state, *group, view.id, level, xf);
        }
        (Tool::Component { type_id }, Some(level)) => component_tool(ui, resp, painter, state, level, *type_id, xf),
        (Tool::Pipe { type_id }, Some(level)) => {
            segment_tool(ui, resp, painter, state, level, *type_id, Run::Pipe, xf);
        }
        (Tool::Conduit { type_id }, Some(level)) => {
            segment_tool(ui, resp, painter, state, level, *type_id, Run::Conduit, xf);
        }
        (Tool::CableTray { type_id }, Some(level)) => {
            segment_tool(ui, resp, painter, state, level, *type_id, Run::Tray, xf);
        }
        (Tool::LightningConductor { type_id }, Some(level)) => {
            segment_tool(ui, resp, painter, state, level, *type_id, Run::Conductor, xf);
        }
        (Tool::Valve { type_id }, Some(_)) => valve_tool(resp, painter, state, *type_id, xf, drawing),
        _ => {}
    }
}

/// Run a creating command: the new element is selected; a refusal goes to the status bar.
pub(crate) fn run_create<C: cc_engine::Command + serde::Serialize>(
    state: &mut AppState,
    command: C,
) -> Option<ElementId> {
    let id = crate::actions::run_command(state, command)?["id"].as_u64().map(ElementId)?;
    state.selection = std::collections::BTreeSet::from([id]);
    Some(id)
}

/// Click to place a column (snaps to wall ends and grid crossings through the usual snaps).
fn column_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    if resp.hovered() && ui.input(|i| i.key_pressed(Key::Space)) {
        state.interaction.rotation = (state.interaction.rotation + 90.0).rem_euclid(360.0);
    }
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let s = snap_at(state, Some(level), raw, None, &grid_crossings(state.project()), xf.scale, shift);
    draw_snap(painter, xf, s);
    if let Some(data @ cc_core::TypeData::Column { .. }) = state.project().element_type(type_id).map(|t| &t.data) {
        let outline: Vec<Pos2> = cc_geom::column_outline(state.project(), data, s.point, state.interaction.rotation)
            .iter()
            .map(|p| xf.to_screen(*p))
            .collect();
        painter.add(egui::Shape::closed_line(outline, Stroke::new(1.5, PREVIEW)));
    }
    if resp.clicked() {
        let command = create::ColumnCreate {
            position: s.point.to_array(),
            rotation: Some(state.interaction.rotation),
            level: Some(Ref::Id(level.0)),
            type_ref: Some(Ref::Id(type_id.0)),
            ..Default::default()
        };
        run_create(state, command);
    }
}

/// Options of the pipe and conduit tools and of placing devices, kept between uses.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MepOptions {
    /// System of new pipes.
    pub system: Option<cc_core::SystemId>,
    /// Circuit of new conduits and devices.
    pub circuit: Option<cc_core::SystemId>,
    /// Cabling (a rack's data system) of new data outlets.
    pub data: Option<cc_core::SystemId>,
    /// Lightning protection system of new conductors and devices (`None`: the engine's default).
    pub lightning: Option<cc_core::SystemId>,
    /// Elevation of new pipes and conduits above the level (`None`: the engine's default).
    pub offset: Option<f64>,
    /// Fall of new pipes, percent (`None`: the default for the system and diameter).
    pub slope: Option<f64>,
    /// Elevation where the next run of a chain starts (the end of the last one).
    pub chain: Option<f64>,
    /// Elevation a chain goes up or down to at its last point before the next
    /// run (a vertical run), set by changing the elevation while drawing.
    pub rise: Option<f64>,
    /// In a section or elevation, how far along the view direction the chain
    /// being drawn lies (`cc_views::Frame::depth`).
    pub depth: Option<f64>,
}

/// The device kind of a component type, if it is an electrical device.
pub fn device_type(project: &Project, type_id: ElementTypeId) -> Option<cc_core::DeviceKind> {
    match project.element_type(type_id).map(|t| &t.data) {
        Some(cc_core::TypeData::Component { def, .. }) => def.mep.and_then(|m| m.device()),
        _ => None,
    }
}

/// The ribbon tool that places a component type: the generic component tool,
/// plumbing fixtures, electrical devices, or a device with a tool of its own
/// (`commands::DEVICE_TOOLS`). The options bar lists the types of one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentGroup {
    Generic,
    Fixture,
    Device,
    Own(cc_core::DeviceKind),
}

/// Which tool places `type_id` (`Generic` for any type that is no fixture or device).
pub fn component_group(project: &Project, type_id: ElementTypeId) -> ComponentGroup {
    let Some(cc_core::TypeData::Component { def, .. }) = project.element_type(type_id).map(|t| &t.data) else {
        return ComponentGroup::Generic;
    };
    match def.mep {
        Some(cc_core::MepData::Fixture { .. }) => ComponentGroup::Fixture,
        Some(cc_core::MepData::Device { device, .. }) if crate::commands::DEVICE_TOOLS.contains(&device) => {
            ComponentGroup::Own(device)
        }
        Some(cc_core::MepData::Device { .. }) => ComponentGroup::Device,
        None => ComponentGroup::Generic,
    }
}

/// The types the options bar offers to a tool of `category` placing `type_id`:
/// all of the category, but for components only those placed by the same
/// tool (fixtures, electrical devices, a device with its own tool, the rest).
pub fn tool_types(
    project: &Project,
    category: Category,
    type_id: ElementTypeId,
    material: Option<cc_core::StructuralMaterial>,
) -> Vec<(ElementTypeId, String)> {
    let group = (category == Category::Component).then(|| component_group(project, type_id));
    project
        .types_of(category)
        .filter(|t| group.is_none_or(|g| component_group(project, t.id) == g))
        .filter(|t| material.is_none_or(|m| project.structural_material(&t.data) == Some(m)))
        .map(|t| (t.id, t.name.clone()))
        .collect()
}

/// The first component type that is an electrical device (`device`) or a plumbing fixture.
pub fn mep_component_type(project: &Project, device: bool) -> Option<ElementTypeId> {
    project
        .types_of(Category::Component)
        .find(|t| match &t.data {
            cc_core::TypeData::Component { def, .. } => match def.mep {
                Some(cc_core::MepData::Device { device: d, .. }) => {
                    device && d.class() == cc_core::SystemClass::Circuit
                }
                Some(cc_core::MepData::Fixture { .. }) => !device,
                None => false,
            },
            _ => false,
        })
        .map(|t| t.id)
}

/// What a run tool draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Pipe,
    Conduit,
    Tray,
    Conductor,
}

/// The elevation above the level new runs of `run` take when none is set
/// (pipes by the kind of `system`, conduits and trays by `level`).
pub fn default_run_offset(
    project: &Project,
    run: Run,
    system: Option<cc_core::SystemId>,
    level: Option<LevelId>,
) -> f64 {
    let kind = system.and_then(|id| project.system(id)).map(|s| s.kind);
    match (run, level) {
        (Run::Pipe, _) => cc_engine::pipe_offset(project, kind),
        (Run::Conduit, Some(level)) => cc_engine::conduit_offset(project, level),
        (Run::Tray, Some(level)) => cc_engine::tray_offset(project, level),
        // Conductors lie on the roof under them unless an elevation is given.
        (Run::Conductor, _) => 0.0,
        (_, None) => project.defaults().ceiling,
    }
}

/// The elevation of a run of the tool's network at `p` (pipes of the tool's
/// system, any conduit or any tray; risers of other floors included) nearest
/// `wanted`, leaving out `skip`. Conductors follow the roof, so none.
fn joined_at(
    state: &AppState,
    run: Run,
    level: LevelId,
    p: DVec2,
    wanted: f64,
    skip: Option<ElementId>,
) -> Option<f64> {
    let (category, system) = match run {
        Run::Pipe => (Category::Pipe, state.mep.system),
        Run::Conduit => (Category::Conduit, None),
        Run::Tray => (Category::CableTray, None),
        Run::Conductor => return None,
    };
    cc_engine::joined_offset_except(state.project(), level, p.to_array(), category, system, wanted, skip)
}

/// Clicks chain pipe, conduit, cable tray or lightning conductor runs: each ends where the next
/// one starts, at the elevation the last one reached (a sloped drain keeps
/// falling). A new elevation set while drawing makes a vertical run at the
/// last point first; clicking that point again makes only the vertical run.
#[allow(clippy::too_many_arguments)]
fn segment_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    run: Run,
    xf: &Xf,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let anchor = state.interaction.anchor;
    let s = snap_at(state, Some(level), raw, anchor, &[], xf.scale, shift);
    draw_snap(painter, xf, s);
    let project = state.project();
    let ty = project.element_type(type_id);
    // A tray shows as wide as it is.
    let diameter = ty.and_then(|t| t.diameter().or(t.tray_section().map(|s| s.0))).unwrap_or(0.025);
    let system = match run {
        Run::Pipe => state.mep.system,
        Run::Conduit | Run::Tray => state.mep.circuit,
        Run::Conductor => state.mep.lightning,
    };
    let color = system.and_then(|id| project.system(id)).map_or(PREVIEW, |sys| {
        let [r, g, b] = sys.color();
        Color32::from_rgb(r, g, b)
    });
    if let Some(a) = anchor
        && state.mep.rise.is_some()
    {
        painter.circle_stroke(xf.to_screen(a), (diameter / 2.0 * xf.scale).max(4.0) as f32, Stroke::new(1.5, color));
    }
    if let Some(a) = anchor {
        let half = (diameter / 2.0).max(1.0 / xf.scale);
        let n = (s.point - a).normalize_or_zero().perp() * half;
        let pts = vec![xf.to_screen(a - n), xf.to_screen(s.point - n), xf.to_screen(s.point + n), xf.to_screen(a + n)];
        painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5, color)));
        temp_dimension(painter, xf, a, s.point, None, None, half);
    }
    if !resp.clicked() {
        return;
    }
    let Some(a) = anchor else {
        state.interaction.anchor = Some(s.point);
        state.mep.chain = None;
        state.mep.rise = None;
        // Starting on a run of the network: the chain starts at its elevation
        // there, and an elevation set apart from it is reached by a vertical run first.
        let wanted = state.mep.offset.unwrap_or_else(|| default_run_offset(state.project(), run, system, Some(level)));
        if let Some(z) = joined_at(state, run, level, s.point, wanted, None) {
            state.mep.chain = Some(z);
            if state.mep.offset.is_some() && (z - wanted).abs() > 1e-3 {
                state.mep.rise = Some(wanted);
            }
        }
        return;
    };
    let level_ref = Some(Ref::Id(level.0));
    let create =
        |state: &mut AppState, start: DVec2, end: Option<DVec2>, offset: Option<f64>, end_offset: Option<f64>| {
            let circuits = state.mep.circuit.map(|id| Ref::Id(id.0)).into_iter().collect();
            match run {
                Run::Pipe => {
                    let command = cc_engine::commands::mep::PipeCreate {
                        start: start.to_array(),
                        end: end.map(|p| p.to_array()),
                        level: level_ref.clone(),
                        type_ref: Some(Ref::Id(type_id.0)),
                        system: state.mep.system.map(|id| Ref::Id(id.0)),
                        offset,
                        end_offset,
                        slope: state.mep.slope,
                    };
                    let out = crate::actions::run_command(state, command);
                    if let Some(id) = out.as_ref().and_then(|o| o["id"].as_u64()) {
                        crate::pipe_catalog_dialog::report_fittings(state, ElementId(id));
                    }
                    out
                }
                Run::Conduit => {
                    let command = cc_engine::commands::mep::ConduitCreate {
                        start: start.to_array(),
                        end: end.map(|p| p.to_array()),
                        level: level_ref.clone(),
                        type_ref: Some(Ref::Id(type_id.0)),
                        circuits,
                        offset,
                        end_offset,
                    };
                    crate::actions::run_command(state, command)
                }
                Run::Tray => {
                    let command = cc_engine::commands::cable_tray::CableTrayCreate {
                        start: start.to_array(),
                        end: end.map(|p| p.to_array()),
                        level: level_ref.clone(),
                        type_ref: Some(Ref::Id(type_id.0)),
                        circuits,
                        offset,
                        end_offset,
                    };
                    crate::actions::run_command(state, command)
                }
                Run::Conductor => {
                    let command = cc_engine::commands::lightning::LpsConductorCreate {
                        start: start.to_array(),
                        end: end.map(|p| p.to_array()),
                        level: level_ref.clone(),
                        type_ref: Some(Ref::Id(type_id.0)),
                        role: None,
                        offset,
                        end_offset,
                        system: state.mep.lightning.map(|id| Ref::Id(id.0)),
                    };
                    crate::actions::run_command(state, command)
                }
            }
        };
    let (before, depth) = (chain_at(state), state.session.doc.undo_depth());
    let select = |state: &mut AppState, out: &serde_json::Value| {
        if let Some(id) = out["id"].as_u64() {
            state.selection = BTreeSet::from([ElementId(id)]);
        }
    };
    if let (Some(to), Some(from)) = (state.mep.rise.take(), state.mep.chain)
        && (to - from).abs() > 1e-3
        && let Some(out) = create(state, a, None, Some(from), Some(to))
    {
        select(state, &out);
        state.mep.chain = Some(to);
    }
    if a.distance(s.point) > 0.01 {
        let offset = state.mep.chain.or(state.mep.offset);
        if let Some(out) = create(state, a, Some(s.point), offset, None) {
            select(state, &out);
            let end = out["params"]["end_offset"].as_f64();
            state.mep.chain = end;
            state.interaction.anchor = Some(s.point);
            // Ending on another run of the network at a different elevation:
            // a vertical run there joins the two.
            let id = out["id"].as_u64().map(ElementId);
            if let Some(e) = end
                && let Some(z) = joined_at(state, run, level, s.point, e, id)
                && (z - e).abs() > 1e-3
            {
                create(state, s.point, None, Some(e), Some(z));
            }
        }
    }
    chain_placed(state, before, depth);
}

/// Truss tool options, kept between uses.
#[derive(Debug, Clone, PartialEq)]
pub struct TrussOptions {
    pub shape: cc_core::truss::TrussShape,
    pub pattern: cc_core::truss::TrussPattern,
    /// Chord to chord (flat), or the rise (mono, gable), meters.
    pub height: f64,
    /// Number of panels; 0 picks about one per 1.5 m.
    pub panels: u32,
    pub copies: u32,
    /// Copy to copy, meters.
    pub spacing: f64,
}

impl Default for TrussOptions {
    fn default() -> Self {
        Self {
            shape: Default::default(),
            pattern: Default::default(),
            height: cc_core::truss::DEFAULT_HEIGHT,
            panels: 0,
            copies: 1,
            spacing: cc_core::truss::DEFAULT_SPACING,
        }
    }
}

/// The command the tool runs for a truss from `a` to `b`.
pub fn truss_command(
    o: &TrussOptions,
    material: cc_core::StructuralMaterial,
    level: LevelId,
    a: DVec2,
    b: DVec2,
) -> cc_engine::commands::framing::TrussCreate {
    // Auto panels on a gable: the engine's default is even already.
    let panels = (o.panels > 0).then(|| {
        if o.shape == cc_core::truss::TrussShape::Gable && !o.panels.is_multiple_of(2) {
            o.panels + 1
        } else {
            o.panels
        }
    });
    cc_engine::commands::framing::TrussCreate {
        start: a.to_array(),
        end: b.to_array(),
        height: o.height,
        panels,
        pattern: Some(o.pattern.code().into()),
        shape: Some(o.shape.code().into()),
        copies: Some(o.copies),
        spacing: Some(o.spacing),
        material: Some(material.code().into()),
        level: Some(Ref::Id(level.0)),
        ..Default::default()
    }
}

/// Two clicks: the ends of a truss, laid out with the options bar's values
/// and the Structure tab's material; the new truss is selected.
fn truss_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    material: cc_core::StructuralMaterial,
    xf: &Xf,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let crossings = grid_crossings(state.project());
    let anchor = state.interaction.anchor;
    let s = snap_at(state, Some(level), raw, anchor, &crossings, xf.scale, shift);
    draw_snap(painter, xf, s);
    if let Some(a) = anchor {
        painter.line_segment([xf.to_screen(a), xf.to_screen(s.point)], Stroke::new(1.5, PREVIEW));
        temp_dimension(painter, xf, a, s.point, None, None, 0.1);
    }
    if resp.clicked() {
        match anchor {
            None => state.interaction.anchor = Some(s.point),
            Some(a) if a.distance(s.point) >= *cc_core::truss::LENGTH.start() => {
                let command = truss_command(&state.truss, material, level, a, s.point);
                if let Some(out) = crate::actions::run_command(state, command)
                    && let Some(id) = out["id"].as_u64()
                {
                    state.selection = [ElementId(id)].into_iter().collect();
                }
                state.interaction.anchor = None;
            }
            _ => {}
        }
    }
}

/// Bracing tool options, kept between uses.
#[derive(Debug, Clone, PartialEq)]
pub struct BracingOptions {
    pub pattern: cc_core::bracing::BracingPattern,
    /// One storey, meters.
    pub height: f64,
    pub stories: u32,
    /// A diagonal rises toward the first click instead of the second.
    pub flip: bool,
    /// Diagonals change direction storey by storey.
    pub alternate: bool,
}

impl Default for BracingOptions {
    fn default() -> Self {
        Self {
            pattern: Default::default(),
            height: cc_core::bracing::DEFAULT_HEIGHT,
            stories: 1,
            flip: false,
            alternate: false,
        }
    }
}

/// The command the tool runs for a braced bay from `a` to `b`.
pub fn bracing_command(
    o: &BracingOptions,
    material: cc_core::StructuralMaterial,
    level: LevelId,
    a: DVec2,
    b: DVec2,
) -> cc_engine::commands::bracing::BracingCreate {
    cc_engine::commands::bracing::BracingCreate {
        start: Some(a.to_array()),
        end: Some(b.to_array()),
        pattern: Some(o.pattern.code().into()),
        height: Some(o.height),
        stories: Some(o.stories),
        flip: o.flip,
        alternate: o.alternate,
        material: Some(material.code().into()),
        level: Some(Ref::Id(level.0)),
        ..Default::default()
    }
}

/// Two clicks: the column axes of a bay, braced with the options bar's
/// values and the Structure tab's material; the new bracing is selected.
fn bracing_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    material: cc_core::StructuralMaterial,
    xf: &Xf,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let crossings = grid_crossings(state.project());
    let anchor = state.interaction.anchor;
    let s = snap_at(state, Some(level), raw, anchor, &crossings, xf.scale, shift);
    draw_snap(painter, xf, s);
    if let Some(a) = anchor {
        painter.line_segment([xf.to_screen(a), xf.to_screen(s.point)], Stroke::new(1.5, PREVIEW));
        temp_dimension(painter, xf, a, s.point, None, None, 0.1);
    }
    if resp.clicked() {
        match anchor {
            None => state.interaction.anchor = Some(s.point),
            Some(a) if a.distance(s.point) >= *cc_core::bracing::LENGTH.start() => {
                let command = bracing_command(&state.bracing, material, level, a, s.point);
                if let Some(out) = crate::actions::run_command(state, command)
                    && let Some(id) = out["id"].as_u64()
                {
                    state.selection = [ElementId(id)].into_iter().collect();
                }
                state.interaction.anchor = None;
            }
            _ => {}
        }
    }
}

/// The first foundation type of `kind`.
pub fn foundation_type(project: &Project, kind: cc_core::FoundationKind) -> Option<ElementTypeId> {
    project
        .types_of(Category::Foundation)
        .find(|t| matches!(t.data, cc_core::TypeData::Foundation { kind: k, .. } if k == kind))
        .map(|t| t.id)
}

/// Click to place a pad footing; Space turns it by 90°.
fn footing_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    // A strip type draws strips, as the wall tool draws walls.
    if is_strip(state.project(), type_id) {
        strip_tool(ui, resp, painter, state, level, type_id, xf);
        return;
    }
    if resp.hovered() && ui.input(|i| i.key_pressed(Key::Space)) {
        state.interaction.rotation = (state.interaction.rotation + 90.0).rem_euclid(360.0);
    }
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let s = snap_at(state, Some(level), raw, None, &grid_crossings(state.project()), xf.scale, shift);
    draw_snap(painter, xf, s);
    if let Some(cc_core::TypeData::Foundation { width, length, .. }) =
        state.project().element_type(type_id).map(|t| &t.data)
    {
        let outline: Vec<Pos2> = cc_geom::rect_outline(*width, *length, s.point, state.interaction.rotation)
            .iter()
            .map(|p| xf.to_screen(*p))
            .collect();
        painter.add(egui::Shape::closed_line(outline, Stroke::new(1.5, PREVIEW)));
    }
    if resp.clicked() {
        let command = cc_engine::commands::foundation::FootingCreate {
            position: s.point.to_array(),
            rotation: Some(state.interaction.rotation),
            level: Some(Ref::Id(level.0)),
            type_ref: Some(Ref::Id(type_id.0)),
            ..Default::default()
        };
        run_create(state, command);
    }
}

/// Whether `type_id` is a strip footing type.
/// The ends and the arc of an arc wall, arc beam or arc strip footing: what
/// the curvature handle of a selected element bends.
fn bendable(e: &cc_core::Element) -> Option<(DVec2, DVec2, cc_core::arc::Arc)> {
    match &e.kind {
        ElementKind::Wall(w) => Some((w.start, w.end, w.arc()?)),
        ElementKind::Beam(b) => Some((b.start, b.end, b.arc()?)),
        ElementKind::Foundation(f) => match &f.shape {
            cc_core::FoundationShape::Strip { start, end, .. } => Some((*start, *end, f.shape.arc()?)),
            _ => None,
        },
        _ => None,
    }
}

/// Give a wall, beam or strip footing a new bulge (the curvature handle's edit).
fn set_bulge(e: &mut cc_core::Element, to: f64) {
    match &mut e.kind {
        ElementKind::Wall(w) => w.bulge = to,
        ElementKind::Beam(b) => b.bulge = to,
        ElementKind::Foundation(f) => {
            if let cc_core::FoundationShape::Strip { bulge, .. } = &mut f.shape {
                *bulge = to;
            }
        }
        _ => {}
    }
}

pub fn is_strip(project: &Project, type_id: ElementTypeId) -> bool {
    matches!(
        project.element_type(type_id).map(|t| &t.data),
        Some(cc_core::TypeData::Foundation { kind: cc_core::FoundationKind::Strip, .. })
    )
}

/// Strip footings, drawn as walls are: a chain of straight strips, or in
/// arc mode the start, the end and then a point on the arc (or a typed radius).
fn strip_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let anchor = state.interaction.anchor;
    let crossings = grid_crossings(state.project());
    let s = snap_at(state, Some(level), raw, anchor, &crossings, xf.scale, shift);
    let mut p = s.point;
    draw_snap(painter, xf, s);
    let half = match state.project().element_type(type_id).map(|t| &t.data) {
        Some(cc_core::TypeData::Foundation { width, .. }) => width / 2.0,
        _ => 0.1,
    };
    let arc_end = state.interaction.points.first().copied().filter(|_| state.strip_arc);
    if let (Some(a), Some(b)) = (anchor, arc_end) {
        let radius = state.typed.length_value();
        let bulge = match radius {
            Some(r) => bulge_with_radius(a, b, p, r),
            None => cc_core::arc::Arc::bulge_through(a, p, b),
        };
        match bulge {
            Some(bulge) => arc_preview(painter, xf, a, b, bulge, 0.0, half),
            None => paint_wall_preview(painter, xf, a, b, 0.0, half),
        }
        let unit = format::unit_symbol(format::current().0.length.unit.symbol());
        let arc = bulge.and_then(|bulge| cc_core::arc::Arc::from_bulge(a, b, bulge));
        let text = match (radius, arc) {
            (Some(_), Some(arc)) => {
                format!("R {} {unit} \u{23ce}  {}", state.typed.length, format::length(arc.length()))
            }
            (Some(_), None) => format!("R {} {unit}  {}", state.typed.length, t!("msg-arc-radius-short")),
            (None, Some(arc)) => format!("R {}  {}", format::length(arc.radius), format::length(arc.length())),
            (None, None) => String::new(),
        };
        if !text.is_empty() {
            label(painter, xf.to_screen(p), text);
        }
        let enter = ui.input(|i| i.key_pressed(Key::Enter)) && radius.is_some();
        if resp.clicked() || enter {
            match bulge {
                Some(bulge) => {
                    let (before, depth) = (chain_at(state), state.session.doc.undo_depth());
                    create_strip(state, level, type_id, a, b, bulge);
                    state.interaction.anchor = Some(b);
                    state.interaction.points.clear();
                    state.typed.clear();
                    if let Some(arc) = cc_core::arc::Arc::from_bulge(a, b, bulge) {
                        state.interaction.prev_dir = Some(-arc.tangent(arc.length()));
                    }
                    chain_placed(state, before, depth);
                }
                None if radius.is_some() => state.message = t!("msg-arc-radius-short"),
                None => state.message = t!("msg-arc-collinear"),
            }
        }
        return;
    }
    if let Some(a) = anchor {
        if !state.typed.is_empty() {
            p = state.typed.apply(a, p, state.interaction.prev_dir);
        }
        if state.strip_arc {
            painter.line_segment([xf.to_screen(a), xf.to_screen(p)], Stroke::new(1.0, PREVIEW));
        } else {
            paint_wall_preview(painter, xf, a, p, 0.0, half);
        }
        temp_dimension(painter, xf, a, p, state.interaction.prev_dir, Some(&state.typed), half);
    }
    let enter = ui.input(|i| i.key_pressed(Key::Enter)) && !state.typed.is_empty();
    if resp.clicked() || enter {
        match anchor {
            None => state.interaction.anchor = Some(p),
            Some(a) if a.distance(p) > 0.01 && state.strip_arc => {
                // The end of the arc; the next click places a point on it.
                state.interaction.points = vec![p];
                state.message = t!("hint-wall-arc-point");
                state.typed.clear();
            }
            Some(a) if a.distance(p) > 0.01 => {
                let (before, depth) = (chain_at(state), state.session.doc.undo_depth());
                create_strip(state, level, type_id, a, p, 0.0);
                state.interaction.anchor = Some(p);
                state.interaction.prev_dir = Some(a - p);
                state.typed.clear();
                chain_placed(state, before, depth);
            }
            _ => {}
        }
    }
}

/// Create a strip footing from `a` to `b` (an arc when `bulge` is not 0).
fn create_strip(state: &mut AppState, level: LevelId, type_id: ElementTypeId, a: DVec2, b: DVec2, bulge: f64) {
    let command = cc_engine::commands::foundation::StripFootingCreate {
        start: a.to_array(),
        end: b.to_array(),
        bulge: (bulge != 0.0).then_some(bulge),
        level: Some(Ref::Id(level.0)),
        type_ref: Some(Ref::Id(type_id.0)),
        ..Default::default()
    };
    run_create(state, command);
}

/// Click to place a component; Space turns it by 90°.
fn component_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    if resp.hovered() && ui.input(|i| i.key_pressed(Key::Space)) {
        state.interaction.rotation = (state.interaction.rotation + 90.0).rem_euclid(360.0);
    }
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let s = snap_at(state, Some(level), raw, None, &[], xf.scale, shift);
    draw_snap(painter, xf, s);
    let rotation = state.interaction.rotation;
    if let Some(cc_core::TypeData::Component { def, .. }) = state.project().element_type(type_id).map(|t| &t.data) {
        let rot = DVec2::from_angle(rotation.to_radians());
        let (parts, _) = cc_geom::resolve_pieces(def, &Default::default(), &[]);
        for part in parts.iter().filter(|p| p.in_plan && !p.void) {
            let outline: Vec<Pos2> = part.footprint.iter().map(|p| xf.to_screen(s.point + rot.rotate(*p))).collect();
            painter.add(egui::Shape::closed_line(outline, Stroke::new(1.5, PREVIEW)));
        }
    }
    if resp.clicked() {
        let device = device_type(state.project(), type_id);
        if device == Some(cc_core::DeviceKind::Rack) {
            // A rack comes with the cabling its outlets are cabled to.
            let command = cc_engine::commands::cabling::RackPlace {
                position: s.point.to_array(),
                level: Some(Ref::Id(level.0)),
                rotation: Some(rotation),
                type_ref: Some(Ref::Id(type_id.0)),
                ..Default::default()
            };
            run_create(state, command);
            return;
        }
        let system = match device.map(|d| d.class()) {
            Some(cc_core::SystemClass::Circuit) => state.mep.circuit,
            Some(cc_core::SystemClass::Data) => state.mep.data,
            Some(cc_core::SystemClass::Lightning) => state.mep.lightning,
            _ => None,
        };
        let command = create::ComponentPlace {
            position: s.point.to_array(),
            type_ref: Ref::Id(type_id.0),
            rotation: Some(rotation),
            level: Some(Ref::Id(level.0)),
            base_offset: None,
            system: system.filter(|id| state.project().system(*id).is_some()).map(|s| Ref::Id(s.0)),
        };
        run_create(state, command);
    }
}

/// Intersections of grid lines, offered as snap points.
pub(crate) fn grid_crossings(project: &Project) -> Vec<DVec2> {
    let grids: Vec<(DVec2, DVec2)> = project
        .elements
        .values()
        .filter_map(|e| match &e.kind {
            ElementKind::Grid(g) => Some((g.start, g.end)),
            _ => None,
        })
        .collect();
    let mut points = Vec::new();
    for (i, &(a, b)) in grids.iter().enumerate() {
        for &(c, d) in grids.iter().skip(i + 1) {
            if let Some(t) = polygon::line_intersect(a, b - a, c, d - c)
                && (0.0..=1.0).contains(&t)
            {
                points.push(a + (b - a) * t);
            }
        }
    }
    points
}

/// A grid end being drawn or dragged lines up with the ends of the other
/// grids (`cc_core::grid::align_end`, within the snap distance): `s` moves
/// onto the bubble line of a parallel grid's end, drawn as a guide from that
/// end, unless it already sits on a model point or a crossing of guides.
/// `skip` is the grid being dragged.
fn align_grid_end(
    project: &Project,
    skip: Option<ElementId>,
    fixed: Option<DVec2>,
    raw: DVec2,
    s: Snap,
    scale: f64,
) -> Snap {
    if matches!(s.kind, SnapKind::Endpoint | SnapKind::Midpoint | SnapKind::Intersection) {
        return s;
    }
    let others: Vec<(DVec2, DVec2)> = project
        .elements
        .values()
        .filter(|e| Some(e.id) != skip)
        .filter_map(|e| match &e.kind {
            ElementKind::Grid(g) => Some((g.start, g.end)),
            _ => None,
        })
        .collect();
    match cc_core::grid::align_end(&others, fixed, raw, SNAP_PX / scale) {
        Some(a) => Snap { point: a.point, kind: SnapKind::Alignment, guides: [Some((a.reference, a.point)), None] },
        None => s,
    }
}

/// Two clicks: start and end of a beam. Its top is at the level above by default.
/// The command the beam tool runs for a beam from `a` to `b` (an arc with a `bulge`).
pub fn beam_command(level: LevelId, type_id: ElementTypeId, a: DVec2, b: DVec2, bulge: f64) -> create::BeamCreate {
    create::BeamCreate {
        start: a.to_array(),
        end: b.to_array(),
        level: Some(Ref::Id(level.0)),
        type_ref: Some(Ref::Id(type_id.0)),
        bulge: (bulge != 0.0).then_some(bulge),
        ..Default::default()
    }
}

fn beam_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let crossings = grid_crossings(state.project());
    let anchor = state.interaction.anchor;
    let s = snap_at(state, Some(level), raw, anchor, &crossings, xf.scale, shift);
    draw_snap(painter, xf, s);
    // As wide as the type's section (its profile turned in the type).
    let project = state.project();
    let section = project.element_type(type_id).and_then(|t| project.type_section(&t.data));
    let width = section.map(|s| s.outline.bbox()).map_or(0.15, |(lo, hi)| hi.x - lo.x);
    let width = if width.is_finite() && width > 0.0 { width } else { 0.15 };
    // Arc mode: the start, the end, then a point on the arc (or a typed radius).
    let arc_end = state.interaction.points.first().copied().filter(|_| state.beam_arc);
    if let (Some(a), Some(b)) = (anchor, arc_end) {
        let p = s.point;
        let radius = state.typed.length_value();
        let bulge = match radius {
            Some(r) => bulge_with_radius(a, b, p, r),
            None => cc_core::arc::Arc::bulge_through(a, p, b),
        };
        match bulge {
            Some(bulge) => arc_preview(painter, xf, a, b, bulge, 0.0, width / 2.0),
            None => paint_wall_preview(painter, xf, a, b, 0.0, width / 2.0),
        }
        if let Some(arc) = bulge.and_then(|bulge| cc_core::arc::Arc::from_bulge(a, b, bulge)) {
            label(
                painter,
                xf.to_screen(p),
                format!("R {}  {}", format::length(arc.radius), format::length(arc.length())),
            );
        }
        let enter = ui.input(|i| i.key_pressed(Key::Enter)) && radius.is_some();
        if resp.clicked() || enter {
            match bulge {
                Some(bulge) => {
                    let command = beam_command(level, type_id, a, b, bulge);
                    let (before, depth) = (chain_at(state), state.session.doc.undo_depth());
                    run_create(state, command);
                    state.interaction.anchor = Some(b);
                    state.interaction.points.clear();
                    state.typed.clear();
                    chain_placed(state, before, depth);
                }
                None if radius.is_some() => state.message = t!("msg-arc-radius-short"),
                None => state.message = t!("msg-arc-collinear"),
            }
        }
        return;
    }
    if let Some(a) = state.interaction.anchor {
        if state.beam_arc {
            painter.line_segment([xf.to_screen(a), xf.to_screen(s.point)], Stroke::new(1.0, PREVIEW));
        } else {
            let n = (s.point - a).normalize_or_zero().perp() * (width / 2.0);
            let pts =
                vec![xf.to_screen(a - n), xf.to_screen(s.point - n), xf.to_screen(s.point + n), xf.to_screen(a + n)];
            painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5, PREVIEW)));
        }
        temp_dimension(painter, xf, a, s.point, None, None, width / 2.0);
    }
    if resp.clicked() {
        match state.interaction.anchor {
            None => state.interaction.anchor = Some(s.point),
            Some(a) if a.distance(s.point) > 0.05 && state.beam_arc => {
                // The end of the arc; the next click places a point on it.
                state.interaction.points = vec![s.point];
                state.message = t!("hint-wall-arc-point");
                state.typed.clear();
            }
            Some(a) if a.distance(s.point) > 0.05 => {
                let command = beam_command(level, type_id, a, s.point, 0.0);
                let (before, depth) = (chain_at(state), state.session.doc.undo_depth());
                run_create(state, command);
                state.interaction.anchor = Some(s.point);
                chain_placed(state, before, depth);
            }
            _ => {}
        }
    }
}

/// Two clicks: the foot of the stair, then a point giving the direction of
/// its first flight; the shape comes from the options bar.
fn stair_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let s = snap_at(state, Some(level), raw, state.interaction.anchor, &[], xf.scale, shift);
    draw_snap(painter, xf, s);
    let project = state.project();
    let Some(cc_core::TypeData::Stair { width, max_riser, tread, rules, .. }) =
        project.element_type(type_id).map(|t| t.data.clone())
    else {
        return;
    };
    let height = match default_top(project, level) {
        cc_core::WallTop::Level { level: top, .. } => project.level_elevation(top) - project.level_elevation(level),
        cc_core::WallTop::Unconnected => 3.0,
    };
    let layout = state.stair_layout;
    if let Some(a) = state.interaction.anchor {
        let u = (s.point - a).normalize_or(DVec2::X);
        let g = cc_geom::stair::layout_stair(a, u, width, 0.0, height, max_riser, tread, &rules, layout);
        for step in &g.steps {
            let pts: Vec<_> = step.outline.iter().map(|p| xf.to_screen(*p)).collect();
            painter.add(egui::Shape::closed_line(pts, Stroke::new(1.0, PREVIEW)));
        }
        let end = g.walkline.last().map_or(a, |p| p.truncate());
        let text = if format::imperial() {
            t!("label-imp-stair", "risers" => g.risers, "run" => format::meters(g.run()))
        } else {
            t!("label-stair", "risers" => g.risers, "run" => format::meters(g.run()))
        };
        label(painter, xf.to_screen(end), text);
    }
    if resp.clicked() {
        match state.interaction.anchor {
            None => state.interaction.anchor = Some(s.point),
            Some(a) if a.distance(s.point) > 0.05 => {
                let d = s.point - a;
                let command =
                    crate::stair_ui::create_command(layout, a.to_array(), d.y.atan2(d.x).to_degrees(), level, type_id);
                run_create(state, command);
                state.interaction.anchor = None;
            }
            _ => {}
        }
    }
}

/// Two clicks: the foot of the ramp, then a point giving the direction of
/// its first flight; the shape comes from the options bar.
fn ramp_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let s = snap_at(state, Some(level), raw, state.interaction.anchor, &[], xf.scale, shift);
    draw_snap(painter, xf, s);
    let project = state.project();
    let Some(cc_core::TypeData::Ramp { width, rules, .. }) = project.element_type(type_id).map(|t| t.data.clone())
    else {
        return;
    };
    let height = match default_top(project, level) {
        cc_core::WallTop::Level { level: top, .. } => project.level_elevation(top) - project.level_elevation(level),
        cc_core::WallTop::Unconnected => 3.0,
    };
    let layout = state.ramp_layout;
    if let Some(a) = state.interaction.anchor {
        let u = (s.point - a).normalize_or(DVec2::X);
        let g = cc_geom::ramp::layout_ramp(a, u, width, 0.0, height, &rules, layout);
        for piece in &g.pieces {
            let pts: Vec<_> = piece.outline.iter().map(|p| xf.to_screen(*p)).collect();
            painter.add(egui::Shape::closed_line(pts, Stroke::new(1.0, PREVIEW)));
        }
        let end = g.walkline.last().map_or(a, |p| p.truncate());
        let text = if format::imperial() {
            t!("label-imp-ramp", "flights" => g.check.flights, "run" => format::meters(g.run()))
        } else {
            t!("label-ramp", "flights" => g.check.flights, "run" => format::meters(g.run()))
        };
        label(painter, xf.to_screen(end), text);
    }
    if resp.clicked() {
        match state.interaction.anchor {
            None => state.interaction.anchor = Some(s.point),
            Some(a) if a.distance(s.point) > 0.05 => {
                let d = s.point - a;
                let command =
                    crate::stair_ui::ramp_command(layout, a.to_array(), d.y.atan2(d.x).to_degrees(), level, type_id);
                run_create(state, command);
                state.interaction.anchor = None;
            }
            _ => {}
        }
    }
}

/// Click the points of a railing's or swept profile's path; Enter, a double
/// click or Finish ends it (`finish` makes the element). A `closed` path
/// previews its way back to the first point.
#[allow(clippy::too_many_arguments)]
fn path_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
    closed: bool,
    finish: fn(&mut AppState, LevelId, ElementTypeId),
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let last = state.interaction.points.last().copied();
    let s = snap_at(state, Some(level), raw, last, &state.interaction.points.clone(), xf.scale, shift);
    draw_snap(painter, xf, s);
    let pts: Vec<Pos2> =
        state.interaction.points.iter().map(|p| xf.to_screen(*p)).chain([xf.to_screen(s.point)]).collect();
    if pts.len() >= 3 && closed {
        painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5, PREVIEW)));
    } else if pts.len() >= 2 {
        painter.add(egui::Shape::line(pts, Stroke::new(1.5, PREVIEW)));
    }
    let done = resp.double_clicked() || ui.input(|i| i.key_pressed(Key::Enter));
    if resp.clicked() && !resp.double_clicked() {
        state.interaction.points.push(s.point);
    }
    if done {
        finish(state, level, type_id);
    }
}

/// Options of the railing tool: put railings on a stair or ramp picked in
/// the view instead of drawing a path.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RailingHostOptions {
    pub on: bool,
    /// Both sides of the host, not only the side nearest the click.
    pub both: bool,
}

/// Whether `id` is a stair or a ramp (an element railings can follow).
pub fn railing_host(state: &AppState, id: ElementId) -> bool {
    state.project().element(id).is_some_and(|e| matches!(e.kind, ElementKind::Stair(_) | ElementKind::Ramp(_)))
}

/// The railing tool picking a host: the stair or ramp under the pointer is
/// highlighted, and a click puts a railing on its side nearest the click
/// (or on both sides).
fn host_railing_tool(
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    type_id: ElementTypeId,
    xf: &Xf,
    drawing: &cc_views::Drawing2D,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let Some(host) = drawing.hit_test(raw, 6.0 / xf.scale).filter(|id| railing_host(state, *id)) else { return };
    let lit: std::collections::BTreeSet<ElementId> = [host].into_iter().collect();
    crate::modify::paint_ghost(painter, xf, drawing, &lit, &cc_core::PlanTransform::IDENTITY);
    if resp.clicked() {
        let command = cc_engine::commands::stair::StairRailingsAdd {
            id: host.0,
            side: state.railing_host.both.then(|| "both".to_string()),
            type_ref: Some(Ref::Id(type_id.0)),
            inset: None,
            near: Some(raw.to_array()),
        };
        crate::actions::run_command(state, command);
    }
}

/// The pipe under the pointer, or the pipe of a valve under it.
fn pipe_at(project: &Project, drawing: &cc_views::Drawing2D, p: DVec2, reach: f64) -> Option<ElementId> {
    let id = drawing.hit_test(p, reach)?;
    match &project.element(id)?.kind {
        ElementKind::Pipe(_) => Some(id),
        ElementKind::Valve(v) => project.valve_host(v).map(|(pipe, _)| pipe.id),
        _ => None,
    }
}

/// Click a pipe to place a valve of `type_id` there; the pipe lights up under the pointer.
fn valve_tool(
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    type_id: ElementTypeId,
    xf: &Xf,
    drawing: &cc_views::Drawing2D,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let Some(pipe) = pipe_at(state.project(), drawing, raw, 6.0 / xf.scale) else { return };
    let lit: BTreeSet<ElementId> = [pipe].into_iter().collect();
    crate::modify::paint_ghost(painter, xf, drawing, &lit, &cc_core::PlanTransform::IDENTITY);
    if resp.clicked() {
        let command = cc_engine::commands::valve::ValvePlace {
            pipe: pipe.0,
            point: Some(raw.to_array()),
            type_ref: Some(Ref::Id(type_id.0)),
            ..Default::default()
        };
        run_create(state, command);
    }
}

/// Options of the swept profile tool.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SweepOptions {
    /// Height of the path above the level.
    pub base_offset: f64,
    /// The path runs back to its first point.
    pub closed: bool,
    /// The profile on the right of the path.
    pub flip: bool,
}

/// Create the swept profile from the points clicked so far.
pub fn finish_sweep(state: &mut AppState, level: LevelId, type_id: ElementTypeId) {
    let mut path = std::mem::take(&mut state.interaction.points);
    path.dedup_by(|a, b| a.distance(*b) < 1e-3);
    let o = state.sweep;
    if path.len() >= if o.closed { 3 } else { 2 } {
        let command = cc_engine::commands::sweep::SweepCreate {
            path: path.iter().map(|p| p.to_array()).collect(),
            closed: o.closed,
            level: Some(Ref::Id(level.0)),
            type_ref: Some(Ref::Id(type_id.0)),
            base_offset: Some(o.base_offset),
            flip: o.flip,
            curves: None,
        };
        run_create(state, command);
    }
}

/// Create the railing from the points clicked so far.
pub fn finish_railing(state: &mut AppState, level: LevelId, type_id: ElementTypeId) {
    let mut path = std::mem::take(&mut state.interaction.points);
    path.dedup_by(|a, b| a.distance(*b) < 1e-3);
    if path.len() >= 2 {
        let command = create::RailingCreate {
            path: path.iter().map(|p| p.to_array()).collect(),
            level: Some(Ref::Id(level.0)),
            type_ref: Some(Ref::Id(type_id.0)),
            ..Default::default()
        };
        run_create(state, command);
    }
}

/// Click inside walls to create a room; the enclosed region under the cursor is previewed.
fn room_tool(
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    let Some(p) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let boundary = state.session.geom().room_at(state.project(), level, p, state.session.doc.creation_phase);
    if let Some(b) = &boundary {
        let pts: Vec<Pos2> = b.iter().map(|q| xf.to_screen(*q)).collect();
        crate::paint::fill_polygon(painter, pts.clone(), PREVIEW.gamma_multiply(0.18));
        painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5, PREVIEW)));
    }
    if resp.clicked() {
        if boundary.is_none() {
            state.message = t!("msg-room-not-enclosed");
            return;
        }
        let _ = type_id;
        let command = create::RoomCreate { point: p.to_array(), level: Some(Ref::Id(level.0)), ..Default::default() };
        run_create(state, command);
    }
}

/// Two clicks: start and end of a grid line.
fn grid_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    if state.grid_pick_walls {
        state.interaction.anchor = None;
        grid_pick_walls(resp, painter, state, level, xf);
        return;
    }
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let anchor = state.interaction.anchor;
    let s = snap_at(state, Some(level), raw, anchor, &[], xf.scale, shift);
    // The ends line up with the bubbles of the other grids.
    let s = align_grid_end(state.project(), None, anchor, raw, s, xf.scale);
    draw_snap(painter, xf, s);
    // A typed length (and angle) places the end along the cursor's direction (issue #158).
    let p = anchor.map_or(s.point, |a| typed_end(state, a, s.point));
    if let Some(a) = anchor {
        painter.add(egui::Shape::dashed_line(
            &[xf.to_screen(a), xf.to_screen(p)],
            Stroke::new(1.5, PREVIEW),
            10.0,
            4.0,
        ));
        temp_dimension(painter, xf, a, p, None, Some(&state.typed), 0.0);
        // The name the grid will get (the engine's default for `grid_create`).
        if a.distance(p) > 0.1 {
            let name = cc_core::grid::next_name(create::grids(state.project()), a, p);
            label(painter, xf.to_screen(p), format!("{} {name}", t!("tool-grid")));
        }
    }
    let enter = ui.input(|i| i.key_pressed(Key::Enter)) && !state.typed.is_empty();
    if resp.clicked() || enter {
        match state.interaction.anchor {
            None => state.interaction.anchor = Some(p),
            Some(a) if a.distance(p) > 0.1 => {
                let _ = type_id;
                let command = create::GridCreate {
                    start: a.to_array(),
                    end: p.to_array(),
                    level: Some(Ref::Id(level.0)),
                    ..Default::default()
                };
                run_create(state, command);
                state.interaction.anchor = None;
                state.typed.clear();
            }
            _ => {}
        }
    }
}

/// The grid tool's *Pick Walls* mode: a click on a wall runs `grid_from_walls`
/// on it, which puts a grid on its location line (issue #551).
fn grid_pick_walls(resp: &Response, painter: &Painter, state: &mut AppState, level: LevelId, xf: &Xf) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let project = state.project();
    let hovered = wall_under(project, state.session.geom(), level, raw, SNAP_PX / xf.scale)
        .and_then(|(id, _, _)| Some((id, project.element(id)?.as_wall()?)));
    let Some((wall_id, wall)) = hovered else {
        painter.circle_stroke(xf.to_screen(raw), 4.0, Stroke::new(1.0, Color32::GRAY));
        return;
    };
    if !wall.is_curved() {
        // The grid the click makes: the location line, 1 m past each end (the command's default).
        let dir = (wall.end - wall.start).normalize_or_zero();
        let (a, b) = (wall.start - dir, wall.end + dir);
        let line = [xf.to_screen(a), xf.to_screen(b)];
        painter.extend(egui::Shape::dashed_line(&line, Stroke::new(1.5, PREVIEW), 10.0, 4.0));
        let name = cc_core::grid::next_name(create::grids(project), a, b);
        label(painter, xf.to_screen(raw), format!("{} {name}", t!("tool-grid")));
    }
    if resp.clicked() {
        let command =
            create::GridFromWalls { walls: vec![wall_id.0], level: Some(Ref::Id(level.0)), ..Default::default() };
        let Some(out) = crate::actions::run_command(state, command) else { return };
        let ids: std::collections::BTreeSet<ElementId> =
            out["ids"].as_array().into_iter().flatten().filter_map(|v| v.as_u64()).map(ElementId).collect();
        if ids.is_empty() {
            state.message = t!("msg-grid-on-wall");
        } else {
            state.selection = ids;
        }
    }
}

/// Room separation lines: two clicks (or a typed length) draw a line that
/// bounds rooms; the next one starts where the last ended, so a chain
/// closes a space, until Esc.
fn room_separator_tool(ui: &Ui, resp: &Response, painter: &Painter, state: &mut AppState, level: LevelId, xf: &Xf) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let anchor = state.interaction.anchor;
    let s = snap_at(state, Some(level), raw, anchor, &[], xf.scale, shift);
    draw_snap(painter, xf, s);
    let p = anchor.map_or(s.point, |a| typed_end(state, a, s.point));
    if let Some(a) = anchor {
        painter.line_segment([xf.to_screen(a), xf.to_screen(p)], Stroke::new(1.5, PREVIEW));
        temp_dimension(painter, xf, a, p, None, Some(&state.typed), 0.0);
    }
    let enter = ui.input(|i| i.key_pressed(Key::Enter)) && !state.typed.is_empty();
    if resp.clicked() || enter {
        match state.interaction.anchor {
            None => state.interaction.anchor = Some(p),
            Some(a) if a.distance(p) > 0.01 => {
                let command = create::RoomSeparatorCreate {
                    start: a.to_array(),
                    end: p.to_array(),
                    level: Some(Ref::Id(level.0)),
                };
                run_create(state, command);
                state.interaction.anchor = Some(p);
                state.typed.clear();
            }
            _ => {}
        }
    }
}

/// The end of a segment from `a` towards the cursor point `p`: at the
/// typed length and angle (from the X axis), if any were typed.
fn typed_end(state: &AppState, a: DVec2, p: DVec2) -> DVec2 {
    if state.typed.is_empty() { p } else { state.typed.apply(a, p, None) }
}

/// Measure between two references: two clicks snapped to the view's
/// linework; the result (the engine's `measure`) stays until the next click.
fn measure_tool(ui: &Ui, resp: &Response, painter: &Painter, state: &mut AppState, xf: &Xf, drawing: &Drawing2D) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    // The view's own linework (not its underlay or its hatches).
    let ends: Vec<DVec2> = drawing.snap_lines().into_iter().flat_map(|(a, b)| [a, b]).collect();
    let points = state.interaction.points.clone();
    let anchor = match points.as_slice() {
        [a] => Some(*a),
        _ => None,
    };
    let s = snap_at(state, None, raw, anchor, &ends, xf.scale, shift);
    draw_snap(painter, xf, s);
    let tol = 6.0 / xf.scale;
    let stroke = Stroke::new(1.5, PREVIEW);
    match points.as_slice() {
        [a] => {
            painter.line_segment([xf.to_screen(*a), xf.to_screen(s.point)], stroke);
            label(painter, xf.to_screen(s.point), format::length(a.distance(s.point)));
            if resp.clicked() {
                let line_a = state.interaction.targets_lines.first().copied();
                let line_b = line_at(drawing, s.point, tol);
                let command = cc_engine::commands::query::Measure {
                    a: a.to_array(),
                    b: s.point.to_array(),
                    line_a: line_a.map(|(p, q)| [p.to_array(), q.to_array()]),
                    line_b: line_b.map(|(p, q)| [p.to_array(), q.to_array()]),
                };
                if let Some(out) = crate::actions::run_command(state, command) {
                    let num = |k: &str| out[k].as_f64().unwrap_or(0.0);
                    let mut text = t!(
                        "msg-measure",
                        "distance" => format::length(num("distance")),
                        "dx" => format::length(num("dx").abs()),
                        "dy" => format::length(num("dy").abs()),
                        "angle" => format!("{:.2}°", num("angle"))
                    );
                    if let Some(between) = out["between_lines"].as_f64() {
                        text.push_str(&t!("msg-measure-lines", "distance" => format::length(between)));
                    }
                    state.message = text;
                }
                state.interaction.points.push(s.point);
            }
        }
        [a, b, ..] => {
            // The last measurement stays on screen until the next pick.
            painter.line_segment([xf.to_screen(*a), xf.to_screen(*b)], stroke);
            label(painter, xf.to_screen((*a + *b) / 2.0), format::length(a.distance(*b)));
            if resp.clicked() {
                state.interaction.points = vec![s.point];
                state.interaction.targets_lines = line_at(drawing, s.point, tol).into_iter().collect();
            }
        }
        [] => {
            if resp.clicked() {
                state.interaction.points.push(s.point);
                state.interaction.targets_lines = line_at(drawing, s.point, tol).into_iter().collect();
            }
        }
    }
}

/// Three clicks: the two measured points, then the position of the dimension line.
#[allow(clippy::too_many_arguments)]
fn dimension_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    view: &View,
    (type_id, mode): (ElementTypeId, DimensionMode),
    xf: &Xf,
    drawing: &Drawing2D,
) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let scale = view.scale.max(1);
    let style = cc_views::dimension_type(state.project(), type_id).1;
    let tol = 6.0 / xf.scale;
    let points = state.interaction.points.clone();
    let place = |state: &mut AppState, dim: cc_core::Dimension| {
        // The engine places it; its ends follow the elements they were placed on.
        let (kind, direction, vertex) = match dim.kind {
            DimensionKind::Aligned => ("aligned", None, None),
            DimensionKind::Linear { dir } => {
                ("linear", Some(if dir.x.abs() >= dir.y.abs() { "horizontal" } else { "vertical" }), None)
            }
            DimensionKind::Ordinate { dir } => {
                ("ordinate", Some(if dir.x.abs() >= dir.y.abs() { "horizontal" } else { "vertical" }), None)
            }
            DimensionKind::Angular { vertex, .. } => ("angular", None, Some(vertex.to_array())),
            DimensionKind::Radial => ("radial", None, None),
            DimensionKind::Diameter => ("diameter", None, None),
        };
        let command = cc_engine::commands::annotate::DimensionCreate {
            view: cc_engine::Ref::Id(dim.view.0),
            a: dim.a.to_array(),
            b: dim.b.to_array(),
            kind: Some(kind.to_string()),
            offset: Some(dim.offset),
            vertex,
            direction: direction.map(str::to_string),
            type_ref: Some(cc_engine::Ref::Id(type_id.0)),
        };
        match state.session.run(command) {
            Ok(out) => {
                if let Some(id) = out["id"].as_u64() {
                    state.selection = std::collections::BTreeSet::from([ElementId(id)]);
                }
            }
            Err(e) => state.message = e.message,
        }
        state.interaction.points.clear();
    };
    let dim = |a: DVec2, b: DVec2, offset: f64, kind: DimensionKind| cc_core::Dimension {
        view: view.id,
        a,
        b,
        offset,
        kind,
        refs: Default::default(),
        locked: None,
    };
    match mode {
        DimensionMode::Aligned | DimensionMode::Linear | DimensionMode::Ordinate => {
            let shift = ui.input(|i| i.modifiers.shift);
            // Snap to the visible linework of the view (not its underlay or its hatches).
            let ends: Vec<DVec2> = drawing.snap_lines().into_iter().flat_map(|(a, b)| [a, b]).collect();
            let linear = mode != DimensionMode::Aligned;
            // Ordinate dimensions always continue from their origin.
            let ordinate = mode == DimensionMode::Ordinate;
            let continuous = state.dim_continuous || ordinate;
            // A chain of another view or mode, or with Single chosen, ends.
            if state
                .interaction
                .dim_chain
                .is_some_and(|c| c.view != view.id || c.linear != linear || c.ordinate != ordinate)
                || !continuous
            {
                state.interaction.dim_chain = None;
            }
            if let Some(chain) = state.interaction.dim_chain {
                // Each click adds the next dimension of the chain, on its line.
                if ui.input(|i| i.key_pressed(Key::Enter)) || resp.secondary_clicked() {
                    state.interaction.dim_chain = None;
                    return;
                }
                let s = snap_at(state, None, raw, Some(chain.last), &ends, xf.scale, shift);
                draw_snap(painter, xf, s);
                let offset = (chain.line - chain.last).dot(chain.dir.perp());
                let next = if ordinate {
                    cc_core::dim_line::ordinate(view.id, &[chain.last, s.point], chain.dir, offset)
                } else {
                    cc_core::dim_line::chain(view.id, &[chain.last, s.point], chain.dir, offset, !linear)
                };
                match next.and_then(|dims| dims.into_iter().next()) {
                    Some(d) => {
                        paint_dimension(painter, xf, &d, scale, &style);
                        if resp.clicked() && place_chain(state, type_id, &chain, s.point, offset) && !ordinate {
                            state.interaction.dim_chain = Some(DimChain { last: s.point, ..chain });
                        }
                    }
                    None if resp.clicked() => state.message = t!("msg-dimension-zero"),
                    None => {}
                }
                return;
            }
            let anchor = points.last().copied();
            let s = snap_at(state, None, raw, anchor, &ends, xf.scale, shift);
            match points.as_slice() {
                [] => {
                    draw_snap(painter, xf, s);
                    if resp.clicked() {
                        state.interaction.points.push(s.point);
                    }
                }
                [a] => {
                    draw_snap(painter, xf, s);
                    painter.line_segment([xf.to_screen(*a), xf.to_screen(s.point)], Stroke::new(1.5, PREVIEW));
                    label(painter, xf.to_screen(s.point), format::meters(a.distance(s.point)));
                    if resp.clicked() && a.distance(s.point) > 1e-3 {
                        state.interaction.points.push(s.point);
                    }
                }
                [a, b, ..] => {
                    let kind = match mode {
                        DimensionMode::Linear => DimensionKind::Linear { dir: linear_direction(*a, *b, raw) },
                        DimensionMode::Ordinate => DimensionKind::Ordinate { dir: linear_direction(*a, *b, raw) },
                        _ => DimensionKind::Aligned,
                    };
                    let d = dim(*a, *b, 0.0, kind);
                    let dir = d.direction().unwrap_or(DVec2::X);
                    let d = cc_core::Dimension { offset: (raw - *a).dot(dir.perp()), ..d };
                    // The line lines up with the line of a parallel dimension nearby.
                    let others: Vec<cc_core::Dimension> = state
                        .project()
                        .elements
                        .values()
                        .filter_map(|e| match &e.kind {
                            ElementKind::Dimension(o) if o.view == view.id => Some((**o).clone()),
                            _ => None,
                        })
                        .collect();
                    let d = match cc_core::dim_line::align(&d, &others, SNAP_PX / xf.scale) {
                        Some(line) => {
                            draw_line_guide(painter, xf, line.reference, line.point);
                            cc_core::Dimension { offset: line.offset, ..d }
                        }
                        None => d,
                    };
                    paint_dimension(painter, xf, &d, scale, &style);
                    if resp.clicked() {
                        if d.value() > 1e-6 && continuous {
                            // The first dimension of a chain.
                            let line = *a + dir.perp() * d.offset;
                            let chain = DimChain { view: view.id, last: *a, dir, line, linear, ordinate };
                            if place_chain(state, type_id, &chain, *b, d.offset) {
                                let last = if ordinate { *a } else { *b };
                                state.interaction.dim_chain = Some(DimChain { last, ..chain });
                            }
                            state.interaction.points.clear();
                        } else if d.value() > 1e-6 {
                            place(state, d);
                        } else {
                            state.message = t!("msg-dimension-zero");
                        }
                    }
                }
            }
        }
        DimensionMode::Angular => {
            let hovered = line_at(drawing, raw, tol);
            if let Some((p, q)) = hovered
                && points.len() < 4
            {
                painter.line_segment([xf.to_screen(p), xf.to_screen(q)], Stroke::new(2.5, PREVIEW));
            }
            // points: [pick on line 1, its other end, pick on line 2, its other end].
            match points.as_slice() {
                [p1, q1, p2, q2] => {
                    let Some(vertex) = line_intersection(*p1, *q1, *p2, *q2) else {
                        state.interaction.points.clear();
                        state.message = t!("msg-lines-parallel");
                        return;
                    };
                    // The quadrant holding the cursor picks the rays.
                    let ray = |p: DVec2, q: DVec2, pick: DVec2| {
                        let dir = (q - p).normalize_or(DVec2::X);
                        let toward = if (raw - vertex).dot(dir) >= 0.0 { dir } else { -dir };
                        vertex + toward * (pick - vertex).length().max(1e-3)
                    };
                    let d = dim(
                        ray(*p1, *q1, *p1),
                        ray(*p2, *q2, *p2),
                        (raw - vertex).length(),
                        DimensionKind::Angular { vertex, rays: Default::default() },
                    );
                    paint_dimension(painter, xf, &d, scale, &style);
                    if resp.clicked() && d.value() > 1e-6 {
                        place(state, d);
                    }
                }
                _ => {
                    if resp.clicked() {
                        match hovered {
                            Some((p, q)) => {
                                let pick = closest_on_segment(p, q, raw);
                                let other = if pick.distance(p) > pick.distance(q) { p } else { q };
                                state.interaction.points.extend([pick, other]);
                                if state.interaction.points.len() == 2 {
                                    state.message = t!("hint-dim-angular-second");
                                }
                            }
                            None => state.message = t!("hint-dim-angular"),
                        }
                    }
                }
            }
        }
        DimensionMode::Radial | DimensionMode::Diameter => {
            let picked = match points.as_slice() {
                [center, rim] => Some((*center, center.distance(*rim))),
                _ => arc_at(drawing, raw, tol),
            };
            let Some((center, r)) = picked else {
                if resp.clicked() {
                    state.message = t!("msg-pick-arc");
                }
                return;
            };
            let b = center + (raw - center).normalize_or(DVec2::X) * r;
            let kind = if mode == DimensionMode::Radial { DimensionKind::Radial } else { DimensionKind::Diameter };
            let d = dim(center, b, 0.0, kind);
            if points.is_empty() {
                painter.circle_stroke(xf.to_screen(center), (r * xf.scale) as f32, Stroke::new(2.5, PREVIEW));
            }
            paint_dimension(painter, xf, &d, scale, &style);
            if resp.clicked() {
                if points.is_empty() {
                    // Keep the arc while the leader is placed.
                    state.interaction.points = vec![center, b];
                    state.message = t!("hint-dim-radial-place");
                } else {
                    place(state, d);
                }
            }
        }
    }
}

/// Horizontal or vertical measuring direction for a linear dimension from
/// `a` to `b`, by where the cursor places the line: above or below the
/// points' box measures horizontally, beside it vertically.
pub(crate) fn linear_direction(a: DVec2, b: DVec2, cursor: DVec2) -> DVec2 {
    let (lo, hi) = (a.min(b), a.max(b));
    let outside = |v: f64, lo: f64, hi: f64| (lo - v).max(v - hi).max(0.0);
    let (ox, oy) = (outside(cursor.x, lo.x, hi.x), outside(cursor.y, lo.y, hi.y));
    let horizontal = if ox == oy { (b - a).x.abs() >= (b - a).y.abs() } else { oy > ox };
    if horizontal { DVec2::X } else { DVec2::Y }
}

/// Place the next dimension of `chain`, from its last point (or origin) to
/// `to`, with its line at `offset` from that point (`dimension_chain_create`
/// or `dimension_ordinate_create`); selects it. False (with the error
/// shown) when it was refused.
fn place_chain(state: &mut AppState, type_id: ElementTypeId, chain: &DimChain, to: DVec2, offset: f64) -> bool {
    let dir = chain.dir;
    let axis = if dir.x.abs() >= dir.y.abs() { "horizontal" } else { "vertical" };
    let points = vec![chain.last.to_array(), to.to_array()];
    let view = Ref::Id(chain.view.0);
    let type_ref = Some(Ref::Id(type_id.0));
    let result = if chain.ordinate {
        state.session.run(cc_engine::commands::annotate::DimensionOrdinateCreate {
            view,
            points,
            offset: Some(offset),
            direction: Some(axis.to_string()),
            angle: None,
            type_ref,
        })
    } else {
        state.session.run(cc_engine::commands::annotate::DimensionChainCreate {
            view,
            points,
            kind: Some(if chain.linear { "linear" } else { "aligned" }.to_string()),
            offset: Some(offset),
            direction: chain.linear.then(|| axis.to_string()),
            angle: (!chain.linear).then(|| dir.y.atan2(dir.x).to_degrees()),
            type_ref,
        })
    };
    match result {
        Ok(out) => {
            let ids = out["ids"].as_array().map(|ids| ids.iter().filter_map(|id| id.as_u64()).map(ElementId));
            state.selection = ids.into_iter().flatten().collect();
            true
        }
        Err(e) => {
            state.message = e.message;
            false
        }
    }
}

/// The dashed guide from the end of another dimension's line to the line
/// being placed on it.
fn draw_line_guide(painter: &Painter, xf: &Xf, reference: DVec2, point: DVec2) {
    let (a, b) = (xf.to_screen(reference), xf.to_screen(point));
    let stroke = Stroke::new(1.0, TEMP_DIM.gamma_multiply(0.7));
    if a.distance(b) > 1.0 {
        painter.extend(egui::Shape::dashed_line(&[a, b], stroke, 6.0, 4.0));
    }
    painter.circle_stroke(a, 3.0, Stroke::new(1.0, TEMP_DIM));
}

/// Paint a dimension being placed, as it will be drawn.
fn paint_dimension(
    painter: &Painter,
    xf: &Xf,
    d: &cc_core::Dimension,
    scale: u32,
    style: &cc_core::dim_style::DimensionStyle,
) {
    let Some(layout) = cc_views::dimension_layout(d, scale, style) else { return };
    let stroke = Stroke::new(1.25, PREVIEW);
    for (a, b, _) in &layout.lines {
        painter.line_segment([xf.to_screen(*a), xf.to_screen(*b)], stroke);
    }
    // The type's marks, in the preview color.
    let mut marks = Drawing2D::default();
    cc_views::draw_marks(&mut marks, &layout, style, scale, None);
    for prim in &marks.prims {
        match prim {
            cc_views::Prim::Line { a, b, .. } => {
                painter.line_segment([xf.to_screen(*a), xf.to_screen(*b)], stroke);
            }
            cc_views::Prim::Fill { pts, .. } => {
                let pts = pts.iter().map(|p| xf.to_screen(*p)).collect();
                painter.add(egui::Shape::convex_polygon(pts, PREVIEW, Stroke::NONE));
            }
            _ => {}
        }
    }
    let up = DVec2::from_angle(layout.text_angle).perp();
    let at = xf.to_screen(layout.text_pos + up * (2.0 * scale as f64 / 1000.0));
    dim_text(painter, at, layout.text, -layout.text_angle as f32, true);
}

/// The linework segment (of an element) nearest to `p` within `tol`.
pub(crate) fn line_at(drawing: &Drawing2D, p: DVec2, tol: f64) -> Option<(DVec2, DVec2)> {
    drawing
        .prims
        .iter()
        .filter_map(|prim| match prim {
            cc_views::Prim::Line { a, b, element: Some(_), .. } => Some((*a, *b)),
            _ => None,
        })
        .map(|(a, b)| (closest_on_segment(a, b, p).distance(p), (a, b)))
        .filter(|(d, _)| *d <= tol)
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .map(|(_, l)| l)
}

/// Whether `p` lies on the segment `a`-`b` within `tol`.
pub(crate) fn point_on_segment(a: DVec2, b: DVec2, p: DVec2, tol: f64) -> bool {
    closest_on_segment(a, b, p).distance(p) <= tol
}

fn closest_on_segment(a: DVec2, b: DVec2, p: DVec2) -> DVec2 {
    let ab = b - a;
    let t = if ab.length_squared() > 1e-18 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    a + ab * t
}

/// Intersection of the infinite lines `p1`-`q1` and `p2`-`q2` (`None` when parallel).
fn line_intersection(p1: DVec2, q1: DVec2, p2: DVec2, q2: DVec2) -> Option<DVec2> {
    let (d1, d2) = (q1 - p1, q2 - p2);
    let den = d1.perp_dot(d2);
    if den.abs() < 1e-12 * d1.length() * d2.length() {
        return None;
    }
    Some(p1 + d1 * ((p2 - p1).perp_dot(d2) / den))
}

/// An arc or circle drawn as a chain of short segments near `p`: its
/// center and radius. Needs four consecutive points of one element on a
/// common circle (corners of straight linework do not qualify).
pub(crate) fn arc_at(drawing: &Drawing2D, p: DVec2, tol: f64) -> Option<(DVec2, f64)> {
    let (hit, element) = drawing
        .prims
        .iter()
        .filter_map(|prim| match prim {
            cc_views::Prim::Line { a, b, element: Some(e), .. } => Some(((*a, *b), *e)),
            _ => None,
        })
        .map(|(l, e)| (closest_on_segment(l.0, l.1, p).distance(p), l, e))
        .filter(|(d, _, _)| *d <= tol)
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .map(|(_, l, e)| (l, e))?;
    let segments: Vec<(DVec2, DVec2)> = drawing
        .prims
        .iter()
        .filter_map(|prim| match prim {
            cc_views::Prim::Line { a, b, element: Some(e), .. } if *e == element => Some((*a, *b)),
            _ => None,
        })
        .collect();
    let eps = 1e-6;
    // The far end of a segment touching `at`, other than `not`.
    let next = |at: DVec2, not: DVec2| {
        segments.iter().find_map(|(a, b)| {
            if a.distance(at) < eps && b.distance(not) > eps {
                Some(*b)
            } else if b.distance(at) < eps && a.distance(not) > eps {
                Some(*a)
            } else {
                None
            }
        })
    };
    let (a, b) = hit;
    let mut chain = vec![a, b];
    if let Some(c) = next(b, a) {
        chain.push(c);
        if let Some(d) = next(c, b) {
            chain.push(d);
        }
    }
    if chain.len() < 4
        && let Some(z) = next(a, b)
    {
        chain.insert(0, z);
        if chain.len() < 4
            && let Some(y) = next(z, a)
        {
            chain.insert(0, y);
        }
    }
    if chain.len() < 4 {
        return None;
    }
    let center = circumcenter(chain[0], chain[1], chain[2])?;
    let r = center.distance(chain[0]);
    // Short segments of a real arc, all on the circle.
    let on_circle = chain.iter().all(|q| (q.distance(center) - r).abs() <= 1e-3 * r.max(1e-3));
    let short = chain.windows(2).all(|w| w[0].distance(w[1]) < r);
    (on_circle && short && r.is_finite() && r > 1e-6).then_some((center, r))
}

fn circumcenter(a: DVec2, b: DVec2, c: DVec2) -> Option<DVec2> {
    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
    if d.abs() < 1e-12 {
        return None;
    }
    let (a2, b2, c2) = (a.length_squared(), b.length_squared(), c.length_squared());
    Some(DVec2::new(
        (a2 * (b.y - c.y) + b2 * (c.y - a.y) + c2 * (a.y - b.y)) / d,
        (a2 * (c.x - b.x) + b2 * (a.x - c.x) + c2 * (b.x - a.x)) / d,
    ))
}

fn wall_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    // Space swaps the sides of the walls drawn next (the body goes to the other side of the line).
    if resp.hovered() && ui.input(|i| i.key_pressed(Key::Space)) {
        state.interaction.wall_flip = !state.interaction.wall_flip;
        state.message = t!("msg-wall-side-flipped");
    }
    if state.wall_mode == WallMode::Spline {
        spline_wall_tool(ui, resp, painter, state, level, type_id, xf);
        return;
    }
    let arc_mode = state.wall_mode == WallMode::Arc;
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let anchor = state.interaction.anchor;
    let s = snap_at(state, Some(level), raw, anchor, &[], xf.scale, shift);
    let mut p = s.point;
    draw_snap(painter, xf, s);

    let (center, half) = wall_body(state, type_id);
    // Arc mode: after the start and the end, the third point is on the arc,
    // or a typed radius gives the arc on the cursor's side.
    let arc_end = state.interaction.points.first().copied().filter(|_| arc_mode);
    if let (Some(a), Some(b)) = (anchor, arc_end) {
        let radius = state.typed.length_value();
        let bulge = match radius {
            Some(r) => bulge_with_radius(a, b, p, r),
            None => cc_core::arc::Arc::bulge_through(a, p, b),
        };
        match bulge {
            Some(bulge) => arc_preview(painter, xf, a, b, bulge, center, half),
            None => paint_wall_preview(painter, xf, a, b, center, half),
        }
        let unit = format::unit_symbol(format::current().0.length.unit.symbol());
        let arc = bulge.and_then(|bulge| cc_core::arc::Arc::from_bulge(a, b, bulge));
        let text = match (radius, arc) {
            (Some(_), Some(arc)) => {
                format!("R {} {unit} \u{23ce}  {}", state.typed.length, format::length(arc.length()))
            }
            (Some(_), None) => format!("R {} {unit}  {}", state.typed.length, t!("msg-arc-radius-short")),
            (None, Some(arc)) => format!("R {}  {}", format::length(arc.radius), format::length(arc.length())),
            (None, None) => String::new(),
        };
        if !text.is_empty() {
            label(painter, xf.to_screen(p), text);
        }
        let enter = ui.input(|i| i.key_pressed(Key::Enter)) && radius.is_some();
        if resp.clicked() || enter {
            match bulge {
                Some(bulge) => {
                    let (before, depth) = (chain_at(state), state.session.doc.undo_depth());
                    create_wall(state, level, type_id, a, b, bulge);
                    state.interaction.anchor = Some(b);
                    state.interaction.points.clear();
                    state.typed.clear();
                    // The next wall starts along the arc's tangent at its end.
                    if let Some(arc) = cc_core::arc::Arc::from_bulge(a, b, bulge) {
                        state.interaction.prev_dir = Some(-arc.tangent(arc.length()));
                    }
                    chain_placed(state, before, depth);
                }
                None if radius.is_some() => state.message = t!("msg-arc-radius-short"),
                None => state.message = t!("msg-arc-collinear"),
            }
        }
        return;
    }
    if let Some(a) = anchor {
        if !state.typed.is_empty() {
            p = state.typed.apply(a, p, state.interaction.prev_dir);
        }
        if arc_mode {
            painter.line_segment([xf.to_screen(a), xf.to_screen(p)], Stroke::new(1.0, PREVIEW));
        } else {
            paint_wall_preview(painter, xf, a, p, center, half);
        }
        let side = (center + half).max(0.0);
        temp_dimension(painter, xf, a, p, state.interaction.prev_dir, Some(&state.typed), side);
    }

    let enter = ui.input(|i| i.key_pressed(Key::Enter)) && !state.typed.is_empty();
    if resp.clicked() || enter {
        match anchor {
            None => state.interaction.anchor = Some(p),
            Some(a) if a.distance(p) > 0.01 && arc_mode => {
                // The end of the arc; the next click places a point on it.
                state.interaction.points = vec![p];
                state.message = t!("hint-wall-arc-point");
                state.typed.clear();
            }
            Some(a) if a.distance(p) > 0.01 => place_wall_segment(state, level, type_id, a, p),
            _ => {}
        }
    }
}

/// The wall tool's straight wall from the chain's anchor `a` to `p`, in a
/// plan or a 3D view: made through `wall_create`, and the chain goes on from `p`.
pub(crate) fn place_wall_segment(state: &mut AppState, level: LevelId, type_id: ElementTypeId, a: DVec2, p: DVec2) {
    let (before, depth) = (chain_at(state), state.session.doc.undo_depth());
    create_wall(state, level, type_id, a, p, 0.0);
    state.interaction.anchor = Some(p);
    // The next wall's angle is measured from this one (as an interior angle).
    state.interaction.prev_dir = Some(a - p);
    state.typed.clear();
    chain_placed(state, before, depth);
}

/// Where the body of the walls the tool draws lies: its centerline across
/// from the drawn location line (to its left; to its right for a flipped
/// wall, which runs the other way), and half its thickness.
pub(crate) fn wall_body(state: &AppState, type_id: ElementTypeId) -> (f64, f64) {
    let ty = state.project().element_type(type_id);
    let half = ty.map_or(0.075, |t| t.thickness() * 0.5);
    let center = -ty.map_or(0.0, |t| t.location_offset(state.wall_location_line));
    let center = if state.interaction.wall_flip { -center } else { center };
    (center, half)
}

/// The arc of `radius` from `a` to `b` on the side of `p`: of the shorter and
/// the longer arc, the one whose middle is nearer `p`.
fn bulge_with_radius(a: DVec2, b: DVec2, p: DVec2, radius: f64) -> Option<f64> {
    use cc_core::arc::Arc;
    // A counter-clockwise arc bulges to the right of a → b.
    let ccw = (b - a).perp_dot(p - a) < 0.0;
    let gap = |bulge: &f64| {
        Arc::from_bulge(a, b, *bulge).map_or(f64::INFINITY, |arc| arc.point(arc.length() * 0.5).distance(p))
    };
    [false, true]
        .into_iter()
        .filter_map(|major| Arc::bulge_radius(a, b, radius, ccw, major))
        .min_by(|x, y| gap(x).total_cmp(&gap(y)))
}

/// What the wall tool draws.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WallMode {
    /// Straight walls from point to point.
    #[default]
    Line,
    /// Arcs: the start, the end, then a point on the arc.
    Arc,
    /// A smooth curve through the points clicked (see [`cc_core::wall_spline`]).
    Spline,
    /// Four walls from two opposite corners.
    Rect,
    /// A regular polygon by its center and a corner.
    Polygon,
    /// A regular polygon by its center and the middle of a side.
    PolygonOut,
    /// Two half-circle walls by the center and a point on the circle.
    Circle,
    /// An arc by its center, start and end.
    ArcCenter,
    /// An arc tangent to the free end of a wall.
    ArcTangent,
    /// Spline walls along an ellipse: its center, an axis end, the other axis.
    Ellipse,
    /// An arc wall rounding the corner of two straight walls.
    Fillet,
    /// Walls along picked lines (detail lines and grids).
    PickLines,
}

impl WallMode {
    /// The sketch tool that draws the shape modes (see [`crate::wall_draw_ui`]).
    pub fn shape(self) -> Option<crate::sketch_mode::Draw> {
        use crate::sketch_mode::Draw;
        Some(match self {
            WallMode::Rect => Draw::Rect,
            WallMode::Polygon => Draw::Polygon,
            WallMode::PolygonOut => Draw::PolygonOut,
            WallMode::Circle => Draw::Circle,
            WallMode::ArcCenter => Draw::ArcCenter,
            WallMode::ArcTangent => Draw::ArcTangent,
            WallMode::Ellipse => Draw::Ellipse,
            _ => return None,
        })
    }
}

/// The wall tool's Spline mode: each click adds a point the wall passes
/// through; a click on the last point again (a double-click), Enter or
/// Esc (see [`spline_wall_escape`]) makes the wall. While drawing, the preview shows the wall's faces, or
/// why the curve makes no wall (marked where it happens); then the wall
/// is not made and the reason goes to the status bar.
fn spline_wall_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    let picks = state.interaction.points.clone();
    let enter = ui.input(|i| i.key_pressed(Key::Enter));
    // Enter with nothing typed ends the wall where it is.
    if enter && state.typed.is_empty() && !picks.is_empty() {
        finish_spline_wall(state, level, type_id);
        return;
    }
    let line = state.wall_location_line;
    for q in &picks {
        painter.circle_stroke(xf.to_screen(*q), 3.0, Stroke::new(1.2, PREVIEW));
    }
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else {
        spline_wall_preview(painter, xf, state.project(), type_id, line, &spline_fit(state, picks.clone()));
        return;
    };
    let shift = ui.input(|i| i.modifiers.shift);
    let last = picks.last().copied();
    let s = snap_at(state, Some(level), raw, last, &picks, xf.scale, shift);
    draw_snap(painter, xf, s);
    let mut p = s.point;
    if let Some(a) = last
        && !state.typed.is_empty()
    {
        p = state.typed.apply(a, p, state.interaction.prev_dir);
        temp_dimension(painter, xf, a, p, state.interaction.prev_dir, Some(&state.typed), 0.0);
    }
    // A click on the last point again ends the wall (a double-click does).
    let on_last = picks.len() >= 2 && last.is_some_and(|l| xf.to_screen(l).distance(xf.to_screen(p)) <= 6.0);
    let mut fit = picks.clone();
    if !on_last {
        fit.push(p);
    }
    match spline_wall_preview(painter, xf, state.project(), type_id, line, &spline_fit(state, fit.clone())) {
        Some(Ok(length)) => label(painter, xf.to_screen(p), format::length(length)),
        Some(Err(e)) => label(painter, xf.to_screen(p), crate::i18n::tr(e.key())),
        None => {}
    }
    let click = resp.clicked() || (enter && !state.typed.is_empty());
    if !click {
        return;
    }
    if on_last || (resp.double_clicked() && picks.len() >= 2) {
        finish_spline_wall(state, level, type_id);
    } else if picks.len() <= cc_core::wall_spline::MAX_SEGMENTS && last.is_none_or(|l| l.distance(p) > 1e-3) {
        if let Some(a) = last {
            state.interaction.prev_dir = Some(a - p);
        }
        state.interaction.points.push(p);
        state.typed.clear();
    }
}

/// The spline wall through `fit` previewed: its location line and faces,
/// or the curve in the warning color with the trouble marked. Its length,
/// or why it makes no wall; `None` before two points.
fn spline_wall_preview(
    painter: &Painter,
    xf: &Xf,
    project: &Project,
    type_id: ElementTypeId,
    line: cc_core::LocationLine,
    fit: &[DVec2],
) -> Option<Result<f64, cc_core::wall_spline::SplineError>> {
    if fit.len() < 2 {
        return None;
    }
    let spline = cc_core::wall_spline::WallSpline::through(fit);
    Some(paint_wall_spline(painter, xf, project, type_id, line, spline.as_ref(), fit))
}

/// The type, location line and curve of spline wall `id`.
fn spline_wall_of(
    project: &Project,
    id: ElementId,
) -> Option<(ElementTypeId, cc_core::LocationLine, cc_core::wall_spline::WallSpline)> {
    let e = project.element(id)?;
    let w = e.as_wall()?;
    Some((e.type_id, w.location_line, w.spline.clone()?))
}

/// A spline wall of type `type_id` drawn on `line` along `spline`: its
/// location line and faces, or, when it makes no wall, the curve (else the
/// `fallback` polyline) in the warning color with the trouble marked. Its
/// length, or why it makes no wall.
fn paint_wall_spline(
    painter: &Painter,
    xf: &Xf,
    project: &Project,
    type_id: ElementTypeId,
    line: cc_core::LocationLine,
    spline: Option<&cc_core::wall_spline::WallSpline>,
    fallback: &[DVec2],
) -> Result<f64, cc_core::wall_spline::SplineError> {
    use cc_core::wall_spline::SplineError;
    let polyline = |pts: &[DVec2], stroke: Stroke| {
        painter.add(egui::Shape::line(pts.iter().map(|q| xf.to_screen(*q)).collect(), stroke));
    };
    let checked = spline.ok_or(SplineError::Points).and_then(|s| project.check_wall_spline(type_id, line, s));
    match checked {
        Ok(path) => {
            polyline(path.points(), Stroke::new(1.0, PREVIEW));
            let (left, right) = project.wall_faces(type_id, line);
            for v in [left, right] {
                polyline(&path.face(v), Stroke::new(1.5, PREVIEW));
            }
            Ok(path.length())
        }
        Err(e) => {
            let warn = crate::theme::PALETTE.danger;
            match spline.and_then(|s| s.path()) {
                Some(path) => polyline(path.points(), Stroke::new(1.5, warn)),
                None => polyline(fallback, Stroke::new(1.5, warn)),
            }
            if let Some(q) = e.point() {
                painter.circle_stroke(xf.to_screen(q), 7.0, Stroke::new(2.0, warn));
            }
            Err(e)
        }
    }
}

/// Esc while a spline wall is being drawn ends it where it is, as it ends
/// a chain of straight walls (issue #401): the wall through the points
/// clicked is made. A curve that makes no wall is dropped with the reason
/// in the status bar; a single point is left to the caller to drop.
/// Returns whether it did, so the next Esc leaves the tool.
pub fn spline_wall_escape(state: &mut AppState) -> bool {
    let Tool::Wall { type_id } = state.tool else { return false };
    if state.wall_mode != WallMode::Spline || state.interaction.points.len() < 2 {
        return false;
    }
    let Some(level) = state.active_level() else { return false };
    finish_spline_wall(state, level, type_id);
    state.interaction = Default::default();
    true
}

/// Make the spline wall through the points clicked, or say why not (the
/// points stay, to be changed).
fn finish_spline_wall(state: &mut AppState, level: LevelId, type_id: ElementTypeId) {
    use cc_core::wall_spline::{SplineError, WallSpline};
    let fit = spline_fit(state, state.interaction.points.clone());
    let (Some(&a), Some(&b)) = (fit.first(), fit.last()) else { return };
    if fit.len() < 2 {
        state.message = t!("msg-wall-spline-two-points");
        return;
    }
    let line = state.wall_location_line;
    let spline = WallSpline::through(&fit).ok_or(SplineError::Points);
    if let Err(e) = spline.and_then(|s| state.project().check_wall_spline(type_id, line, &s)) {
        state.message = crate::i18n::tr(e.key());
        return;
    }
    let (before, depth) = (chain_at(state), state.session.doc.undo_depth());
    let through = fit.get(1..fit.len() - 1).unwrap_or_default().iter().map(|q| q.to_array()).collect();
    let command = create::WallCreate { through: Some(through), ..wall_command(state, level, type_id, a, b) };
    if run_create(state, command).is_some() {
        state.interaction.points.clear();
        state.interaction.prev_dir = None;
        state.typed.clear();
        chain_placed(state, before, depth);
    }
}

/// Create a wall from `a` to `b` (an arc when `bulge` is not 0) with the
/// tool options; a flipped one (Space) runs from `b` to `a`, the same line
/// walked the other way.
fn create_wall(state: &mut AppState, level: LevelId, type_id: ElementTypeId, a: DVec2, b: DVec2, bulge: f64) {
    let (a, b, bulge) = if state.interaction.wall_flip { (b, a, -bulge) } else { (a, b, bulge) };
    let command =
        create::WallCreate { bulge: (bulge != 0.0).then_some(bulge), ..wall_command(state, level, type_id, a, b) };
    run_create(state, command);
}

/// The points a spline wall passes through, from its start: those clicked,
/// backwards for a flipped wall (Space).
fn spline_fit(state: &AppState, mut fit: Vec<DVec2>) -> Vec<DVec2> {
    if state.interaction.wall_flip {
        fit.reverse();
    }
    fit
}

/// The command for a straight wall from `a` to `b` with the tool options.
fn wall_command(state: &AppState, level: LevelId, type_id: ElementTypeId, a: DVec2, b: DVec2) -> create::WallCreate {
    let location_line =
        serde_json::to_value(state.wall_location_line).ok().and_then(|v| v.as_str().map(str::to_string));
    create::WallCreate {
        start: a.to_array(),
        end: b.to_array(),
        level: Some(Ref::Id(level.0)),
        type_ref: Some(Ref::Id(type_id.0)),
        height: Some(state.wall_height),
        top_level: state.wall_top_level.map(|l| Ref::Id(l.0)),
        location_line,
        ..Default::default()
    }
}

/// Preview of a straight wall drawn from `a` to `b`: its location line and
/// faces, `half` either side of its centerline `center` to the left of the line.
fn paint_wall_preview(painter: &Painter, xf: &Xf, a: DVec2, b: DVec2, center: f64, half: f64) {
    let left = (b - a).normalize_or_zero().perp();
    let stroke = Stroke::new(1.5, PREVIEW);
    painter.line_segment([xf.to_screen(a), xf.to_screen(b)], Stroke::new(1.0, PREVIEW));
    for v in [center + half, center - half] {
        let n = left * v;
        painter.line_segment([xf.to_screen(a + n), xf.to_screen(b + n)], stroke);
    }
}

/// Preview of an arc wall drawn from `a` to `b` with `bulge`: its location
/// line and faces, as in [`paint_wall_preview`].
pub(crate) fn arc_preview(painter: &Painter, xf: &Xf, a: DVec2, b: DVec2, bulge: f64, center: f64, half: f64) {
    let Some(arc) = cc_core::arc::Arc::from_bulge(a, b, bulge) else {
        paint_wall_preview(painter, xf, a, b, center, half);
        return;
    };
    for (v, width) in [(0.0, 1.0), (center + half, 1.5), (center - half, 1.5)] {
        if arc.radius_at(v) <= 0.0 {
            continue;
        }
        let pts: Vec<Pos2> =
            arc.points(0.0, arc.length(), v, cc_core::arc::ARC_STEP).into_iter().map(|q| xf.to_screen(q)).collect();
        painter.add(egui::Shape::line(pts, Stroke::new(width, PREVIEW)));
    }
}

/// Nearest wall on `level` to `raw`: (wall, u along wall, signed v).
fn wall_under(
    project: &Project,
    geom: &ModelGeometry,
    level: LevelId,
    raw: DVec2,
    slack: f64,
) -> Option<(ElementId, f64, f64)> {
    geom.walls
        .values()
        .filter(|g| project.element(g.element).is_some_and(|e| e.level == level))
        .filter_map(|g| {
            let (u, v) = g.local(raw);
            (u >= 0.0 && u <= g.length && v.abs() <= g.half + slack).then_some((g.element, u, v, v.abs()))
        })
        .min_by(|a, b| a.3.total_cmp(&b.3))
        .map(|(id, u, v, _)| (id, u, v))
}

/// Whether the hosted tool of `category` takes a sill in the options bar
/// (windows, niches and wall openings; doors stand on the floor).
pub(crate) fn takes_sill(category: Category) -> bool {
    matches!(category, Category::Window | Category::Niche | Category::WallOpening)
}

/// The sills the options bar accepts, meters: those niche types may have,
/// which `window_create` and `niche_create` both take.
pub(crate) const SILL_RANGE: std::ops::RangeInclusive<f64> =
    cc_engine::commands::niche::SILL.0..=cc_engine::commands::niche::SILL.1;

/// The sill the hosted tool places an opening of type `ty` at: the options
/// bar's `chosen` one for windows and niches (issue #304), else the type's.
pub(crate) fn hosted_sill(chosen: Option<f64>, category: Category, ty: &cc_core::ElementType) -> f64 {
    match chosen.filter(|v| v.is_finite() && takes_sill(category)) {
        Some(v) => v.clamp(*SILL_RANGE.start(), *SILL_RANGE.end()),
        None => ty.default_sill(),
    }
}

#[allow(clippy::too_many_arguments)]
fn hosted_tool(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    category: Category,
    type_id: ElementTypeId,
    xf: &Xf,
) {
    if ui.input(|i| i.key_pressed(Key::Space)) {
        state.interaction.flip_hand = !state.interaction.flip_hand;
    }
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let project = &state.session.doc.project;
    let Some(ty) = project.element_type(type_id) else { return };
    let Some((width, _)) = ty.opening_size() else { return };
    let sill = hosted_sill(state.hosted_sill, category, ty);
    // Some reach off the wall, to aim at marks of a drawing beside it (issue #251).
    let Some((host, u, v)) = wall_under(project, state.session.geom(), level, raw, 30.0 / xf.scale) else {
        painter.circle_stroke(xf.to_screen(raw), 4.0, Stroke::new(1.0, Color32::GRAY));
        return;
    };
    // Spline walls host nothing yet: say so rather than preview a refusal.
    if project.element(host).and_then(|e| e.as_wall()).is_some_and(|w| w.spline.is_some()) {
        painter.circle_stroke(xf.to_screen(raw), 4.0, Stroke::new(1.0, Color32::GRAY));
        label(painter, xf.to_screen(raw), t!("msg-spline-wall-hosts"));
        if resp.clicked() {
            state.message = t!("msg-spline-wall-hosts");
        }
        return;
    }
    let r = SNAP_PX / xf.scale;
    let features = cad_snap(state, raw, width * 0.5 + 2.0 * r);
    let Some(g) = state.session.geom().walls.get(&host) else { return };
    let Some(placed) = crate::opening_place::place(g, width, (u, v), &features, r, &state.typed) else {
        label(painter, xf.to_screen(raw), t!("msg-wall-too-short"));
        return;
    };
    let offset = placed.offset;
    let flip_facing = v < 0.0;
    let side = if flip_facing { -1.0 } else { 1.0 };
    crate::opening_place::paint_dimensions(painter, xf, g, offset, side, &state.typed);
    if let Some(s) = placed.snapped {
        let at = match s.part {
            crate::opening_place::Part::Center => offset,
            crate::opening_place::Part::StartEdge => offset - width * 0.5,
            crate::opening_place::Part::EndEdge => offset + width * 0.5,
        };
        let line = [xf.to_screen(s.point), xf.to_screen(g.world(at, 0.0))];
        painter.extend(egui::Shape::dashed_line(&line, Stroke::new(1.0, TEMP_DIM), 4.0, 3.0));
        draw_snap(painter, xf, Snap::plain(s.point, true));
    }
    let (u0, u1) = (offset - width * 0.5, offset + width * 0.5);
    let rect = g.outline((u0, u1), (u0, u1));
    let pts: Vec<Pos2> = rect.iter().map(|p| xf.to_screen(*p)).collect();
    painter.add(egui::Shape::closed_line(pts, Stroke::new(2.0, PREVIEW)));
    if category == Category::Door {
        let hinge_u = if state.interaction.flip_hand { u1 } else { u0 };
        let hinge = g.world(hinge_u, side * g.half);
        let normal = g.normal_at(offset);
        painter.line_segment(
            [xf.to_screen(hinge), xf.to_screen(hinge + normal * side * width)],
            Stroke::new(1.5, PREVIEW),
        );
    }
    if placed.outside {
        label(painter, xf.to_screen(raw), t!("msg-opening-past-wall-end"));
    }

    // A click, or Enter after a typed distance (issue #250).
    let enter = ui.input(|i| i.key_pressed(Key::Enter)) && !state.typed.is_empty();
    if resp.clicked() || enter {
        if placed.outside {
            state.message = t!("msg-opening-past-wall-end");
            return;
        }
        let flip_hand = state.interaction.flip_hand;
        state.typed.clear();
        create_opening(state, category, type_id, host, offset, sill, flip_facing, flip_hand);
    }
}

/// Create a door, window or niche of `type_id` in wall `host`, centered
/// `offset` along it, through the same commands in every view.
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_opening(
    state: &mut AppState,
    category: Category,
    type_id: ElementTypeId,
    host: ElementId,
    offset: f64,
    sill: f64,
    flip_facing: bool,
    flip_hand: bool,
) {
    let args = create::HostedArgs {
        wall: Some(host.0),
        offset: Some(offset),
        sill: Some(sill),
        type_ref: Some(Ref::Id(type_id.0)),
        flip_facing: Some(flip_facing),
        flip_hand: Some(flip_hand),
        point: None,
    };
    match category {
        Category::Door => run_create(state, create::DoorCreate { args }),
        // A niche has no hand; it is in the face clicked.
        Category::Niche => run_create(
            state,
            cc_engine::commands::niche::NicheCreate {
                wall: args.wall,
                offset: args.offset,
                point: None,
                sill: args.sill,
                type_ref: args.type_ref,
                flip_facing: args.flip_facing,
            },
        ),
        // A wall opening has no hand or facing: a hole through the wall.
        Category::WallOpening => run_create(
            state,
            cc_engine::commands::wall_opening::WallOpeningCreate {
                wall: args.wall,
                offset: args.offset,
                point: None,
                sill: args.sill,
                type_ref: args.type_ref,
                ..Default::default()
            },
        ),
        _ => run_create(state, create::WindowCreate { args }),
    };
}

/// Add the sketched outline `pts` as an opening of `roof` (refused, with a
/// message, when it is not inside the roof or overlaps another opening).
/// Add the sketched opening `pts` to the roof or floor `host`.
pub fn add_opening(state: &mut AppState, host: ElementId, pts: Vec<DVec2>) {
    if pts.len() < 3 || polygon::area(&pts) < 1e-4 {
        state.message = t!("msg-sketch-invalid");
        return;
    }
    let floor = matches!(state.project().element(host).map(|e| &e.kind), Some(ElementKind::Floor(_)));
    let added = if floor {
        let outline = pts.iter().map(|p| [p.x, p.y]).collect();
        crate::actions::run_command(state, create::FloorOpeningAdd { id: host.0, outline }).is_some()
    } else {
        crate::engine_edit::element(state, host, None, |e| {
            if let ElementKind::Roof(r) = &mut e.kind {
                r.holes.push(pts);
            }
        })
    };
    state.interaction.points.clear();
    if added {
        state.set_tool(Tool::Select);
        state.selection = BTreeSet::from([host]);
    }
}

/// Points of an outline sketched with clicks: closing it (a click on the
/// first point, or Enter) returns them.
fn sketch_input(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    level: LevelId,
    xf: &Xf,
) -> Option<Vec<DVec2>> {
    if ui.input(|i| i.key_pressed(Key::Backspace)) && state.typed.is_empty() {
        state.interaction.points.pop();
    }
    let finish_key = ui.input(|i| i.key_pressed(Key::Enter));
    let pts = state.interaction.points.clone();
    let stroke = Stroke::new(1.8, Color32::from_rgb(200, 40, 160));
    for w in pts.windows(2) {
        painter.line_segment([xf.to_screen(w[0]), xf.to_screen(w[1])], stroke);
    }
    let mut point = None;
    if let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) {
        let shift = ui.input(|i| i.modifiers.shift);
        let s = snap_at(state, Some(level), raw, pts.last().copied(), &pts, xf.scale, shift);
        draw_snap(painter, xf, s);
        if let Some(last) = pts.last() {
            painter.line_segment([xf.to_screen(*last), xf.to_screen(s.point)], Stroke::new(1.0, PREVIEW));
            let previous = pts.len().checked_sub(2).and_then(|i| pts.get(i)).map(|q| *q - *last);
            temp_dimension(painter, xf, *last, s.point, previous, None, 0.0);
        }
        if pts.len() >= 2 {
            painter.extend(egui::Shape::dashed_line(
                &[xf.to_screen(s.point), xf.to_screen(pts[0])],
                Stroke::new(1.0, PREVIEW),
                5.0,
                4.0,
            ));
        }
        point = Some(s.point);
    }
    if finish_key && pts.len() >= 3 {
        return Some(pts);
    }
    if resp.clicked()
        && let Some(p) = point
    {
        if pts.len() >= 3 && p.distance(pts[0]) * xf.scale < SNAP_PX {
            return Some(pts);
        } else if pts.last().is_none_or(|l| l.distance(p) > 1e-3) {
            state.interaction.points.push(p);
        }
    }
    None
}

fn section_tool(ui: &Ui, resp: &Response, painter: &Painter, state: &mut AppState, level: Option<LevelId>, xf: &Xf) {
    let Some(raw) = resp.hover_pos().map(|p| xf.to_world(p)) else { return };
    let shift = ui.input(|i| i.modifiers.shift);
    let s = snap_at(state, level, raw, state.interaction.anchor, &[], xf.scale, shift);
    draw_snap(painter, xf, s);
    if let Some(a) = state.interaction.anchor {
        let stroke = Stroke::new(1.5, PREVIEW);
        painter.line_segment([xf.to_screen(a), xf.to_screen(s.point)], stroke);
        let look = -(s.point - a).normalize_or_zero().perp();
        let mid = (a + s.point) * 0.5;
        painter.arrow(xf.to_screen(mid), (xf.to_screen(mid + look) - xf.to_screen(mid)).normalized() * 30.0, stroke);
    }
    if resp.clicked() {
        match state.interaction.anchor {
            None => state.interaction.anchor = Some(s.point),
            Some(a) if a.distance(s.point) > 0.1 => {
                let end = s.point;
                let command = views::ViewCreate {
                    kind: "section".into(),
                    start: Some(a.to_array()),
                    end: Some(end.to_array()),
                    ..Default::default()
                };
                let Some(id) = crate::actions::run_command(state, command).and_then(|o| o["id"].as_u64()) else {
                    return;
                };
                let id = ViewId(id);
                state.set_tool(Tool::Select);
                state.open_view(id);
            }
            _ => {}
        }
    }
}

/// Resize cursor along a screen direction (end handles stretch along the element).
fn resize_cursor(dir: egui::Vec2) -> egui::CursorIcon {
    // Fold the angle into [0°, 180°): screen y points down.
    let angle = dir.y.atan2(dir.x).to_degrees().rem_euclid(180.0);
    match angle {
        a if !(22.5..157.5).contains(&a) => egui::CursorIcon::ResizeHorizontal,
        a if a < 67.5 => egui::CursorIcon::ResizeNwSe,
        a if a < 112.5 => egui::CursorIcon::ResizeVertical,
        _ => egui::CursorIcon::ResizeNeSw,
    }
}

/// The outline of a tag's box around `center`, turned `rotation` radians.
fn tag_outline(painter: &Painter, xf: &Xf, tag: &cc_views::TagHandle, center: DVec2, rotation: f64) {
    let turned = cc_views::TagHandle { rotation, ..*tag };
    let pts: Vec<Pos2> = turned.corners_at(center).iter().map(|p| xf.to_screen(*p)).collect();
    painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5, PREVIEW)));
}

/// The angle a tag turned about `center` toward `p` takes, degrees: whole
/// degrees, or steps of 15 with `shift`.
fn tag_angle(center: DVec2, p: DVec2, shift: bool) -> f64 {
    let d = p - center;
    let deg = d.y.atan2(d.x).to_degrees();
    let step = if shift { 15.0 } else { 1.0 };
    ((deg / step).round() * step).rem_euclid(360.0)
}

/// Seconds the pointer rests on an end grip before its label shows.
const GRIP_TIP_DELAY: f64 = 1.5;

/// Whether the pointer has been on the end grip `grip` (the element, its
/// start) for [`GRIP_TIP_DELAY`]; leaving it or moving to another starts over.
pub(crate) fn rested_on_grip<G: Copy + PartialEq + Send + Sync + 'static>(ui: &Ui, grip: Option<G>) -> bool {
    let key = egui::Id::new(("end_grip_hovered_since", std::any::TypeId::of::<G>()));
    let Some(grip) = grip else {
        ui.data_mut(|d| d.remove::<(G, f64)>(key));
        return false;
    };
    let now = ui.input(|i| i.time);
    let since = match ui.data(|d| d.get_temp::<(G, f64)>(key)) {
        Some((g, since)) if g == grip => since,
        _ => {
            ui.data_mut(|d| d.insert_temp(key, (grip, now)));
            now
        }
    };
    let left = GRIP_TIP_DELAY - (now - since);
    if left > 0.0 {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
    }
    left <= 0.0
}

/// Whether `pos` (screen) is on an end grip of a selected element.
pub(crate) fn near_grip(state: &AppState, xf: &Xf, pos: Pos2) -> bool {
    state.selection.iter().take(50).filter_map(|id| state.project().element(*id)).any(|e| {
        cc_core::wall_ops::line_of(e).is_some_and(|(a, b)| [a, b].iter().any(|p| xf.to_screen(*p).distance(pos) <= 8.0))
    })
}

/// Distance from the tag's box to the grip that turns it, screen points.
const ROTATE_GRIP_GAP: f64 = 14.0;

/// Tags, grid bubbles and elevation markers under the Select tool: tags of
/// plans (and the grip that turns the tag of the element selected alone)
/// and the markers of elevations in floor plans are dragged to a new spot,
/// the bubbles of grids in plans, elevations and sections; a right click on
/// a tag or a bubble offers to hide or reset it. Every change runs
/// `tag_set` or `mark_move`. Returns `true` when it took the pointer (a
/// click on a tag still selects its element).
fn annotation_handles(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    movable: bool,
    xf: &Xf,
    drawing: &Drawing2D,
) -> bool {
    use cc_engine::commands::tags::{FittingTagSet, TagSet};
    let Some(view_id) = state.active_view else { return false };
    let Some(view) = state.project().view(view_id) else { return false };
    let floor_plan = matches!(view.kind, ViewKind::FloorPlan { .. });
    let projected = cc_core::view_mark::MarkKind::of_view(&view.kind).is_some();
    let (tags_ok, bubbles_ok, marks_ok) = (movable, movable || projected, movable && floor_plan);
    let levels_ok = cc_core::level_head::shows_levels(&view.kind);
    let sections_ok = marks_ok
        || (cc_core::view_mark::is_upright(&view.kind) && state.tool == Tool::Select && state.sketch.is_none());
    let shift = ui.input(|i| i.modifiers.shift);
    let raw = resp.hover_pos().map(|p| xf.to_world(p));
    let tag_set = |id: cc_core::ElementId| TagSet { view: Ref::Id(view_id.0), ids: vec![id.0], ..Default::default() };
    let fitting_set = |key: String| FittingTagSet { view: Ref::Id(view_id.0), keys: vec![key], ..Default::default() };

    // A drag under way: its preview, and the change when it ends.
    let end = raw.or(state.cursor);
    let stopped = resp.drag_stopped();
    match state.interaction.drag.clone() {
        Some(Drag::Tag { tag, start }) => {
            if let Some(raw) = raw {
                tag_outline(painter, xf, &tag, tag.center + (raw - start), tag.rotation);
            }
            if stopped {
                state.interaction.drag = None;
                if let Some(p) = end
                    && p.distance(start) > 1e-6
                {
                    let delta = Some((p - start).to_array());
                    crate::actions::run_command(state, TagSet { delta, ..tag_set(tag.element) });
                }
            }
            return true;
        }
        Some(Drag::FittingTag { tag, start }) => {
            if let Some(raw) = raw {
                tag_outline(painter, xf, &tag.tag, tag.tag.center + (raw - start), tag.tag.rotation);
            }
            if stopped {
                state.interaction.drag = None;
                if let Some(p) = end
                    && p.distance(start) > 1e-6
                {
                    let delta = Some((p - start).to_array());
                    crate::actions::run_command(state, FittingTagSet { delta, ..fitting_set(tag.key) });
                }
            }
            return true;
        }
        Some(Drag::TagRotate { tag }) => {
            if let Some(raw) = raw {
                let deg = tag_angle(tag.center, raw, shift);
                tag_outline(painter, xf, &tag, tag.center, deg.to_radians());
                label(painter, xf.to_screen(raw), format!("{deg:.0}°"));
            }
            if stopped {
                state.interaction.drag = None;
                if let Some(p) = end {
                    let rotation = Some(Some(tag_angle(tag.center, p, shift)));
                    crate::actions::run_command(state, TagSet { rotation, ..tag_set(tag.element) });
                }
            }
            return true;
        }
        Some(Drag::Bubble { bubble, start }) => {
            if let Some(raw) = raw {
                let c = xf.to_screen(bubble.center + (raw - start));
                painter.circle_stroke(c, (bubble.radius * xf.scale) as f32, Stroke::new(1.5, PREVIEW));
            }
            if stopped {
                state.interaction.drag = None;
                if let Some(p) = end
                    && p.distance(start) > 1e-6
                {
                    let delta = p - start;
                    let command = if bubble.start {
                        TagSet {
                            start_offset: Some(Some((bubble.offset + delta).to_array())),
                            ..tag_set(bubble.element)
                        }
                    } else {
                        TagSet { delta: Some(delta.to_array()), ..tag_set(bubble.element) }
                    };
                    crate::actions::run_command(state, command);
                }
            }
            return true;
        }
        Some(Drag::LevelHead { level, head, kink, start }) => {
            let held = (view_id, level, head, kink);
            let alone = ui.input(|i| i.modifiers.shift || i.modifiers.alt);
            crate::level_head_ui::drag(painter, xf, state, drawing, held, start, (raw, end), (stopped, alone));
            return true;
        }
        Some(Drag::LevelEnd { grip, start }) => {
            let alone = ui.input(|i| i.modifiers.shift || i.modifiers.alt);
            crate::level_head_ui::drag_end(
                painter,
                xf,
                state,
                drawing,
                (view_id, grip),
                start,
                (raw, end),
                (stopped, alone),
            );
            return true;
        }
        Some(Drag::Mark { mark, start }) => {
            if let Some(raw) = raw {
                let c = mark.center + (raw - start);
                let rect = egui::Rect::from_center_size(
                    xf.to_screen(c),
                    (mark.half * 2.0 * xf.scale).as_vec2().to_array().into(),
                );
                painter.rect_stroke(rect, 2.0, Stroke::new(1.5, PREVIEW), egui::StrokeKind::Middle);
            }
            if stopped {
                state.interaction.drag = None;
                if let Some(p) = end
                    && p.distance(start) > 1e-6
                {
                    let command = cc_engine::commands::view_marks::MarkMove {
                        plan: Ref::Id(view_id.0),
                        view: Ref::Id(mark.view.0),
                        delta: Some((p - start).to_array()),
                        offset: None,
                        reset: false,
                    };
                    crate::actions::run_command(state, command);
                }
            }
            return true;
        }
        Some(_) => return false,
        None => {}
    }

    // The grip that turns the tag of the element selected alone.
    let alone = (state.selection.len() == 1).then(|| state.selection.iter().next().copied()).flatten();
    let turning = alone.filter(|_| tags_ok).and_then(|id| drawing.tags.iter().find(|t| t.element == id).copied());
    let grip = turning.map(|t| (t, xf.to_screen(t.rotate_grip(ROTATE_GRIP_GAP / xf.scale))));
    if let Some((_, at)) = grip {
        painter.circle(at, 4.5, Color32::WHITE, Stroke::new(1.5, HIGHLIGHT));
    }
    // The selected level, with the grips of its line's ends without a head.
    let levels_pick = levels_ok && state.tool == Tool::Select;
    let level = crate::level_head_ui::selected(state, view_id).filter(|_| levels_pick);
    let mut ends = Vec::new();
    if let Some(level) = level {
        crate::level_head_ui::outline(painter, xf, drawing, level, HIGHLIGHT);
        ends = crate::level_head_ui::end_grips(drawing);
        ends.retain(|g| g.level == level);
    }
    // The level a click would select.
    let aimed = resp.hover_pos().map(|p| xf.to_world(crate::aim::at(ui.ctx(), state, drawing, xf, p)));
    if levels_pick
        && let Some(over) = aimed.and_then(|w| crate::level_head_ui::clicked(drawing, w, xf))
        && level != Some(over)
    {
        crate::level_head_ui::outline(painter, xf, drawing, over, HIGHLIGHT.gamma_multiply(0.7));
    }
    crate::level_head_ui::show_end_grips(ui, resp, painter, xf, &ends);
    let on_grip = |p: Pos2| grip.filter(|(_, at)| at.distance(p) <= 7.0).map(|(t, _)| t);
    let handle_at = |state: &AppState, p: Pos2| -> Option<Drag> {
        if near_grip(state, xf, p) {
            return None;
        }
        let w = xf.to_world(p);
        if tags_ok && let Some(tag) = drawing.tag_at(w) {
            return Some(Drag::Tag { tag, start: w });
        }
        if tags_ok && let Some(tag) = drawing.fitting_tag_at(w) {
            return Some(Drag::FittingTag { tag, start: w });
        }
        if bubbles_ok && let Some(bubble) = drawing.bubble_at(w) {
            return Some(Drag::Bubble { bubble, start: w });
        }
        if let Some(grip) = crate::level_head_ui::end_grip_at(&ends, p, xf) {
            return Some(Drag::LevelEnd { grip, start: w });
        }
        if levels_ok && let Some((level, head, kink)) = crate::level_head_ui::head_at(drawing, w, xf) {
            return Some(Drag::LevelHead { level, head, kink, start: w });
        }
        if marks_ok && let Some(mark) = drawing.mark_at(w) {
            return Some(Drag::Mark { mark, start: w });
        }
        None
    };
    if let Some(p) = resp.hover_pos() {
        if on_grip(p).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Alias);
        } else if crate::level_head_ui::end_grip_at(&ends, p, xf).is_some() {
            ui.ctx().set_cursor_icon(resize_cursor(xf.to_screen(DVec2::X) - xf.to_screen(DVec2::ZERO)));
        } else if handle_at(state, p).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
        let drag = on_grip(origin).map(|tag| Drag::TagRotate { tag }).or_else(|| handle_at(state, origin));
        // A head dragged selects its level; a drag off the levels lets go of it.
        match &drag {
            Some(Drag::LevelHead { level, .. }) if levels_pick => {
                crate::level_head_ui::select(state, view_id, *level);
            }
            Some(Drag::LevelEnd { .. }) => {}
            _ => state.level_selection = None,
        }
        if drag.is_some() {
            state.interaction.drag = drag;
            return true;
        }
    }

    // A click on a level's head or line selects it; one elsewhere lets go of it.
    if resp.clicked() {
        let on_end = resp.hover_pos().is_some_and(|p| crate::level_head_ui::end_grip_at(&ends, p, xf).is_some());
        if on_end {
            return true;
        }
        // With Ctrl or Shift the click adds to the elements selected.
        let adds = ui.input(|i| i.modifiers.command || i.modifiers.shift) && !state.selection.is_empty();
        let hit = aimed.filter(|_| levels_pick && !adds).and_then(|w| crate::level_head_ui::clicked(drawing, w, xf));
        state.level_selection = None;
        if let Some(level) = hit {
            crate::level_head_ui::select(state, view_id, level);
            return true;
        }
    }

    // A right click on a tag or a bubble: hide or reset it.
    if resp.secondary_clicked() {
        state.interaction.menu_at = raw;
        state.interaction.hidden_section_heads =
            sections_ok.then(|| (view_id, crate::section_mark::hidden_in(state, view_id, drawing)));
        let picked = raw.and_then(|w| {
            let tag = drawing.tag_at(w).filter(|_| tags_ok).map(|t| t.element);
            tag.or_else(|| drawing.bubble_at(w).filter(|_| bubbles_ok).map(|b| b.element))
        });
        state.interaction.tag_menu = picked.map(|id| (view_id, id));
        // Else a fitting's label.
        let fitting = raw.filter(|_| tags_ok && picked.is_none()).and_then(|w| drawing.fitting_tag_at(w));
        state.interaction.fitting_menu = fitting.as_ref().map(|t| (view_id, t.key.clone()));
        // Else a level's head or line.
        let level = aimed.filter(|_| levels_ok && picked.is_none() && fitting.is_none());
        state.interaction.level_menu =
            level.and_then(|w| crate::level_head_ui::picked(drawing, w, xf)).map(|l| (view_id, l));
        // Its menu is open: the level shows as selected.
        if let Some((view, level)) = state.interaction.level_menu.filter(|_| levels_pick) {
            crate::level_head_ui::select(state, view, level);
        }
        // Else a section's mark.
        let free = state.interaction.level_menu.is_none() && picked.is_none() && fitting.is_none();
        let section = raw.zip(aimed).filter(|_| sections_ok && free).and_then(|(w, aimed)| {
            crate::section_mark::menu_at(state, view_id, drawing, w, aimed, xf, resp.long_touched())
        });
        state.interaction.section_menu = section.map(|(section, head)| (view_id, section, head));
        if let Some((section, _)) = section {
            state.selection.clear();
            state.section_selection = Some(section);
        }
    }
    crate::section_mark::paint_hidden_head(painter, xf, state, view_id);
    crate::level_head_ui::paint_hidden_head(painter, xf, state, view_id);
    crate::section_mark::menu(resp, state);
    crate::level_head_ui::menu(resp, state);
    if let Some((view, id)) = state.interaction.tag_menu {
        let mut hide = None;
        let open = resp.context_menu(|ui| {
            if ui.button(t!("menu-hide-tag")).clicked() {
                hide = Some(true);
                ui.close();
            }
            if ui.button(t!("action-reset-tag")).clicked() {
                hide = Some(false);
                ui.close();
            }
        });
        if open.is_none() && !resp.secondary_clicked() {
            state.interaction.tag_menu = None;
        }
        match hide {
            Some(true) => crate::tag_type_ui::hide_tag(state, view, id),
            Some(false) => crate::tag_type_ui::reset_tag(state, view, id),
            None => {}
        }
    }
    if let Some((view, key)) = state.interaction.fitting_menu.clone() {
        let mut hide = None;
        let open = resp.context_menu(|ui| {
            if ui.button(t!("menu-hide-tag")).clicked() {
                hide = Some(true);
                ui.close();
            }
            if ui.button(t!("action-reset-tag")).clicked() {
                hide = Some(false);
                ui.close();
            }
        });
        if open.is_none() && !resp.secondary_clicked() {
            state.interaction.fitting_menu = None;
        }
        if let Some(hidden) = hide {
            let set = FittingTagSet { view: Ref::Id(view.0), keys: vec![key], ..Default::default() };
            let command =
                if hidden { FittingTagSet { hidden: Some(true), ..set } } else { FittingTagSet { reset: true, ..set } };
            crate::actions::run_command(state, command);
        }
    }
    false
}

/// The Select tool in a 2D view (and other tools' picking where they do not
/// apply). `cycling` is the view when Tab may cycle the pre-selection (the
/// Select tool itself, see [`crate::preselect`]).
#[allow(clippy::too_many_arguments)]
fn select(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    movable: bool,
    xf: &Xf,
    drawing: &Drawing2D,
    cycling: Option<ViewId>,
) {
    // Callout and section marks first: they lie over the model.
    if crate::callout_ui::select(ui, resp, painter, state, xf, drawing) {
        return;
    }
    // The crop region of an interior elevation (the view itself, never a
    // plan: `movable` is for marks in plans), resized by its sides.
    if crate::interior_ui::crop_handles(ui, resp, painter, state, xf, drawing) {
        return;
    }
    // A double click on an interior elevation marker's arrow opens its view.
    if crate::interior_ui::open_arrow(resp, state, xf, drawing) {
        return;
    }
    let raw = resp.hover_pos().map(|p| xf.to_world(p));
    let tol = 5.0 / xf.scale;
    // What a click takes: the element under the pointer (beside a finger,
    // the nearest line's) or, with the Select tool, the candidate Tab has
    // stepped to.
    let aimed = resp.hover_pos().map(|p| crate::aim::at(ui.ctx(), state, drawing, xf, p));
    use crate::preselect::Candidate;
    let (candidates, index) = match cycling {
        Some(view) => crate::preselect::frame(state, view, resp.rect, aimed, drawing, xf, tol),
        None => {
            (aimed.and_then(|p| drawing.hit_test(xf.to_world(p), tol)).map(Candidate::One).into_iter().collect(), 0)
        }
    };
    let current = candidates.get(index);
    state.interaction.tab.current = current.filter(|_| cycling.is_some()).cloned();
    // A double click on a section mark or an elevation marker opens its view.
    if crate::section_mark::open(resp, state, xf, drawing) {
        return;
    }
    let upright =
        cycling.and_then(|v| state.project().view(v)).is_some_and(|v| cc_core::view_mark::is_upright(&v.kind));
    if (movable || upright) && crate::section_mark::select(ui, resp, painter, state, xf, drawing) {
        return;
    }
    // The grips of selected detail lines, in any view that holds them.
    if crate::detail_ui::grips(ui, resp, painter, state, xf) {
        return;
    }
    // Tags, grid bubbles and elevation markers are dragged on their own.
    if annotation_handles(ui, resp, painter, state, movable, xf, drawing) {
        return;
    }
    // Text notes, by the heads and the lines of their leaders or by their text.
    if cycling.is_some() && crate::leader_ui::drags(ui, resp, painter, state, xf, drawing) {
        return;
    }
    // The jambs, sill and head of a wall opening selected alone, and the opening itself.
    if let Some(view) = cycling
        && crate::opening_handles::canvas(ui, resp, painter, state, view, xf, drawing)
    {
        return;
    }
    let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
    if cycling.is_some()
        && state.interaction.drag.is_none()
        && let Some(c) = current
    {
        let cycled = state.interaction.tab.cycle.is_some().then_some((index, candidates.len()));
        if let Some(text) = crate::preselect::label(state.project(), c, cycled) {
            // Several under the pointer: say that Tab steps through them.
            let text = match candidates.len() {
                n if n > 1 && cycled.is_none() => t!("status-preselect-tab", "label" => text, "count" => n),
                _ => text,
            };
            state.hint.set(text);
        }
    }

    // A right click off tags, labels and levels: the menu of what is under the
    // pointer (selected first), else of the selection or the view.
    if let Some(view) = cycling {
        let i = &state.interaction;
        let other_menu =
            i.tag_menu.is_some() || i.fitting_menu.is_some() || i.level_menu.is_some() || i.section_menu.is_some();
        if resp.secondary_clicked() && !other_menu {
            let hit: Vec<ElementId> = current.map(|c| c.ids().to_vec()).unwrap_or_default();
            crate::context_menu::picked(state, view, &hit);
            let alone = state.selection.iter().copied().next().filter(|id| state.selection.len() == 1 && hit == [*id]);
            state.interaction.leader_menu = (alone.zip(resp.hover_pos()))
                .and_then(|(id, p)| Some((id, crate::leader_ui::removable_at(ui, state, xf, id, p)?)));
        }
        crate::context_menu::show(resp, state, view);
        crate::leader_ui::paint_menu_leader(painter, state, xf);
    }

    // Pre-selection highlight (a candidate Tab stepped to even when selected).
    if state.interaction.drag.is_none()
        && let Some(c) = current
        && (index > 0 || !c.ids().iter().all(|id| state.selection.contains(id)))
    {
        let only: BTreeSet<ElementId> = c.ids().iter().copied().collect();
        let opts = PaintOptions { highlight: &only, px_per_mm: 0.0, mono: Some(HIGHLIGHT), only: Some(&only) };
        paint_drawing(painter, drawing, xf, &opts);
    }

    // End handles of selected walls, beams and grids (not pinned ones).
    let grips: Vec<(ElementId, bool, DVec2, DVec2)> = if movable && state.interaction.drag.is_none() {
        state
            .selection
            .iter()
            .take(50)
            .filter(|id| !state.project().is_pinned(**id))
            .filter_map(|id| state.project().element(*id).and_then(cc_core::wall_ops::line_of).map(|l| (*id, l)))
            .flat_map(|(id, (a, b))| [(id, true, a, b), (id, false, b, a)])
            .collect()
    } else {
        Vec::new()
    };
    // Curvature handles of selected arc walls and strip footings, at the middle of the arc.
    let bends: Vec<(ElementId, DVec2, DVec2, cc_core::arc::Arc)> = if movable && state.interaction.drag.is_none() {
        state
            .selection
            .iter()
            .take(50)
            .filter(|id| !state.project().is_pinned(**id))
            .filter_map(|id| {
                let (a, b, arc) = bendable(state.project().element(*id)?)?;
                Some((*id, a, b, arc))
            })
            .collect()
    } else {
        Vec::new()
    };
    // The points a selected spline wall passes through, between its ends (the end grips move those).
    let knots: Vec<(ElementId, usize, DVec2)> = if movable && state.interaction.drag.is_none() {
        state
            .selection
            .iter()
            .take(50)
            .filter(|id| !state.project().is_pinned(**id))
            .filter_map(|id| Some((*id, state.project().element(*id)?.as_wall()?.spline.as_ref()?)))
            .flat_map(|(id, s)| {
                let n = s.knots().count();
                s.knots().enumerate().filter(move |(k, _)| *k > 0 && *k + 1 < n).map(move |(k, at)| (id, k, at))
            })
            .collect()
    } else {
        Vec::new()
    };
    let grip_at = |p: Pos2| grips.iter().find(|g| xf.to_screen(g.2).distance(p) <= 7.0).copied();
    let knot_at = |p: Pos2| knots.iter().find(|k| xf.to_screen(k.2).distance(p) <= 7.0).copied();
    for (.., at) in &knots {
        let r = egui::Rect::from_center_size(xf.to_screen(*at), egui::vec2(9.0, 9.0));
        painter.rect_filled(r, 1.5, Color32::WHITE);
        painter.rect_stroke(r, 1.5, Stroke::new(1.5, HIGHLIGHT), egui::StrokeKind::Middle);
    }
    if resp.hover_pos().and_then(knot_at).is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
    }
    // Hotspots of selected scripted components.
    let spots = if movable && state.interaction.drag.is_none() { selected_hotspots(state) } else { Vec::new() };
    let spot_at = |p: Pos2| spots.iter().find(|s| xf.to_screen(s.2).distance(p) <= 7.0).cloned();
    for (.., at, _, shape, color) in &spots {
        hotspot_marker(painter, xf.to_screen(*at), *shape, *color);
    }
    let bend_at = |p: Pos2| {
        bends.iter().find(|(.., arc)| xf.to_screen(arc.point(arc.length() * 0.5)).distance(p) <= 7.0).copied()
    };
    for (_, _, at, _) in &grips {
        let r = egui::Rect::from_center_size(xf.to_screen(*at), egui::vec2(9.0, 9.0));
        painter.rect_filled(r, 1.5, Color32::WHITE);
        painter.rect_stroke(r, 1.5, Stroke::new(1.5, HIGHLIGHT), egui::StrokeKind::Middle);
    }
    for (.., arc) in &bends {
        let c = xf.to_screen(arc.point(arc.length() * 0.5));
        painter.circle(c, 4.5, Color32::WHITE, Stroke::new(1.5, HIGHLIGHT));
    }
    let hovered_grip = resp.hover_pos().and_then(grip_at);
    let rested = rested_on_grip(ui, hovered_grip.map(|(id, at_start, ..)| (id, at_start)));
    if let Some((id, _, at, other)) = hovered_grip {
        ui.ctx().set_cursor_icon(resize_cursor(xf.to_screen(other) - xf.to_screen(at)));
        // Where walls are joined, once the pointer rests there: the key that takes them along.
        if rested && !cc_core::wall_ops::connected_ends(state.project(), id, at).is_empty() {
            label(painter, xf.to_screen(at), t!("tip-drag-joined"));
        }
    } else if let Some((.., arc)) = resp.hover_pos().and_then(bend_at) {
        // The handle moves the arc's middle toward or away from its center.
        let mid = arc.point(arc.length() * 0.5);
        ui.ctx().set_cursor_icon(resize_cursor(xf.to_screen(mid) - xf.to_screen(arc.center)));
    }

    // The elevation, section, legend or drafting view whose elements are
    // moved and copied as it shows them.
    let holds = |v: &ViewId| state.project().view(*v).is_some_and(|v| cc_views::hosts_cad(&v.kind));
    let in_view = cycling.filter(|v| !movable && holds(v));
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
        let w = xf.to_world(origin);
        if let Some((id, name, _, z, shape, color)) = spot_at(origin) {
            state.interaction.drag = Some(Drag::Hotspot { id, name, z, shape, color });
            return;
        }
        if let Some((id, at_start, _, fixed)) = grip_at(origin) {
            state.interaction.drag = Some(Drag::Grip { id, at_start, fixed });
            return;
        }
        if let Some((id, knot, _)) = knot_at(origin) {
            state.interaction.drag = Some(Drag::Knot { id, knot });
            return;
        }
        if let Some((id, a, b, _)) = bend_at(origin) {
            state.interaction.drag = Some(Drag::Bend { id, a, b });
            return;
        }
        // A drag moves what it starts on: an element's line, or an element
        // already selected. Elsewhere (empty paper, inside a floor or a
        // hatch) it draws a selection box.
        let grabbed = drawing
            .hit_test_line(w, tol)
            .or_else(|| drawing.hit_test(w, tol).filter(|id| state.selection.contains(id)));
        // With Ctrl, also the text of a note or a bar tag not selected yet:
        // without it, the text is dragged by its own handles.
        let is_text = |id: &ElementId| {
            let kind = state.project().element(*id).map(|e| &e.kind);
            matches!(kind, Some(ElementKind::Text(_) | ElementKind::BarTag(_)))
        };
        let grabbed = grabbed.or_else(|| drawing.hit_test(w, tol).filter(|id| ctrl && is_text(id)));
        match grabbed {
            Some(hit) if movable || in_view.is_some() => {
                if !state.selection.contains(&hit) {
                    state.selection = BTreeSet::from([hit]);
                }
                // What is still selected from a plan, and not seen here, stays.
                let mut ids = state.selection.clone();
                if in_view.is_some() {
                    let seen: BTreeSet<ElementId> = drawing.own_prims().iter().filter_map(|p| p.element()).collect();
                    ids.retain(|id| seen.contains(id));
                }
                // A group goes whole, also what of it is not seen.
                if crate::group_ui::editing(state).is_none() {
                    ids = state.project().with_groups(ids);
                }
                let ids = ids.into_iter().collect();
                state.interaction.drag = Some(Drag::Move { start: w, ids, copy: ctrl });
            }
            _ => state.interaction.drag = Some(Drag::Box { start: origin }),
        }
    }

    let delta_of = |start: DVec2, raw: DVec2| {
        let step = round_step(xf.scale);
        let mut d = raw - start;
        if shift {
            d = if d.x.abs() >= d.y.abs() { DVec2::new(d.x, 0.0) } else { DVec2::new(0.0, d.y) };
        }
        (d / step).round() * step
    };

    // Dragging an end handle: the end snaps like a drawing point. It moves
    // the element alone; with Alt, the walls joined there go along.
    if let (Some(Drag::Grip { id, at_start, fixed }), Some(raw)) = (state.interaction.drag.clone(), raw) {
        ui.ctx().set_cursor_icon(resize_cursor(xf.to_screen(raw) - xf.to_screen(fixed)));
        let level = state.project().element(id).map(|e| e.level);
        // An arc wall keeps its bulge: the arc stretches with the end.
        let bulge = state.project().element(id).and_then(|e| e.as_wall()).map_or(0.0, |w| w.bulge);
        // Shift holds a straight element on its own line:
        // the end only lengthens or shortens it, at whatever angle it runs.
        let line = (shift && bulge == 0.0 && spline_wall_of(state.project(), id).is_none())
            .then(|| state.project().element(id).and_then(cc_core::wall_ops::line_of))
            .flatten()
            .map(|(a, b)| if at_start { a - b } else { b - a })
            .and_then(|d| d.try_normalize());
        let s = snap_at(state, level, raw, Some(fixed), &[], xf.scale, shift && line.is_none());
        // A grid's end lines up with the ends of the other grids.
        let alt = ui.input(|i| i.modifiers.alt);
        let is_grid = state.project().element(id).is_some_and(|e| e.category() == Category::Grid);
        let s = if is_grid { align_grid_end(state.project(), Some(id), Some(fixed), raw, s, xf.scale) } else { s };
        let s = match line {
            Some(dir) => along_line(s, fixed, dir, round_step(xf.scale)),
            None => s,
        };
        draw_snap(painter, xf, s);
        // A spline wall's end moves with its handle (as the engine moves it).
        let spline = spline_wall_of(state.project(), id).map(|(type_id, line, mut spline)| {
            let old = if at_start { spline.ends().map(|e| e.0) } else { spline.ends().map(|e| e.1) };
            spline.move_end(at_start, s.point - old.unwrap_or(s.point));
            let checked = paint_wall_spline(painter, xf, state.project(), type_id, line, Some(&spline), &[]);
            if let Err(e) = checked {
                label(painter, xf.to_screen(raw), crate::i18n::tr(e.key()));
            }
            checked
        });
        if spline.is_some() {
            // Drawn above.
        } else if bulge != 0.0 {
            let (a, b) = if at_start { (s.point, fixed) } else { (fixed, s.point) };
            arc_preview(painter, xf, a, b, bulge, 0.0, 0.0);
        } else {
            painter.line_segment([xf.to_screen(fixed), xf.to_screen(s.point)], Stroke::new(2.0, PREVIEW));
        }
        if spline.is_none() {
            temp_dimension(painter, xf, fixed, s.point, None, None, 0.0);
        }
        // The joined walls as they will follow.
        if alt {
            let ends = state.project().element(id).and_then(cc_core::wall_ops::line_of);
            let from = ends.map(|(a, b)| if at_start { a } else { b });
            let joined = from.map(|p| cc_core::wall_ops::connected_ends(state.project(), id, p)).unwrap_or_default();
            for (other, other_start) in joined {
                let Some(e) = state.project().element(other) else { continue };
                let Some((a, b)) = cc_core::wall_ops::line_of(e) else { continue };
                let far = if other_start { b } else { a };
                match e.as_wall().map_or(0.0, |w| w.bulge) {
                    0.0 => {
                        let ends = [xf.to_screen(far), xf.to_screen(s.point)];
                        painter.line_segment(ends, Stroke::new(1.5, PREVIEW));
                    }
                    bulge if other_start => arc_preview(painter, xf, s.point, far, bulge, 0.0, 0.0),
                    bulge => arc_preview(painter, xf, far, s.point, bulge, 0.0, 0.0),
                }
            }
        }
        if resp.drag_stopped() {
            state.interaction.drag = None;
            if let Some(Err(e)) = spline {
                state.message = crate::i18n::tr(e.key());
                return;
            }
            let end = if at_start { "start" } else { "end" };
            let command =
                modify_cmd::ElementMoveEnd { id: id.0, end: end.into(), point: s.point.to_array(), joined: alt };
            crate::actions::run_command(state, command);
        }
        return;
    }

    // Dragging a point of a spline wall: its handles go along, so the curve
    // keeps its tangent there; a curve that makes no wall is not kept.
    if let (Some(Drag::Knot { id, knot }), Some(raw)) = (state.interaction.drag.clone(), raw) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
        let level = state.project().element(id).map(|e| e.level);
        let s = snap_at(state, level, raw, None, &[], xf.scale, shift);
        draw_snap(painter, xf, s);
        let moved = spline_wall_of(state.project(), id).map(|(type_id, line, spline)| {
            let control = crate::sketch_mode::spline_moved(&spline.control, false, 3 * knot, s.point);
            let moved = cc_core::wall_spline::WallSpline { control };
            let checked = paint_wall_spline(painter, xf, state.project(), type_id, line, Some(&moved), &[]);
            match checked {
                Ok(length) => label(painter, xf.to_screen(raw), format::length(length)),
                Err(e) => label(painter, xf.to_screen(raw), crate::i18n::tr(e.key())),
            }
            checked.map(|_| moved)
        });
        if resp.drag_stopped() {
            state.interaction.drag = None;
            match moved {
                Some(Ok(moved)) => {
                    crate::engine_edit::element(state, id, None, |e| {
                        if let ElementKind::Wall(w) = &mut e.kind {
                            w.spline = Some(moved);
                        }
                    });
                }
                Some(Err(e)) => state.message = crate::i18n::tr(e.key()),
                None => {}
            }
        }
        return;
    }

    // Dragging a hotspot: it snaps like a drawing point and keeps its elevation.
    if let (Some(Drag::Hotspot { id, name, z, shape, color }), Some(raw)) = (state.interaction.drag.clone(), raw) {
        let level = state.project().element(id).map(|e| e.level);
        let s = snap_at(state, level, raw, None, &[], xf.scale, shift);
        draw_snap(painter, xf, s);
        hotspot_marker(painter, xf.to_screen(s.point), shape, color);
        if resp.drag_stopped() {
            state.interaction.drag = None;
            let command = cc_engine::commands::component_script::ComponentHotspotMove {
                element: id.0,
                name,
                point: [s.point.x, s.point.y, z],
                world: true,
            };
            crate::actions::run_command(state, command);
        }
        return;
    }

    // Dragging an arc wall's curvature handle: the arc passes through the cursor
    // and its ends stay.
    if let (Some(Drag::Bend { id, a, b }), Some(raw)) = (state.interaction.drag.clone(), raw) {
        let bulge = cc_core::arc::Arc::bulge_through(a, raw, b);
        if let Some((bulge, arc)) = bulge.and_then(|bulge| Some((bulge, cc_core::arc::Arc::from_bulge(a, b, bulge)?))) {
            let mid = arc.point(arc.length() * 0.5);
            ui.ctx().set_cursor_icon(resize_cursor(xf.to_screen(mid) - xf.to_screen(arc.center)));
            arc_preview(painter, xf, a, b, bulge, 0.0, 0.0);
            label(
                painter,
                xf.to_screen(raw),
                format!("R {}  {}", format::length(arc.radius), format::length(arc.length())),
            );
        }
        if resp.drag_stopped() {
            state.interaction.drag = None;
            match bulge {
                Some(bulge) => {
                    crate::engine_edit::element(state, id, None, |e| set_bulge(e, bulge));
                }
                None => state.message = t!("msg-arc-collinear"),
            }
        }
        return;
    }

    match (&state.interaction.drag, raw) {
        (Some(Drag::Move { start, ids, copy }), Some(raw)) => {
            let delta = delta_of(*start, raw);
            let only: BTreeSet<_> = ids.iter().copied().collect();
            let ghost = Xf { origin: xf.origin - delta, ..*xf };
            let opts = PaintOptions { highlight: &only, px_per_mm: 0.0, mono: Some(PREVIEW), only: Some(&only) };
            paint_drawing(painter, drawing, &ghost, &opts);
            let verb = if *copy { t!("label-copy") } else { t!("label-move") };
            label(painter, xf.to_screen(raw), format!("{verb} {}", format::length(delta.length())));
        }
        (Some(Drag::Box { start }), _) => {
            if let Some(cur) = resp.interact_pointer_pos().or(resp.hover_pos()) {
                select_box(painter, *start, cur);
            }
        }
        _ => {}
    }

    if resp.drag_stopped() {
        match state.interaction.drag.take() {
            Some(Drag::Move { start, ids, copy }) => {
                if let Some(raw) = raw.or(state.cursor) {
                    let delta = delta_of(start, raw);
                    if delta.length() > 1e-6 {
                        if let Some(view) = in_view {
                            crate::nudge::dragged(state, view, &ids, delta, u32::from(copy));
                        } else if copy {
                            duplicate(state, &ids, delta);
                        } else {
                            move_elements(state, &ids, delta);
                        }
                    }
                }
            }
            // Handled above while the pointer is over the view.
            Some(
                Drag::Grip { .. }
                | Drag::DetailGrip { .. }
                | Drag::Note { .. }
                | Drag::Bend { .. }
                | Drag::Knot { .. }
                | Drag::Hotspot { .. }
                | Drag::Opening(_)
                | Drag::Section { .. }
                | Drag::Callout { .. }
                | Drag::CropEdge { .. }
                | Drag::CropVertex { .. }
                | Drag::CropBreak { .. }
                | Drag::CropAnnotation { .. }
                | Drag::InteriorCrop { .. }
                | Drag::Tag { .. }
                | Drag::TagRotate { .. }
                | Drag::FittingTag { .. }
                | Drag::Bubble { .. }
                | Drag::LevelHead { .. }
                | Drag::LevelEnd { .. }
                | Drag::Mark { .. },
            ) => {}
            Some(Drag::Box { start }) => {
                let end = resp.interact_pointer_pos().or(resp.hover_pos()).unwrap_or(start);
                let (a, b) = (xf.to_world(start), xf.to_world(end));
                // A turned view picks in its drawing turned as it shows.
                let ids = if xf.upright() {
                    drawing.elements_in(a.min(b), a.max(b), end.x >= start.x)
                } else {
                    let (a, b) = (xf.turn.rotate(a), xf.turn.rotate(b));
                    cc_views::turned(drawing, xf.turn).elements_in(a.min(b), a.max(b), end.x >= start.x)
                };
                if !ctrl {
                    state.selection.clear();
                }
                state.selection.extend(ids);
            }
            None => {}
        }
    }

    if resp.clicked() {
        match current.map(Candidate::ids) {
            // Ctrl toggles: a chain is added unless all of it is selected.
            Some(ids) if ctrl => {
                if ids.iter().any(|id| !state.selection.contains(id)) {
                    state.selection.extend(ids.iter().copied());
                } else {
                    for id in ids {
                        state.selection.remove(id);
                    }
                }
            }
            Some(ids) => state.selection = ids.iter().copied().collect(),
            None if !ctrl => state.selection.clear(),
            None => {}
        }
        state.interaction.tab.cycle = None;
    }
}

fn raw_ids(ids: &[ElementId]) -> Vec<u64> {
    ids.iter().map(|i| i.0).collect()
}

fn ids_of(v: &serde_json::Value) -> Vec<ElementId> {
    v.as_array().map(|a| a.iter().filter_map(serde_json::Value::as_u64).map(ElementId).collect()).unwrap_or_default()
}

/// After a move, rotate or mirror: tell how many pinned elements stayed.
fn note_pinned(state: &mut AppState, out: &serde_json::Value) {
    let pinned = ids_of(&out["pinned_skipped"]).len();
    if pinned > 0 {
        state.message = t!("msg-pinned-skipped", "count" => pinned);
    }
}

/// Translate elements; hosted elements slide along their host unless it moves too.
pub fn move_elements(state: &mut AppState, ids: &[ElementId], delta: DVec2) {
    let command = modify_cmd::ElementsMove { ids: raw_ids(ids), delta: delta.to_array() };
    if let Some(out) = crate::actions::run_command(state, command) {
        note_pinned(state, &out);
    }
}

/// Copy elements by `delta`, `count` times (an array); the copies are selected and returned.
pub fn copy_elements(state: &mut AppState, ids: &[ElementId], delta: DVec2, count: u32) -> Vec<ElementId> {
    let command = modify_cmd::ElementsCopy { ids: raw_ids(ids), delta: delta.to_array(), count: Some(count) };
    let created = crate::actions::run_command(state, command).map(|o| ids_of(&o["created"])).unwrap_or_default();
    state.selection = created.iter().copied().collect();
    created
}

/// Copy elements by `delta`; hosted elements follow copied hosts.
pub fn duplicate(state: &mut AppState, ids: &[ElementId], delta: DVec2) {
    copy_elements(state, ids, delta, 1);
}

/// Rotate (or copy rotated) by `angle` radians about `center`; returns the
/// elements rotated or created (copies are selected).
pub fn rotate_elements(
    state: &mut AppState,
    ids: &[ElementId],
    center: DVec2,
    angle: f64,
    copy: bool,
) -> Vec<ElementId> {
    let command = modify_cmd::ElementsRotate {
        ids: raw_ids(ids),
        angle: angle.to_degrees(),
        center: Some(center.to_array()),
        copy,
        view: crate::modify::level_view(state).map(|v| cc_engine::Ref::Id(v.0)),
    };
    let Some(out) = crate::actions::run_command(state, command) else { return Vec::new() };
    if copy {
        let created = ids_of(&out["created"]);
        state.selection = created.iter().copied().collect();
        created
    } else {
        note_pinned(state, &out);
        ids_of(&out["changed"])
    }
}

/// Mirror (or copy mirrored) across the line through `a` and `b`; returns the
/// elements mirrored or created (copies are selected).
pub fn mirror_elements(state: &mut AppState, ids: &[ElementId], a: DVec2, b: DVec2, copy: bool) -> Vec<ElementId> {
    let command = modify_cmd::ElementsMirror {
        ids: raw_ids(ids),
        axis: Some([a.to_array(), b.to_array()]),
        axis_element: None,
        copy: Some(copy),
        view: crate::modify::level_view(state).map(|v| cc_engine::Ref::Id(v.0)),
    };
    let Some(out) = crate::actions::run_command(state, command) else { return Vec::new() };
    if copy {
        let created = ids_of(&out["created"]);
        state.selection = created.iter().copied().collect();
        created
    } else {
        note_pinned(state, &out);
        ids_of(&out["changed"])
    }
}

/// Space on a selection: components and columns turn 90° about their
/// insertion point, doors and windows flip to the other side of the wall,
/// walls swap their exterior and interior sides (their doors and windows
/// going with them). Returns whether anything changed (one undo step), and
/// says so in the status bar; walls that cannot be flipped say why there.
pub fn rotate_selection(state: &mut AppState) -> bool {
    let ids: Vec<ElementId> = state.selection.iter().copied().collect();
    if ids.is_empty() {
        return false;
    }
    let Ok(out) = state.session.run(modify_cmd::ElementsTurn { ids: raw_ids(&ids) }) else { return false };
    let changed = ids_of(&out["changed"]);
    let not_flipped = ids_of(&out["not_flipped"]);
    if changed.is_empty() {
        if !not_flipped.is_empty() {
            // The engine's reason for the first wall that cannot be flipped.
            crate::actions::run_command(state, modify_cmd::WallFlip { walls: raw_ids(&not_flipped) });
        }
        return false;
    }
    let walls_only = changed.iter().all(|id| state.project().element(*id).is_some_and(|e| e.as_wall().is_some()));
    state.message = if walls_only { t!("msg-walls-flipped") } else { t!("msg-rotated") };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shift holds a dragged end on its element's line: a free point's foot
    /// at a round length, a snapped point's foot exactly, on a slanted line too.
    #[test]
    fn shift_holds_an_end_on_its_line() {
        let dir = DVec2::new(1.0, 1.0).normalize();
        let fixed = DVec2::ZERO;
        let free = along_line(Snap::plain(DVec2::new(3.0, 2.0), false), fixed, dir, 0.1);
        assert!(
            free.point.perp_dot(dir).abs() < 1e-9
                && ((free.point.length() * 10.0).round() - free.point.length() * 10.0).abs() < 1e-9
        );
        let snapped = along_line(Snap::plain(DVec2::new(4.0, 0.0), true), fixed, dir, 0.1);
        assert!((snapped.point - DVec2::new(2.0, 2.0)).length() < 1e-9 && snapped.kind == SnapKind::Alignment);
        // A snap on the line already stays as it is.
        let on = along_line(Snap::plain(DVec2::new(1.0, 1.0), true), fixed, dir, 0.1);
        assert_eq!(on.kind, SnapKind::Endpoint);
    }

    /// 100 px per meter: the snap radius is 0.1 m.
    const SCALE: f64 = 100.0;

    /// The plumbing fixture and electrical device tools offer only their own
    /// types in the options bar, not furniture or each other's (issue #255);
    /// the generic component tool offers no fixtures or devices.
    #[test]
    fn mep_component_tools_list_only_their_types() {
        let project = crate::actions::new_project();
        let group = |id| component_group(&project, id);
        for (device, wanted) in [(false, ComponentGroup::Fixture), (true, ComponentGroup::Device)] {
            let first = mep_component_type(&project, device).expect("the template has one");
            let listed = tool_types(&project, Category::Component, first, None);
            assert!(listed.iter().any(|(id, _)| *id == first));
            assert!(listed.iter().all(|(id, _)| group(*id) == wanted), "{wanted:?}: {listed:?}");
            let key = Tool::Component { type_id: first }.name_key(&project);
            assert_eq!(key, if device { "tool-device" } else { "tool-fixture" });
        }
        let furniture = project
            .types_of(Category::Component)
            .find(|t| group(t.id) == ComponentGroup::Generic)
            .map(|t| t.id)
            .expect("the template has furniture");
        let listed = tool_types(&project, Category::Component, furniture, None);
        assert!(!listed.is_empty() && listed.iter().all(|(id, _)| group(*id) == ComponentGroup::Generic));
        assert!(listed.len() < project.types_of(Category::Component).count());
        assert_eq!(Tool::Component { type_id: furniture }.name_key(&project), "tool-component");
        // Other categories keep every type.
        let wall = project.types_of(Category::Wall).next().map(|t| t.id).unwrap();
        assert_eq!(tool_types(&project, Category::Wall, wall, None).len(), project.types_of(Category::Wall).count());
    }

    /// The curvature handle bends arc strip footings as it bends arc walls
    /// (a straight strip has none, like a straight wall), through the engine
    /// in one undo step; a bulge the engine refuses leaves the strip as it was.
    #[test]
    fn the_curvature_handle_bends_arc_strip_footings() {
        fn strip(state: &mut AppState, args: serde_json::Value) -> ElementId {
            let out = state.session.execute("strip_footing_create", args).unwrap();
            ElementId(out["id"].as_u64().unwrap())
        }
        let mut state = AppState::new(cc_core::Document::new(crate::actions::new_project()));
        let level = state.project().levels.first().map(|l| l.id.0).unwrap();
        let arc = strip(&mut state, serde_json::json!({"level": level, "start": [0, 0], "end": [6, 0], "mid": [3, 1]}));
        let straight = strip(&mut state, serde_json::json!({"level": level, "start": [0, 5], "end": [6, 5]}));
        let element = |state: &AppState, id| state.project().element(id).cloned().unwrap();
        assert!(bendable(&element(&state, straight)).is_none());
        let (a, b, before) = bendable(&element(&state, arc)).expect("an arc strip has a handle");
        assert_eq!((a, b), (DVec2::ZERO, DVec2::new(6.0, 0.0)));
        // Drag the middle up to (3, 2): the ends stay, the arc passes there.
        let bulge = cc_core::arc::Arc::bulge_through(a, DVec2::new(3.0, 2.0), b).unwrap();
        let depth = state.session.doc.undo_depth();
        assert!(crate::engine_edit::element(&mut state, arc, None, |e| set_bulge(e, bulge)));
        assert_eq!(state.session.doc.undo_depth(), depth + 1);
        let (a2, b2, after) = bendable(&element(&state, arc)).unwrap();
        assert_eq!((a2, b2), (a, b));
        assert!(after.radius < before.radius, "{} {}", after.radius, before.radius);
        assert!(after.point(after.length() * 0.5).distance(DVec2::new(3.0, 2.0)) < 1e-9);
        // A bulge out of range is refused: unchanged, with a message.
        let kept = element(&state, arc);
        assert!(!crate::engine_edit::element(&mut state, arc, None, |e| set_bulge(e, 1e3)));
        assert_eq!(element(&state, arc), kept);
        assert!(!state.message.is_empty());
    }

    /// The beam tool's command makes a straight beam or, with a bulge, an
    /// arc beam, which then has the curvature handle and snaps by its arc.
    #[test]
    fn the_beam_tool_draws_arc_beams() {
        let mut state = AppState::new(cc_core::Document::new(crate::actions::new_project()));
        let level = state.project().levels.first().map(|l| l.id).unwrap();
        let type_id = state.project().default_type(Category::Beam).unwrap();
        let (a, b) = (DVec2::new(2.5, 0.0), DVec2::new(0.0, 2.5));
        let made = |state: &mut AppState, command: create::BeamCreate| {
            ElementId(state.session.run(command).unwrap()["id"].as_u64().unwrap())
        };
        let straight = made(&mut state, beam_command(level, type_id, a + DVec2::X * 10.0, b + DVec2::X * 10.0, 0.0));
        let bulge = cc_core::arc::Arc::bulge_through(a, DVec2::from_angle(0.7) * 2.5, b).unwrap();
        let arc = made(&mut state, beam_command(level, type_id, a, b, bulge));
        let element = |state: &AppState, id| state.project().element(id).cloned().unwrap();
        assert!(bendable(&element(&state, straight)).is_none());
        let (a2, b2, curve) = bendable(&element(&state, arc)).expect("an arc beam has a handle");
        assert_eq!((a2, b2), (a, b));
        assert!((curve.radius - 2.5).abs() < 1e-9 && curve.center.length() < 1e-9);
        // The handle bends it through the engine, in one undo step.
        let tighter = cc_core::arc::Arc::bulge_through(a, DVec2::new(2.5, 2.5), b).unwrap();
        let depth = state.session.doc.undo_depth();
        assert!(crate::engine_edit::element(&mut state, arc, None, |e| set_bulge(e, tighter)));
        assert_eq!(state.session.doc.undo_depth(), depth + 1);
        let (.., bent) = bendable(&element(&state, arc)).unwrap();
        assert!(bent.point(bent.length() * 0.5).distance(DVec2::new(2.5, 2.5)) < 1e-9);
        // Its ends, middle and arc are snap targets.
        state.sync();
        let snaps = model_snaps_cached(&mut state, Some(level));
        assert!(snaps.arcs.iter().any(|c| (c.radius - bent.radius).abs() < 1e-9));
        assert!(snaps.ends.contains(&a) && snaps.ends.contains(&b));
    }

    #[test]
    fn typed_radius_takes_the_cursor_side() {
        use cc_core::arc::Arc;
        let (a, b) = (DVec2::ZERO, DVec2::new(4.0, 0.0));
        let mid = |p: DVec2| {
            let arc = Arc::from_bulge(a, b, bulge_with_radius(a, b, p, 4.0).unwrap()).unwrap();
            assert!((arc.radius - 4.0).abs() < 1e-9);
            (arc.point(arc.length() * 0.5), arc.sweep.abs().to_degrees())
        };
        // Near the chord: the shorter arc on the cursor's side (above, then below).
        let (m, sweep) = mid(DVec2::new(2.0, 0.5));
        assert!(m.y > 0.0 && (sweep - 60.0).abs() < 1e-9, "{m} {sweep}");
        let (m, sweep) = mid(DVec2::new(2.0, -0.5));
        assert!(m.y < 0.0 && (sweep - 60.0).abs() < 1e-9, "{m} {sweep}");
        // Far out on that side: the longer arc.
        let (m, sweep) = mid(DVec2::new(2.0, 7.0));
        assert!(m.y > 7.0 && (sweep - 300.0).abs() < 1e-9, "{m} {sweep}");
        // Too short a radius.
        assert_eq!(bulge_with_radius(a, b, DVec2::new(2.0, 1.0), 1.0), None);
    }

    /// Issue #158: a grid's length can be typed after its first point.
    #[test]
    fn grids_take_a_typed_length() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        let tool = Tool::for_category(state.project(), cc_core::Category::Grid).unwrap();
        state.set_tool(tool);
        assert!(!state.typing_segment(), "no first point yet");
        let a = DVec2::new(1.0, 2.0);
        state.interaction.anchor = Some(a);
        assert!(state.typing_segment());
        let cursor = DVec2::new(1.0, 5.0);
        assert_eq!(typed_end(&state, a, cursor), cursor, "nothing typed: the cursor");
        "12,5".chars().for_each(|c| state.typed.push(c));
        assert!(typed_end(&state, a, cursor).distance(DVec2::new(1.0, 14.5)) < 1e-9);
    }

    #[test]
    fn typed_length_and_angle_place_the_segment_end() {
        let a = DVec2::new(1.0, 1.0);
        let mut typed = TypedInput::default();
        // Nothing typed: the cursor point.
        assert_eq!(typed.apply(a, DVec2::new(4.0, 1.0), None), DVec2::new(4.0, 1.0));
        "2,5".chars().for_each(|c| typed.push(c));
        assert!(typed.apply(a, DVec2::new(4.0, 1.0), None).distance(DVec2::new(3.5, 1.0)) < 1e-9);
        // Tab: digits go to the angle, turned to the cursor's side of the X axis.
        typed.angle_active = true;
        "90".chars().for_each(|c| typed.push(c));
        let below = typed.apply(a, DVec2::new(4.0, -0.5), None);
        assert!(
            below.distance(DVec2::new(1.0, -1.5)) < 1e-9,
            "{below} {:?} {:?}",
            typed.angle_value(),
            typed.length_value()
        );
        assert!(typed.apply(a, DVec2::new(4.0, 1.5), None).distance(DVec2::new(1.0, 3.5)) < 1e-9);
        typed.pop();
        typed.pop();
        assert!(typed.angle.is_empty() && typed.length == "2,5");
    }

    #[test]
    fn linear_dimensions_follow_the_cursor_side() {
        let (a, b) = (DVec2::new(0.0, 0.0), DVec2::new(4.0, 3.0));
        // Above the points' box: horizontal; beside it: vertical.
        assert_eq!(linear_direction(a, b, DVec2::new(2.0, 5.0)), DVec2::X);
        assert_eq!(linear_direction(a, b, DVec2::new(6.0, 1.0)), DVec2::Y);
        assert_eq!(
            line_intersection(a, DVec2::X, DVec2::new(2.0, 5.0), DVec2::new(2.0, 1.0)),
            Some(DVec2::new(2.0, 0.0))
        );
        assert_eq!(line_intersection(a, DVec2::X, DVec2::Y, DVec2::new(1.0, 1.0)), None);
    }

    #[test]
    fn ordinate_points_measure_from_the_origin_on_one_line() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        let plan = *state.project().views.iter().find(|(_, v)| v.is_plan()).unwrap().0;
        let type_id = state.project().default_type(Category::Dimension).unwrap();
        let origin = DVec2::new(100.0, 100.0);
        let line = origin - DVec2::Y;
        let chain = DimChain { view: plan, last: origin, dir: DVec2::X, line, linear: true, ordinate: true };
        for (x, total) in [(100.6, 0.6), (101.2, 1.2), (102.4, 2.4)] {
            assert!(place_chain(&mut state, type_id, &chain, DVec2::new(x, 100.2), -1.0));
            let [id] = state.selection.iter().copied().collect::<Vec<_>>()[..] else { panic!("one selected") };
            let Some(ElementKind::Dimension(d)) = state.project().element(id).map(|e| &e.kind) else { panic!() };
            assert!(matches!(d.kind, DimensionKind::Ordinate { .. }), "{d:?}");
            assert_eq!(d.a, origin);
            assert!((d.value() - total).abs() < 1e-9, "{d:?}");
            assert!((d.a.y + d.offset - line.y).abs() < 1e-9);
        }
    }

    #[test]
    fn a_continued_chain_stays_on_its_line_and_selects_the_new_dimension() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        let plan = *state.project().views.iter().find(|(_, v)| v.is_plan()).unwrap().0;
        let type_id = state.project().default_type(Category::Dimension).unwrap();
        let dims = |state: &AppState| -> Vec<cc_core::Dimension> {
            let mut ids: Vec<_> = state.selection.iter().copied().collect();
            ids.sort();
            ids.iter()
                .filter_map(|id| match &state.project().element(*id)?.kind {
                    ElementKind::Dimension(d) => Some((**d).clone()),
                    _ => None,
                })
                .collect()
        };
        // An aligned chain along a slanted line, its line 1.5 m to the left.
        let dir = DVec2::new(3.0, 4.0).normalize();
        let first = DVec2::new(100.0, 100.0);
        let line = first + dir.perp() * 1.5;
        let mut chain = DimChain { view: plan, last: first, dir, line, linear: false, ordinate: false };
        for (to, aligned) in [(first + dir * 5.0, true), (first + DVec2::new(7.0, 6.0), false)] {
            let offset = (chain.line - chain.last).dot(dir.perp());
            assert!(place_chain(&mut state, type_id, &chain, to, offset));
            let placed = dims(&state);
            let [d] = placed.as_slice() else { panic!("one new dimension selected: {placed:?}") };
            assert_eq!(matches!(d.kind, DimensionKind::Aligned), aligned, "{d:?}");
            let (pa, pb) = cc_core::dim_line::extent(d).unwrap();
            for p in [pa, pb] {
                assert!((p - line).perp_dot(dir).abs() < 1e-9, "{p} on the chain line");
            }
            chain.last = to;
        }
        // A segment across the direction measures nothing and is refused.
        let across = chain.last + dir.perp() * 2.0;
        assert!(!place_chain(&mut state, type_id, &chain, across, 0.0));
        assert!(!state.message.is_empty());
    }

    #[test]
    fn arcs_are_found_on_curved_linework_only() {
        let mut d = Drawing2D::default();
        let (c, r) = (DVec2::new(2.0, 1.0), 0.5);
        let pts: Vec<DVec2> =
            (0..24).map(|i| c + DVec2::from_angle(i as f64 / 24.0 * std::f64::consts::TAU) * r).collect();
        d.polyline(&pts, true, cc_views::LineStyle::Cut, Some(ElementId(7)));
        // A rectangle's corner is not an arc.
        let rect = [DVec2::new(5.0, 0.0), DVec2::new(7.0, 0.0), DVec2::new(7.0, 2.0), DVec2::new(5.0, 2.0)];
        d.polyline(&rect, true, cc_views::LineStyle::Cut, Some(ElementId(8)));
        let (center, radius) = arc_at(&d, c + DVec2::new(r, 0.01), 0.05).unwrap();
        assert!(center.distance(c) < 1e-9 && (radius - r).abs() < 1e-9);
        assert!(arc_at(&d, DVec2::new(7.0, 1.0), 0.05).is_none());
        assert_eq!(line_at(&d, DVec2::new(7.01, 1.0), 0.05), Some((DVec2::new(7.0, 0.0), DVec2::new(7.0, 2.0))));
    }

    fn empty() -> (Project, LevelId) {
        let p = crate::actions::new_project();
        let level = p.levels[0].id;
        (p, level)
    }

    /// The tools snap to an imported drawing's ends and circle centers in its view only.
    #[test]
    fn snaps_to_imported_drawings() {
        let dir = std::env::temp_dir().join(format!("ccad-app-snap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("snap.dxf");
        let dxf = "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n3\n21\n0\n\
                   0\nCIRCLE\n8\n0\n10\n6\n20\n2\n40\n1\n0\nENDSEC\n0\nEOF\n";
        std::fs::write(&path, dxf).unwrap();
        let mut state = AppState::new(cc_core::Document::new(crate::actions::new_project()));
        let level = state.project().levels[0].id;
        let plan = state.project().views.values().find(|v| v.level() == Some(level)).map(|v| v.id).unwrap();
        state.active_view = Some(plan);
        crate::cad_ui::import_cad_path(&mut state, path);
        crate::jobs::wait(&mut state);
        assert_eq!(state.selection.len(), 1, "{}", state.message);
        state.sync();
        let s = snap_at(&mut state, Some(level), DVec2::new(3.04, 0.03), None, &[], SCALE, false);
        assert_eq!(s.kind, SnapKind::Endpoint);
        assert!(s.point.distance(DVec2::new(3.0, 0.0)) < 1e-12);
        let s = snap_at(&mut state, Some(level), DVec2::new(6.03, 2.02), None, &[], SCALE, false);
        assert_eq!(s.kind, SnapKind::Center);
        assert!(s.point.distance(DVec2::new(6.0, 2.0)) < 1e-12);
        // Not in another view.
        let other = state.project().views.values().find(|v| v.level().is_some() && v.id != plan).map(|v| v.id);
        state.active_view = other;
        let s = snap_at(&mut state, Some(level), DVec2::new(6.03, 2.02), None, &[], SCALE, false);
        assert_ne!(s.kind, SnapKind::Center);
    }

    #[test]
    fn two_guides_cross_at_an_alignment() {
        let (p, level) = empty();
        // Acquired points (0, 0) and (5, 3): their vertical and horizontal guides cross at (5, 0) and (0, 3).
        let tracked = [DVec2::new(0.0, 0.0), DVec2::new(5.0, 3.0)];
        let s =
            snap(&p, &ModelGeometry::default(), Some(level), DVec2::new(5.04, 0.03), None, &[], &tracked, SCALE, false);
        assert_eq!(s.kind, SnapKind::Intersection);
        assert!(s.point.distance(DVec2::new(5.0, 0.0)) < 1e-12, "{}", s.point);
        assert!(s.guides.iter().all(Option::is_some));
    }

    #[test]
    fn a_turned_view_guides_and_squares_along_the_screen() {
        let (p, level) = empty();
        let model = model_snaps(&p, &ModelGeometry::default(), Some(level));
        let (cad, on) = (cc_core::cad::CadSnap::default(), crate::snaps::SnapSettings::default());
        // The view turned 30°: the screen's x axis runs at 30° on the model.
        let turn = DVec2::from_angle(-30f64.to_radians());
        let across = DVec2::from_angle(30f64.to_radians());
        let snap = |raw: DVec2, anchor: Option<DVec2>, tracked: &[DVec2], ortho: bool| {
            snap_with(&model, raw, anchor, &[], tracked, SCALE, ortho, turn, &cad, &on)
        };
        // Ortho from the origin squares to the screen, not to the model.
        let s = snap(across * 4.0 + across.perp() * 0.4, Some(DVec2::ZERO), &[], true);
        assert!(s.point.perp_dot(across).abs() < 1e-9, "{}", s.point);
        // A point's guides run along the screen: two of them cross square to it.
        let (a, b) = (DVec2::ZERO, across * 5.0 + across.perp() * 3.0);
        let s = snap(across * 5.0 + DVec2::splat(0.02), None, &[a, b], false);
        assert_eq!(s.kind, SnapKind::Intersection);
        assert!(s.point.distance(across * 5.0) < 1e-9, "{}", s.point);
    }

    #[test]
    fn the_drawing_direction_meets_a_guide() {
        let (p, level) = empty();
        // Drawing from (0, 0) at 30°: the line meets the vertical guide of (4, 9) at x = 4.
        let anchor = DVec2::ZERO;
        let dir = DVec2::from_angle(30f64.to_radians());
        let target = anchor + dir * (4.0 / dir.x);
        let raw = target + dir.perp() * 0.02 + DVec2::new(0.03, 0.0);
        let s = snap(
            &p,
            &ModelGeometry::default(),
            Some(level),
            raw,
            Some(anchor),
            &[],
            &[DVec2::new(4.0, 9.0)],
            SCALE,
            false,
        );
        assert_eq!(s.kind, SnapKind::Alignment);
        assert!(s.point.distance(target) < 1e-9, "{} vs {target}", s.point);
    }

    /// Issue #125: Backspace or Ctrl+Z takes back the last wall of a chain
    /// and the tool goes on from where it started; Ctrl+Y puts it back.
    #[test]
    fn chains_step_back_one_segment_without_leaving_the_tool() {
        use crate::commands::{UiCommand, run};
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        let level = state.project().levels[0].id;
        let type_id = Tool::for_category(state.project(), cc_core::Category::Wall).and_then(|t| match t {
            Tool::Wall { type_id } => Some(type_id),
            _ => None,
        });
        let type_id = type_id.unwrap();
        state.set_tool(Tool::Wall { type_id });
        let walls = |state: &AppState| {
            state.project().elements.values().filter(|e| e.category() == cc_core::Category::Wall).count()
        };
        let before = walls(&state);
        // Three walls, placed the way the tool places them.
        let pts = [DVec2::new(30.0, 30.0), DVec2::new(34.0, 30.0), DVec2::new(34.0, 33.0), DVec2::new(30.0, 33.0)];
        state.interaction.anchor = Some(pts[0]);
        for w in pts.windows(2) {
            let (at, depth) = (chain_at(&state), state.session.doc.undo_depth());
            create_wall(&mut state, level, type_id, w[0], w[1], 0.0);
            state.interaction.anchor = Some(w[1]);
            state.interaction.prev_dir = Some(w[0] - w[1]);
            chain_placed(&mut state, at, depth);
        }
        assert_eq!(walls(&state), before + 3);
        let ctx = egui::Context::default();
        // The keys themselves, through the app's shortcuts (issue #161).
        let press = |state: &mut AppState, key: egui::Key| {
            let modifiers = egui::Modifiers::COMMAND;
            let event = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            let input = egui::RawInput { events: vec![event], ..Default::default() };
            ctx.begin_pass(input);
            crate::app::shortcuts(&ctx, state);
            ctx.end_pass().textures_delta.clear();
        };
        // Ctrl+Z: the last wall goes, the chain goes on from its start, the tool stays.
        press(&mut state, egui::Key::Z);
        assert_eq!(walls(&state), before + 2);
        assert_eq!(state.interaction.anchor, Some(pts[2]));
        assert_eq!(state.interaction.prev_dir, Some(pts[1] - pts[2]));
        assert!(matches!(state.tool, Tool::Wall { .. }));
        // Ctrl+Y puts it back and the chain goes on from its end.
        press(&mut state, egui::Key::Y);
        assert_eq!((walls(&state), state.interaction.anchor), (before + 3, Some(pts[3])));
        // The quick access buttons do the same.
        run(&mut state, &ctx, UiCommand::Undo);
        assert_eq!((walls(&state), state.interaction.anchor), (before + 2, Some(pts[2])));
        run(&mut state, &ctx, UiCommand::Redo);
        assert_eq!((walls(&state), state.interaction.anchor), (before + 3, Some(pts[3])));
        // Backspace walks back the whole chain, then drops the start point.
        for (left, anchor) in [(2, pts[2]), (1, pts[1]), (0, pts[0])] {
            assert!(chain_back(&mut state));
            assert_eq!((walls(&state), state.interaction.anchor), (before + left, Some(anchor)));
        }
        assert!(chain_back(&mut state));
        assert_eq!(state.interaction.anchor, None);
        assert!(!chain_back(&mut state), "nothing left to take back");
        // A change made some other way is not undone by stepping back.
        state.interaction.anchor = Some(pts[0]);
        let (at, depth) = (chain_at(&state), state.session.doc.undo_depth());
        create_wall(&mut state, level, type_id, pts[0], pts[1], 0.0);
        state.interaction.anchor = Some(pts[1]);
        chain_placed(&mut state, at, depth);
        create_wall(&mut state, level, type_id, pts[2], pts[3], 0.0);
        assert!(chain_back(&mut state), "the anchor is dropped");
        assert_eq!(walls(&state), before + 2, "both walls stay");
    }

    #[test]
    fn space_turns_components_and_flips_doors() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        let pick = |state: &AppState, f: fn(&ElementKind) -> bool| {
            state.project().elements.values().find(|e| f(&e.kind)).map(|e| e.id).unwrap()
        };
        let comp = pick(&state, |k| matches!(k, ElementKind::Component(_)));
        let door = pick(&state, |k| matches!(k, ElementKind::Door(_)));
        let host = state.project().element(door).and_then(|e| e.as_hosted()).map(|h| h.host).unwrap();
        // A wall other than the door's: the door turns by itself.
        let wall = state.project().walls().map(|(e, _)| e.id).find(|id| *id != host).unwrap();
        let wall_before = state.project().element(wall).and_then(|e| e.as_wall()).cloned().unwrap();
        let before = state.project().element(comp).cloned().unwrap();
        state.selection = [comp, door, wall].into_iter().collect();
        let depth = state.session.doc.undo_depth();
        assert!(rotate_selection(&mut state));
        assert_eq!(state.session.doc.undo_depth(), depth + 1);
        assert_eq!(state.message, t!("msg-rotated"));
        // The wall flipped: the same line walked the other way.
        let wall_after = state.project().element(wall).and_then(|e| e.as_wall()).cloned().unwrap();
        assert_eq!((wall_after.start, wall_after.end), (wall_before.end, wall_before.start));
        let (ElementKind::Component(a), Some(ElementKind::Component(b))) =
            (&before.kind, state.project().element(comp).map(|e| &e.kind))
        else {
            panic!("component")
        };
        assert_eq!(b.rotation_deg, (a.rotation_deg + 90.0).rem_euclid(360.0));
        assert_eq!(a.position, b.position);
        assert!(matches!(state.project().element(door).map(|e| &e.kind), Some(ElementKind::Door(h)) if h.flip_facing));
        // Walls alone flip, their doors going with them (facing the same way).
        let facing = |state: &AppState| state.project().element(door).and_then(|e| e.as_hosted()).unwrap().flip_facing;
        let was = facing(&state);
        state.selection = [host, door].into_iter().collect();
        assert!(rotate_selection(&mut state));
        assert_eq!(state.message, t!("msg-walls-flipped"));
        assert_eq!(facing(&state), !was, "the door went with its wall, not turned again");
        // Nothing turnable selected: no undo step.
        let floor = pick(&state, |k| matches!(k, ElementKind::Floor(_)));
        state.selection = [floor].into_iter().collect();
        let depth = state.session.doc.undo_depth();
        assert!(!rotate_selection(&mut state));
        assert_eq!(state.session.doc.undo_depth(), depth);
    }

    /// Space while drawing a wall swaps its sides: the wall runs from the
    /// second point to the first, so its exterior is on the other side.
    #[test]
    fn a_flipped_wall_tool_draws_walls_the_other_way() {
        let mut state = AppState::new(cc_core::Document::new(crate::actions::new_project()));
        let level = state.project().levels[0].id;
        let type_id = state.project().default_type(Category::Wall).unwrap();
        let (a, b) = (DVec2::ZERO, DVec2::new(4.0, 0.0));
        state.interaction.wall_flip = true;
        create_wall(&mut state, level, type_id, a, b, 0.0);
        let (_, w) = state.project().walls().last().unwrap();
        assert_eq!((w.start, w.end), (b, a));
        // An arc keeps its side of the line: its bulge changes sign with the direction.
        create_wall(&mut state, level, type_id, a, b, 0.5);
        let (_, w) = state.project().walls().find(|(_, w)| w.bulge != 0.0).unwrap();
        assert_eq!((w.start, w.end, w.bulge), (b, a, -0.5));
    }

    #[test]
    fn end_handles_use_a_resize_cursor_along_the_element() {
        use egui::{CursorIcon as C, vec2};
        assert_eq!(resize_cursor(vec2(10.0, 0.0)), C::ResizeHorizontal);
        assert_eq!(resize_cursor(vec2(-10.0, 1.0)), C::ResizeHorizontal);
        assert_eq!(resize_cursor(vec2(0.0, -10.0)), C::ResizeVertical);
        // Screen y points down: towards the lower right is NW-SE.
        assert_eq!(resize_cursor(vec2(10.0, 10.0)), C::ResizeNwSe);
        assert_eq!(resize_cursor(vec2(10.0, -10.0)), C::ResizeNeSw);
    }

    #[test]
    fn far_from_guides_the_pointer_is_free() {
        let (p, level) = empty();
        let s = snap(
            &p,
            &ModelGeometry::default(),
            Some(level),
            DVec2::new(2.33, 1.71),
            None,
            &[],
            &[DVec2::new(5.0, 5.0)],
            SCALE,
            false,
        );
        assert_eq!(s.kind, SnapKind::Free);
        assert!(s.guides.iter().all(Option::is_none));
        // Endpoints still win over alignments.
        let s = snap(
            &p,
            &ModelGeometry::default(),
            Some(level),
            DVec2::new(5.01, 5.0),
            None,
            &[DVec2::new(5.0, 5.0)],
            &[DVec2::ZERO],
            SCALE,
            false,
        );
        assert_eq!(s.kind, SnapKind::Endpoint);
    }

    /// Wall corners and faces are snap points, not only the wall's axis:
    /// sketching a ceiling inside a room lands on the inner face.
    #[test]
    fn wall_faces_and_corners_snap() {
        let p = crate::home::sample_project("casa_simples").unwrap();
        let geom = ModelGeometry::build(&p);
        let (id, w) = geom.walls.iter().find(|(_, w)| w.arc.is_none() && w.half > 0.05).unwrap();
        let level = p.element(*id).unwrap().level;
        let corner = w.footprint()[0];
        let s = snap(&p, &geom, Some(level), corner + DVec2::splat(0.004), None, &[], &[], SCALE, false);
        assert_eq!(s.kind, SnapKind::Endpoint);
        assert!(s.point.distance(corner) < 1e-9, "{} vs {corner}", s.point);
        // Along the right face, just outside it.
        let (u0, u1) = w.inner_range();
        let face = w.world(u0 + (u1 - u0) * 0.3, -w.half);
        let s = snap(&p, &geom, Some(level), face - w.normal * 0.01, None, &[], &[], SCALE, false);
        assert_eq!(s.kind, SnapKind::Nearest);
        assert!(s.point.distance(face) < 1e-6, "{} vs {face}", s.point);
    }

    /// Issue #317: beams and footings have snap points like columns do:
    /// the ends and middle of a beam's line, the corners and the middles of
    /// the sides of both, a pad's center.
    #[test]
    fn beams_and_footings_snap() {
        let mut state = AppState::new(cc_core::Document::new(crate::actions::new_project()));
        let level = state.project().levels.first().map(|l| l.id).unwrap();
        let mut make = |name: &str, args: serde_json::Value| {
            ElementId(state.session.execute(name, args).unwrap()["id"].as_u64().unwrap())
        };
        let beam = make("beam_create", serde_json::json!({"level": level.0, "start": [0, 0], "end": [4, 0]}));
        let pad = make("footing_create", serde_json::json!({"level": level.0, "position": [10, 10], "rotation": 30}));
        let strip =
            make("strip_footing_create", serde_json::json!({"level": level.0, "start": [0, 20], "end": [6, 20]}));
        let (project, geom) = state.session.project_and_geometry();
        let near = DVec2::new(0.004, 0.003);
        let at = |p: DVec2| snap(project, geom, Some(level), p + near, None, &[], &[], SCALE, false);
        let hits = |p: DVec2, kind: SnapKind| {
            let s = at(p);
            assert_eq!(s.kind, kind, "at {p}");
            assert!(s.point.distance(p) < 1e-9, "{} vs {p}", s.point);
        };

        // The beam's location line, and the faces of its body.
        hits(DVec2::new(4.0, 0.0), SnapKind::Endpoint);
        hits(DVec2::new(2.0, 0.0), SnapKind::Midpoint);
        let body = geom.beams[&beam].footprint();
        assert!(body[0].distance(body[1]) > 0.05, "a beam with some width");
        hits(body[0], SnapKind::Endpoint);
        hits((body[0] + body[1]) * 0.5, SnapKind::Midpoint);
        let on_face = body[0].lerp(body[1], 0.3);
        assert_eq!(at(on_face).kind, SnapKind::Nearest);

        // The pad: its center, its corners and the middles of its sides.
        hits(DVec2::new(10.0, 10.0), SnapKind::Center);
        let outline = geom.foundations[&pad].footprint.clone();
        assert_eq!(outline.len(), 4);
        hits(outline[2], SnapKind::Endpoint);
        hits((outline[0] + outline[1]) * 0.5, SnapKind::Midpoint);

        // The strip: the ends and middle of its line, and its corners.
        hits(DVec2::new(6.0, 20.0), SnapKind::Endpoint);
        hits(DVec2::new(3.0, 20.0), SnapKind::Midpoint);
        hits(geom.foundations[&strip].footprint[0], SnapKind::Endpoint);

        // On another level they are not there.
        let s = snap(project, geom, None, DVec2::new(2.0, 0.0) + near, None, &[], &[], SCALE, false);
        assert_eq!(s.kind, SnapKind::Free);
    }

    /// The snap settings turn each kind off; the tool's own points stay.
    #[test]
    fn snap_settings_choose_the_kinds() {
        use crate::snaps::{SnapOption, SnapSettings};
        let model = ModelSnaps {
            ends: vec![DVec2::ZERO, DVec2::new(4.0, 0.0)],
            mids: vec![DVec2::new(2.0, 0.0)],
            centers: vec![DVec2::new(8.0, 8.0)],
            lines: vec![(DVec2::ZERO, DVec2::new(4.0, 0.0)), (DVec2::new(1.0, -1.0), DVec2::new(1.0, 1.0))],
            arcs: Vec::new(),
        };
        let cad = cc_core::cad::CadSnap::default();
        let kind = |on: &SnapSettings, p: DVec2, extra: &[DVec2]| {
            snap_with(&model, p + DVec2::new(0.003, 0.004), None, extra, &[], SCALE, false, DVec2::X, &cad, on).kind
        };
        let all = SnapSettings::default();
        let without = |o: SnapOption| {
            let mut s = all;
            *s.get_mut(o) = false;
            s.effective()
        };
        let cases = [
            (DVec2::new(4.0, 0.0), SnapOption::Endpoint, SnapKind::Endpoint),
            (DVec2::new(2.0, 0.0), SnapOption::Midpoint, SnapKind::Midpoint),
            (DVec2::new(8.0, 8.0), SnapOption::Center, SnapKind::Center),
            (DVec2::new(1.0, 0.0), SnapOption::Intersection, SnapKind::Intersection),
            (DVec2::new(3.0, 0.0), SnapOption::Nearest, SnapKind::Nearest),
        ];
        for (p, option, expected) in cases {
            assert_eq!(kind(&all, p, &[]), expected, "{option:?} on");
            assert_ne!(kind(&without(option), p, &[]), expected, "{option:?} off");
            assert_eq!(kind(&without(SnapOption::Enabled), p, &[]), SnapKind::Free, "all off at {p}");
        }
        // Guides from an acquired point.
        let guided = |on: &SnapSettings| {
            snap_with(
                &model,
                DVec2::new(20.0, 30.004),
                None,
                &[],
                &[DVec2::new(15.0, 30.0)],
                SCALE,
                false,
                DVec2::X,
                &cad,
                on,
            )
            .kind
        };
        assert_eq!(guided(&all), SnapKind::Alignment);
        assert_eq!(guided(&without(SnapOption::Alignment)), SnapKind::Free);
        // The points a tool passes itself (the start of a chain) always snap.
        let own = [DVec2::new(30.0, 30.0)];
        assert_eq!(kind(&without(SnapOption::Enabled), own[0], &own), SnapKind::Endpoint);
    }

    /// With *every element* on, the tools snap to what the view draws.
    #[test]
    fn the_view_s_elements_are_snapped_to() {
        let mut state = AppState::new(cc_core::Document::new(crate::actions::new_project()));
        let level = state.project().levels.first().map(|l| l.id).unwrap();
        let plan = state.project().views.values().find(|v| v.level() == Some(level)).map(|v| v.id).unwrap();
        state.active_view = Some(plan);
        let pile = state.session.execute("pile_create", serde_json::json!({"level": level.0, "position": [3, 3]}));
        let pile = ElementId(pile.unwrap()["id"].as_u64().unwrap());
        let drawing = state.drawing(plan).unwrap();
        // Any line the plan draws for the pile, away from its center.
        let (a, b) = drawing
            .prims
            .iter()
            .find_map(|p| match p {
                cc_views::Prim::Line { a, b, element: Some(e), style, .. }
                    if *e == pile && *style != cc_views::LineStyle::Annotation && a.distance(*b) > 0.01 =>
                {
                    Some((*a, *b))
                }
                _ => None,
            })
            .unwrap();
        let p = a.lerp(b, 0.3);
        let s = snap_at(&mut state, Some(level), p, None, &[], 2000.0, false);
        assert!(!s.is_free(), "{:?} on the pile's line {a} {b}", s.kind);
        state.prefs.snaps.elements = false;
        state.interaction.tracked.clear();
        let s = snap_at(&mut state, Some(level), p, None, &[], 2000.0, false);
        assert!(s.is_free(), "{:?} without the view's elements", s.kind);
    }
}
