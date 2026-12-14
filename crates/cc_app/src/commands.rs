//! Interface commands: every ribbon, quick access and palette entry is a
//! [`UiCommand`], so its label, shortcut, description, the engine command it
//! runs and whether it is available now (and why not) are defined once and
//! read by every place that shows it.

use crate::actions;
use crate::icons::{Badge, Icon};
use crate::ribbon::{category_icon, dimension_icon};
use crate::state::{AppState, PendingAction};
use crate::t;
use crate::tools::{ComponentGroup, DimensionMode, Tool};
use cc_core::{Category, ViewCategory};

/// The user's two-letter keys by command id (empty: no keys), as
/// Preferences → Shortcuts sets them; `preferences::sync_look` keeps it in
/// step with the preferences.
static KEY_OVERRIDES: std::sync::RwLock<std::collections::BTreeMap<String, String>> =
    std::sync::RwLock::new(std::collections::BTreeMap::new());

/// Use `keys` (command id → two letters, or empty) as the custom shortcuts.
pub fn set_key_overrides(keys: &std::collections::BTreeMap<String, String>) {
    if let Ok(mut current) = KEY_OVERRIDES.write()
        && *current != *keys
    {
        current.clone_from(keys);
    }
}

/// Two ASCII capital letters, the form of the keys typed in a view.
pub fn is_letter_keys(keys: &str) -> bool {
    keys.len() == 2 && keys.chars().all(|c| c.is_ascii_uppercase())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiCommand {
    Home,
    New,
    Open,
    Save,
    SaveAs,
    CloseProject,
    ImportIfc,
    /// Open a Revit project (.rvt) as a new project, converted to IFC first.
    #[cfg(feature = "rvt")]
    ImportRvt,
    /// Import a DWG or DXF drawing into the active view.
    ImportCad,
    /// Import a picture or an SVG drawing into the active view.
    ImportImage,
    /// Insert a SketchUp model into the open project.
    ImportSkp,
    /// Insert a Wavefront OBJ model into the open project.
    ImportObj,
    /// Insert a glTF model (.glb, .gltf) into the open project.
    ImportGltf,
    ExportIfc,
    ExportGltf,
    ExportPdf,
    ExportSvg,
    ExportImage,
    ExportDxf,
    About,
    CheckUpdates,
    Preferences,
    Undo,
    Redo,
    Default3D,
    /// The placement tool of a model category.
    Place(Category),
    /// Start the column or beam tool on a type of the given structural material.
    StructurePlace(Category, cc_core::StructuralMaterial),
    NewComponent,
    LoadComponent,
    ComponentLibrary,
    /// Open the component modeling environment on the selected component.
    EditComponent,
    /// Environment tools and actions.
    CompExtrusion,
    CompRevolution,
    CompSweep,
    CompBlend,
    CompRefPlane,
    CompDimension,
    CompEqual,
    CompConnector,
    CompSaveFile,
    CompFinish,
    CompCancel,
    /// Sketch mode: drawing tools, picking the walls, finish and cancel.
    SketchLine,
    SketchRect,
    SketchPolygon,
    SketchPolygonOut,
    SketchCircle,
    SketchEllipse,
    SketchSpline,
    SketchArc3,
    SketchArcCenter,
    SketchArcTangent,
    /// A measured point of a terrain (its elevation from the options bar).
    SketchPoint,
    SketchPickWalls,
    SketchFinish,
    SketchCancel,
    /// The wall tool's *Fillet* mode: an arc wall rounding the corner of two walls.
    WallFillet,
    /// The wall tool's *Pick Lines* mode: walls along detail lines and grids.
    WallPickLines,
    /// The Detail Line tool's *Fillet Arc*: an arc rounding the corner of two straight detail lines.
    DetailFillet,
    /// Open the sketch of the selected floor, ceiling, roof or mass.
    EditBoundary,
    /// Open the profile of the selected sweep's type in a sketch.
    EditProfile,
    /// Open the elevation profile of the selected wall in a sketch.
    EditWallProfile,
    /// Remove the selected wall's elevation profile.
    ResetWallProfile,
    /// Open the active sheet's title block in the editor.
    EditTitleBlock,
    /// Create a title block from the standard layout and open it.
    NewTitleBlock,
    /// Sketch lines and arcs of a title block.
    TbLines,
    /// Place a text on a title block.
    TbText,
    /// Place a picture on a title block.
    TbImage,
    Select,
    SelectInstances,
    ColumnsAtGrids,
    /// Opens the Grid Frame dialog.
    GridFrame,
    SteelBuilding,
    /// Opens the Wall Framing dialog for light steel.
    LightSteelFrame,
    /// Opens the Wall Framing dialog for wood.
    WoodFrame,
    AlignGridEnds,
    BeamsOnGrids,
    BeamsBetweenColumns,
    StructuralSchedules,
    FootingsUnderColumns,
    StripFootingsUnderWalls,
    FoundationSlab,
    SlabJoinSupports,
    AnalyticalView,
    AnalyticalExport,
    Truss,
    /// Brace the bay between two selected columns, else start the Bracing tool.
    Bracing,
    TypicalRebar,
    /// Reinforce the selected pile caps, else the active level's caps without reinforcement.
    PileCapRebar,
    /// Reinforce the selected piles and the selected caps' piles, else the active level's.
    PileRebar,
    /// Place connections of a kind on the selected members, else the active level's.
    Connection(cc_core::connection::ConnectionKind),
    RebarView,
    SteelSchedule,
    StructuralPlan,
    NumberStructure,
    StructureTags,
    PlaceFixture,
    PlaceDevice,
    Systems,
    PlumbingPlan,
    ElectricalPlan,
    MepSchedules,
    MepConnect,
    MepSizing,
    PanelDiagram,
    /// Place a communications or lightning protection device (its built-in type made on first use).
    PlaceDeviceOf(cc_core::DeviceKind),
    EarthRing,
    LpsCheck,
    Cabling,
    CommunicationsPlan,
    LightningPlan,
    Dimension(DimensionMode),
    Text,
    LevelMarkPlan,
    LevelMarkSection,
    AddLeader,
    DetailLine,
    FilledRegion,
    MaskingRegion,
    LineStyles,
    /// Opens the Tag Types dialog: tag and view mark types.
    TagTypes,
    BrowserOrganization,
    DetailComponent,
    CreateDetailComponent,
    Move,
    CopyElements,
    Rotate,
    MirrorPick,
    MirrorDraw,
    /// Swap the exterior and interior sides of the selected walls (Space).
    FlipWalls,
    Array,
    Align,
    PushPull,
    /// Walls, floors and a roof from the selected masses.
    MassWalls,
    MassSlabs,
    MassRoof,
    Offset,
    TrimCorner,
    TrimExtend,
    Split,
    ToggleJoin,
    Measure,
    JoinGeometry,
    UnjoinGeometry,
    /// Pick a roof (a wing or bay), then the roof it meets.
    JoinRoof,
    /// Unjoin the selected roofs from the roofs they were joined to.
    UnjoinRoof,
    AttachTop,
    DetachTop,
    /// Paint faces with a material in a 3D view.
    Paint,
    RemovePaint,
    Group,
    Ungroup,
    /// Edit the selected group: its members can be picked one by one.
    EditGroup,
    /// End Edit Group.
    FinishGroup,
    /// Put the selected elements into the group (the one being edited, or
    /// the one the selection touches).
    AddToGroup,
    /// Take the selected members out of the group being edited.
    RemoveFromGroup,
    RenameGroup,
    /// Place copies of the selected group with clicks.
    PlaceGroup,
    /// Explode the selected imported drawing into native 2D elements.
    Explode,
    Pin,
    Unpin,
    Delete,
    Paste,
    Cut,
    ClipboardCopy,
    MatchType,
    /// Start the tool that draws an element like the selected one (#405).
    CreateSimilar,
    FloorPlan,
    CeilingPlan,
    New3D,
    Section,
    /// Draw a callout: a detail view of a region of the active view.
    Callout,
    /// Place an interior elevation marker in a space of the active plan.
    InteriorElevation,
    /// Interior elevations of the selected rooms, a marker at each room's point.
    RoomInteriorElevations,
    Elevations,
    Legend,
    DraftingView,
    Schedule,
    Sheet,
    ZoomFit,
    /// Close every view tab but the active one.
    CloseInactiveViews,
    VisibilityGraphics,
    ViewFilters,
    ViewTemplates,
    SunSettings,
    /// Switch the active 3D view between perspective and orthographic projection.
    ToggleProjection,
    /// Path trace the active 3D view in the render window.
    Render,
    OverrideGraphics,
    HideInView,
    /// Show the elements hidden in the active view again.
    UnhideInView,
    /// Reveal Hidden: draw what is hidden in the active view, to pick and unhide it.
    RevealHidden,
    TempHide,
    TempIsolate,
    TempHideCategory,
    TempIsolateCategory,
    TempReset,
    TempPermanent,
    Phases,
    DesignOptions,
    ActiveOption,
    Demolish,
    /// Click placed components to run their actions.
    Interact,
    CurtainGrid,
    ProjectInfo,
    SiteLocation,
    /// Opens the Property Line by Table dialog (distances and bearings).
    PropertyLineTable,
    Units,
    Levels,
    Materials,
    FillPatterns,
    Profiles,
    /// The Pipe Catalog: pipe series, their sizes and fittings, and types made from them.
    PipeCatalog,
    MacroRecord,
    MacroRun,
    /// Open or close the macro editor.
    MacroEditor,
    /// Open or close the visual programming editor.
    VisualProgramming,
    Plugins,
    PluginCommands,
    /// Open or close the Plugin console.
    PluginConsole,
    ToggleRibbon,
    CommandPalette,
}

/// Communications and lightning protection devices placed by a tool of their own.
pub const DEVICE_TOOLS: [cc_core::DeviceKind; 4] = [
    cc_core::DeviceKind::AirTerminal,
    cc_core::DeviceKind::EarthElectrode,
    cc_core::DeviceKind::Rack,
    cc_core::DeviceKind::DataOutlet,
];

/// Model categories placed by a tool of their own (dimensions and text have their own commands).
const PLACED: [Category; 29] = [
    Category::Wall,
    Category::Door,
    Category::Window,
    Category::Niche,
    Category::WallOpening,
    Category::Floor,
    Category::Ceiling,
    Category::Roof,
    Category::Stair,
    Category::Ramp,
    Category::Railing,
    Category::Sweep,
    Category::Room,
    Category::RoomSeparator,
    Category::Component,
    Category::Grid,
    Category::Column,
    Category::Beam,
    Category::Foundation,
    Category::Pipe,
    Category::Conduit,
    Category::CableTray,
    Category::Valve,
    Category::LightningConductor,
    Category::Mass,
    Category::Shaft,
    Category::Topography,
    Category::Pad,
    Category::PropertyLine,
];

impl UiCommand {
    /// Every command, in ribbon order.
    pub fn all() -> Vec<UiCommand> {
        use UiCommand::*;
        let mut all = vec![
            Home,
            New,
            Open,
            Save,
            SaveAs,
            CloseProject,
            ImportIfc,
            #[cfg(feature = "rvt")]
            ImportRvt,
            ImportCad,
            ImportImage,
            ImportSkp,
            ImportObj,
            ImportGltf,
            ExportIfc,
            ExportGltf,
            ExportPdf,
            ExportSvg,
            ExportImage,
            ExportDxf,
            About,
            CheckUpdates,
            Preferences,
            Undo,
            Redo,
            Default3D,
        ];
        all.extend(PLACED.map(Place));
        all.extend([NewComponent, LoadComponent, ComponentLibrary, EditComponent, Select, SelectInstances]);
        all.extend([
            CompExtrusion,
            CompRevolution,
            CompSweep,
            CompBlend,
            CompRefPlane,
            CompDimension,
            CompEqual,
            CompConnector,
            CompSaveFile,
            CompFinish,
            CompCancel,
        ]);
        all.extend([
            SketchLine,
            SketchRect,
            SketchPolygon,
            SketchPolygonOut,
            SketchCircle,
            SketchEllipse,
            SketchSpline,
            SketchArc3,
            SketchArcCenter,
            SketchArcTangent,
            SketchPoint,
            SketchPickWalls,
            SketchFinish,
            SketchCancel,
            WallFillet,
            WallPickLines,
            DetailFillet,
            EditBoundary,
            EditProfile,
            EditWallProfile,
            ResetWallProfile,
            EditTitleBlock,
            NewTitleBlock,
            TbLines,
            TbText,
            TbImage,
        ]);
        all.extend([
            AlignGridEnds,
            ColumnsAtGrids,
            GridFrame,
            SteelBuilding,
            LightSteelFrame,
            WoodFrame,
            BeamsOnGrids,
            BeamsBetweenColumns,
            StructuralSchedules,
        ]);
        all.extend([FootingsUnderColumns, StripFootingsUnderWalls, FoundationSlab, SlabJoinSupports]);
        all.extend([AnalyticalView, AnalyticalExport, Truss, Bracing, TypicalRebar, PileCapRebar, PileRebar]);
        all.extend([RebarView, SteelSchedule]);
        all.extend(cc_core::connection::ConnectionKind::ALL.map(Connection));
        all.extend([StructuralPlan, NumberStructure, StructureTags]);
        all.extend([PlaceFixture, PlaceDevice, MepConnect, Systems, MepSizing, PlumbingPlan, ElectricalPlan]);
        all.extend([MepSchedules, PanelDiagram]);
        all.extend(DEVICE_TOOLS.map(PlaceDeviceOf));
        all.extend([EarthRing, LpsCheck, Cabling, CommunicationsPlan, LightningPlan]);
        all.extend(DimensionMode::ALL.map(Dimension));
        all.extend([
            Text,
            LevelMarkPlan,
            LevelMarkSection,
            AddLeader,
            DetailLine,
            FilledRegion,
            MaskingRegion,
            LineStyles,
            TagTypes,
            BrowserOrganization,
            DetailComponent,
            CreateDetailComponent,
            Move,
            CopyElements,
            Rotate,
            MirrorPick,
            MirrorDraw,
            FlipWalls,
            Array,
            Align,
            PushPull,
            MassWalls,
            MassSlabs,
            MassRoof,
            Offset,
            TrimCorner,
            TrimExtend,
            Split,
            ToggleJoin,
            Measure,
            JoinGeometry,
            UnjoinGeometry,
            JoinRoof,
            UnjoinRoof,
            AttachTop,
            DetachTop,
            Paint,
            RemovePaint,
            Group,
            Ungroup,
            EditGroup,
            FinishGroup,
            AddToGroup,
            RemoveFromGroup,
            RenameGroup,
            PlaceGroup,
            Explode,
            Pin,
            Unpin,
            Delete,
            Paste,
            Cut,
            ClipboardCopy,
            MatchType,
            CreateSimilar,
            FloorPlan,
            CeilingPlan,
            New3D,
            Section,
            Callout,
            InteriorElevation,
            RoomInteriorElevations,
            Elevations,
            Legend,
            DraftingView,
            Schedule,
            Sheet,
            ZoomFit,
            CloseInactiveViews,
            VisibilityGraphics,
            ViewFilters,
            ViewTemplates,
            SunSettings,
            ToggleProjection,
            Render,
            OverrideGraphics,
            HideInView,
            UnhideInView,
            RevealHidden,
            TempHide,
            TempIsolate,
            TempHideCategory,
            TempIsolateCategory,
            TempReset,
            TempPermanent,
            Phases,
            DesignOptions,
            ActiveOption,
            Demolish,
            Interact,
            CurtainGrid,
            ProjectInfo,
            SiteLocation,
            PropertyLineTable,
            Units,
            Levels,
            Materials,
            FillPatterns,
            Profiles,
            PipeCatalog,
            MacroRecord,
            MacroRun,
            MacroEditor,
            VisualProgramming,
            Plugins,
            PluginCommands,
            PluginConsole,
            ToggleRibbon,
            CommandPalette,
        ]);
        all
    }

    /// The command a two-letter key sequence runs.
    pub fn from_keys(keys: &str) -> Option<UiCommand> {
        Self::all().into_iter().find(|c| c.shortcut().as_deref() == Some(keys))
    }

    /// The command named `id` (see [`UiCommand::id`]).
    pub fn from_id(id: &str) -> Option<UiCommand> {
        Self::all().into_iter().find(|c| c.id() == id)
    }

    pub fn icon(self) -> Icon {
        use UiCommand::*;
        match self {
            Home => Icon::Home,
            New => Icon::New,
            Open | ImportIfc | ImportSkp | ImportObj | ImportGltf => Icon::Open,
            #[cfg(feature = "rvt")]
            ImportRvt => Icon::Open,
            Save => Icon::Save,
            SaveAs => Icon::SaveAs,
            CloseProject => Icon::CloseProject,
            ExportIfc | ExportGltf => Icon::Export,
            ExportPdf | ExportSvg | Sheet => Icon::Sheet,
            ExportImage => Icon::Image,
            ExportDxf => Icon::CadImport,
            ImportCad => Icon::CadImport,
            ImportImage => Icon::Image,
            About => Icon::About,
            CheckUpdates => Icon::Update,
            Preferences => Icon::Settings,
            Undo => Icon::Undo,
            Redo => Icon::Redo,
            Default3D | New3D => Icon::View3D,
            Place(category) | StructurePlace(category, _) => category_icon(category),
            NewComponent | LoadComponent | EditComponent => Icon::Component,
            CompExtrusion => Icon::Extrusion,
            CompRevolution => Icon::Revolution,
            CompSweep => Icon::Sweep,
            CompBlend => Icon::Blend,
            CompRefPlane => Icon::RefPlane,
            CompDimension => Icon::Dimension,
            CompEqual => Icon::Equal,
            CompConnector => Icon::Connector,
            CompSaveFile => Icon::Save,
            CompFinish => Icon::Finish,
            CompCancel => Icon::Close,
            SketchLine => Icon::DrawLine,
            SketchRect => Icon::DrawRect,
            SketchPolygon => Icon::DrawPolygon,
            SketchPolygonOut => Icon::DrawPolygonOut,
            SketchCircle => Icon::DrawCircle,
            SketchEllipse => Icon::DrawEllipse,
            SketchSpline => Icon::DrawSpline,
            SketchArc3 => Icon::DrawArc3,
            SketchArcCenter => Icon::DrawArcCenter,
            SketchArcTangent => Icon::DrawArcTangent,
            SketchPoint => Icon::DrawPoint,
            SketchPickWalls => Icon::Wall,
            SketchFinish => Icon::Finish,
            SketchCancel => Icon::Close,
            WallFillet => Icon::DrawFillet,
            WallPickLines => Icon::PickLines,
            DetailFillet => Icon::DrawFillet,
            EditBoundary => Icon::EditBoundary,
            EditProfile => Icon::EditProfile,
            EditWallProfile | ResetWallProfile => Icon::WallProfile,
            EditTitleBlock | NewTitleBlock => Icon::TitleBlock,
            TbLines => Icon::DrawLine,
            TbText => Icon::Text,
            TbImage => Icon::Image,
            ComponentLibrary => Icon::Library,
            Select => Icon::Select,
            SelectInstances => Icon::SelectInstances,
            ColumnsAtGrids => Icon::ColumnsAtGrids,
            GridFrame => Icon::GridFrame,
            SteelBuilding => Icon::SteelBuilding,
            LightSteelFrame | WoodFrame => Icon::WallFraming,
            AlignGridEnds => Icon::AlignGridEnds,
            BeamsOnGrids => Icon::BeamsOnGrids,
            BeamsBetweenColumns => Icon::BeamsBetweenColumns,
            StructuralSchedules => Icon::Schedule,
            FootingsUnderColumns => Icon::FootingsUnderColumns,
            StripFootingsUnderWalls => Icon::StripFooting,
            FoundationSlab => Icon::FoundationSlab,
            SlabJoinSupports => Icon::SlabSupports,
            AnalyticalView | AnalyticalExport => Icon::Analytical,
            Truss => Icon::Truss,
            Bracing => Icon::Brace,
            TypicalRebar => Icon::Rebar,
            PileCapRebar => Icon::RebarPileCap,
            PileRebar => Icon::RebarPile,
            Connection(_) => Icon::Connection,
            RebarView => Icon::RebarView,
            SteelSchedule => Icon::Schedule,
            StructuralPlan => Icon::StructuralPlan,
            NumberStructure => Icon::NumberMarks,
            StructureTags => Icon::StructureTags,
            PlaceFixture => Icon::PlumbingFixture,
            PlaceDevice => Icon::Outlet,
            PlaceDeviceOf(d) => match d {
                cc_core::DeviceKind::AirTerminal => Icon::AirTerminal,
                cc_core::DeviceKind::EarthElectrode => Icon::EarthElectrode,
                cc_core::DeviceKind::Rack => Icon::Rack,
                _ => Icon::DataOutlet,
            },
            EarthRing => Icon::EarthRing,
            LpsCheck => Icon::LpsCheck,
            Cabling => Icon::Cabling,
            LightningPlan => Icon::LightningPlan,
            CommunicationsPlan => Icon::CommunicationsPlan,
            Systems => Icon::Systems,
            PlumbingPlan => Icon::PlumbingPlan,
            ElectricalPlan => Icon::ElectricalPlan,
            MepSchedules => Icon::Schedule,
            MepConnect => Icon::Connect,
            MepSizing => Icon::Sizing,
            PanelDiagram => Icon::Systems,
            Dimension(mode) => dimension_icon(mode),
            Text => Icon::Text,
            DetailLine => Icon::DetailLine,
            DetailComponent | CreateDetailComponent => Icon::DetailComponent,
            FilledRegion => Icon::FilledRegion,
            MaskingRegion => Icon::MaskingRegion,
            LineStyles => Icon::LineStyles,
            TagTypes => Icon::TagTypes,
            BrowserOrganization => Icon::BrowserOrganization,
            LevelMarkPlan => Icon::LevelMarkPlan,
            LevelMarkSection => Icon::LevelMarkSection,
            AddLeader => Icon::Leader,
            Move => Icon::Move,
            CopyElements | ClipboardCopy => Icon::Copy,
            Rotate => Icon::Rotate,
            MirrorPick => Icon::MirrorPick,
            MirrorDraw | FlipWalls => Icon::MirrorDraw,
            Array => Icon::Array,
            Align => Icon::Align,
            PushPull => Icon::PushPull,
            MassWalls => Icon::Wall,
            MassSlabs => Icon::Floor,
            MassRoof => Icon::Roof,
            Offset => Icon::Offset,
            TrimCorner => Icon::TrimCorner,
            TrimExtend => Icon::TrimExtend,
            Split => Icon::Split,
            ToggleJoin => Icon::Join,
            Measure => Icon::Measure,
            JoinGeometry => Icon::JoinGeometry,
            Group => Icon::Group,
            Ungroup => Icon::Ungroup,
            EditGroup => Icon::GroupEdit,
            FinishGroup => Icon::Finish,
            AddToGroup => Icon::GroupAdd,
            RemoveFromGroup => Icon::GroupRemove,
            RenameGroup => Icon::Rename,
            PlaceGroup => Icon::Group,
            Explode => Icon::Explode,
            UnjoinGeometry => Icon::UnjoinGeometry,
            JoinRoof | UnjoinRoof => Icon::RoofJoin,
            AttachTop | DetachTop => Icon::AttachTop,
            Paint | RemovePaint => Icon::Paint,
            Pin => Icon::Pin,
            Unpin => Icon::Unpin,
            Delete => Icon::Delete,
            Paste => Icon::Paste,
            Cut => Icon::Cut,
            MatchType => Icon::MatchType,
            CreateSimilar => Icon::CreateSimilar,
            FloorPlan => Icon::FloorPlan,
            CeilingPlan => Icon::CeilingPlan,
            Section => Icon::Section,
            Callout => Icon::Callout,
            InteriorElevation | RoomInteriorElevations => Icon::Elevation,
            Elevations => Icon::Elevation,
            Legend => Icon::Legend,
            DraftingView => Icon::DraftingView,
            Schedule => Icon::Schedule,
            ZoomFit => Icon::ZoomFit,
            CloseInactiveViews => Icon::CloseViews,
            VisibilityGraphics => Icon::Visibility,
            ViewFilters => Icon::Filter,
            ViewTemplates => Icon::ViewTemplate,
            SunSettings => Icon::Sun,
            ToggleProjection => Icon::Projection,
            Render => Icon::Render,
            OverrideGraphics => Icon::OverrideGraphics,
            HideInView | TempHide | TempHideCategory | TempPermanent => Icon::Hide,
            TempIsolate | TempIsolateCategory => Icon::Isolate,
            TempReset => Icon::ResetTemporary,
            UnhideInView => Icon::Unhide,
            RevealHidden => Icon::RevealHidden,
            Phases => Icon::Phases,
            DesignOptions => Icon::DesignOptions,
            ActiveOption => Icon::ActiveOption,
            Demolish => Icon::Demolish,
            Interact => Icon::Interact,
            CurtainGrid => Icon::CurtainGrid,
            ProjectInfo => Icon::ProjectInfo,
            SiteLocation => Icon::SiteLocation,
            PropertyLineTable => Icon::PropertyLineTable,
            Units => Icon::Dimension,
            Levels => Icon::Levels,
            Materials => Icon::Materials,
            FillPatterns => Icon::FillPatterns,
            Profiles => Icon::Profiles,
            PipeCatalog => Icon::PipeCatalog,
            MacroRecord => Icon::MacroRecord,
            MacroRun => Icon::MacroRun,
            MacroEditor => Icon::MacroEdit,
            VisualProgramming => Icon::Graph,
            Plugins | PluginCommands | PluginConsole => Icon::Plugin,
            ToggleRibbon => Icon::ChevronUp,
            CommandPalette => Icon::Search,
        }
    }

    /// The mark of the kind of action: creating, importing, exporting.
    pub fn badge(self) -> Option<Badge> {
        use UiCommand::*;
        match self {
            NewComponent
            | FloorPlan
            | CeilingPlan
            | New3D
            | Legend
            | DraftingView
            | Schedule
            | StructuralSchedules
            | Sheet
            | SteelSchedule
            | StructuralPlan
            | PlumbingPlan
            | ElectricalPlan
            | MepSchedules
            | PanelDiagram
            | NewTitleBlock
            | PlaceGroup
            | CreateDetailComponent => Some(Badge::New),
            ImportIfc | ImportCad | ImportImage | ImportSkp | ImportObj | ImportGltf | LoadComponent => {
                Some(Badge::Import)
            }
            #[cfg(feature = "rvt")]
            ImportRvt => Some(Badge::Import),
            ExportPdf | ExportSvg | ExportImage | ExportDxf | AnalyticalExport => Some(Badge::Export),
            Delete | DetachTop | UnjoinRoof | RemovePaint | ResetWallProfile => Some(Badge::Remove),
            _ => None,
        }
    }

    /// Button label.
    pub fn label(self, state: &AppState) -> String {
        use UiCommand::*;
        match self {
            Home => t!("action-home"),
            New => t!("action-new"),
            Open => t!("action-open"),
            Save => t!("action-save"),
            SaveAs => t!("action-save-as"),
            CloseProject => t!("action-close-project"),
            ImportIfc => t!("action-import-ifc"),
            #[cfg(feature = "rvt")]
            ImportRvt => t!("action-import-rvt"),
            ImportCad => t!("action-import-cad"),
            ImportImage => t!("action-import-image"),
            ImportSkp => t!("action-import-skp"),
            ImportObj => t!("action-import-obj"),
            ImportGltf => t!("action-import-gltf"),
            ExportIfc => t!("action-export-ifc"),
            ExportGltf => t!("action-export-gltf"),
            ExportPdf => t!("action-export-pdf"),
            ExportSvg => t!("action-export-svg"),
            ExportImage => t!("action-export-image"),
            ExportDxf => t!("action-export-dxf"),
            About => t!("dlg-about"),
            CheckUpdates => t!("action-check-updates"),
            Preferences => t!("action-preferences"),
            Undo => t!("action-undo"),
            Redo => t!("action-redo"),
            Default3D => t!("action-default-3d"),
            Place(category) | StructurePlace(category, _) => place_label(category),
            NewComponent => t!("action-new-component"),
            EditComponent => t!("action-edit-component"),
            CompExtrusion => t!("comp-env-extrusion"),
            CompRevolution => t!("comp-env-revolution"),
            CompSweep => t!("comp-env-sweep"),
            CompBlend => t!("comp-env-blend"),
            CompRefPlane => t!("comp-env-ref-plane"),
            CompDimension => t!("comp-env-dimension"),
            CompEqual => t!("comp-env-equal"),
            CompConnector => t!("comp-env-connector"),
            CompSaveFile => t!("action-save-component"),
            CompFinish => t!("comp-env-finish"),
            CompCancel => t!("comp-env-cancel"),
            SketchLine => t!("sketch-tool-line"),
            SketchRect => t!("sketch-tool-rect"),
            SketchPolygon => t!("sketch-tool-polygon"),
            SketchPolygonOut => t!("sketch-tool-polygon-out"),
            SketchCircle => t!("sketch-tool-circle"),
            SketchEllipse => t!("sketch-tool-ellipse"),
            SketchSpline => t!("sketch-tool-spline"),
            SketchArc3 => t!("sketch-tool-arc3"),
            SketchArcCenter => t!("sketch-tool-arc-center"),
            SketchArcTangent => t!("sketch-tool-arc-tangent"),
            SketchPoint => t!("sketch-tool-point"),
            SketchPickWalls => t!("sketch-from-walls"),
            SketchFinish => t!("sketch-finish-mode"),
            SketchCancel => t!("sketch-cancel-mode"),
            WallFillet => t!("wall-tool-fillet"),
            WallPickLines => t!("wall-tool-pick-lines"),
            DetailFillet => t!("wall-tool-fillet"),
            EditBoundary => t!("edit-boundary"),
            EditProfile => t!("edit-profile"),
            EditWallProfile => t!("edit-wall-profile"),
            ResetWallProfile => t!("reset-wall-profile"),
            EditTitleBlock => t!("action-edit-title-block"),
            NewTitleBlock => t!("action-new-title-block"),
            TbLines => t!("tb-tool-lines"),
            TbText => t!("tb-tool-text"),
            TbImage => t!("tb-tool-image"),
            LoadComponent => t!("action-load-component"),
            ComponentLibrary => t!("action-component-library"),
            Select => t!("tool-select"),
            SelectInstances => t!("action-select-instances"),
            ColumnsAtGrids => t!("action-columns-at-grids"),
            GridFrame => t!("action-grid-frame"),
            SteelBuilding => t!("action-steel-building"),
            LightSteelFrame => t!("action-light-steel-frame"),
            WoodFrame => t!("action-wood-frame"),
            AlignGridEnds => t!("action-align-grid-ends"),
            BeamsOnGrids => t!("action-beams-on-grids"),
            BeamsBetweenColumns => t!("action-beams-between-columns"),
            StructuralSchedules => t!("action-structural-schedules"),
            FootingsUnderColumns => t!("action-footings-under-columns"),
            StripFootingsUnderWalls => t!("action-strip-footings-under-walls"),
            FoundationSlab => t!("tool-foundation-slab"),
            SlabJoinSupports => t!("action-slab-join-supports"),
            AnalyticalView => t!("action-analytical-view"),
            AnalyticalExport => t!("action-analytical-export"),
            Truss => t!("tool-truss"),
            Bracing => t!("action-bracing"),
            TypicalRebar => t!("action-rebar-typical"),
            PileCapRebar => t!("action-pile-cap-rebar"),
            PileRebar => t!("action-pile-rebar"),
            Connection(kind) => crate::i18n::tr(kind.key()),
            RebarView => t!("action-rebar-view"),
            SteelSchedule => t!("action-steel-schedule"),
            StructuralPlan => t!("action-structural-plan"),
            NumberStructure => t!("action-number-structure"),
            StructureTags => t!("action-structure-tags"),
            PlaceFixture => t!("tool-fixture"),
            PlaceDevice => t!("tool-device"),
            PlaceDeviceOf(d) => crate::i18n::tr(d.key()),
            EarthRing => t!("action-earth-ring"),
            LpsCheck => t!("dlg-lps-check"),
            Cabling => t!("dlg-cabling"),
            LightningPlan => t!("action-lightning-plan"),
            CommunicationsPlan => t!("action-communications-plan"),
            Systems => t!("dlg-systems"),
            PlumbingPlan => t!("action-plumbing-plan"),
            ElectricalPlan => t!("action-electrical-plan"),
            MepSchedules => t!("action-mep-schedules"),
            MepConnect => t!("action-mep-connect"),
            MepSizing => t!("dlg-mep-sizing"),
            PanelDiagram => t!("action-panel-diagram"),
            Dimension(mode) => crate::i18n::tr(mode.key()),
            Text => t!("tool-text"),
            DetailLine => t!("tool-detail-line"),
            DetailComponent => t!("tool-detail-component"),
            CreateDetailComponent => t!("action-create-detail-component"),
            FilledRegion => t!("tool-filled-region"),
            MaskingRegion => t!("tool-masking-region"),
            LineStyles => t!("action-line-styles"),
            TagTypes => t!("action-tag-types"),
            BrowserOrganization => t!("action-browser-organization"),
            LevelMarkPlan => t!("tool-level-mark-plan"),
            LevelMarkSection => t!("tool-level-mark-section"),
            AddLeader => t!("tool-add-leader"),
            Move => t!("tool-move"),
            CopyElements => t!("tool-copy"),
            Rotate => t!("tool-rotate"),
            MirrorPick => t!("tool-mirror-pick"),
            MirrorDraw => t!("tool-mirror-draw"),
            FlipWalls => t!("tool-flip-walls"),
            Array => t!("tool-array"),
            Align => t!("tool-align"),
            PushPull => t!("tool-push-pull"),
            MassWalls => t!("action-mass-walls"),
            MassSlabs => t!("action-mass-slabs"),
            MassRoof => t!("action-mass-roof"),
            Offset => t!("tool-offset"),
            TrimCorner => t!("tool-trim-corner"),
            TrimExtend => t!("tool-trim-extend"),
            Split => t!("tool-split"),
            ToggleJoin => t!("tool-toggle-join"),
            Measure => t!("tool-measure"),
            JoinGeometry => t!("tool-join-geometry"),
            Group => t!("action-group"),
            Ungroup => t!("action-ungroup"),
            EditGroup => t!("action-edit-group"),
            FinishGroup => t!("action-finish-group"),
            AddToGroup => t!("action-add-to-group"),
            RemoveFromGroup => t!("action-remove-from-group"),
            RenameGroup => t!("action-rename-group"),
            PlaceGroup => t!("action-place-group"),
            Explode => t!("action-explode"),
            UnjoinGeometry => t!("tool-unjoin-geometry"),
            JoinRoof => t!("tool-join-roof"),
            UnjoinRoof => t!("tool-unjoin-roof"),
            AttachTop => t!("tool-attach-top"),
            DetachTop => t!("tool-detach-top"),
            Paint => t!("tool-paint"),
            RemovePaint => t!("tool-remove-paint"),
            Pin => t!("action-pin"),
            Unpin => t!("action-unpin"),
            Delete => t!("action-delete"),
            Paste => t!("action-paste"),
            Cut => t!("action-cut"),
            ClipboardCopy => t!("action-copy"),
            MatchType => t!("tool-match-type"),
            CreateSimilar => t!("action-create-similar"),
            FloorPlan => t!("view-new-floor-plan"),
            CeilingPlan => t!("view-new-ceiling-plan"),
            New3D => t!("view-new-3d"),
            Section => t!("tool-section"),
            Callout => t!("tool-callout"),
            InteriorElevation => t!("tool-interior-elevation"),
            RoomInteriorElevations => t!("cmd-room-interior-elevations"),
            Elevations => t!("view-elevations"),
            Legend => t!("view-new-legend"),
            DraftingView => t!("view-new-drafting"),
            Schedule => t!("view-new-schedule"),
            Sheet => t!("view-new-sheet"),
            ZoomFit => t!("action-zoom-fit"),
            CloseInactiveViews => t!("action-close-inactive-views"),
            VisibilityGraphics => t!("action-visibility-graphics"),
            ViewFilters => t!("action-view-filters"),
            ViewTemplates => t!("action-view-templates"),
            SunSettings => t!("action-sun-settings"),
            ToggleProjection => t!("action-toggle-projection"),
            Render => t!("action-render"),
            OverrideGraphics => t!("action-override-graphics"),
            HideInView => t!("action-hide-in-view"),
            UnhideInView => t!("action-unhide-in-view"),
            RevealHidden => t!("action-reveal-hidden"),
            TempHide => t!("action-temp-hide"),
            TempIsolate => t!("action-temp-isolate"),
            TempHideCategory => t!("action-temp-hide-category"),
            TempIsolateCategory => t!("action-temp-isolate-category"),
            TempReset => t!("action-temp-reset"),
            TempPermanent => t!("action-temp-permanent"),
            Phases => t!("action-phases"),
            DesignOptions => t!("action-design-options"),
            ActiveOption => crate::design_options_ui::active_label(state),
            Demolish => t!("tool-demolish"),
            Interact => t!("tool-interact"),
            CurtainGrid => t!("tool-curtain-grid"),
            ProjectInfo => t!("dlg-project-info"),
            SiteLocation => t!("dlg-site-location"),
            PropertyLineTable => t!("tool-property-line-table"),
            Units => t!("dlg-units"),
            Levels => t!("dlg-levels"),
            Materials => t!("dlg-materials"),
            FillPatterns => t!("dlg-fill-patterns"),
            Profiles => t!("cmd-profiles"),
            PipeCatalog => t!("cmd-pipe-catalog"),
            MacroRecord if state.session.is_recording() => t!("action-macro-stop"),
            MacroRecord => t!("action-macro-record"),
            MacroRun => t!("action-macro-run"),
            MacroEditor => t!("action-macro-editor"),
            VisualProgramming => t!("action-visual-programming"),
            Plugins => t!("action-plugins"),
            PluginCommands => t!("action-plugin-commands"),
            PluginConsole => t!("action-plugin-console"),
            ToggleRibbon if state.ribbon_collapsed => t!("action-ribbon-expand"),
            ToggleRibbon => t!("action-ribbon-collapse"),
            CommandPalette => t!("action-command-palette"),
        }
    }

    /// Tooltip title: the label, plus what undo and redo would change.
    pub fn title(self, state: &AppState) -> String {
        let doc = &state.session.doc;
        let step = match self {
            UiCommand::Undo => doc.undo_name(),
            UiCommand::Redo => doc.redo_name(),
            _ => None,
        };
        match step {
            Some(name) => format!("{}: {name}", self.label(state)),
            None => self.label(state),
        }
    }

    /// What the command does, one or two sentences.
    pub fn description(self) -> String {
        use UiCommand::*;
        match self {
            Home => t!("cmd-desc-home"),
            New => t!("cmd-desc-new"),
            Open => t!("cmd-desc-open"),
            Save => t!("cmd-desc-save"),
            SaveAs => t!("cmd-desc-save-as"),
            CloseProject => t!("cmd-desc-close-project"),
            ImportIfc => t!("cmd-desc-import-ifc"),
            #[cfg(feature = "rvt")]
            ImportRvt => t!("cmd-desc-import-rvt"),
            ImportCad => t!("cmd-desc-import-cad"),
            ImportImage => t!("cmd-desc-import-image"),
            ImportSkp => t!("cmd-desc-import-skp"),
            ImportObj => t!("cmd-desc-import-obj"),
            ImportGltf => t!("cmd-desc-import-gltf"),
            ExportIfc => t!("cmd-desc-export-ifc"),
            ExportGltf => t!("cmd-desc-export-gltf"),
            ExportPdf => t!("cmd-desc-export-pdf"),
            ExportSvg => t!("cmd-desc-export-svg"),
            ExportImage => t!("cmd-desc-export-image"),
            ExportDxf => t!("cmd-desc-export-dxf"),
            About => t!("cmd-desc-about"),
            CheckUpdates => t!("cmd-desc-check-updates"),
            Preferences => t!("cmd-desc-preferences"),
            Undo => t!("cmd-desc-undo"),
            Redo => t!("cmd-desc-redo"),
            Default3D => t!("cmd-desc-default-3d"),
            Place(category) | StructurePlace(category, _) => place_description(category),
            NewComponent => t!("cmd-desc-new-component"),
            EditComponent => t!("cmd-desc-edit-component"),
            CompExtrusion => t!("cmd-desc-comp-extrusion"),
            CompRevolution => t!("cmd-desc-comp-revolution"),
            CompSweep => t!("cmd-desc-comp-sweep"),
            CompBlend => t!("cmd-desc-comp-blend"),
            CompRefPlane => t!("cmd-desc-comp-ref-plane"),
            CompDimension => t!("cmd-desc-comp-dimension"),
            CompEqual => t!("cmd-desc-comp-equal"),
            CompConnector => t!("cmd-desc-comp-connector"),
            CompSaveFile => t!("cmd-desc-comp-save"),
            CompFinish => t!("cmd-desc-comp-finish"),
            CompCancel => t!("cmd-desc-comp-cancel"),
            SketchLine => t!("cmd-desc-sketch-tool-line"),
            SketchRect => t!("cmd-desc-sketch-tool-rect"),
            SketchPolygon => t!("cmd-desc-sketch-tool-polygon"),
            SketchPolygonOut => t!("cmd-desc-sketch-tool-polygon-out"),
            SketchCircle => t!("cmd-desc-sketch-tool-circle"),
            SketchEllipse => t!("cmd-desc-sketch-tool-ellipse"),
            SketchSpline => t!("cmd-desc-sketch-tool-spline"),
            SketchArc3 => t!("cmd-desc-sketch-tool-arc3"),
            SketchArcCenter => t!("cmd-desc-sketch-tool-arc-center"),
            SketchArcTangent => t!("cmd-desc-sketch-tool-arc-tangent"),
            SketchPoint => t!("cmd-desc-sketch-tool-point"),
            SketchPickWalls => t!("cmd-desc-sketch-from-walls"),
            SketchFinish => t!("cmd-desc-sketch-finish-mode"),
            SketchCancel => t!("cmd-desc-sketch-cancel-mode"),
            WallFillet => t!("cmd-desc-wall-tool-fillet"),
            WallPickLines => t!("cmd-desc-wall-tool-pick-lines"),
            DetailFillet => t!("cmd-desc-detail-tool-fillet"),
            EditBoundary => t!("cmd-desc-edit-boundary"),
            EditProfile => t!("cmd-desc-edit-profile"),
            EditWallProfile => t!("cmd-desc-edit-wall-profile"),
            ResetWallProfile => t!("cmd-desc-reset-wall-profile"),
            EditTitleBlock => t!("cmd-desc-edit-title-block"),
            NewTitleBlock => t!("cmd-desc-new-title-block"),
            TbLines => t!("cmd-desc-tb-lines"),
            TbText => t!("cmd-desc-tb-text"),
            TbImage => t!("cmd-desc-tb-image"),
            LoadComponent => t!("cmd-desc-load-component"),
            ComponentLibrary => t!("cmd-desc-component-library"),
            Select => t!("cmd-desc-select"),
            SelectInstances => t!("cmd-desc-select-instances"),
            ColumnsAtGrids => t!("cmd-desc-columns-at-grids"),
            GridFrame => t!("cmd-desc-grid-frame"),
            SteelBuilding => t!("cmd-desc-steel-building"),
            LightSteelFrame => t!("cmd-desc-light-steel-frame"),
            WoodFrame => t!("cmd-desc-wood-frame"),
            AlignGridEnds => t!("cmd-desc-align-grid-ends"),
            BeamsOnGrids => t!("cmd-desc-beams-on-grids"),
            BeamsBetweenColumns => t!("cmd-desc-beams-between-columns"),
            StructuralSchedules => t!("cmd-desc-structural-schedules"),
            FootingsUnderColumns => t!("cmd-desc-footings-under-columns"),
            StripFootingsUnderWalls => t!("cmd-desc-strip-footings-under-walls"),
            FoundationSlab => t!("cmd-desc-foundation-slab"),
            SlabJoinSupports => t!("cmd-desc-slab-join-supports"),
            AnalyticalView => t!("cmd-desc-analytical-view"),
            AnalyticalExport => t!("cmd-desc-analytical-export"),
            Truss => t!("cmd-desc-truss"),
            Bracing => t!("cmd-desc-bracing"),
            TypicalRebar => t!("cmd-desc-rebar-typical"),
            PileCapRebar => t!("cmd-desc-pile-cap-rebar"),
            PileRebar => t!("cmd-desc-pile-rebar"),
            Connection(kind) => match kind {
                cc_core::connection::ConnectionKind::BasePlate => t!("cmd-desc-base-plate"),
                cc_core::connection::ConnectionKind::EndPlate => t!("cmd-desc-end-plate"),
                cc_core::connection::ConnectionKind::FinPlate => t!("cmd-desc-fin-plate"),
                cc_core::connection::ConnectionKind::TimberBolts => t!("cmd-desc-timber-bolts"),
                cc_core::connection::ConnectionKind::Hanger => t!("cmd-desc-hanger"),
            },
            RebarView => t!("cmd-desc-rebar-view"),
            SteelSchedule => t!("cmd-desc-steel-schedule"),
            StructuralPlan => t!("cmd-desc-structural-plan"),
            NumberStructure => t!("cmd-desc-number-structure"),
            StructureTags => t!("cmd-desc-structure-tags"),
            PlaceFixture => t!("cmd-desc-fixture"),
            PlaceDevice => t!("cmd-desc-device"),
            PlaceDeviceOf(d) => match d {
                cc_core::DeviceKind::AirTerminal => t!("cmd-desc-air-terminal"),
                cc_core::DeviceKind::EarthElectrode => t!("cmd-desc-earth-electrode"),
                cc_core::DeviceKind::Rack => t!("cmd-desc-rack"),
                _ => t!("cmd-desc-data-outlet"),
            },
            EarthRing => t!("cmd-desc-earth-ring"),
            LpsCheck => t!("cmd-desc-lps-check"),
            Cabling => t!("cmd-desc-cabling"),
            LightningPlan => t!("cmd-desc-lightning-plan"),
            CommunicationsPlan => t!("cmd-desc-communications-plan"),
            Systems => t!("cmd-desc-systems"),
            PlumbingPlan => t!("cmd-desc-plumbing-plan"),
            ElectricalPlan => t!("cmd-desc-electrical-plan"),
            MepSchedules => t!("cmd-desc-mep-schedules"),
            MepConnect => t!("cmd-desc-mep-connect"),
            MepSizing => t!("cmd-desc-mep-sizing"),
            PanelDiagram => t!("cmd-desc-panel-diagram"),
            Dimension(DimensionMode::Aligned) => t!("cmd-desc-dim-aligned"),
            Dimension(DimensionMode::Linear) => t!("cmd-desc-dim-linear"),
            Dimension(DimensionMode::Ordinate) => t!("cmd-desc-dim-ordinate"),
            Dimension(DimensionMode::Angular) => t!("cmd-desc-dim-angular"),
            Dimension(DimensionMode::Radial) => t!("cmd-desc-dim-radial"),
            Dimension(DimensionMode::Diameter) => t!("cmd-desc-dim-diameter"),
            Text => t!("cmd-desc-text"),
            DetailLine => t!("cmd-desc-detail-line"),
            DetailComponent => t!("cmd-desc-detail-component"),
            CreateDetailComponent => t!("cmd-desc-create-detail-component"),
            FilledRegion => t!("cmd-desc-filled-region"),
            MaskingRegion => t!("cmd-desc-masking-region"),
            LineStyles => t!("cmd-desc-line-styles"),
            TagTypes => t!("cmd-desc-tag-types"),
            BrowserOrganization => t!("cmd-desc-browser-organization"),
            LevelMarkPlan => t!("cmd-desc-level-mark-plan"),
            LevelMarkSection => t!("cmd-desc-level-mark-section"),
            AddLeader => t!("hint-add-leader-button"),
            Move => t!("cmd-desc-move"),
            CopyElements => t!("cmd-desc-copy-elements"),
            Rotate => t!("cmd-desc-rotate"),
            MirrorPick => t!("cmd-desc-mirror-pick"),
            MirrorDraw => t!("cmd-desc-mirror-draw"),
            FlipWalls => t!("cmd-desc-flip-walls"),
            Array => t!("cmd-desc-array"),
            Align => t!("cmd-desc-align"),
            PushPull => t!("cmd-desc-push-pull"),
            MassWalls => t!("cmd-desc-mass-walls"),
            MassSlabs => t!("cmd-desc-mass-slabs"),
            MassRoof => t!("cmd-desc-mass-roof"),
            Offset => t!("cmd-desc-offset"),
            TrimCorner => t!("cmd-desc-trim-corner"),
            TrimExtend => t!("cmd-desc-trim-extend"),
            Split => t!("cmd-desc-split"),
            ToggleJoin => t!("cmd-desc-toggle-join"),
            Measure => t!("cmd-desc-measure"),
            JoinGeometry => t!("cmd-desc-join-geometry"),
            Group => t!("cmd-desc-group"),
            Ungroup => t!("cmd-desc-ungroup"),
            EditGroup => t!("cmd-desc-edit-group"),
            FinishGroup => t!("cmd-desc-finish-group"),
            AddToGroup => t!("cmd-desc-add-to-group"),
            RemoveFromGroup => t!("cmd-desc-remove-from-group"),
            RenameGroup => t!("cmd-desc-rename-group"),
            PlaceGroup => t!("cmd-desc-place-group"),
            Explode => t!("cmd-desc-explode"),
            UnjoinGeometry => t!("cmd-desc-unjoin-geometry"),
            JoinRoof => t!("cmd-desc-join-roof"),
            UnjoinRoof => t!("cmd-desc-unjoin-roof"),
            AttachTop => t!("cmd-desc-attach-top"),
            DetachTop => t!("cmd-desc-detach-top"),
            Paint => t!("cmd-desc-paint"),
            RemovePaint => t!("cmd-desc-remove-paint"),
            Pin => t!("cmd-desc-pin"),
            Unpin => t!("cmd-desc-unpin"),
            Delete => t!("cmd-desc-delete"),
            Paste => t!("cmd-desc-paste"),
            Cut => t!("cmd-desc-cut"),
            ClipboardCopy => t!("cmd-desc-copy"),
            MatchType => t!("cmd-desc-match-type"),
            CreateSimilar => t!("cmd-desc-create-similar"),
            FloorPlan => t!("cmd-desc-floor-plan"),
            CeilingPlan => t!("cmd-desc-ceiling-plan"),
            New3D => t!("cmd-desc-new-3d"),
            Section => t!("cmd-desc-section"),
            Callout => t!("cmd-desc-callout"),
            InteriorElevation => t!("cmd-desc-interior-elevation"),
            RoomInteriorElevations => t!("cmd-desc-room-interior-elevations"),
            Elevations => t!("cmd-desc-elevations"),
            Legend => t!("cmd-desc-legend"),
            DraftingView => t!("cmd-desc-drafting"),
            Schedule => t!("cmd-desc-schedule"),
            Sheet => t!("cmd-desc-sheet"),
            ZoomFit => t!("cmd-desc-zoom-fit"),
            CloseInactiveViews => t!("cmd-desc-close-inactive-views"),
            VisibilityGraphics => t!("cmd-desc-visibility-graphics"),
            ViewFilters => t!("cmd-desc-view-filters"),
            ViewTemplates => t!("cmd-desc-view-templates"),
            SunSettings => t!("cmd-desc-sun-settings"),
            ToggleProjection => t!("cmd-desc-toggle-projection"),
            Render => t!("cmd-desc-render"),
            OverrideGraphics => t!("cmd-desc-override-graphics"),
            HideInView => t!("cmd-desc-hide-in-view"),
            UnhideInView => t!("cmd-desc-unhide-in-view"),
            RevealHidden => t!("cmd-desc-reveal-hidden"),
            TempHide => t!("cmd-desc-temp-hide"),
            TempIsolate => t!("cmd-desc-temp-isolate"),
            TempHideCategory => t!("cmd-desc-temp-hide-category"),
            TempIsolateCategory => t!("cmd-desc-temp-isolate-category"),
            TempReset => t!("cmd-desc-temp-reset"),
            TempPermanent => t!("cmd-desc-temp-permanent"),
            Phases => t!("cmd-desc-phases"),
            DesignOptions => t!("cmd-desc-design-options"),
            ActiveOption => t!("hint-active-option"),
            Demolish => t!("cmd-desc-demolish"),
            Interact => t!("cmd-desc-interact"),
            CurtainGrid => t!("cmd-desc-curtain-grid"),
            ProjectInfo => t!("cmd-desc-project-info"),
            SiteLocation => t!("cmd-desc-site-location"),
            PropertyLineTable => t!("cmd-desc-property-line-table"),
            Units => t!("cmd-desc-units"),
            Levels => t!("cmd-desc-levels"),
            Materials => t!("cmd-desc-materials"),
            FillPatterns => t!("cmd-desc-fill-patterns"),
            Profiles => t!("cmd-profiles-desc"),
            PipeCatalog => t!("cmd-pipe-catalog-desc"),
            MacroRecord => t!("hint-macro-record"),
            MacroRun => t!("hint-macro-run"),
            MacroEditor => t!("hint-macro-editor"),
            VisualProgramming => t!("cmd-desc-visual-programming"),
            Plugins => t!("cmd-desc-plugins"),
            PluginCommands => t!("cmd-desc-plugin-commands"),
            PluginConsole => t!("cmd-desc-plugin-console"),
            ToggleRibbon => t!("cmd-desc-toggle-ribbon"),
            CommandPalette => t!("cmd-desc-command-palette"),
        }
    }

    /// Keyboard shortcut: a Ctrl chord or a two-letter sequence typed in a
    /// view; two-letter keys follow the user's choices (Preferences →
    /// Shortcuts).
    pub fn shortcut(self) -> Option<String> {
        let custom = KEY_OVERRIDES.read().ok().and_then(|keys| keys.get(&self.id()).cloned());
        self.keys_with(custom.as_deref())
    }

    /// The keys the command has when the user chose `custom` for it (two
    /// letters, or empty for none).
    pub fn keys_with(self, custom: Option<&str>) -> Option<String> {
        let default = self.default_shortcut().map(str::to_string);
        match custom {
            _ if !self.customizable() => default,
            // A key that always works stays the shortcut without letters.
            Some("") if self.fixed_key().is_some() => default,
            Some("") => None,
            Some(keys) => Some(keys.to_string()),
            None => default,
        }
    }

    /// The key that always runs the command, whatever two letters the user
    /// gives it as well: Delete deletes.
    pub fn fixed_key(self) -> Option<&'static str> {
        (self == UiCommand::Delete).then(|| self.default_shortcut()).flatten()
    }

    /// A stable name of the command, under which its custom keys are kept.
    pub fn id(self) -> String {
        format!("{self:?}")
    }

    /// Whether the user may change the keys: two-letter ones and commands
    /// without keys, and Delete, which takes two letters beside its key
    /// (Ctrl chords and Esc are fixed).
    pub fn customizable(self) -> bool {
        self.fixed_key().is_some() || self.default_shortcut().is_none_or(is_letter_keys)
    }

    /// The keys the command has before any change by the user.
    pub fn default_shortcut(self) -> Option<&'static str> {
        use UiCommand::*;
        Some(match self {
            New => "Ctrl+N",
            Open => "Ctrl+O",
            Save => "Ctrl+S",
            SaveAs => "Ctrl+Shift+S",
            CloseProject => "Ctrl+W",
            ExportPdf => "Ctrl+P",
            Undo => "Ctrl+Z",
            Redo => "Ctrl+Y",
            Place(Category::Wall) => "WA",
            Place(Category::Door) => "DR",
            Place(Category::Window) => "WN",
            Place(Category::WallOpening) => "WO",
            Place(Category::Floor) => "SB",
            Place(Category::Ceiling) => "FO",
            Place(Category::Roof) => "TE",
            Place(Category::Stair) => "ST",
            Place(Category::Ramp) => "RP",
            Place(Category::Mass) => "MS",
            Place(Category::Shaft) => "SF",
            Place(Category::Topography) => "TS",
            Place(Category::Pad) => "PD",
            Place(Category::PropertyLine) => "PL",
            Place(Category::Railing) => "RA",
            Place(Category::Sweep) => "SW",
            Place(Category::Room) => "RM",
            Place(Category::Component) => "CM",
            Place(Category::Grid) => "GR",
            Place(Category::Column) => "CL",
            Place(Category::Beam) => "BM",
            Place(Category::Foundation) => "FT",
            Place(Category::Pipe) => "PI",
            Place(Category::Conduit) => "CN",
            Place(Category::CableTray) => "TY",
            Place(Category::Valve) => "VL",
            Place(Category::LightningConductor) => "LC",
            PlaceDeviceOf(cc_core::DeviceKind::AirTerminal) => "AT",
            PlaceDeviceOf(cc_core::DeviceKind::DataOutlet) => "DO",
            Select => "MD",
            SelectInstances => "SA",
            Group => "GP",
            Measure => "ME",
            Ungroup => "UG",
            Dimension(DimensionMode::Aligned) => "DI",
            Text => "TT",
            DetailLine => "DL",
            DetailComponent => "DC",
            FilledRegion => "FR",
            Move => "MV",
            CopyElements => "CO",
            Rotate => "RO",
            MirrorPick => "MM",
            MirrorDraw => "DM",
            FlipWalls => "Space",
            Array => "AR",
            Align => "AL",
            PushPull => "PP",
            Offset => "OF",
            TrimCorner => "TR",
            TrimExtend => "TX",
            Split => "SL",
            Pin => "PN",
            Unpin => "UP",
            Delete => "Delete",
            Paste => "Ctrl+V",
            Cut => "Ctrl+X",
            ClipboardCopy => "Ctrl+C",
            MatchType => "MA",
            CreateSimilar => "CS",
            Section => "CT",
            ZoomFit => "ZE",
            VisibilityGraphics => "VG",
            HideInView => "EH",
            UnhideInView => "EU",
            RevealHidden => "RH",
            TempHide => "HH",
            TempIsolate => "HI",
            TempHideCategory => "HC",
            TempIsolateCategory => "IC",
            TempReset => "HR",
            Demolish => "DE",
            Paint => "PA",
            ToggleRibbon => "Ctrl+F1",
            Preferences => "Ctrl+,",
            CommandPalette => "Ctrl+Shift+P",
            _ => return None,
        })
    }

    /// The engine command that makes the change, as scripts and the MCP server call it.
    pub fn engine(self) -> Option<&'static str> {
        use UiCommand::*;
        Some(match self {
            New => "project_new",
            Open => "project_open",
            Save | SaveAs => "project_save",
            VisualProgramming => "graph_run",
            ImportIfc => "ifc_import",
            #[cfg(feature = "rvt")]
            ImportRvt => "rvt_import",
            ImportCad => "cad_import",
            ImportImage => "image_import",
            ImportSkp => "skp_import",
            ImportObj => "obj_import",
            ImportGltf => "gltf_import",
            ExportIfc => "ifc_export",
            ExportGltf => "gltf_export",
            ExportPdf | ExportSvg => "sheet_export",
            ExportImage | ExportDxf => "view_export",
            Undo => "undo",
            SelectInstances => "elements_list",
            ColumnsAtGrids => "columns_at_grids",
            GridFrame => "grid_frame_create",
            SteelBuilding => "steel_building_create",
            LightSteelFrame | WoodFrame => "wall_framing_create",
            AlignGridEnds => "grids_align_ends",
            BeamsOnGrids => "beams_on_grids",
            BeamsBetweenColumns => "beams_between_columns",
            Redo => "redo",
            Place(Category::Wall) => "wall_create",
            Place(Category::Door) => "door_create",
            Place(Category::Window) => "window_create",
            Place(Category::Niche) => "niche_create",
            Place(Category::WallOpening) => "wall_opening_create",
            Place(Category::Floor) => "floor_create",
            Place(Category::Ceiling) => "ceiling_create",
            Place(Category::Roof) => "roof_create",
            Place(Category::Stair) => "stair_create",
            Place(Category::Ramp) => "ramp_create",
            Place(Category::Mass) => "mass_create",
            Place(Category::Shaft) => "shaft_create",
            Place(Category::Topography) => "topography_create",
            Place(Category::Pad) => "pad_create",
            Place(Category::PropertyLine) => "property_line_create",
            Place(Category::Railing) => "railing_create",
            Place(Category::Sweep) => "sweep_create",
            Place(Category::Room) => "room_create",
            Place(Category::RoomSeparator) => "room_separator_create",
            Place(Category::Grid) => "grid_create",
            Place(Category::Column) => "column_create",
            Place(Category::Beam) => "beam_create",
            Place(Category::Foundation) => "footing_create",
            Place(Category::Pipe) => "pipe_create",
            Place(Category::Conduit) => "conduit_create",
            Place(Category::CableTray) => "cable_tray_create",
            Place(Category::Valve) => "valve_place",
            Place(Category::LightningConductor) => "lps_conductor_create",
            PlaceDeviceOf(cc_core::DeviceKind::AirTerminal) => "air_terminal_place",
            PlaceDeviceOf(cc_core::DeviceKind::EarthElectrode) => "earth_electrode_place",
            PlaceDeviceOf(cc_core::DeviceKind::Rack) => "rack_place",
            PlaceDeviceOf(_) => "data_outlet_place",
            EarthRing => "earth_ring_create",
            LpsCheck => "lps_check",
            Cabling => "cabling_list",
            LightningPlan | CommunicationsPlan => "view_create",
            PlaceFixture | PlaceDevice => "component_place",
            Systems => "system_set",
            MepConnect => "mep_connect",
            MepSizing => "mep_sizing",
            PanelDiagram => "view_create",
            PlumbingPlan | ElectricalPlan | MepSchedules => "view_create",
            FootingsUnderColumns => "footings_under_columns",
            StripFootingsUnderWalls => "strip_footings_under_walls",
            FoundationSlab => "foundation_slab_create",
            SlabJoinSupports => "slab_join_supports",
            AnalyticalView => "view_create",
            AnalyticalExport => "analytical_export",
            Truss => "truss_create",
            Bracing => "bracing_create",
            TypicalRebar => "rebar_typical",
            PileCapRebar => "pile_cap_rebar_create",
            PileRebar => "pile_rebar_create",
            Connection(_) => "connections_create",
            RebarView | SteelSchedule | StructuralPlan => "view_create",
            NumberStructure => "structure_number",
            StructureTags => "view_set",
            Place(_) => "component_place",
            NewComponent => "component_create",
            EditComponent => "component_get",
            CompExtrusion | CompRevolution | CompSweep | CompBlend => "component_piece_add",
            CompRefPlane => "component_ref_plane_add",
            CompDimension => "component_dimension_add",
            CompEqual => "component_equal_add",
            CompConnector => "component_connector_add",
            SketchFinish | EditBoundary => "sketch_set",
            EditProfile => "sweep_profile_set",
            EditWallProfile => "sketch_set",
            ResetWallProfile => "wall_profile_remove",
            EditTitleBlock => "component_get",
            NewTitleBlock => "title_block_create",
            TbLines | TbText | TbImage => "component_sheet_piece_add",
            CompSaveFile => "component_save",
            LoadComponent => "component_load",
            ComponentLibrary => "component_library_list",
            Dimension(_) => "dimension_create",
            Text => "text_create",
            DetailLine => "detail_line_create",
            DetailComponent => "detail_component_place",
            CreateDetailComponent => "detail_component_create",
            FilledRegion => "filled_region_create",
            MaskingRegion => "masking_region_create",
            LineStyles => "line_styles_list",
            TagTypes => "tag_type_create",
            BrowserOrganization => "browser_schemes_list",
            LevelMarkPlan | LevelMarkSection => "level_mark_create",
            AddLeader => "text_add_leader",
            Move => "elements_move",
            CopyElements | Array => "elements_copy",
            Rotate => "elements_rotate",
            MirrorPick | MirrorDraw => "elements_mirror",
            FlipWalls => "wall_flip",
            Align => "element_align",
            PushPull => "mass_face_move",
            MassWalls => "mass_walls_create",
            MassSlabs => "mass_slabs_create",
            MassRoof => "mass_roof_create",
            Offset => "element_offset",
            TrimCorner => "trim_corner",
            TrimExtend => "trim_extend",
            Split => "element_split",
            ToggleJoin => "wall_join",
            JoinGeometry => "geometry_join",
            Measure => "measure",
            Group => "group_create",
            Ungroup => "group_ungroup",
            AddToGroup => "group_add",
            RemoveFromGroup => "group_remove",
            RenameGroup => "group_rename",
            PlaceGroup => "group_place",
            Explode => "cad_explode",
            UnjoinGeometry => "geometry_unjoin",
            JoinRoof => "roof_join",
            UnjoinRoof => "roof_unjoin",
            AttachTop | DetachTop => "wall_attach",
            Paint => "paint",
            RemovePaint => "paint_remove",
            Pin | Unpin => "elements_pin",
            Delete | Cut => "elements_delete",
            Paste => "elements_paste",
            ClipboardCopy => "elements_export",
            MatchType => "elements_set_type",
            FloorPlan | CeilingPlan | New3D | Section | Legend | DraftingView | Schedule | Sheet => "view_create",
            Callout => "callout_create",
            InteriorElevation | RoomInteriorElevations => "interior_elevations_create",
            ProjectInfo => "project_info_set",
            SiteLocation => "site_set",
            PropertyLineTable => "property_line_create",
            VisibilityGraphics => "view_graphics_set",
            ViewFilters => "filter_set",
            ViewTemplates => "template_set",
            SunSettings | ToggleProjection => "view_set",
            Render => "view_render",
            OverrideGraphics => "element_override_set",
            HideInView | UnhideInView => "element_hide_in_view",
            TempHide | TempIsolate | TempHideCategory | TempIsolateCategory | TempReset | RevealHidden => {
                "view_temporary"
            }
            TempPermanent => "view_temporary_apply",
            Phases => "phase_set",
            DesignOptions => "option_set",
            ActiveOption => "option_active_set",
            Demolish => "elements_demolish",
            Interact => "component_interact",
            CurtainGrid => "curtain_grid_set",
            Units => "units_set",
            Levels => "level_set",
            Materials => "material_set",
            FillPatterns => "fill_patterns_list",
            Profiles => "profiles_list",
            PipeCatalog => "pipe_series_list",
            _ => return None,
        })
    }

    /// Why the command cannot run now, or `None` when it can.
    pub fn unavailable(self, state: &AppState) -> Option<String> {
        use UiCommand::*;
        if let StructurePlace(category, _) = self {
            return Place(category).unavailable(state);
        }
        let project_open = state.project_open && !state.show_home;
        match self {
            Home | New | Open | ImportIfc | About | CheckUpdates | Preferences | ToggleRibbon | CommandPalette => {
                return None;
            }
            #[cfg(feature = "rvt")]
            ImportRvt => return None,
            _ if !project_open => return Some(t!("why-no-project")),
            _ => {}
        }
        let has_sel = !state.selection.is_empty();
        let project = state.project();
        let walls = || {
            state.selection.iter().filter_map(|id| project.element(*id)).filter_map(|e| match &e.kind {
                cc_core::ElementKind::Wall(w) => Some(w),
                _ => None,
            })
        };
        match self {
            AttachTop | FlipWalls if walls().next().is_none() => Some(t!("why-select-walls")),
            DetachTop if !walls().any(|w| w.attach_top.is_some()) => Some(t!("why-select-attached-walls")),
            UnjoinRoof if crate::modify::joined_roofs(state).is_empty() => Some(t!("why-select-joined-roofs")),
            Undo if state.sketch.as_ref().is_some_and(|s| !s.can_undo()) => Some(t!("why-nothing-undo")),
            Redo if state.sketch.as_ref().is_some_and(|s| !s.can_redo()) => Some(t!("why-nothing-redo")),
            Undo | Redo if state.sketch.is_some() => None,
            Undo if !state.session.doc.can_undo() => Some(t!("why-nothing-undo")),
            Redo if !state.session.doc.can_redo() => Some(t!("why-nothing-redo")),
            // The wall tool draws with the same shapes.
            WallFillet | WallPickLines if !wall_drawing(state) => Some(t!("why-wall-tool")),
            DetailFillet if !detail_drawing(state) => Some(t!("why-detail-line-tool")),
            command if wall_drawing(state) && wall_mode(command).is_some() => None,
            command if detail_draw(state, command).is_some() => None,
            SketchLine | SketchRect | SketchPolygon | SketchPolygonOut | SketchCircle | SketchEllipse
            | SketchSpline | SketchArc3 | SketchArcCenter | SketchArcTangent | SketchPoint | SketchPickWalls
            | SketchFinish | SketchCancel
                if state.sketch.is_none() =>
            {
                Some(t!("why-no-sketch"))
            }
            SketchPoint if !crate::sketch_mode::takes_points(state) => Some(t!("why-sketch-points")),
            // A wall's profile is drawn with lines and arcs.
            SketchPolygon | SketchPolygonOut | SketchCircle | SketchEllipse | SketchSpline
                if crate::wall_profile_ui::is_open(state) =>
            {
                Some(t!("why-wall-profile-curves"))
            }
            SketchPickWalls
                if state.active_level().is_none()
                    || crate::wall_profile_ui::is_open(state)
                    || crate::component_sketch::piece(state).is_some()
                    || crate::title_block_env::is_sheet_sketch(state) =>
            {
                Some(t!("msg-open-plan"))
            }
            // In a sketch the modify tools act on its curves.
            Move | CopyElements | Rotate | MirrorPick | MirrorDraw | Offset | TrimCorner | TrimExtend | Split
                if state.sketch.is_some() =>
            {
                let needs_selection = sketch_draw(self).is_some_and(|d| d.on_selection());
                state
                    .sketch
                    .as_ref()
                    .is_some_and(|s| needs_selection && s.selected.is_empty() && !self.selected(state))
                    .then(|| t!("msg-select-first"))
            }
            Delete if state.sketch.is_some() => {
                state.sketch.as_ref().is_some_and(|s| s.nothing_selected()).then(|| t!("msg-select-first"))
            }
            EditBoundary if crate::sketch_mode::boundary_target(state).is_none() => Some(t!("why-select-outline")),
            EditProfile if crate::profile_sketch::target(state).is_none() => Some(t!("why-select-sweep")),
            EditWallProfile => crate::wall_profile_ui::refusal(state),
            ResetWallProfile => crate::wall_profile_ui::reset_refusal(state),
            Profiles if crate::profiles_dialog::section_sketch_open(state) => Some(t!("why-profile-sketch-open")),
            TbLines | TbText | TbImage if !crate::title_block_env::is_open(state) => Some(t!("why-title-block-editor")),
            EditTitleBlock if crate::title_block_env::sheet_title_block(state).is_none() => {
                Some(t!("why-sheet-title-block"))
            }
            ExportPdf | ExportSvg if actions::active_sheet(state).is_none() => Some(t!("hint-export-sheet")),
            ExportImage if actions::image_view(state).is_none() => Some(t!("hint-export-image")),
            ExportDxf if actions::image_view(state).is_none() => Some(t!("hint-export-dxf")),
            ExportGltf if actions::gltf_view(state).is_none() => Some(t!("hint-export-gltf")),
            ImportCad | ImportImage | DetailLine | FilledRegion | MaskingRegion | DetailComponent
                if crate::cad_ui::cad_view(state).is_none() =>
            {
                Some(t!("why-cad-view"))
            }
            DetailComponent if Tool::for_category(project, Category::DetailComponent).is_none() => {
                Some(t!("why-no-detail-component"))
            }
            CreateDetailComponent if crate::detail_component_ui::selection(state).is_none() => {
                Some(t!("why-select-detail"))
            }
            // Pads grade a terrain of the plan's level.
            Place(Category::Pad) if !actions::terrain_on_level(state) => Some(t!("why-no-terrain")),
            // Valves go on pipes.
            Place(Category::Valve) if project.elements_of(Category::Pipe).next().is_none() => Some(t!("why-no-pipes")),
            // A project without a ramp, mass, sweep, shaft, terrain, pad, property line, cable tray, valve or wall opening type gets
            // one when the tool starts.
            Place(category)
                if !matches!(
                    category,
                    Category::Ramp
                        | Category::Mass
                        | Category::Sweep
                        | Category::Shaft
                        | Category::Topography
                        | Category::Pad
                        | Category::PropertyLine
                        | Category::CableTray
                        | Category::Valve
                        | Category::WallOpening
                ) && Tool::for_category(project, category).is_none() =>
            {
                Some(t!("msg-no-type"))
            }
            Dimension(_) if Tool::for_category(project, Category::Dimension).is_none() => Some(t!("msg-no-type")),
            Text if Tool::for_category(project, Category::Text).is_none() => Some(t!("msg-no-type")),
            LevelMarkPlan if !active_view_is(state, cc_core::View::is_plan) => Some(t!("msg-open-plan")),
            Callout if !active_view_is(state, |v| v.kind.holds_callouts()) => Some(t!("why-callout-view")),
            InteriorElevation if !active_view_is(state, |v| matches!(v.kind, cc_core::ViewKind::FloorPlan { .. })) => {
                Some(t!("msg-open-plan"))
            }
            RoomInteriorElevations if crate::interior_ui::selected_rooms(state).is_empty() => {
                Some(t!("why-select-rooms"))
            }
            LevelMarkSection if !active_view_is(state, |v| v.projection().is_some()) => Some(t!("why-open-section")),
            AddLeader if crate::ribbon::selected_text(state).is_none() && !self.selected(state) => {
                Some(t!("why-select-text"))
            }
            Move | CopyElements | Rotate | MirrorPick | MirrorDraw | Array if !has_sel && !self.selected(state) => {
                Some(t!("msg-select-first"))
            }
            Pin | Unpin | Delete | Cut | ClipboardCopy | SelectInstances if !has_sel => Some(t!("msg-select-first")),
            SelectInstances if state.active_view.is_none() => Some(t!("why-no-view")),
            Group if state.selection.len() < 2 => Some(t!("msg-group-two")),
            ColumnsAtGrids | GridFrame if crate::actions::grids_for(state).len() < 2 => Some(t!("msg-grids-two")),
            AlignGridEnds if crate::actions::reference_grid(state).is_none() => Some(t!("why-select-one-grid")),
            BeamsOnGrids if crate::actions::grids_for(state).is_empty() => Some(t!("why-no-grids")),
            BeamsBetweenColumns if crate::actions::selected_columns(state).len() < 2 => Some(t!("msg-columns-two")),
            FootingsUnderColumns if Tool::for_category(project, Category::Foundation).is_none() => {
                Some(t!("msg-no-type"))
            }
            StripFootingsUnderWalls
                if crate::tools::foundation_type(project, cc_core::FoundationKind::Strip).is_none() =>
            {
                Some(t!("msg-no-type"))
            }
            FoundationSlab if crate::tools::foundation_type(project, cc_core::FoundationKind::Slab).is_none() => {
                Some(t!("msg-no-type"))
            }
            Truss if state.prefs.structure_material == cc_core::StructuralMaterial::Concrete => {
                Some(t!("msg-truss-material"))
            }
            Bracing if state.prefs.structure_material == cc_core::StructuralMaterial::Concrete => {
                Some(t!("msg-bracing-material"))
            }
            TypicalRebar | PileCapRebar | PileRebar if project.default_type(Category::Rebar).is_none() => {
                Some(t!("msg-no-rebar-type"))
            }
            StructuralPlan | PlumbingPlan | ElectricalPlan | CommunicationsPlan | LightningPlan | EarthRing
                if project.levels.is_empty() =>
            {
                Some(t!("why-no-levels"))
            }
            PlaceFixture if crate::tools::mep_component_type(project, false).is_none() => Some(t!("msg-no-type")),
            PanelDiagram if crate::systems_dialog::panels(state).is_empty() => Some(t!("why-no-panel")),
            PlaceDevice if crate::tools::mep_component_type(project, true).is_none() => Some(t!("msg-no-type")),
            MepConnect
                if !state
                    .selection
                    .iter()
                    .any(|id| project.element(*id).is_some_and(|e| project.mep_data(e).is_some())) =>
            {
                Some(t!("why-select-fixtures"))
            }
            StructureTags if crate::actions::active_floor_plan(state).is_none() => Some(t!("msg-plan-only")),
            PushPull if !crate::modify3d::active_3d(state) => Some(t!("why-push-pull-3d")),
            MassWalls | MassSlabs | MassRoof if crate::actions::selected_masses(state).is_empty() => {
                Some(t!("why-select-mass"))
            }
            Ungroup if !state.selection.iter().any(|id| project.group_of(*id).is_some()) => Some(t!("why-no-group")),
            EditGroup | RenameGroup | PlaceGroup if crate::group_ui::target(state).is_none() => {
                Some(t!("why-no-group"))
            }
            EditGroup if crate::group_ui::editing(state).is_some() => Some(t!("why-group-editing")),
            PlaceGroup if state.active_level().is_none() => Some(t!("msg-plan-only")),
            FinishGroup if crate::group_ui::editing(state).is_none() => Some(t!("why-group-not-editing")),
            AddToGroup => crate::group_ui::add_refusal(state),
            RemoveFromGroup => crate::group_ui::remove_refusal(state),
            Explode if crate::cad_ui::selected_import(state).is_none() => Some(t!("why-select-cad")),
            Paste if state.clipboard.is_empty() => Some(t!("why-clipboard-empty")),
            CreateSimilar if similar_tool(state).is_none() => Some(t!("why-create-similar")),
            FloorPlan | CeilingPlan if project.levels.is_empty() => Some(t!("why-no-levels")),
            Elevations if project.views_of(ViewCategory::Elevation).next().is_none() => Some(t!("why-no-elevations")),
            ZoomFit | Measure if state.active_view.is_none() => Some(t!("why-no-view")),
            CloseInactiveViews if state.open_tabs <= 1 => Some(t!("why-one-view-open")),
            VisibilityGraphics | OverrideGraphics | HideInView | TempHide | TempIsolate | TempHideCategory
            | TempIsolateCategory | TempReset | TempPermanent | UnhideInView | RevealHidden
                if graphics_view(state).is_none() =>
            {
                Some(t!("why-no-graphics-view"))
            }
            OverrideGraphics | HideInView | UnhideInView | TempHide | TempIsolate | TempHideCategory
            | TempIsolateCategory
                if !has_sel =>
            {
                Some(t!("msg-select-first"))
            }
            UnhideInView if !actions::hidden_selected(state) => Some(t!("why-not-hidden")),
            TempReset | TempPermanent
                if graphics_view(state).and_then(|v| state.session.temporary(v)).is_none_or(|t| !t.hides_any()) =>
            {
                Some(t!("msg-nothing-temporary"))
            }
            Demolish if phase_view(state).is_none() => Some(t!("why-no-phase-view")),
            SunSettings if !active_view_is(state, |v| v.kind.takes_sun()) => Some(t!("why-sun-view")),
            Render if !active_view_is(state, |v| v.kind.takes_render()) => Some(t!("why-render-view")),
            ToggleProjection if !crate::modify3d::active_3d(state) => Some(t!("why-projection-3d")),
            ActiveOption if state.project().option_sets.is_empty() => Some(t!("why-no-option-sets")),
            Paint | RemovePaint if !crate::modify3d::active_3d(state) => Some(t!("why-paint-3d")),
            Paint if state.project().materials.is_empty() => Some(t!("why-no-materials")),
            // These pick ends and sides on plan linework; the other modify tools work in 3D too.
            TrimCorner | TrimExtend | Split | Offset | ToggleJoin if crate::modify3d::active_3d(state) => {
                Some(t!("msg-plan-only"))
            }
            MacroRun if state.session.is_recording() => Some(t!("why-recording")),
            EditComponent if crate::component_env::target_type(state).is_none() => Some(t!("why-select-component")),
            CompExtrusion | CompRevolution | CompSweep | CompBlend | CompRefPlane | CompDimension | CompEqual
            | CompConnector | CompSaveFile | CompFinish | CompCancel
                if state.component_env.is_none() =>
            {
                Some(t!("why-no-component-env"))
            }
            _ => None,
        }
    }

    /// Whether the command's tool or mode is the active one.
    pub fn selected(self, state: &AppState) -> bool {
        use UiCommand::*;
        let tool = &state.tool;
        match self {
            RevealHidden => actions::revealing(state),
            Place(Category::Component) => is_component_group(state, ComponentGroup::Generic),
            Place(category) => tool.category() == Some(category) && !matches!(tool, Tool::Section | Tool::Truss { .. }),
            PlaceFixture => is_component_group(state, ComponentGroup::Fixture),
            PlaceDevice => is_component_group(state, ComponentGroup::Device),
            PlaceDeviceOf(device) => is_component_group(state, ComponentGroup::Own(device)),
            Truss => matches!(tool, Tool::Truss { .. }),
            Bracing => matches!(tool, Tool::Bracing { .. }),
            StructureTags => crate::actions::active_floor_plan(state).is_some_and(|(_, tags)| tags),
            Select if state.sketch.is_some() => {
                state.sketch.as_ref().is_some_and(|s| s.draw == crate::sketch_mode::Draw::Select)
            }
            Select if state.component_env.is_some() => {
                state.component_env.as_ref().is_some_and(|e| e.tool == crate::component_env::EnvTool::Select)
            }
            Select => *tool == Tool::Select,
            TbLines => crate::title_block_env::is_sheet_sketch(state),
            TbText => state.component_env.as_ref().is_some_and(|e| e.tool == crate::component_env::EnvTool::SheetText),
            TbImage => state
                .component_env
                .as_ref()
                .is_some_and(|e| matches!(e.tool, crate::component_env::EnvTool::SheetImage { .. })),
            command if wall_drawing(state) && wall_mode(command).is_some() => {
                wall_mode(command) == Some(state.wall_mode)
            }
            command if detail_draw(state, command).is_some() => {
                !state.detail.fillet && detail_draw(state, command) == Some(state.detail.draw)
            }
            DetailFillet => detail_drawing(state) && state.detail.fillet,
            SketchLine | SketchRect | SketchPolygon | SketchPolygonOut | SketchCircle | SketchEllipse
            | SketchSpline | SketchArc3 | SketchArcCenter | SketchArcTangent | SketchPoint => {
                state.sketch.as_ref().is_some_and(|s| sketch_draw(self) == Some(s.draw))
            }
            Move | CopyElements | Rotate | MirrorPick | MirrorDraw | Offset | TrimCorner | TrimExtend | Split
                if state.sketch.is_some() =>
            {
                state.sketch.as_ref().is_some_and(|s| sketch_draw(self) == Some(s.draw))
            }
            CompExtrusion | CompRevolution | CompSweep | CompBlend => {
                let want = match self {
                    CompExtrusion => crate::component_sketch::PieceKind::Extrusion,
                    CompRevolution => crate::component_sketch::PieceKind::Revolution,
                    CompSweep => crate::component_sketch::PieceKind::Sweep,
                    _ => crate::component_sketch::PieceKind::Blend,
                };
                crate::component_sketch::piece(state).is_some_and(|p| p.kind == want)
            }
            CompRefPlane => state
                .component_env
                .as_ref()
                .is_some_and(|e| matches!(e.tool, crate::component_env::EnvTool::RefPlane { .. })),
            CompConnector => {
                state.component_env.as_ref().is_some_and(|e| matches!(e.tool, crate::component_env::EnvTool::Connector))
            }
            CompEqual => state
                .component_env
                .as_ref()
                .is_some_and(|e| matches!(e.tool, crate::component_env::EnvTool::Equal { .. })),
            CompDimension => state
                .component_env
                .as_ref()
                .is_some_and(|e| matches!(e.tool, crate::component_env::EnvTool::Dimension { .. })),
            Dimension(mode) => matches!(tool, Tool::Dimension { mode: m, .. } if *m == mode),
            Text => matches!(tool, Tool::Text { .. }),
            DetailLine => *tool == Tool::DetailLine,
            DetailComponent => matches!(tool, Tool::DetailComponent { .. }),
            FilledRegion => matches!(tool, Tool::Sketch { category: Category::FilledRegion, .. }),
            MaskingRegion => matches!(tool, Tool::Sketch { category: Category::MaskingRegion, .. }),
            LevelMarkPlan | LevelMarkSection => matches!(tool, Tool::LevelMark { .. }),
            AddLeader => matches!(tool, Tool::AddLeader { .. }),
            Move => *tool == Tool::Move,
            CopyElements => *tool == Tool::Copy,
            Rotate => *tool == Tool::Rotate,
            MirrorPick => *tool == Tool::Mirror { draw: false },
            MirrorDraw => *tool == Tool::Mirror { draw: true },
            Array => *tool == Tool::Array,
            Align => *tool == Tool::Align,
            PushPull => *tool == Tool::PushPull,
            Offset => *tool == Tool::Offset,
            TrimCorner => *tool == Tool::TrimCorner,
            TrimExtend => *tool == Tool::TrimExtend,
            Split => *tool == Tool::Split,
            ToggleJoin => *tool == Tool::ToggleJoin,
            Measure => *tool == Tool::Measure,
            JoinGeometry => *tool == Tool::JoinGeometry { unjoin: false },
            UnjoinGeometry => *tool == Tool::JoinGeometry { unjoin: true },
            JoinRoof => *tool == Tool::JoinRoof,
            AttachTop => *tool == Tool::AttachTop,
            Paint => *tool == Tool::Paint { remove: false },
            RemovePaint => *tool == Tool::Paint { remove: true },
            Paste => *tool == Tool::Paste,
            PlaceGroup => matches!(tool, Tool::PlaceGroup { .. }),
            EditGroup => crate::group_ui::editing(state).is_some(),
            MatchType => *tool == Tool::MatchType,
            Demolish => *tool == Tool::Demolish,
            Interact => *tool == Tool::Interact,
            CurtainGrid => *tool == Tool::CurtainGrid,
            Section => *tool == Tool::Section,
            Callout => *tool == Tool::Callout,
            InteriorElevation => *tool == Tool::InteriorElevation,
            FoundationSlab => matches!(tool, Tool::Sketch { category: Category::Foundation, .. }),
            MacroRecord => state.session.is_recording(),
            ActiveOption => state.project().active_option().is_some(),
            VisualProgramming => state.graph.open,
            MacroEditor => state.macro_editor.open,
            PluginConsole => state.plugins.console.open,
            ToggleRibbon => state.ribbon_collapsed,
            _ => false,
        }
    }
}

/// The active view when it is a 2D view with a phase (plans, elevations, sections).
pub fn phase_view(state: &AppState) -> Option<cc_core::ViewId> {
    state.active_view.filter(|v| {
        state.project().view(*v).is_some_and(|v| {
            matches!(
                v.kind,
                cc_core::ViewKind::FloorPlan { .. }
                    | cc_core::ViewKind::CeilingPlan { .. }
                    | cc_core::ViewKind::Elevation { .. }
                    | cc_core::ViewKind::Section { .. }
                    | cc_core::ViewKind::ThreeD { .. }
            )
        })
    })
}

/// The active view when it has visibility/graphics (plans, elevations, sections, 3D, drafting views).
pub fn graphics_view(state: &AppState) -> Option<cc_core::ViewId> {
    state.active_view.filter(|v| state.project().view(*v).is_some_and(|v| v.kind.has_graphics()))
}

/// Whether the component tool is placing types of `group`.
fn is_component_group(state: &AppState, group: ComponentGroup) -> bool {
    matches!(state.tool, Tool::Component { type_id } if crate::tools::component_group(state.project(), type_id) == group)
}

/// Whether the active view is one `test` accepts.
fn active_view_is(state: &AppState, test: impl Fn(&cc_core::View) -> bool) -> bool {
    state.active_view.and_then(|v| state.project().view(v)).is_some_and(test)
}

fn place_label(category: Category) -> String {
    match category {
        Category::Wall => t!("tool-wall"),
        Category::Door => t!("tool-door"),
        Category::Window => t!("tool-window"),
        Category::Niche => t!("tool-niche"),
        Category::WallOpening => t!("tool-wall-opening"),
        Category::Floor => t!("tool-floor"),
        Category::Ceiling => t!("tool-ceiling"),
        Category::Roof => t!("tool-roof"),
        Category::Stair => t!("tool-stair"),
        Category::Ramp => t!("tool-ramp"),
        Category::Railing => t!("tool-railing"),
        Category::Sweep => t!("tool-sweep"),
        Category::Room => t!("tool-room"),
        Category::RoomSeparator => t!("tool-room-separator"),
        Category::Grid => t!("tool-grid"),
        Category::Column => t!("tool-column"),
        Category::Beam => t!("tool-beam"),
        Category::Foundation => t!("tool-footing"),
        Category::Rebar => t!("category-rebar"),
        Category::Pipe => t!("tool-pipe"),
        Category::Conduit => t!("tool-conduit"),
        Category::CableTray => t!("tool-cable-tray"),
        Category::Valve => t!("tool-valve"),
        Category::LightningConductor => t!("tool-lightning-conductor"),
        Category::Dimension => t!("tool-dimension"),
        Category::Text => t!("tool-text"),
        Category::DetailLine => t!("tool-detail-line"),
        Category::DetailComponent => t!("tool-detail-component"),
        Category::FilledRegion => t!("tool-filled-region"),
        Category::MaskingRegion => t!("tool-masking-region"),
        Category::LevelMark => t!("tool-level-mark"),
        Category::BarTag => t!("category-bar-tag"),
        Category::Tag => t!("category-tag"),
        Category::ViewMark => t!("category-view-mark"),
        Category::SectionMark => t!("category-section-mark"),
        Category::ElevationMark => t!("category-elevation-mark"),
        Category::CalloutMark => t!("category-callout-mark"),
        Category::Level => t!("category-level"),
        Category::TitleBlock => t!("category-title-block"),
        Category::Component => t!("tool-component"),
        Category::CadImport => t!("action-import-cad"),
        Category::Mass => t!("tool-mass"),
        Category::Shaft => t!("tool-shaft"),
        Category::InteriorMarker => t!("tool-interior-elevation"),
        Category::SteelBuilding => t!("category-steel-building"),
        Category::Truss => t!("category-truss"),
        Category::Bracing => t!("category-bracing"),
        Category::Connection => t!("category-connection"),
        Category::WallFraming => t!("category-wall-framing"),
        Category::Topography => t!("tool-topography"),
        Category::Pad => t!("tool-pad"),
        Category::PropertyLine => t!("tool-property-line"),
        // Made by commands (pile caps, `pile_create`), not drawn.
        Category::Pile => t!("category-pile"),
    }
}

fn place_description(category: Category) -> String {
    match category {
        Category::Wall => t!("cmd-desc-wall"),
        Category::Door => t!("cmd-desc-door"),
        Category::Window => t!("cmd-desc-window"),
        Category::Niche => t!("cmd-desc-niche"),
        Category::WallOpening => t!("cmd-desc-wall-opening"),
        Category::Floor => t!("cmd-desc-floor"),
        Category::Ceiling => t!("cmd-desc-ceiling"),
        Category::Roof => t!("cmd-desc-roof"),
        Category::Stair => t!("cmd-desc-stair"),
        Category::Ramp => t!("cmd-desc-ramp"),
        Category::Railing => t!("cmd-desc-railing"),
        Category::Sweep => t!("cmd-desc-sweep"),
        Category::Room => t!("cmd-desc-room"),
        Category::RoomSeparator => t!("cmd-desc-room-separator"),
        Category::Grid => t!("cmd-desc-grid"),
        Category::Column => t!("cmd-desc-column"),
        Category::Beam => t!("cmd-desc-beam"),
        Category::Foundation => t!("cmd-desc-footing"),
        Category::Rebar => t!("cmd-desc-rebar-typical"),
        Category::Pipe => t!("cmd-desc-pipe"),
        Category::Conduit => t!("cmd-desc-conduit"),
        Category::CableTray => t!("cmd-desc-cable-tray"),
        Category::Valve => t!("cmd-desc-valve"),
        Category::LightningConductor => t!("cmd-desc-lightning-conductor"),
        Category::Dimension => t!("cmd-desc-dim-aligned"),
        Category::Text => t!("cmd-desc-text"),
        Category::DetailLine => t!("cmd-desc-detail-line"),
        Category::DetailComponent => t!("cmd-desc-detail-component"),
        Category::FilledRegion => t!("cmd-desc-filled-region"),
        Category::MaskingRegion => t!("cmd-desc-masking-region"),
        Category::LevelMark => t!("cmd-desc-level-mark-plan"),
        Category::BarTag => t!("category-bar-tag"),
        Category::Tag => t!("category-tag"),
        Category::ViewMark => t!("category-view-mark"),
        Category::SectionMark => t!("category-section-mark"),
        Category::ElevationMark => t!("category-elevation-mark"),
        Category::CalloutMark => t!("category-callout-mark"),
        Category::Level => t!("category-level"),
        Category::TitleBlock => t!("category-title-block"),
        Category::Component => t!("cmd-desc-component"),
        Category::CadImport => t!("cmd-desc-import-cad"),
        Category::Mass => t!("cmd-desc-mass"),
        Category::Shaft => t!("cmd-desc-shaft"),
        Category::InteriorMarker => t!("cmd-desc-interior-elevation"),
        Category::SteelBuilding => t!("cmd-desc-steel-building"),
        Category::Truss => t!("cmd-desc-truss"),
        Category::Bracing => t!("cmd-desc-bracing"),
        Category::Connection => t!("category-connection"),
        Category::WallFraming => t!("cmd-desc-light-steel-frame"),
        Category::Topography => t!("cmd-desc-topography"),
        Category::Pad => t!("cmd-desc-pad"),
        Category::PropertyLine => t!("cmd-desc-property-line"),
        Category::Pile => t!("category-pile"),
    }
}

/// Run `command` if it is available; otherwise say why in the status bar.
pub fn invoke(state: &mut AppState, ctx: &egui::Context, command: UiCommand) {
    match command.unavailable(state) {
        Some(why) => state.message = why,
        None => run(state, ctx, command),
    }
}

/// Run `command` (callers check availability first). Menu commands act on
/// their most likely choice: the active level, the first elevation.
/// The wall tool is drawing, outside a sketch: the Draw group's commands pick its mode.
fn wall_drawing(state: &AppState) -> bool {
    state.sketch.is_none() && matches!(state.tool, Tool::Wall { .. })
}

/// The Detail Line tool is drawing, outside a sketch: the Draw group's commands pick its shape.
fn detail_drawing(state: &AppState) -> bool {
    state.sketch.is_none() && state.tool == Tool::DetailLine
}

/// The shape of the Detail Line tool a Draw command picks, while that tool
/// is active outside a sketch.
fn detail_draw(state: &AppState, command: UiCommand) -> Option<crate::sketch_mode::Draw> {
    if !detail_drawing(state) {
        return None;
    }
    sketch_draw(command).filter(|d| crate::detail_ui::DRAWS.contains(d))
}

/// The wall tool's mode a Draw command picks.
fn wall_mode(command: UiCommand) -> Option<crate::tools::WallMode> {
    use crate::tools::WallMode;
    Some(match command {
        UiCommand::SketchLine => WallMode::Line,
        UiCommand::SketchRect => WallMode::Rect,
        UiCommand::SketchPolygon => WallMode::Polygon,
        UiCommand::SketchPolygonOut => WallMode::PolygonOut,
        UiCommand::SketchCircle => WallMode::Circle,
        UiCommand::SketchEllipse => WallMode::Ellipse,
        UiCommand::SketchSpline => WallMode::Spline,
        UiCommand::SketchArc3 => WallMode::Arc,
        UiCommand::SketchArcCenter => WallMode::ArcCenter,
        UiCommand::SketchArcTangent => WallMode::ArcTangent,
        UiCommand::WallFillet => WallMode::Fillet,
        UiCommand::WallPickLines => WallMode::PickLines,
        _ => return None,
    })
}

/// The drawing tool a sketch command picks.
fn sketch_draw(command: UiCommand) -> Option<crate::sketch_mode::Draw> {
    use crate::sketch_mode::Draw;
    Some(match command {
        UiCommand::SketchLine => Draw::Line,
        UiCommand::SketchRect => Draw::Rect,
        UiCommand::SketchPolygon => Draw::Polygon,
        UiCommand::SketchPolygonOut => Draw::PolygonOut,
        UiCommand::SketchCircle => Draw::Circle,
        UiCommand::SketchEllipse => Draw::Ellipse,
        UiCommand::SketchSpline => Draw::Spline,
        UiCommand::SketchArc3 => Draw::Arc3,
        UiCommand::SketchArcCenter => Draw::ArcCenter,
        UiCommand::SketchArcTangent => Draw::ArcTangent,
        UiCommand::SketchPoint => Draw::Point,
        UiCommand::Move => Draw::Move,
        UiCommand::CopyElements => Draw::Copy,
        UiCommand::Rotate => Draw::Rotate,
        UiCommand::MirrorPick => Draw::MirrorPick,
        UiCommand::MirrorDraw => Draw::MirrorAxis,
        UiCommand::Offset => Draw::Offset,
        UiCommand::TrimCorner => Draw::TrimCorner,
        UiCommand::TrimExtend => Draw::TrimExtend,
        UiCommand::Split => Draw::Split,
        _ => return None,
    })
}

/// The commands that edit only some categories, for what is selected: one
/// group per selected category that has any, with the category's name, and
/// the active sheet's title block. These are the Modify tab's highlighted
/// groups and part of the right-click menu over a view, their only places in
/// the ribbon.
pub fn contextual(state: &AppState) -> Vec<(String, Vec<UiCommand>)> {
    use UiCommand::*;
    let project = state.project();
    // Bounded: a box selection can hold thousands of elements.
    let elements: Vec<&cc_core::Element> =
        state.selection.iter().take(2000).filter_map(|id| project.element(*id)).collect();
    let categories: std::collections::BTreeSet<Category> = elements.iter().map(|e| e.category()).collect();
    let mut groups = Vec::new();
    for category in categories {
        let of = || elements.iter().filter(move |e| e.category() == category);
        let mut list = Vec::new();
        // An outline drawn as a sketch (floors, ceilings, roofs, pads…).
        if of().any(|e| crate::sketch_mode::has_boundary(e)) {
            list.push(EditBoundary);
        }
        list.extend_from_slice(match category {
            Category::Wall => {
                &[FlipWalls, AttachTop, DetachTop, EditWallProfile, ResetWallProfile, Place(Category::WallOpening)][..]
            }
            Category::Roof => &[JoinRoof, UnjoinRoof],
            Category::Grid => &[AlignGridEnds],
            Category::Sweep => &[EditProfile],
            Category::Text => &[AddLeader],
            Category::Room => &[RoomInteriorElevations],
            _ => &[],
        });
        // Components (not detail ones) open in the component editor.
        let component = of().any(|e| {
            matches!(
                project.element_type(e.type_id).map(|t| &t.data),
                Some(cc_core::TypeData::Component { def, .. }) if def.kind != cc_core::ComponentKind::Detail
            )
        });
        if component {
            list.push(EditComponent);
        }
        if !list.is_empty() {
            groups.push((actions::t_category(category), list));
        }
    }
    // The group being edited, or the one the selection touches.
    if crate::group_ui::editing(state).is_some() {
        groups.push((t!("group-group"), vec![FinishGroup, AddToGroup, RemoveFromGroup, RenameGroup]));
    } else if crate::group_ui::target(state).is_some() {
        groups.push((t!("group-group"), vec![EditGroup, AddToGroup, RenameGroup, PlaceGroup]));
    }
    if crate::title_block_env::sheet_title_block(state).is_some() {
        groups.push((t!("prop-title-block"), vec![EditTitleBlock]));
    }
    groups
}

pub fn run(state: &mut AppState, ctx: &egui::Context, command: UiCommand) {
    use UiCommand::*;
    // A ribbon panel shown over the views closes once a command runs.
    state.ribbon_peek = false;
    match command {
        Home => state.show_home = true,
        New => crate::new_project_dialog::open(state),
        Open => actions::guarded(state, PendingAction::Open),
        Save => {
            actions::save(state, false);
        }
        SaveAs => {
            actions::save(state, true);
        }
        CloseProject => actions::guarded(state, PendingAction::Close),
        ImportIfc => actions::guarded(state, PendingAction::ImportIfc),
        #[cfg(feature = "rvt")]
        ImportRvt => actions::guarded(state, PendingAction::ImportRvt),
        ImportCad => crate::cad_ui::import_cad(state),
        ImportImage => crate::cad_ui::import_image(state),
        ImportSkp => actions::import_skp(state),
        ImportObj => crate::obj_ui::import_obj(state),
        ImportGltf => crate::obj_ui::import_gltf(state),
        ExportIfc => actions::export_ifc(state),
        ExportGltf => crate::gltf_export_ui::open(state),
        ExportPdf => actions::export_sheet(state, actions::SheetFormat::Pdf),
        ExportSvg => actions::export_sheet(state, actions::SheetFormat::Svg),
        ExportImage => actions::export_image(state),
        ExportDxf => actions::export_dxf(state),
        About => state.dialogs.about = true,
        CheckUpdates => state.updates.start(ctx, true),
        Preferences => crate::preferences::open(state, crate::preferences::Section::General),
        Undo => match state.sketch.as_mut() {
            Some(s) => s.undo(),
            None => {
                // While a chain is drawn, undo steps it back and the tool goes on;
                // another tool halfway through a pick undoes nothing.
                if !crate::tools::chain_back(state) && state.interaction.is_idle() {
                    actions::run_command(state, cc_engine::commands::project::Undo {});
                }
            }
        },
        Redo => match state.sketch.as_mut() {
            Some(s) => s.redo(),
            None => {
                if !crate::tools::chain_forward(state) {
                    actions::run_command(state, cc_engine::commands::project::Redo {});
                }
            }
        },
        Default3D => actions::open_default_3d(state),
        Place(category) => actions::activate_category_tool(state, category),
        StructurePlace(category, material) => actions::structure_place(state, category, material),
        NewComponent => crate::new_component_dialog::open(state),
        LoadComponent => actions::load_component(state),
        EditComponent => {
            if let Some(t) = crate::component_env::target_type(state) {
                crate::component_env::open(state, t);
            }
        }
        CompExtrusion => crate::component_sketch::start(state, crate::component_sketch::PieceKind::Extrusion),
        CompRevolution => crate::component_sketch::start(state, crate::component_sketch::PieceKind::Revolution),
        CompSweep => crate::component_sketch::start(state, crate::component_sketch::PieceKind::Sweep),
        CompBlend => crate::component_sketch::start(state, crate::component_sketch::PieceKind::Blend),
        CompRefPlane => {
            crate::component_env::set_tool(state, crate::component_env::EnvTool::RefPlane { first: None });
        }
        CompDimension => {
            crate::component_env::set_tool(state, crate::component_env::EnvTool::Dimension { first: None });
        }
        CompConnector => crate::component_env::set_tool(state, crate::component_env::EnvTool::Connector),
        CompEqual => crate::component_env::set_tool(
            state,
            crate::component_env::EnvTool::Equal { picked: Vec::new(), view: None },
        ),
        CompSaveFile => crate::component_env::save_file(state),
        CompFinish => crate::component_env::finish(state),
        CompCancel => crate::component_env::cancel(state),
        ComponentLibrary => crate::library::open(state),
        Select if state.sketch.is_some() => crate::sketch_mode::set_draw(state, crate::sketch_mode::Draw::Select),
        Select if state.component_env.is_some() => {
            crate::component_env::set_tool(state, crate::component_env::EnvTool::Select);
        }
        Select => state.set_tool(Tool::Select),
        command if wall_drawing(state) && wall_mode(command).is_some() => {
            if let Some(mode) = wall_mode(command) {
                crate::wall_draw_ui::set_mode(state, mode);
            }
        }
        command if detail_draw(state, command).is_some() => {
            if let Some(draw) = detail_draw(state, command) {
                state.detail.draw = draw;
                state.detail.fillet = false;
            }
        }
        DetailFillet => state.detail.fillet = true,
        WallFillet | WallPickLines => {}
        SketchLine | SketchRect | SketchPolygon | SketchPolygonOut | SketchCircle | SketchEllipse | SketchSpline
        | SketchArc3 | SketchArcCenter | SketchArcTangent | SketchPoint => {
            if let Some(draw) = sketch_draw(command) {
                crate::sketch_mode::set_draw(state, draw);
            }
        }
        Move | CopyElements | Rotate | MirrorPick | MirrorDraw | Offset | TrimCorner | TrimExtend | Split
            if state.sketch.is_some() =>
        {
            if let Some(draw) = sketch_draw(command) {
                crate::sketch_mode::set_draw(state, draw);
            }
        }
        SketchPickWalls => crate::sketch_mode::pick_walls(state),
        SketchFinish => crate::sketch_mode::finish(state),
        SketchCancel => crate::sketch_mode::cancel(state),
        EditBoundary => crate::sketch_mode::edit_boundary(state),
        EditProfile => crate::profile_sketch::edit_selected(state),
        EditWallProfile => crate::wall_profile_ui::edit_selected(state),
        ResetWallProfile => crate::wall_profile_ui::reset_selected(state),
        EditTitleBlock => {
            if let Some(id) = actions::active_sheet(state) {
                crate::title_block_env::edit_sheet(state, id);
            }
        }
        NewTitleBlock => crate::title_block_env::new_title_block(state),
        TbLines => crate::title_block_env::start_lines(state),
        TbText => crate::component_env::set_tool(state, crate::component_env::EnvTool::SheetText),
        TbImage => crate::title_block_env::pick_image(state),
        SelectInstances => crate::actions::select_instances(state),
        Group => crate::actions::group_selection(state),
        ColumnsAtGrids => crate::actions::columns_at_grids(state),
        GridFrame => crate::grid_frame_ui::open(state),
        SteelBuilding => crate::steel_building_ui::open(state),
        LightSteelFrame => crate::wall_framing_ui::open(state, cc_core::wall_framing::FramingSystem::LightSteel),
        WoodFrame => crate::wall_framing_ui::open(state, cc_core::wall_framing::FramingSystem::Wood),
        AlignGridEnds => crate::actions::align_grid_ends(state),
        BeamsOnGrids => crate::actions::beams_on_grids(state),
        BeamsBetweenColumns => crate::actions::beams_between_columns(state),
        FootingsUnderColumns => crate::actions::footings_under_columns(state),
        StripFootingsUnderWalls => crate::actions::strip_footings_under_walls(state),
        FoundationSlab => {
            if let Some(type_id) = crate::tools::foundation_type(state.project(), cc_core::FoundationKind::Slab) {
                state.set_tool(Tool::Sketch { category: Category::Foundation, type_id });
                state.message = t!("hint-foundation-slab");
            }
        }
        SlabJoinSupports => crate::actions::slab_join_supports(state),
        AnalyticalView => crate::actions::open_analytical_view(state),
        AnalyticalExport => crate::actions::export_analytical(state),
        Truss => {
            let material = state.prefs.structure_material;
            if material != cc_core::StructuralMaterial::Concrete {
                state.set_tool(Tool::Truss { material });
                state.message = t!("hint-truss");
            }
        }
        Bracing => crate::bracing_ui::start(state),
        TypicalRebar => crate::actions::typical_rebar(state),
        PileCapRebar => crate::actions::pile_cap_rebar(state),
        PileRebar => crate::actions::pile_rebar(state),
        Connection(kind) => crate::connection_ui::place(state, kind),
        RebarView => crate::actions::open_rebar_view(state),
        SteelSchedule => {
            actions::new_schedule(state, Category::Rebar);
        }
        StructuralPlan => crate::actions::open_structural_plan(state),
        NumberStructure => crate::actions::number_structure(state),
        StructureTags => crate::actions::toggle_structure_tags(state),
        PlaceFixture | PlaceDevice => {
            let device = command == PlaceDevice;
            if let Some(type_id) = crate::tools::mep_component_type(state.project(), device) {
                state.set_tool(Tool::Component { type_id });
                state.message = if device { t!("hint-device") } else { t!("hint-component") };
            }
        }
        Systems => state.dialogs.systems = true,
        MepConnect => crate::actions::mep_connect(state),
        MepSizing => state.dialogs.sizing = true,
        PanelDiagram => crate::actions::open_panel_diagram(state),
        PlumbingPlan => crate::actions::open_mep_plan(state, cc_core::MepDiscipline::Plumbing),
        ElectricalPlan => crate::actions::open_mep_plan(state, cc_core::MepDiscipline::Electrical),
        CommunicationsPlan => crate::actions::open_mep_plan(state, cc_core::MepDiscipline::Communications),
        LightningPlan => crate::actions::open_mep_plan(state, cc_core::MepDiscipline::Lightning),
        PlaceDeviceOf(device) => crate::lps_cabling_ui::device_tool(state, device),
        EarthRing => crate::lps_cabling_ui::earth_ring(state),
        LpsCheck => state.dialogs.lps_check = true,
        Cabling => state.dialogs.cabling = true,
        MepSchedules => {
            actions::new_schedule(state, Category::Pipe);
            actions::new_schedule(state, Category::Conduit);
        }
        StructuralSchedules => {
            actions::new_schedule(state, Category::Column);
            actions::new_schedule(state, Category::Beam);
        }
        Ungroup => crate::actions::ungroup_selection(state),
        EditGroup => crate::group_ui::edit_target(state),
        FinishGroup => crate::group_ui::finish(state),
        AddToGroup => crate::group_ui::add_selection(state),
        RemoveFromGroup => crate::group_ui::remove_selection(state),
        RenameGroup => crate::group_ui::rename_target(state),
        PlaceGroup => crate::group_ui::place_target(state),
        Explode => crate::cad_ui::explode_selected(state),
        Dimension(mode) => {
            if let Some(Tool::Dimension { type_id, .. }) = Tool::for_category(state.project(), Category::Dimension) {
                state.set_tool(Tool::Dimension { type_id, mode });
                state.message = crate::i18n::tr(mode.hint_key());
            }
        }
        Text => {
            if let Some(tool) = Tool::for_category(state.project(), Category::Text) {
                state.set_tool(tool);
                state.message = t!("hint-text");
            }
        }
        DetailLine => {
            state.set_tool(Tool::DetailLine);
            state.message = t!("hint-detail-line");
        }
        DetailComponent => {
            if let Some(tool) = Tool::for_category(state.project(), Category::DetailComponent) {
                state.set_tool(tool);
                state.message = t!("hint-detail-component");
            }
        }
        CreateDetailComponent => crate::detail_component_ui::create_from_selection(state),
        FilledRegion => crate::region_ui::start(state, Category::FilledRegion),
        MaskingRegion => crate::region_ui::start(state, Category::MaskingRegion),
        LineStyles => crate::line_styles_dialog::open(state),
        TagTypes => crate::tag_type_ui::open_list(state),
        BrowserOrganization => crate::browser_org_dialog::open(state),
        LevelMarkPlan | LevelMarkSection => {
            // A project gets its level mark type with its first mark.
            if Tool::for_category(state.project(), Category::LevelMark).is_none() {
                let command = cc_engine::commands::level_mark::LevelMarkTypeCreate::default();
                crate::actions::run_command(state, command);
            }
            if let Some(tool) = Tool::for_category(state.project(), Category::LevelMark) {
                state.set_tool(tool);
                state.message = t!("hint-level-mark");
            }
        }
        AddLeader => {
            if let Some(id) = crate::ribbon::selected_text(state) {
                state.set_tool(Tool::AddLeader { id });
                state.message = t!("hint-add-leader");
            }
        }
        Move => crate::modify::start(state, Tool::Move),
        CopyElements => crate::modify::start(state, Tool::Copy),
        Rotate => crate::modify::start(state, Tool::Rotate),
        MirrorPick => crate::modify::start(state, Tool::Mirror { draw: false }),
        MirrorDraw => crate::modify::start(state, Tool::Mirror { draw: true }),
        Array => crate::modify::start(state, Tool::Array),
        Align => crate::modify::start_pick(state, Tool::Align),
        MassWalls => crate::actions::from_masses(state, "walls"),
        MassSlabs => crate::actions::from_masses(state, "slabs"),
        MassRoof => crate::actions::from_masses(state, "roof"),
        PushPull => {
            state.set_tool(Tool::PushPull);
            state.message = t!("hint-push-pull");
        }
        Offset => crate::modify::start_pick(state, Tool::Offset),
        TrimCorner => crate::modify::start_pick(state, Tool::TrimCorner),
        TrimExtend => crate::modify::start_pick(state, Tool::TrimExtend),
        Split => crate::modify::start_pick(state, Tool::Split),
        ToggleJoin => crate::modify::start_pick(state, Tool::ToggleJoin),
        Measure => {
            state.set_tool(Tool::Measure);
            state.message = t!("hint-measure");
        }
        JoinGeometry | UnjoinGeometry => {
            state.set_tool(Tool::JoinGeometry { unjoin: command == UnjoinGeometry });
            state.message = t!("hint-join-pick");
        }
        JoinRoof => crate::modify::start_roof_join(state),
        UnjoinRoof => crate::modify::unjoin_roofs(state),
        AttachTop => crate::modify::start_attach(state),
        DetachTop => crate::modify::detach_tops(state),
        FlipWalls => crate::modify::flip_walls(state),
        Paint => crate::paint_ui::start(state, false),
        RemovePaint => crate::paint_ui::start(state, true),
        Pin => crate::modify::set_pinned(state, true),
        Unpin => crate::modify::set_pinned(state, false),
        Delete => match state.sketch.as_mut() {
            Some(s) => s.delete_selected(),
            None => state.delete_selection(),
        },
        Paste => crate::clipboard::paste(state),
        Cut => crate::clipboard::cut(ctx, state),
        ClipboardCopy => {
            crate::clipboard::copy(ctx, state);
        }
        MatchType => crate::clipboard::start_match_type(state),
        CreateSimilar => create_similar(state),
        FloorPlan | CeilingPlan => {
            let level = state.active_level().or_else(|| state.project().levels.first().map(|l| l.id));
            if let Some(level) = level {
                actions::new_plan(state, level, command == CeilingPlan);
            }
        }
        New3D => {
            actions::new_3d(state);
        }
        Section => {
            state.set_tool(Tool::Section);
            state.message = t!("msg-section-hint");
        }
        Callout => {
            state.set_tool(Tool::Callout);
            state.message = t!("msg-callout-hint");
        }
        InteriorElevation => {
            state.set_tool(Tool::InteriorElevation);
            state.message = t!("hint-interior-elevation");
        }
        RoomInteriorElevations => crate::interior_ui::for_selected_rooms(state),
        Elevations => {
            let first = state.project().views_of(ViewCategory::Elevation).next().map(|v| v.id);
            if let Some(id) = first {
                state.open_view(id);
            }
        }
        Legend => {
            actions::new_legend(state);
        }
        DraftingView => {
            actions::new_drafting_view(state);
        }
        Schedule => {
            actions::new_schedule(state, Category::Wall);
        }
        Sheet => {
            actions::new_sheet(state);
        }
        ZoomFit => crate::app::zoom_fit(state),
        CloseInactiveViews => state.close_others_than = state.active_view,
        VisibilityGraphics => {
            if let Some(view) = graphics_view(state) {
                crate::graphics_dialog::open(state, crate::graphics_dialog::Target::View(view));
            }
        }
        ViewFilters => crate::graphics_dialog::open_filters(state),
        ViewTemplates => crate::graphics_dialog::open_templates(state),
        SunSettings => crate::sun_ui::open(state),
        Render => crate::render_ui::open(state),
        ToggleProjection => {
            if let Some(view) = state.active_view {
                crate::view3d::toggle_projection(state, view);
            }
        }
        OverrideGraphics => crate::graphics_dialog::open_overrides(state),
        HideInView => actions::hide_in_view(state),
        UnhideInView => actions::unhide_in_view(state),
        RevealHidden => actions::reveal_hidden(state, None),
        TempHide => actions::temporary(state, "hide"),
        TempIsolate => actions::temporary(state, "isolate"),
        TempHideCategory => actions::temporary(state, "hide_category"),
        TempIsolateCategory => actions::temporary(state, "isolate_category"),
        TempReset => actions::temporary(state, "reset"),
        TempPermanent => actions::temporary_permanent(state),
        Phases => crate::phases_dialog::open(state),
        DesignOptions => crate::design_options_ui::open(state),
        // A menu in the ribbon; from the palette, the Design Options dialog.
        ActiveOption => crate::design_options_ui::open(state),
        Demolish => crate::phases_dialog::start_demolish(state),
        Interact => crate::interact::start(state),
        CurtainGrid => {
            state.set_tool(Tool::CurtainGrid);
            state.message = t!("hint-curtain-grid");
        }
        ProjectInfo => state.dialogs.project_info = true,
        SiteLocation => crate::site_ui::open(state),
        PropertyLineTable => crate::property_line_ui::open(state),
        Units => state.dialogs.units = true,
        Levels => state.dialogs.levels = true,
        Materials => state.dialogs.materials = true,
        FillPatterns => crate::fill_patterns_dialog::open(state),
        Profiles => crate::profiles_dialog::open(state),
        PipeCatalog => crate::pipe_catalog_dialog::open(state),
        MacroRecord => actions::toggle_macro_recording(state),
        MacroRun => actions::run_macro(state),
        MacroEditor => crate::macro_ui::toggle(state),
        VisualProgramming => crate::graph_ui::toggle(state),
        Plugins => crate::plugins_ui::open(state),
        // A menu in the ribbon; from the palette, the Plugins window.
        PluginCommands => crate::plugins_ui::open(state),
        PluginConsole => crate::plugin_console::toggle(state),
        ToggleRibbon => state.ribbon_collapsed = !state.ribbon_collapsed,
        CommandPalette => crate::palette::toggle(state),
    }
}

/// The tool *Create Similar* starts (#405): that of the selected element,
/// or of the selected elements when they are all of one type.
fn similar_tool(state: &AppState) -> Option<Tool> {
    let project = state.project();
    let mut elements = state.selection.iter().filter_map(|id| project.element(*id));
    let first = elements.next()?;
    if elements.any(|e| e.type_id != first.type_id || e.category() != first.category()) {
        return None;
    }
    Tool::similar(project, first)
}

/// Start the tool that draws an element like the selected one, with its
/// type (a detail line's style too); the selection is cleared.
fn create_similar(state: &mut AppState) {
    let Some(tool) = similar_tool(state) else { return };
    let style = state.selection.iter().find_map(|id| match state.project().element(*id).map(|e| &e.kind) {
        Some(cc_core::ElementKind::DetailLine(l)) => Some(l.style),
        _ => None,
    });
    if let Some(style) = style {
        state.detail.style = style;
    }
    state.selection.clear();
    state.set_tool(tool);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn engine_commands_exist() {
        let names: HashSet<String> = cc_engine::catalog().into_iter().map(|c| c.name.to_string()).collect();
        for command in UiCommand::all() {
            if let Some(name) = command.engine() {
                assert!(names.contains(name), "{command:?} runs unknown engine command {name}");
            }
        }
    }

    #[test]
    fn opening_an_editor_names_the_query_it_reads() {
        // Opening changes nothing: like Edit Component, it reads the definition.
        assert_eq!(UiCommand::EditTitleBlock.engine(), UiCommand::EditComponent.engine());
    }

    #[test]
    fn shortcuts_are_unique() {
        let mut seen = HashSet::new();
        for command in UiCommand::all() {
            if let Some(keys) = command.default_shortcut() {
                assert!(seen.insert(keys), "{keys} is used twice");
                if keys.len() == 2 {
                    assert_eq!(UiCommand::from_keys(keys), Some(command));
                }
            }
        }
        let all = UiCommand::all();
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len(), "a command is listed twice");
    }

    #[test]
    fn availability_follows_the_state() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        state.project_open = true;
        state.show_home = false;
        assert_eq!(UiCommand::Undo.unavailable(&state), Some(t!("why-nothing-undo")));
        assert_eq!(UiCommand::Move.unavailable(&state), Some(t!("msg-select-first")));
        assert_eq!(UiCommand::Place(Category::Wall).unavailable(&state), None);
        let wall = state.project().walls().next().map(|(e, _)| e.id).unwrap();
        state.selection = [wall].into_iter().collect();
        assert_eq!(UiCommand::Move.unavailable(&state), None);
        state.show_home = true;
        assert_eq!(UiCommand::Save.unavailable(&state), Some(t!("why-no-project")));
        assert_eq!(UiCommand::Open.unavailable(&state), None);
    }

    /// *Create Similar* (CS, #405) starts the tool of the selected
    /// element's category with its type, and clears the selection; it needs
    /// one element, or elements of one type, that a tool draws.
    #[test]
    fn create_similar_starts_the_selected_elements_tool() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        state.project_open = true;
        state.show_home = false;
        let ctx = egui::Context::default();
        assert_eq!(UiCommand::from_keys("CS"), Some(UiCommand::CreateSimilar));
        assert_eq!(UiCommand::CreateSimilar.unavailable(&state), Some(t!("why-create-similar")));
        let project = state.project();
        let first_of = |c: Category| project.elements.values().find(|e| e.category() == c).map(|e| (e.id, e.type_id));
        let (wall, wall_type) = first_of(Category::Wall).unwrap();
        let (door, door_type) = first_of(Category::Door).unwrap();
        let (floor, floor_type) = first_of(Category::Floor).unwrap();
        let other_wall =
            project.elements.values().find(|e| e.category() == Category::Wall && e.type_id != wall_type).map(|e| e.id);
        for (id, want) in [
            (wall, Tool::Wall { type_id: wall_type }),
            (door, Tool::Hosted { category: Category::Door, type_id: door_type }),
            (floor, Tool::Sketch { category: Category::Floor, type_id: floor_type }),
        ] {
            state.set_tool(Tool::Select);
            state.selection = [id].into_iter().collect();
            assert_eq!(UiCommand::CreateSimilar.unavailable(&state), None);
            run(&mut state, &ctx, UiCommand::CreateSimilar);
            assert_eq!(state.tool, want);
            assert!(state.selection.is_empty());
        }
        // Elements of two types, or of two categories, have no one tool.
        state.set_tool(Tool::Select);
        state.selection = [wall, door].into_iter().collect();
        assert_eq!(UiCommand::CreateSimilar.unavailable(&state), Some(t!("why-create-similar")));
        if let Some(other) = other_wall {
            state.selection = [wall, other].into_iter().collect();
            assert!(UiCommand::CreateSimilar.unavailable(&state).is_some());
        }
    }

    /// A dimension's kind and a foundation's are kept: a linear dimension
    /// starts the dimension tool in linear mode, a foundation slab the
    /// slab's sketch, a pad the footing tool.
    #[test]
    fn create_similar_keeps_how_the_element_was_drawn() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        let plan = state.project().views.values().find(|v| v.is_plan()).map(|v| v.id).unwrap();
        let mut make = |name: &str, args: serde_json::Value| {
            let out = state.session.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            cc_core::ElementId(out["id"].as_u64().unwrap())
        };
        let dim = make(
            "dimension_create",
            serde_json::json!({"view": plan.0, "a": [100.0, 100.0], "b": [103.0, 100.0], "kind": "linear"}),
        );
        let pad = make("footing_create", serde_json::json!({"position": [120.0, 100.0]}));
        let slab = make(
            "foundation_slab_create",
            serde_json::json!({"boundary": [[130.0, 100.0], [135.0, 100.0], [135.0, 104.0], [130.0, 104.0]]}),
        );
        let ty = |state: &AppState, id: cc_core::ElementId| state.project().element(id).unwrap().type_id;
        for (id, check) in [
            (
                dim,
                &(|t: &Tool| matches!(t, Tool::Dimension { mode: DimensionMode::Linear, .. }))
                    as &dyn Fn(&Tool) -> bool,
            ),
            (pad, &|t: &Tool| matches!(t, Tool::Footing { .. })),
            (slab, &|t: &Tool| matches!(t, Tool::Sketch { category: Category::Foundation, .. })),
        ] {
            state.selection = [id].into_iter().collect();
            let tool = similar_tool(&state).expect("a tool");
            assert!(check(&tool), "{tool:?}");
            assert_eq!(tool.type_id(), Some(ty(&state, id)));
        }
    }

    /// In a 3D view the transform tools, align and join stay available; the
    /// tools that pick ends and sides on plan linework say they need a plan.
    #[test]
    fn modify_tools_in_3d() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        state.project_open = true;
        state.show_home = false;
        let wall = state.project().walls().next().map(|(e, _)| e.id).unwrap();
        state.selection = [wall].into_iter().collect();
        assert_eq!(UiCommand::TrimExtend.unavailable(&state), None);
        let view = state.project().views_of(ViewCategory::ThreeD).next().map(|v| v.id);
        assert!(view.is_some(), "the sample has a 3D view");
        state.active_view = view;
        assert!(crate::modify3d::active_3d(&state));
        for command in [UiCommand::Move, UiCommand::CopyElements, UiCommand::Rotate, UiCommand::MirrorPick] {
            assert_eq!(command.unavailable(&state), None, "{command:?}");
        }
        assert_eq!(UiCommand::Align.unavailable(&state), None);
        assert_eq!(UiCommand::JoinGeometry.unavailable(&state), None);
        for command in [UiCommand::TrimCorner, UiCommand::TrimExtend, UiCommand::Split, UiCommand::Offset] {
            assert_eq!(command.unavailable(&state), Some(t!("msg-plan-only")), "{command:?}");
        }
        // Align explains how it picks in 3D.
        let ctx = egui::Context::default();
        invoke(&mut state, &ctx, UiCommand::Align);
        assert_eq!(state.tool, Tool::Align);
        assert_eq!(state.message, t!("hint-align-3d"));
        assert!(crate::modify3d::works_in_3d(&state.tool));
    }

    /// Paint needs a 3D view; it picks a face there and paints it with the
    /// material of the options bar, and Remove Paint takes it off.
    #[test]
    fn paint_picks_faces_in_3d() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        state.project_open = true;
        state.show_home = false;
        let plan = state.project().views_of(ViewCategory::FloorPlan).next().map(|v| v.id);
        state.active_view = plan;
        assert_eq!(UiCommand::Paint.unavailable(&state), Some(t!("why-paint-3d")));
        let view = state.project().views_of(ViewCategory::ThreeD).next().map(|v| v.id).unwrap();
        state.active_view = Some(view);
        assert_eq!(UiCommand::Paint.unavailable(&state), None);
        let ctx = egui::Context::default();
        invoke(&mut state, &ctx, UiCommand::Paint);
        assert_eq!(state.tool, Tool::Paint { remove: false });
        assert!(state.project().material(&state.paint_material).is_some());
        // A ray straight down onto the middle of the first wall's top.
        let (wall, w) = state.project().walls().next().map(|(e, w)| (e.id, w.clone())).unwrap();
        let mid = (w.start + w.end) * 0.5;
        state.session.sync();
        let ray = cc_geom::Ray { origin: mid.extend(100.0), dir: -glam::DVec3::Z };
        crate::paint_ui::pick(&mut state, view, false, Some(wall), ray);
        assert_eq!(state.message, t!("msg-painted"));
        let painted = state.project().element(wall).unwrap().paints.clone();
        assert_eq!(painted.len(), 1);
        assert!(painted[0].normal.z > 0.5);
        state.session.sync();
        crate::paint_ui::pick(&mut state, view, true, Some(wall), ray);
        assert!(state.project().element(wall).unwrap().paints.is_empty(), "{}", state.message);
        // Nothing under the pointer: the hint again.
        crate::paint_ui::pick(&mut state, view, false, None, ray);
        assert_eq!(state.message, t!("hint-paint"));
    }

    /// Issue #148: *Drafting View* creates and opens a drafting view, which
    /// takes text, dimensions and imported drawings and has visibility/graphics.
    #[test]
    fn drafting_view_entry() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        state.project_open = true;
        state.show_home = false;
        assert_eq!(UiCommand::DraftingView.unavailable(&state), None);
        let ctx = egui::Context::default();
        invoke(&mut state, &ctx, UiCommand::DraftingView);
        let views: Vec<_> = state.project().views_of(ViewCategory::Drafting).cloned().collect();
        let [view] = views.as_slice() else { panic!("one drafting view: {views:?}") };
        let view = view.clone();
        state.active_view = Some(view.id);
        assert_eq!(UiCommand::Text.unavailable(&state), None);
        assert_eq!(UiCommand::Dimension(DimensionMode::Aligned).unavailable(&state), None);
        assert_eq!(UiCommand::ImportCad.unavailable(&state), None);
        assert_eq!(graphics_view(&state), Some(view.id));
        let drawing = state.session.drawing(view.id).unwrap();
        assert!(drawing.prims.is_empty(), "no model in it");
    }

    #[test]
    fn select_all_instances_in_the_view() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        state.project_open = true;
        state.show_home = false;
        let level = state.project().levels[0].id;
        let plan = state.project().views_of(ViewCategory::FloorPlan).find(|v| v.level() == Some(level)).unwrap().id;
        state.active_view = Some(plan);
        assert_eq!(UiCommand::SelectInstances.unavailable(&state), Some(t!("msg-select-first")));
        let (wall, ty) =
            state.project().walls().find(|(e, _)| e.level == level).map(|(e, _)| (e.id, e.type_id)).unwrap();
        state.selection = [wall].into_iter().collect();
        let ctx = egui::Context::default();
        invoke(&mut state, &ctx, UiCommand::SelectInstances);
        let expected: std::collections::BTreeSet<_> =
            state.project().elements.values().filter(|e| e.type_id == ty && e.level == level).map(|e| e.id).collect();
        assert!(expected.len() > 1);
        assert_eq!(state.selection, expected);
    }

    #[test]
    fn view_graphics_commands_follow_the_active_view() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        state.project_open = true;
        state.show_home = false;
        let ctx = egui::Context::default();
        assert_eq!(UiCommand::VisibilityGraphics.unavailable(&state), Some(t!("why-no-graphics-view")));
        let plan = state.project().views_of(ViewCategory::FloorPlan).next().unwrap().id;
        state.active_view = Some(plan);
        assert_eq!(UiCommand::TempHide.unavailable(&state), Some(t!("msg-select-first")));
        assert_eq!(UiCommand::TempReset.unavailable(&state), Some(t!("msg-nothing-temporary")));
        let wall = state.project().walls().next().map(|(e, _)| e.id).unwrap();
        state.selection = [wall].into_iter().collect();
        invoke(&mut state, &ctx, UiCommand::TempHide);
        assert!(state.session.temporary(plan).is_some_and(|t| t.elements.contains(&wall)));
        assert!(state.selection.is_empty());
        assert!(!state.session.doc.can_undo(), "temporary hiding is not an edit");
        invoke(&mut state, &ctx, UiCommand::TempPermanent);
        assert!(state.session.temporary(plan).is_none());
        assert!(state.project().view(plan).unwrap().graphics.hidden.contains(&wall));
        // Reveal Hidden lets the hidden wall be picked, and Unhide shows it again.
        state.selection = [wall].into_iter().collect();
        assert!(UiCommand::UnhideInView.unavailable(&state).is_none());
        state.selection.clear();
        assert_eq!(UiCommand::UnhideInView.unavailable(&state), Some(t!("msg-select-first")));
        assert!(!UiCommand::RevealHidden.selected(&state));
        invoke(&mut state, &ctx, UiCommand::RevealHidden);
        assert!(UiCommand::RevealHidden.selected(&state));
        assert!(state.session.drawing(plan).unwrap().prims.iter().any(|p| p.element() == Some(wall)));
        assert_eq!(UiCommand::TempReset.unavailable(&state), Some(t!("msg-nothing-temporary")));
        let other = state.project().walls().map(|(e, _)| e.id).find(|id| *id != wall).unwrap();
        state.selection = [other].into_iter().collect();
        assert_eq!(UiCommand::UnhideInView.unavailable(&state), Some(t!("why-not-hidden")));
        state.selection = [wall].into_iter().collect();
        invoke(&mut state, &ctx, UiCommand::UnhideInView);
        assert!(!state.project().view(plan).unwrap().graphics.hidden.contains(&wall));
        assert!(state.selection.contains(&wall));
        state.session.doc.undo();
        assert!(state.project().view(plan).unwrap().graphics.hidden.contains(&wall));
        // Leaving the mode drops what is hidden again from the selection.
        invoke(&mut state, &ctx, UiCommand::RevealHidden);
        assert!(state.session.temporary(plan).is_none() && state.selection.is_empty());
        // Visibility/Graphics opens on the view and Cancel undoes its edits.
        invoke(&mut state, &ctx, UiCommand::VisibilityGraphics);
        assert!(
            state.dialogs.graphics.as_ref().is_some_and(|d| d.target == crate::graphics_dialog::Target::View(plan))
        );
    }

    #[test]
    fn explode_turns_the_selected_import_into_detail_lines() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        state.project_open = true;
        state.show_home = false;
        let view = state.project().views.values().find(|v| v.is_plan()).map(|v| v.id).unwrap();
        let dir = std::env::temp_dir().join(format!("ccad-app-explode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lines.dxf");
        let groups = [
            ("0", "SECTION"),
            ("2", "ENTITIES"),
            ("0", "LINE"),
            ("8", "Walls"),
            ("10", "0"),
            ("20", "0"),
            ("11", "1"),
            ("21", "0"),
            ("0", "ENDSEC"),
            ("0", "EOF"),
        ];
        std::fs::write(&path, groups.iter().map(|(c, v)| format!("{c}\n{v}\n")).collect::<String>()).unwrap();
        let command = cc_engine::commands::cad::CadImportFile {
            path,
            view: cc_engine::Ref::Id(view.0),
            position: None,
            align: None,
            units: Some("m".into()),
            rotation: None,
            scale: None,
            color_mode: None,
            halftone: None,
            blocks: None,
        };
        let id = state.session.run(command).unwrap()["id"].as_u64().map(cc_core::ElementId).unwrap();
        let ctx = egui::Context::default();
        assert_eq!(UiCommand::Explode.unavailable(&state), Some(t!("why-select-cad")));
        state.selection = [id].into_iter().collect();
        assert_eq!(UiCommand::Explode.unavailable(&state), None);
        invoke(&mut state, &ctx, UiCommand::Explode);
        assert!(state.project().element(id).is_none());
        assert_eq!(state.selection.len(), 1);
        let line = state.selection.iter().next().and_then(|i| state.project().element(*i)).unwrap();
        assert!(matches!(line.kind, cc_core::ElementKind::DetailLine(_)));
    }

    #[test]
    fn group_selects_together_and_ungroup_releases() {
        let mut state = AppState::new(cc_core::Document::new(crate::home::sample_project("casa_simples").unwrap()));
        state.project_open = true;
        state.show_home = false;
        let walls: Vec<_> = state.project().walls().map(|(e, _)| e.id).take(2).collect();
        let ctx = egui::Context::default();
        state.selection = [walls[0]].into_iter().collect();
        assert_eq!(UiCommand::Group.unavailable(&state), Some(t!("msg-group-two")));
        state.selection = walls.iter().copied().collect();
        invoke(&mut state, &ctx, UiCommand::Group);
        // Picking one member picks the group.
        state.selection = [walls[1]].into_iter().collect();
        state.follow_selection();
        assert_eq!(state.selection, walls.iter().copied().collect());
        invoke(&mut state, &ctx, UiCommand::Ungroup);
        assert!(state.project().groups.is_empty());
        state.selection = [walls[1]].into_iter().collect();
        state.follow_selection();
        assert_eq!(state.selection.len(), 1);
    }
}
