//! Mapping of the ConstructCraft model to IFC4 entities.

use crate::args;
use crate::guid::{encode, guid};
use crate::schema::{ElementClass, TypeLayout, element_class};
use crate::step::{Header, Id, StepWriter, Value, opt_str, reals};
use cc_core::connection::ConnectionKind;
use cc_core::sketch::{Sketch, SketchCurve};
use cc_core::structural_profile::{ProfileMaterial, ProfileShape, SectionOutline};
use cc_core::{
    Element, ElementId, ElementKind, ElementTypeId, FoundationShape, LevelId, Project, RoofShape, TypeData, Uid,
};
use cc_geom::{FRAME_COLOR, ModelGeometry, WallGeom, opening_parts, polygon};
use glam::{DVec2, DVec3};
use std::collections::{BTreeMap, HashMap};

/// The outline and the openings of a profile as loops of sketch curves.
type CurveProfile = (Vec<SketchCurve>, Vec<Vec<SketchCurve>>);

/// The curves of `sketch` when it has arcs or circles and still draws
/// `outline` and `openings` (`None`: the points are written as they are).
fn curve_profile(sketch: Option<&Sketch>, outline: &[DVec2], openings: &[Vec<DVec2>]) -> Option<CurveProfile> {
    let sketch = sketch.filter(|s| s.is_curved() && s.makes(outline, openings))?;
    sketch.curve_profile().ok()
}

/// Openings extend this far beyond each wall face so the boolean cut is clean.
const OPENING_CLEARANCE: f64 = 0.05;

/// Property set of a niche's opening element: its sizes, the face of the
/// wall it is in and the volume it takes out.
pub const NICHE_PSET: &str = "ConstructCAD_Niche";

/// Property set of a wall opening's opening element: its width, height and sill.
pub const WALL_OPENING_PSET: &str = "ConstructCAD_WallOpening";

/// Names of a connection's parts (and of their types).
const PLATE: &str = "Plate";
const BOLT: &str = "Bolt";
const ANCHOR_BOLT: &str = "Anchor Bolt";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExportOptions {
    /// `FILE_NAME` time stamp (ISO 8601). The current UTC time when `None`.
    pub time_stamp: Option<String>,
    /// `FILE_NAME` name, usually the target file name.
    pub file_name: String,
}

/// Serialize `project` as an IFC4 STEP physical file: the main model and
/// the primary option of each design option set (whatever option is being
/// edited), the option of each element in [`DESIGN_OPTION_PSET`].
pub fn export(project: &Project, options: &ExportOptions) -> String {
    let primary;
    let project = if project.option_sets.is_empty() {
        project
    } else {
        let mut p = project.with_options(&project.primary_options()).unwrap_or_else(|| project.clone());
        p.active_option = None;
        primary = p;
        &primary
    };
    let geom = ModelGeometry::build(project);
    let mut x = Exporter::new(project, &geom);
    x.write_all();
    let generator = format!("ConstructCraft {}", env!("CARGO_PKG_VERSION"));
    let header = Header {
        description: vec!["ViewDefinition [DesignTransferView_V1.0]".into()],
        name: options.file_name.clone(),
        time_stamp: options.time_stamp.clone().unwrap_or_else(now_utc),
        author: vec![project.info.author.clone()],
        organization: vec![String::new()],
        preprocessor_version: generator.clone(),
        originating_system: generator,
        authorization: String::new(),
        schema: "IFC4".into(),
    };
    x.w.finish(&header)
}

/// Export `project` to an `.ifc` file at `path`.
pub fn export_to_file(project: &Project, path: &std::path::Path) -> std::io::Result<()> {
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let text = export(project, &ExportOptions { time_stamp: None, file_name });
    // Write to a temp file first so a failed export never truncates an existing file.
    let tmp = path.with_extension("ifc.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

/// A rigid placement: origin plus local X and Z axes (Y = Z × X).
#[derive(Debug, Clone, Copy)]
struct Frame {
    origin: DVec3,
    x: DVec3,
    z: DVec3,
}

impl Frame {
    fn at(origin: DVec3) -> Self {
        Self { origin, x: DVec3::X, z: DVec3::Z }
    }

    /// Placement with Z up and X along `dir` in plan.
    fn horizontal(origin: DVec3, dir: DVec2) -> Self {
        Self { origin, x: DVec3::new(dir.x, dir.y, 0.0), z: DVec3::Z }
    }
}

/// A plan point in the placement coordinates of a wall (X along the wall
/// at its start, Y to its left).
fn wall_local(g: &WallGeom, p: DVec2) -> DVec2 {
    let d = p - g.origin;
    DVec2::new(d.dot(g.dir), d.dot(g.normal))
}

/// A stretch of an attached wall's top (see [`WallGeom::top_profile`]):
/// along the centerline from `u0` to `u1` it runs straight from `z0` to
/// `z1` (absolute elevations), level across the wall. `bounded` when the
/// plane through it, carried on along the wall, would cut the wall where
/// its top runs lower than the body's elsewhere: its half space then
/// stops at the stretch's ends.
#[derive(Debug, Clone, Copy, PartialEq)]
struct TopCut {
    u0: f64,
    u1: f64,
    z0: f64,
    z1: f64,
    bounded: bool,
}

impl TopCut {
    fn slope(&self) -> f64 {
        if self.u1 - self.u0 > 1e-12 { (self.z1 - self.z0) / (self.u1 - self.u0) } else { 0.0 }
    }

    /// The height of its line at `u`.
    fn at(&self, u: f64) -> f64 {
        self.z0 + self.slope() * (u - self.u0)
    }
}

/// The stretches of an attached wall's top that cut its body (an extrusion
/// from `base_z` to `top_z`, the highest point of its top): the segments
/// of `top_profile` merged where one line runs on, less those that run at
/// the body's top. Empty for a wall that is not attached (an elevation
/// profile shapes its body instead; arc, spline and curtain walls keep their
/// own tops), and for one whose top drops to its base, which the geometry
/// keeps a sliver high.
fn top_cuts(g: &WallGeom) -> Vec<TopCut> {
    if g.top_profile.is_empty() || g.is_profiled() || g.is_curved() || g.curtain.is_some() {
        return Vec::new();
    }
    let finite = g.top_profile.iter().all(|s| [s.0, s.1, s.2, s.3].iter().all(|v| v.is_finite()));
    if !finite || g.top_profile.iter().any(|s| s.2.min(s.3) < g.base_z + 0.01) {
        return Vec::new();
    }
    let mut merged: Vec<TopCut> = Vec::with_capacity(g.top_profile.len());
    for &(u0, u1, z0, z1) in &g.top_profile {
        if u1 - u0 < 1e-9 {
            continue;
        }
        let next = TopCut { u0, u1, z0, z1, bounded: false };
        match merged.last_mut() {
            Some(m) if (m.u1 - u0).abs() < 1e-9 && (m.z1 - z0).abs() < 1e-9 && (m.at(u1) - z1).abs() < 1e-9 => {
                (m.u1, m.z1) = (u1, z1);
            }
            _ => merged.push(next),
        }
    }
    // The cuts make the top only where the segments cover the wall without a gap.
    if merged.windows(2).any(|w| (w[0].u1 - w[1].u0).abs() > 1e-6) {
        return Vec::new();
    }
    let top = g.top_z;
    let mut cuts: Vec<TopCut> = merged.iter().copied().filter(|c| c.z0.min(c.z1) < top - 1e-9).collect();
    // A line under the top elsewhere would cut it there too.
    for c in &mut cuts {
        c.bounded = merged.iter().any(|m| c.at(m.u0) < m.z0 - 1e-9 || c.at(m.u1) < m.z1 - 1e-9);
    }
    cuts
}

/// An attached wall's top over its centerline from 0 to its length, as
/// stretches `(a, b, z at a, z at b)` (its first and last segments carried
/// on to the ends, as the body is); empty when it is not attached.
fn top_over_length(g: &WallGeom) -> Vec<(f64, f64, f64, f64)> {
    if g.top_profile.is_empty() || g.is_profiled() || g.is_curved() {
        return Vec::new();
    }
    let last = g.top_profile.len() - 1;
    let mut out = Vec::with_capacity(g.top_profile.len());
    for (i, &(u0, u1, z0, z1)) in g.top_profile.iter().enumerate() {
        let cut = TopCut { u0, u1, z0, z1, bounded: false };
        let a = if i == 0 { 0.0 } else { u0.max(0.0) };
        let b = if i == last { g.length } else { u1.min(g.length) };
        if b > a {
            out.push((a, b, cut.at(a), cut.at(b)));
        }
    }
    out
}

/// The area of an attached wall's face, from its base up to its top, and
/// the height of its highest point over its base; `None` when it is not
/// attached.
fn top_face(g: &WallGeom) -> Option<(f64, f64)> {
    let top = top_over_length(g);
    if top.is_empty() {
        return None;
    }
    let area: f64 = top.iter().map(|&(a, b, za, zb)| (b - a) * ((za + zb) * 0.5 - g.base_z)).sum();
    let high = top.iter().map(|s| s.2.max(s.3)).fold(f64::MIN, f64::max);
    Some((area.max(0.0), high - g.base_z))
}

struct Exporter<'a> {
    w: StepWriter,
    project: &'a Project,
    geom: &'a ModelGeometry,
    seed: String,
    // Shared resources.
    origin3: Id,
    origin2: Id,
    dir_z: Id,
    dir_x: Id,
    identity: Id,
    body_ctx: Id,
    axis_ctx: Id,
    // Caches.
    styles: HashMap<String, Id>,
    materials: HashMap<String, Id>,
    layer_sets: BTreeMap<ElementTypeId, Id>,
    types: BTreeMap<ElementTypeId, Id>,
    layer_usages: BTreeMap<ElementTypeId, Id>,
    /// The profile definition, material profile set and its usage per column and beam type.
    type_profiles: BTreeMap<ElementTypeId, Id>,
    profile_sets: BTreeMap<ElementTypeId, Id>,
    profile_usages: BTreeMap<ElementTypeId, Id>,
    products: BTreeMap<ElementId, Id>,
    // Relationship collectors, emitted at the end.
    typed: BTreeMap<ElementTypeId, Vec<Id>>,
    /// Roof framing: an `IfcMemberType` per roof type and member name, with its members.
    member_types: BTreeMap<(ElementTypeId, &'static str), (Id, Vec<Id>)>,
    contained: BTreeMap<LevelId, Vec<Id>>,
    /// Material usages with the GlobalId tag of their association and the products using them.
    usage_objects: BTreeMap<Id, (String, Vec<Id>)>,
    /// Storey and its placement per level.
    storeys: BTreeMap<LevelId, (Id, Id)>,
    /// Elements whose `Status` went into a common property set of their own.
    status_written: std::collections::BTreeSet<ElementId>,
}

impl<'a> Exporter<'a> {
    fn new(project: &'a Project, geom: &'a ModelGeometry) -> Self {
        let mut w = StepWriter::new();
        let origin3 = w.add("IFCCARTESIANPOINT", args![reals(&[0.0, 0.0, 0.0])]);
        let origin2 = w.add("IFCCARTESIANPOINT", args![reals(&[0.0, 0.0])]);
        let dir_z = w.add("IFCDIRECTION", args![reals(&[0.0, 0.0, 1.0])]);
        let dir_x = w.add("IFCDIRECTION", args![reals(&[1.0, 0.0, 0.0])]);
        let identity = w.add("IFCAXIS2PLACEMENT3D", args![origin3, Value::Null, Value::Null]);
        let info = &project.info;
        Self {
            w,
            project,
            geom,
            // Ids of derived objects (relationships, openings…) hash the project id with a tag.
            seed: if info.uid.is_nil() { format!("{}\u{1f}{}", info.number, info.name) } else { info.uid.to_string() },
            origin3,
            origin2,
            dir_z,
            dir_x,
            identity,
            body_ctx: Id(0),
            axis_ctx: Id(0),
            styles: HashMap::new(),
            materials: HashMap::new(),
            layer_sets: BTreeMap::new(),
            types: BTreeMap::new(),
            layer_usages: BTreeMap::new(),
            type_profiles: BTreeMap::new(),
            profile_sets: BTreeMap::new(),
            profile_usages: BTreeMap::new(),
            products: BTreeMap::new(),
            usage_objects: BTreeMap::new(),
            typed: BTreeMap::new(),
            member_types: BTreeMap::new(),
            contained: BTreeMap::new(),
            storeys: BTreeMap::new(),
            status_written: Default::default(),
        }
    }

    fn guid(&self, tag: &str) -> Value {
        Value::Str(guid(&self.seed, tag))
    }

    /// GlobalId of an object with a persistent id, falling back to a derived one.
    fn guid_of(&self, uid: Uid, tag: &str) -> Value {
        if uid.is_nil() { self.guid(tag) } else { Value::Str(encode(uid.0)) }
    }

    /// `Pset_*` property set with single values, attached to `objects`.
    fn property_set(&mut self, tag: &str, name: &str, objects: Vec<Id>, props: Vec<(&str, Value)>) {
        self.property_set_status(tag, name, objects, props, None);
    }

    /// [`Self::property_set`] with the enumerated `Status` of a construction
    /// phase (`NEW`, `EXISTING`, `DEMOLISH`, `TEMPORARY`).
    fn property_set_status(
        &mut self,
        tag: &str,
        name: &str,
        objects: Vec<Id>,
        props: Vec<(&str, Value)>,
        status: Option<cc_core::PhaseStatus>,
    ) {
        if (props.is_empty() && status.is_none()) || objects.is_empty() {
            return;
        }
        let n = Value::Null;
        let mut props: Vec<Id> = props
            .into_iter()
            .map(|(name, value)| self.w.add("IFCPROPERTYSINGLEVALUE", args![name, n.clone(), value, n.clone()]))
            .collect();
        if let Some(st) = status {
            let values = vec![Value::Typed("IFCLABEL", Box::new(st.ifc().into()))];
            props.push(self.w.add("IFCPROPERTYENUMERATEDVALUE", args!["Status", n.clone(), values, n.clone()]));
        }
        let gid = self.guid(&format!("pset-{tag}"));
        let set = self.w.add("IFCPROPERTYSET", args![gid, n.clone(), name, n.clone(), props]);
        let gid = self.guid(&format!("pset-rel-{tag}"));
        self.w.add("IFCRELDEFINESBYPROPERTIES", args![gid, n.clone(), n.clone(), n, objects, set]);
    }

    fn write_all(&mut self) {
        let project_id = self.write_project();
        self.write_spatial_structure(project_id);
        let walls: Vec<_> = self.project.walls().map(|(e, _)| e.id).collect();
        for id in walls {
            self.write_wall(id);
        }
        let others: Vec<_> = self
            .project
            .elements
            .values()
            .filter(|e| matches!(e.kind, ElementKind::Floor(_) | ElementKind::Ceiling(_) | ElementKind::Roof(_)))
            .map(|e| e.id)
            .collect();
        for id in others {
            self.write_sketched(id);
        }
        self.write_structure();
        self.write_rebar();
        self.write_connections();
        self.write_components();
        self.write_segments();
        self.write_valves();
        let fittings = self.write_fittings();
        self.write_systems(&fittings);
        self.write_spaces();
        self.write_phasing(project_id);
        self.write_design_options();
        self.write_relationships();
    }

    /// The design option of each element in one (only primary options are
    /// exported), in [`DESIGN_OPTION_PSET`]; elements of one option share
    /// the set.
    fn write_design_options(&mut self) {
        let project = self.project;
        let mut by_option: BTreeMap<cc_core::OptionId, Vec<Id>> = BTreeMap::new();
        for (&id, &product) in &self.products {
            if let Some(option) = project.element(id).and_then(|e| e.design_option) {
                by_option.entry(option).or_default().push(product);
            }
        }
        let label = |s: &str| Value::Typed("IFCLABEL", Box::new(s.into()));
        for (option, objects) in by_option {
            let Some((set, o)) = project.design_option(option) else { continue };
            let primary = set.primary_option() == Some(option);
            let props = vec![
                ("OptionSet", label(&set.name)),
                ("Option", label(&o.name)),
                ("Primary", Value::Typed("IFCBOOLEAN", Box::new(primary.into()))),
            ];
            self.property_set(&format!("option-{}", option.0), DESIGN_OPTION_PSET, objects, props);
        }
    }

    /// Construction phases: the project's phases in order (a set on the
    /// project), and for each element its `Status` relative to the last
    /// phase in its common property set (building elements) and the names
    /// of its phases in [`PHASING_PSET`]. Elements sharing values share
    /// the sets.
    fn write_phasing(&mut self, project_id: Id) {
        let project = self.project;
        if project.phases.is_empty() {
            return;
        }
        let names: Vec<(String, Value)> = project
            .phases
            .iter()
            .enumerate()
            .map(|(i, ph)| ((i + 1).to_string(), Value::Typed("IFCLABEL", Box::new(ph.name.as_str().into()))))
            .collect();
        let props = names.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        self.property_set("phases", PHASES_PSET, vec![project_id], props);
        let mut common: BTreeMap<(&'static str, cc_core::PhaseStatus), Vec<Id>> = BTreeMap::new();
        let mut phasing: BTreeMap<(usize, Option<usize>), Vec<Id>> = BTreeMap::new();
        for (&id, &product) in &self.products {
            let Some(e) = project.element(id) else { continue };
            let Some(status) = ifc_status(project, e) else { continue };
            if !self.status_written.contains(&id)
                && let Some(set) = common_pset(project, e)
            {
                common.entry((set, status)).or_default().push(product);
            }
            phasing.entry((project.created_index(e), project.demolished_index(e))).or_default().push(product);
        }
        for ((set, status), objects) in common {
            self.property_set_status(&format!("status-{set}-{}", status.ifc()), set, objects, Vec::new(), Some(status));
        }
        let label =
            |i: usize| project.phases.get(i).map(|ph| Value::Typed("IFCLABEL", Box::new(ph.name.as_str().into())));
        for ((created, demolished), objects) in phasing {
            let mut props = Vec::new();
            props.extend(label(created).map(|v| ("PhaseCreated", v)));
            props.extend(demolished.and_then(label).map(|v| ("PhaseDemolished", v)));
            let tag = format!("phasing-{created}-{}", demolished.map_or(-1, |d| d as i64));
            self.property_set(&tag, PHASING_PSET, objects, props);
        }
    }

    /// Enclosed rooms as `IfcSpace`s aggregated into their storey.
    fn write_spaces(&mut self) {
        let project = self.project;
        let geom = self.geom;
        let mut by_storey: BTreeMap<LevelId, Vec<Id>> = BTreeMap::new();
        for e in project.elements.values() {
            let ElementKind::Room(room) = &e.kind else { continue };
            let Some(boundary) = geom.rooms.get(&e.id) else { continue };
            let Some(storey) = self.storey_placement(e.level) else { continue };
            let placement = self.local_placement(Some(storey), Frame::at(DVec3::ZERO));
            let profile = polygon::ccw(boundary);
            let body = self.extrude_polygon(&profile, self.identity, self.dir_z, room.height.max(0.01));
            let shape = self.shape(vec![body], None);
            let gid = self.guid_of(e.uid, &format!("element-{}", e.id));
            let n = Value::Null;
            let space = self.w.add(
                "IFCSPACE",
                args![
                    gid,
                    n.clone(),
                    opt_str(&room.number),
                    opt_str(&e.comments),
                    n.clone(),
                    placement,
                    shape,
                    opt_str(&room.name),
                    Value::Enum("ELEMENT"),
                    Value::Enum("SPACE"),
                    n
                ],
            );
            self.products.insert(e.id, space);
            by_storey.entry(e.level).or_default().push(space);
            self.quantities(
                e,
                "Qto_SpaceBaseQuantities",
                &[
                    ("Height", Quantity::Length(room.height)),
                    ("NetPerimeter", Quantity::Length(polygon::perimeter(boundary))),
                    ("NetFloorArea", Quantity::Area(polygon::area(boundary))),
                    ("NetVolume", Quantity::Volume(polygon::area(boundary) * room.height)),
                ],
            );
        }
        for (level, spaces) in by_storey {
            let Some(&(storey, _)) = self.storeys.get(&level) else { continue };
            self.aggregate(&format!("agg-spaces-{level}"), storey, spaces);
        }
    }

    // --- Project, units, contexts, spatial structure ---

    fn write_project(&mut self) -> Id {
        let w = &mut self.w;
        let units: Vec<Id> = [
            ("LENGTHUNIT", "METRE"),
            ("AREAUNIT", "SQUARE_METRE"),
            ("VOLUMEUNIT", "CUBIC_METRE"),
            ("PLANEANGLEUNIT", "RADIAN"),
        ]
        .into_iter()
        .map(|(kind, name)| {
            w.add("IFCSIUNIT", args![Value::Derived, Value::Enum(kind), Value::Null, Value::Enum(name)])
        })
        .collect();
        let units = w.add("IFCUNITASSIGNMENT", args![units]);
        let wcs = w.add("IFCAXIS2PLACEMENT3D", args![self.origin3, self.dir_z, self.dir_x]);
        let north = self.project.info.site.as_ref().map_or(glam::DVec2::Y, |site| site.north());
        let north = w.add("IFCDIRECTION", args![reals(&[north.x, north.y])]);
        let model = w.add("IFCGEOMETRICREPRESENTATIONCONTEXT", args![Value::Null, "Model", 3i64, 1e-5, wcs, north]);
        let sub = |w: &mut StepWriter, id: &str, view: &'static str| {
            let d = Value::Derived;
            let args = args![
                id,
                "Model",
                d.clone(),
                d.clone(),
                d.clone(),
                d,
                model,
                Value::Null,
                Value::Enum(view),
                Value::Null
            ];
            w.add("IFCGEOMETRICREPRESENTATIONSUBCONTEXT", args)
        };
        self.body_ctx = sub(w, "Body", "MODEL_VIEW");
        self.axis_ctx = sub(w, "Axis", "GRAPH_VIEW");
        let info = &self.project.info;
        let name = if info.name.is_empty() { "ConstructCraft" } else { info.name.as_str() };
        // IFC's `Name` is the short identifier (the project number) and
        // `LongName` the full name (#369); without a number, `Name` holds the
        // name and `LongName` is left out.
        let (short, long) = if info.number.trim().is_empty() {
            (name.to_string(), Value::Null)
        } else {
            (info.number.clone(), Value::from(name))
        };
        let gid = self.guid_of(self.project.info.uid, "project");
        self.w.add(
            "IFCPROJECT",
            args![gid, Value::Null, short, Value::Null, Value::Null, long, Value::Null, vec![model], units],
        )
    }

    /// The project's postal address (its address line and the site's address parts), if any.
    fn write_address(&mut self) -> Option<Id> {
        let info = &self.project.info;
        let parts = info.site.as_ref().map(|s| s.address.clone()).unwrap_or_default();
        let street = [parts.street.trim(), parts.number.trim()]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        let line = if info.address.trim().is_empty() { street } else { info.address.clone() };
        if line.is_empty() && parts.is_empty() {
            return None;
        }
        let lines = if line.is_empty() { Value::Null } else { Value::List(vec![Value::Str(line)]) };
        let args = args![
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null,
            lines,
            Value::Null,
            opt_str(&parts.city),
            opt_str(&parts.region),
            opt_str(&parts.postcode),
            opt_str(&parts.country)
        ];
        Some(self.w.add("IFCPOSTALADDRESS", args))
    }

    fn write_spatial_structure(&mut self, project_id: Id) {
        let site_placement = self.local_placement(None, Frame::at(DVec3::ZERO));
        let gid = self.guid("site");
        let n = Value::Null;
        let address = self.write_address();
        let location = self.project.info.site.clone();
        let angle = |deg: f64| Value::List(cc_core::site::to_dms(deg).into_iter().map(Value::Int).collect());
        let (lat, lon, elevation, long_name) = match &location {
            Some(l) => (angle(l.latitude), angle(l.longitude), Value::Real(l.elevation), opt_str(&l.place)),
            None => (n.clone(), n.clone(), n.clone(), n.clone()),
        };
        let site = self.w.add(
            "IFCSITE",
            args![
                gid,
                n.clone(),
                n.clone(),
                n.clone(),
                n.clone(),
                site_placement,
                n.clone(),
                long_name,
                Value::Enum("ELEMENT"),
                lat,
                lon,
                elevation,
                n.clone(),
                address
            ],
        );
        let building_placement = self.local_placement(Some(site_placement), Frame::at(DVec3::ZERO));
        let gid = self.guid("building");
        let name = opt_str(&self.project.info.name);
        let building = self.w.add(
            "IFCBUILDING",
            args![
                gid,
                n.clone(),
                name,
                n.clone(),
                n.clone(),
                building_placement,
                n.clone(),
                n.clone(),
                Value::Enum("ELEMENT"),
                n.clone(),
                n.clone(),
                address
            ],
        );
        let mut storeys = Vec::new();
        for level in &self.project.levels {
            let placement =
                self.local_placement(Some(building_placement), Frame::at(DVec3::new(0.0, 0.0, level.elevation)));
            let gid = self.guid(&format!("storey-{}", level.id));
            let storey = self.w.add(
                "IFCBUILDINGSTOREY",
                args![
                    gid,
                    n.clone(),
                    level.name.as_str(),
                    n.clone(),
                    n.clone(),
                    placement,
                    n.clone(),
                    n.clone(),
                    Value::Enum("ELEMENT"),
                    level.elevation
                ],
            );
            self.storeys.insert(level.id, (storey, placement));
            storeys.push(storey);
        }
        self.aggregate("agg-project", project_id, vec![site]);
        self.aggregate("agg-site", site, vec![building]);
        if !storeys.is_empty() {
            self.aggregate("agg-building", building, storeys);
        }
    }

    fn aggregate(&mut self, tag: &str, whole: Id, parts: Vec<Id>) {
        let gid = self.guid(tag);
        self.w.add("IFCRELAGGREGATES", args![gid, Value::Null, Value::Null, Value::Null, whole, parts]);
    }

    // --- Geometry helpers ---

    fn point3(&mut self, p: DVec3) -> Id {
        self.w.add("IFCCARTESIANPOINT", args![reals(&[p.x, p.y, p.z])])
    }

    fn point2(&mut self, p: DVec2) -> Id {
        self.w.add("IFCCARTESIANPOINT", args![reals(&[p.x, p.y])])
    }

    fn direction(&mut self, d: DVec3) -> Id {
        if d == DVec3::Z {
            return self.dir_z;
        }
        if d == DVec3::X {
            return self.dir_x;
        }
        self.w.add("IFCDIRECTION", args![reals(&[d.x, d.y, d.z])])
    }

    fn placement3(&mut self, f: Frame) -> Id {
        if f.origin == DVec3::ZERO && f.x == DVec3::X && f.z == DVec3::Z {
            return self.identity;
        }
        let location = if f.origin == DVec3::ZERO { self.origin3 } else { self.point3(f.origin) };
        if f.x == DVec3::X && f.z == DVec3::Z {
            return self.w.add("IFCAXIS2PLACEMENT3D", args![location, Value::Null, Value::Null]);
        }
        let z = self.direction(f.z);
        let x = self.direction(f.x);
        self.w.add("IFCAXIS2PLACEMENT3D", args![location, z, x])
    }

    fn local_placement(&mut self, relative_to: Option<Id>, f: Frame) -> Id {
        let rel = self.placement3(f);
        self.w.add("IFCLOCALPLACEMENT", args![relative_to, rel])
    }

    /// Closed polyline through `pts` (the first point is repeated at the end).
    fn polyline(&mut self, pts: &[DVec2]) -> Id {
        let mut ids: Vec<Id> = pts.iter().map(|&p| self.point2(p)).collect();
        ids.push(ids[0]);
        self.w.add("IFCPOLYLINE", args![ids])
    }

    /// Extrusion of a closed polygon along `dir` (in `position` coordinates).
    fn extrude_polygon(&mut self, pts: &[DVec2], position: Id, dir: Id, depth: f64) -> Id {
        self.extrude_polygon_with_voids(pts, &[], position, dir, depth)
    }

    /// A polygon with `voids` (openings) extruded by `depth` along `dir`.
    fn extrude_polygon_with_voids(
        &mut self,
        pts: &[DVec2],
        voids: &[Vec<DVec2>],
        position: Id,
        dir: Id,
        depth: f64,
    ) -> Id {
        let curve = self.polyline(pts);
        let profile = if voids.is_empty() {
            self.w.add("IFCARBITRARYCLOSEDPROFILEDEF", args![Value::Enum("AREA"), Value::Null, curve])
        } else {
            let inner: Vec<Id> = voids.iter().map(|v| self.polyline(v)).collect();
            self.w.add("IFCARBITRARYPROFILEDEFWITHVOIDS", args![Value::Enum("AREA"), Value::Null, curve, inner])
        };
        self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, dir, depth])
    }

    /// The extrusion of a profile drawn with arcs or circles (in `position`
    /// coordinates, which are the plan's), so other programs get its exact
    /// area (#368): a lone circle as an `IfcCircleProfileDef` placed at its
    /// center, else its outline and openings as curve loops (see
    /// [`Self::curve_loop`]), with `voids` (shafts' cuts, clockwise) as polylines.
    fn extrude_curves(
        &mut self,
        profile: &CurveProfile,
        voids: &[Vec<DVec2>],
        position: Id,
        dir: Id,
        depth: f64,
    ) -> Id {
        let (outline, openings) = profile;
        let area = Value::Enum("AREA");
        let solid = openings.is_empty() && voids.is_empty();
        let def = match outline.as_slice() {
            [SketchCurve::Circle { center, radius }] if solid => {
                let location = self.point2(*center);
                let position2 = self.w.add("IFCAXIS2PLACEMENT2D", args![location, Value::Null]);
                self.w.add("IFCCIRCLEPROFILEDEF", args![area, Value::Null, position2, *radius])
            }
            _ if solid => {
                let curve = self.curve_loop(outline, true);
                self.w.add("IFCARBITRARYCLOSEDPROFILEDEF", args![area, Value::Null, curve])
            }
            _ => {
                let curve = self.curve_loop(outline, true);
                let mut inner: Vec<Id> = openings.iter().map(|o| self.curve_loop(o, false)).collect();
                inner.extend(voids.iter().map(|v| self.polyline(v)));
                self.w.add("IFCARBITRARYPROFILEDEFWITHVOIDS", args![area, Value::Null, curve, inner])
            }
        };
        self.w.add("IFCEXTRUDEDAREASOLID", args![def, position, dir, depth])
    }

    /// A closed loop of sketch curves, in order end to end, as an
    /// `IfcCompositeCurve`: straight runs as polylines, each arc as its
    /// circle trimmed at its ends (the sense its turn), a whole circle as two
    /// halves turning counter-clockwise when `ccw` (else clockwise), and
    /// ellipses and splines as polylines of their points. The loop closes, so
    /// every segment is continuous with the next.
    fn curve_loop(&mut self, curves: &[SketchCurve], ccw: bool) -> Id {
        let mut parts: Vec<Id> = Vec::new();
        let mut run: Vec<DVec2> = Vec::new();
        for curve in curves {
            let arc = match *curve {
                SketchCurve::Arc { a, b, bulge } => cc_core::arc::Arc::from_bulge(a, b, bulge).map(|arc| (arc, a, b)),
                _ => None,
            };
            if let Some((arc, a, b)) = arc {
                self.flush_run(&mut run, &mut parts);
                let part = self.trimmed_circle(arc.center, arc.radius, a, b, arc.sweep > 0.0);
                parts.push(part);
                continue;
            }
            if let SketchCurve::Circle { center, radius } = *curve {
                self.flush_run(&mut run, &mut parts);
                let (east, west) = (center + DVec2::X * radius, center - DVec2::X * radius);
                let first = self.trimmed_circle(center, radius, east, west, ccw);
                let second = self.trimmed_circle(center, radius, west, east, ccw);
                parts.extend([first, second]);
                continue;
            }
            // Lines, flat arcs, ellipses and splines: points, the joint written once.
            let pts = curve.points();
            let skip = usize::from(!run.is_empty());
            run.extend(pts.into_iter().skip(skip));
        }
        self.flush_run(&mut run, &mut parts);
        let segments: Vec<Id> = parts
            .into_iter()
            .map(|part| self.w.add("IFCCOMPOSITECURVESEGMENT", args![Value::Enum("CONTINUOUS"), true, part]))
            .collect();
        self.w.add("IFCCOMPOSITECURVE", args![segments, false])
    }

    /// The points gathered in `run` as an open polyline part of a curve loop.
    fn flush_run(&mut self, run: &mut Vec<DVec2>, parts: &mut Vec<Id>) {
        let pts = std::mem::take(run);
        if pts.len() >= 2 {
            let ids: Vec<Id> = pts.iter().map(|&p| self.point2(p)).collect();
            parts.push(self.w.add("IFCPOLYLINE", args![ids]));
        }
    }

    /// The circle about `center` from `a` to `b`, counter-clockwise when
    /// `ccw` (the circle's own sense), trimmed by those points.
    fn trimmed_circle(&mut self, center: DVec2, radius: f64, a: DVec2, b: DVec2, ccw: bool) -> Id {
        let location = self.point2(center);
        let position = self.w.add("IFCAXIS2PLACEMENT2D", args![location, Value::Null]);
        let circle = self.w.add("IFCCIRCLE", args![position, radius]);
        let (a, b) = (self.point2(a), self.point2(b));
        self.w.add("IFCTRIMMEDCURVE", args![circle, vec![a], vec![b], ccw, Value::Enum("CARTESIAN")])
    }

    /// Axis-aligned box between `min` and `max`, as a rectangle extruded upwards.
    fn extrude_box(&mut self, min: DVec3, max: DVec3) -> Id {
        let center = DVec2::new(min.x + max.x, min.y + max.y) * 0.5;
        let location = self.point2(center);
        let position2 = self.w.add("IFCAXIS2PLACEMENT2D", args![location, Value::Null]);
        let (dx, dy) = (max.x - min.x, max.y - min.y);
        let profile = self.w.add("IFCRECTANGLEPROFILEDEF", args![Value::Enum("AREA"), Value::Null, position2, dx, dy]);
        let position = self.placement3(Frame::at(DVec3::new(0.0, 0.0, min.z)));
        self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, max.z - min.z])
    }

    /// A box from `min` to `max` (as [`Self::extrude_box`]) whose rectangle
    /// at `min.z` is extruded along `along` (any direction going up) to
    /// the height `max.z`: a parallelepiped.
    fn extrude_box_along(&mut self, min: DVec3, max: DVec3, along: DVec3) -> Id {
        let center = DVec2::new(min.x + max.x, min.y + max.y) * 0.5;
        let location = self.point2(center);
        let position2 = self.w.add("IFCAXIS2PLACEMENT2D", args![location, Value::Null]);
        let (dx, dy) = (max.x - min.x, max.y - min.y);
        let profile = self.w.add("IFCRECTANGLEPROFILEDEF", args![Value::Enum("AREA"), Value::Null, position2, dx, dy]);
        let position = self.placement3(Frame::at(DVec3::new(0.0, 0.0, min.z)));
        let up = along.z.max(1e-9);
        let direction = self.direction(along / up);
        let depth = (max.z - min.z) * (along / up).length();
        self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, direction, depth])
    }

    /// Surface style named after `name` with the given shading color.
    fn style(&mut self, name: &str, color: [u8; 3], transparency: f64) -> Id {
        if let Some(&id) = self.styles.get(name) {
            return id;
        }
        let [r, g, b] = color.map(|c| c as f64 / 255.0);
        let rgb = self.w.add("IFCCOLOURRGB", args![name, r, g, b]);
        let shading = self.w.add("IFCSURFACESTYLESHADING", args![rgb, transparency.clamp(0.0, 1.0)]);
        let style = self.w.add("IFCSURFACESTYLE", args![name, Value::Enum("BOTH"), vec![shading]]);
        self.styles.insert(name.to_string(), style);
        style
    }

    fn styled(&mut self, item: Id, style: Id) {
        self.w.add("IFCSTYLEDITEM", args![item, vec![style], Value::Null]);
    }

    fn material_style(&mut self, material: &str) -> Id {
        let color = self.project.material_color(material);
        let transparency = self.project.material_transparency(material);
        self.style(material, color, transparency)
    }

    /// Product shape from body items and an optional 2D axis curve.
    fn shape(&mut self, body: Vec<Id>, axis: Option<Id>) -> Id {
        self.shape_of_type(body, axis, "SweptSolid")
    }

    fn shape_of_type(&mut self, body: Vec<Id>, axis: Option<Id>, kind: &str) -> Id {
        let mut reps = Vec::new();
        if let Some(curve) = axis {
            reps.push(self.w.add("IFCSHAPEREPRESENTATION", args![self.axis_ctx, "Axis", "Curve2D", vec![curve]]));
        }
        reps.push(self.w.add("IFCSHAPEREPRESENTATION", args![self.body_ctx, "Body", kind, body]));
        self.w.add("IFCPRODUCTDEFINITIONSHAPE", args![Value::Null, Value::Null, reps])
    }

    /// A box in a horizontal frame, as a rectangle extruded upwards; `z0` is the
    /// elevation of the element placement.
    fn oriented_box(&mut self, part: &cc_geom::BoxPart, z0: f64) -> Id {
        let (u, v, z) = (part.u_range, part.v_range, part.z_range);
        let center = self.point2(DVec2::new((u.0 + u.1) / 2.0, (v.0 + v.1) / 2.0));
        let position2 = self.w.add("IFCAXIS2PLACEMENT2D", args![center, Value::Null]);
        let profile = self
            .w
            .add("IFCRECTANGLEPROFILEDEF", args![Value::Enum("AREA"), Value::Null, position2, u.1 - u.0, v.1 - v.0]);
        let frame = Frame::horizontal(DVec3::new(part.origin.x, part.origin.y, z.0 - z0), part.u);
        let position = self.placement3(frame);
        self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, z.1 - z.0])
    }

    /// The `IfcProfileDef` of a column or beam section named `name`: the
    /// parametric IFC profile of `shape` when it has one (its bounding box
    /// centered on the position, as IFC4 places them and as the outlines are
    /// centered; `rotation_deg` as the position's direction), else the placed
    /// `outline` as an arbitrary profile, with voids for its holes. A
    /// mirrored section is always written as its mirrored outline.
    fn profile_def(
        &mut self,
        name: &str,
        shape: Option<&ProfileShape>,
        rotation_deg: f64,
        mirror: bool,
        outline: &SectionOutline,
    ) -> Id {
        let area = Value::Enum("AREA");
        if let Some((entity, values)) = shape.filter(|_| !mirror).and_then(parametric_profile) {
            let turn = if rotation_deg.is_finite() { rotation_deg.to_radians() } else { 0.0 };
            let direction = (turn != 0.0).then(|| {
                let d = DVec2::from_angle(turn);
                self.w.add("IFCDIRECTION", args![reals(&[d.x, d.y])])
            });
            let position = self.w.add("IFCAXIS2PLACEMENT2D", args![self.origin2, direction]);
            let args = [area, Value::from(name), Value::Ref(position)].into_iter().chain(values).collect();
            return self.w.add(entity, args);
        }
        // An annular sector keeps its arcs, so it comes back as one.
        let sector = shape.and_then(|s| sector_curves(s, rotation_deg, mirror));
        if let Some(curves) = sector.filter(|c| on_outline(c, outline)) {
            let curve = self.curve_loop(&curves, true);
            return self.w.add("IFCARBITRARYCLOSEDPROFILEDEF", args![area, name, curve]);
        }
        let curve = self.polyline(&outline.outer);
        if outline.holes.is_empty() {
            return self.w.add("IFCARBITRARYCLOSEDPROFILEDEF", args![area, name, curve]);
        }
        let inner: Vec<Id> = outline.holes.iter().map(|h| self.polyline(h)).collect();
        self.w.add("IFCARBITRARYPROFILEDEFWITHVOIDS", args![area, name, curve, inner])
    }

    /// The profile definition of a column or beam type (written once): its
    /// profile's, named after it, or for a type without one its own
    /// section's, named after the type. `None` when the section fails.
    fn type_profile(&mut self, type_id: ElementTypeId) -> Option<Id> {
        if let Some(&id) = self.type_profiles.get(&type_id) {
            return Some(id);
        }
        let project = self.project;
        let ty = project.element_type(type_id)?;
        let (TypeData::Column { profile_rotation_deg, profile_mirror, .. }
        | TypeData::Beam { profile_rotation_deg, profile_mirror, .. }) = &ty.data
        else {
            return None;
        };
        let section = project.type_section(&ty.data)?;
        let def = section.profile.and_then(|p| project.profile(p));
        let name = def.map_or(ty.name.as_str(), |d| d.name.as_str());
        let id =
            self.profile_def(name, def.map(|d| &d.shape), *profile_rotation_deg, *profile_mirror, &section.outline);
        self.type_profiles.insert(type_id, id);
        Some(id)
    }

    /// The `IfcMaterialProfileSet` of a column or beam type: one material
    /// profile of the type's material and profile, named after the profile.
    fn profile_set(&mut self, type_id: ElementTypeId) -> Option<Id> {
        if let Some(&id) = self.profile_sets.get(&type_id) {
            return Some(id);
        }
        let project = self.project;
        let ty = project.element_type(type_id)?;
        let profile = self.type_profile(type_id)?;
        let def = project.type_section(&ty.data).and_then(|s| s.profile).and_then(|p| project.profile(p));
        let name = def.map_or(ty.name.as_str(), |d| d.name.as_str());
        // Cold-formed sections are told apart from rolled ones by the category.
        let category = match def.map(|d| d.material) {
            Some(ProfileMaterial::ColdFormed) => Value::Str(COLD_FORMED_CATEGORY.into()),
            _ => Value::Null,
        };
        let material = match ty.main_material() {
            "" => Value::Null,
            m => Value::Ref(self.material(m)),
        };
        let n = Value::Null;
        let item = self.w.add("IFCMATERIALPROFILE", args![name, n.clone(), material, profile, n.clone(), category]);
        let set = self.w.add("IFCMATERIALPROFILESET", args![name, n.clone(), vec![item], n]);
        self.profile_sets.insert(type_id, set);
        Some(set)
    }

    /// Assign the material profile set of `type_id` to `product` through
    /// one usage shared per type.
    fn profile_usage(&mut self, type_id: ElementTypeId, product: Id) {
        let Some(set) = self.profile_set(type_id) else { return };
        let usage = match self.profile_usages.get(&type_id) {
            Some(&usage) => usage,
            None => {
                let usage = self.w.add("IFCMATERIALPROFILESETUSAGE", args![set, Value::Null, Value::Null]);
                self.profile_usages.insert(type_id, usage);
                usage
            }
        };
        self.usage_objects
            .entry(usage)
            .or_insert_with(|| (format!("mat-usage-profile-{type_id}"), Vec::new()))
            .1
            .push(product);
    }

    /// Whether joined elements cut part of the element's body away (walls,
    /// which keep their bodies and deduct the shared volume, aside).
    fn cut_by_join(&self, id: ElementId) -> bool {
        !self.geom.walls.contains_key(&id) && self.project.joins.iter().any(|&(_, cut)| cut == id)
    }

    /// The element's body as joins left it: one faceted B-rep per solid,
    /// points relative to `z0`.
    fn cut_body(&mut self, id: ElementId, z0: f64) -> Vec<Id> {
        let geom = self.geom;
        geom.body_of(id).filter(|s| !s.faces.is_empty()).map(|s| self.faceted_brep(&s.faces, z0)).collect()
    }

    /// One faceted B-rep per closed piece of an element.
    fn pieces(&mut self, e: &cc_core::Element, pieces: cc_geom::Pieces, z0: f64) -> Vec<Id> {
        let mut items = Vec::new();
        for piece in pieces {
            let mut s = cc_geom::Solid::new(e.id, e.category(), [0, 0, 0]);
            s.add_polygons(piece);
            if !s.faces.is_empty() {
                items.push(self.faceted_brep(&s.faces, z0));
            }
        }
        items
    }

    /// Closed shell of planar faces (points relative to `z0`).
    fn faceted_brep(&mut self, faces: &[cc_geom::Face], z0: f64) -> Id {
        let mut points: HashMap<(i64, i64, i64), Id> = HashMap::new();
        let mut ifc_faces = Vec::new();
        for face in faces {
            let ids: Vec<Id> = face
                .verts
                .iter()
                .map(|p| {
                    let p = DVec3::new(p.x, p.y, p.z - z0);
                    let key = ((p.x * 1e6).round() as i64, (p.y * 1e6).round() as i64, (p.z * 1e6).round() as i64);
                    *points
                        .entry(key)
                        .or_insert_with(|| self.w.add("IFCCARTESIANPOINT", args![reals(&[p.x, p.y, p.z])]))
                })
                .collect();
            let lp = self.w.add("IFCPOLYLOOP", args![ids]);
            let bound = self.w.add("IFCFACEOUTERBOUND", args![lp, true]);
            ifc_faces.push(self.w.add("IFCFACE", args![vec![bound]]));
        }
        let shell = self.w.add("IFCCLOSEDSHELL", args![ifc_faces]);
        self.w.add("IFCFACETEDBREP", args![shell])
    }

    /// An imported property or quantity set (`None` when nothing in it can be written).
    fn imported_set(&mut self, tag: &str, set: &cc_core::properties::PropertySet) -> Option<Id> {
        let mut seen = std::collections::HashSet::new();
        let mut items = Vec::new();
        for p in set.properties.iter().filter(|p| seen.insert(p.name.as_str())) {
            let item = if set.quantities { self.imported_quantity(p) } else { self.imported_property(p, 0) };
            items.extend(item);
        }
        if items.is_empty() {
            return None;
        }
        let gid = self.guid(&format!("pset-{tag}"));
        let n = Value::Null;
        let name = set.name.as_str();
        Some(if set.quantities {
            self.w.add("IFCELEMENTQUANTITY", args![gid, n.clone(), name, n.clone(), n, items])
        } else {
            self.w.add("IFCPROPERTYSET", args![gid, n.clone(), name, n, items])
        })
    }

    fn imported_quantity(&mut self, p: &cc_core::properties::Property) -> Option<Id> {
        let cc_core::properties::PropertyValue::Quantity { kind, value } = &p.value else { return None };
        let entity = [
            "IFCQUANTITYLENGTH",
            "IFCQUANTITYAREA",
            "IFCQUANTITYVOLUME",
            "IFCQUANTITYCOUNT",
            "IFCQUANTITYWEIGHT",
            "IFCQUANTITYTIME",
        ]
        .into_iter()
        .find(|k| k == kind)?;
        // Quantities are never negative.
        if !(value.is_finite() && *value >= 0.0) {
            return None;
        }
        let n = Value::Null;
        Some(self.w.add(entity, args![p.name.as_str(), n.clone(), n.clone(), *value, n]))
    }

    fn imported_property(&mut self, p: &cc_core::properties::Property, depth: usize) -> Option<Id> {
        use cc_core::properties::PropertyValue as V;
        let n = Value::Null;
        let name = p.name.as_str();
        let list = |values: &[cc_core::properties::IfcValue]| -> Value {
            let values: Vec<Value> = values.iter().map(typed_value).filter(|v| *v != Value::Null).collect();
            if values.is_empty() { Value::Null } else { Value::List(values) }
        };
        let opt = |v: &Option<cc_core::properties::IfcValue>| v.as_ref().map_or(Value::Null, typed_value);
        Some(match &p.value {
            V::Single(v) => self.w.add("IFCPROPERTYSINGLEVALUE", args![name, n.clone(), opt(v), n]),
            V::Enumerated(values) => self.w.add("IFCPROPERTYENUMERATEDVALUE", args![name, n.clone(), list(values), n]),
            V::List(values) => self.w.add("IFCPROPERTYLISTVALUE", args![name, n.clone(), list(values), n]),
            V::Bounded { lower, upper, set_point } => {
                self.w.add("IFCPROPERTYBOUNDEDVALUE", args![name, n.clone(), opt(upper), opt(lower), n, opt(set_point)])
            }
            V::Table { defining, defined } => {
                // Rows come in pairs.
                let rows = defining.len().min(defined.len());
                let (a, b) = (list(&defining[..rows]), list(&defined[..rows]));
                let args = args![name, n.clone(), a, b, n.clone(), n.clone(), n.clone(), n];
                self.w.add("IFCPROPERTYTABLEVALUE", args)
            }
            V::Complex { usage, properties } if depth < 8 => {
                let mut seen = std::collections::HashSet::new();
                let parts: Vec<Id> = properties
                    .iter()
                    .filter(|q| seen.insert(q.name.as_str()))
                    .filter_map(|q| self.imported_property(q, depth + 1))
                    .collect();
                if parts.is_empty() {
                    return None;
                }
                self.w.add("IFCCOMPLEXPROPERTY", args![name, n, usage.as_str(), parts])
            }
            V::Complex { .. } | V::Quantity { .. } => return None,
        })
    }

    /// Polygons as an `IfcPolygonalFaceSet` (shared corners share a point).
    fn face_set(&mut self, faces: &[Vec<DVec3>]) -> Option<Id> {
        let mut coords: Vec<Value> = Vec::new();
        let mut index: HashMap<(i64, i64, i64), i64> = HashMap::new();
        let mut ifc_faces = Vec::new();
        for face in faces {
            let mut ids: Vec<i64> = Vec::with_capacity(face.len());
            for p in face.iter().filter(|p| p.is_finite()) {
                let key = ((p.x * 1e6).round() as i64, (p.y * 1e6).round() as i64, (p.z * 1e6).round() as i64);
                let i = *index.entry(key).or_insert_with(|| {
                    coords.push(reals(&[p.x, p.y, p.z]));
                    coords.len() as i64
                });
                if ids.last() != Some(&i) {
                    ids.push(i);
                }
            }
            if ids.len() > 1 && ids.first() == ids.last() {
                ids.pop();
            }
            if ids.len() >= 3 {
                let ids: Vec<Value> = ids.into_iter().map(Value::Int).collect();
                ifc_faces.push(self.w.add("IFCINDEXEDPOLYGONALFACE", args![ids]));
            }
        }
        if ifc_faces.is_empty() {
            return None;
        }
        let points = self.w.add("IFCCARTESIANPOINTLIST3D", args![coords]);
        Some(self.w.add("IFCPOLYGONALFACESET", args![points, Value::Null, ifc_faces, Value::Null]))
    }

    /// A column's body: its type's profile extruded up in the column's
    /// rotated frame; when the type has no section to sweep, the body as
    /// built, else the type's legacy box. `None` when there is nothing to write.
    fn column_product(&mut self, e: &Element, c: &cc_core::Column, level_z: f64) -> Option<StructureProduct> {
        let project = self.project;
        let data = &project.element_type(e.type_id)?.data;
        let TypeData::Column { section, .. } = data else { return None };
        let (base, top) = project.column_span(e, c);
        let turn = if c.rotation_deg.is_finite() { c.rotation_deg.to_radians() } else { 0.0 };
        let length = Quantity::Length(top - base);
        let (items, volume, brep) = match self.type_profile(e.type_id) {
            Some(profile) => {
                let frame = Frame::horizontal(c.position.extend(base - level_z), DVec2::from_angle(turn));
                let position = self.placement3(frame);
                let item = self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, top - base]);
                (vec![item], section_area(project, data) * (top - base), false)
            }
            None => {
                let body = self.cut_body(e.id, level_z);
                if body.is_empty() {
                    let (width, depth) = section.size();
                    if !(width.is_finite() && depth.is_finite() && width > 0.0 && depth > 0.0) {
                        return None;
                    }
                    let u = DVec2::from_angle(turn);
                    let part = cc_geom::BoxPart {
                        origin: c.position,
                        u,
                        v: u.perp(),
                        u_range: (-width / 2.0, width / 2.0),
                        v_range: (-depth / 2.0, depth / 2.0),
                        z_range: (base, top),
                    };
                    (vec![self.oriented_box(&part, level_z)], width * depth * (top - base), false)
                } else {
                    (body, self.geom.volume(e.id), true)
                }
            }
        };
        let q = vec![("Length", length), ("NetVolume", Quantity::Volume(volume))];
        let product = StructureProduct::new("IFCCOLUMN", "COLUMN", items).quantities("Qto_ColumnBaseQuantities", q);
        Some(if brep { product.brep() } else { product })
    }

    /// Columns, beams, stairs, ramps and railings.
    fn write_structure(&mut self) {
        let project = self.project;
        for e in project.elements.values() {
            let Some(ty) = project.element_type(e.type_id) else { continue };
            let Some(storey) = self.storey_placement(e.level) else { continue };
            let level_z = project.level_elevation(e.level);
            let placement = self.local_placement(Some(storey), Frame::at(DVec3::ZERO));
            let style = self.material_style(ty.main_material());
            let mut axis = None;
            let product: StructureProduct = match (&e.kind, &ty.data) {
                (ElementKind::Column(c), TypeData::Column { .. }) => {
                    let Some(product) = self.column_product(e, c, level_z) else { continue };
                    product
                }
                (ElementKind::Beam(_), TypeData::Beam { .. }) => {
                    // The body as framed into columns and other beams.
                    let Some(g) = self.geom.beams.get(&e.id) else { continue };
                    // The section the body is swept from (the type's box when its profile fails).
                    let section = project.type_section(&ty.data).map(|s| s.outline);
                    let rect = section.as_ref().is_none_or(is_box);
                    let level = g.slope.abs() < 1e-12;
                    let arc = g.arc.is_some();
                    // A straight level profile square at both ends: the section swept along the axis.
                    let swept = match &section {
                        Some(outline) if level && !rect && !arc && g.is_square() => {
                            self.type_profile(e.type_id).map(|profile| (profile, outline.bbox()))
                        }
                        _ => None,
                    };
                    let brep = swept.is_none() && (!level || !rect);
                    // A swept profile is written exact; other bodies as their chords run.
                    let volume = match swept {
                        Some(_) => section_area(project, &ty.data) * (g.end_ext.0 - g.start_ext.0),
                        None => g.volume(),
                    };
                    let items = if let Some((profile, (lo, hi))) = swept {
                        // The body puts the box's middle on the axis and its bottom at the bottom.
                        let start = g.world(g.start_ext.0, -(lo.x + hi.x) * 0.5);
                        let z = g.z_range.0 - lo.y - level_z;
                        let frame = Frame { origin: start.extend(z), x: g.normal.extend(0.0), z: g.dir.extend(0.0) };
                        let position = self.placement3(frame);
                        let length = g.end_ext.0 - g.start_ext.0;
                        vec![self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, length])]
                    } else if brep {
                        // Sloped, or a profile with cut ends: the swept section as a closed shell.
                        let mut s = cc_geom::Solid::new(e.id, e.category(), [0; 3]);
                        g.add_to(&mut s);
                        vec![self.faceted_brep(&s.faces, level_z)]
                    } else if let Some(a) = &g.arc {
                        // A rectangle along an arc: its outline of arcs and lines extruded up.
                        let (h, l, r) = (g.half, (g.start_ext.0, g.end_ext.0), (g.start_ext.1, g.end_ext.1));
                        let profile = self.arc_band_profile([
                            a.at(r.0, -h),
                            a.at((r.0 + r.1) * 0.5, -h),
                            a.at(r.1, -h),
                            a.at(l.1, h),
                            a.at((l.0 + l.1) * 0.5, h),
                            a.at(l.0, h),
                        ]);
                        let position = self.placement3(Frame::at(DVec3::new(0.0, 0.0, g.z_range.0 - level_z)));
                        let depth = g.z_range.1 - g.z_range.0;
                        vec![self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, depth])]
                    } else if g.is_square() {
                        let part = cc_geom::BoxPart {
                            origin: g.origin,
                            u: g.dir,
                            v: g.normal,
                            u_range: (g.start_ext.0, g.end_ext.0),
                            v_range: (-g.half, g.half),
                            z_range: g.z_range,
                        };
                        vec![self.oriented_box(&part, level_z)]
                    } else {
                        // A rectangle with mitered or skewed ends: the footprint in the beam's frame, extruded up.
                        let frame = Frame::horizontal(DVec3::new(g.origin.x, g.origin.y, g.z_range.0 - level_z), g.dir);
                        let position = self.placement3(frame);
                        let (profile, depth) = (g.local_footprint(), g.z_range.1 - g.z_range.0);
                        vec![self.extrude_polygon(&profile, position, self.dir_z, depth)]
                    };
                    // The location line, which keeps the beam's own length.
                    let points: Vec<Id> = g.axis().into_iter().map(|p| self.point2(p)).collect();
                    axis = Some(self.w.add("IFCPOLYLINE", args![points]));
                    let q = vec![("Length", Quantity::Length(g.cut_length())), ("NetVolume", Quantity::Volume(volume))];
                    let product =
                        StructureProduct::new("IFCBEAM", "BEAM", items).quantities("Qto_BeamBaseQuantities", q);
                    if brep { product.brep() } else { product }
                }
                (ElementKind::Foundation(_), TypeData::Foundation { kind, .. }) => {
                    let Some(g) = self.geom.foundations.get(&e.id) else { continue };
                    let frame = Frame::at(DVec3::new(0.0, 0.0, g.z_range.0 - level_z));
                    let position = self.placement3(frame);
                    let depth = g.z_range.1 - g.z_range.0;
                    // A haunched strip: its section revolved or extruded when its ends are
                    // square (#435), else swept along it as a closed shell.
                    let swept = g.body().and_then(|body| self.strip_sweep(body, level_z));
                    let shell = match swept {
                        Some(item) => Some(item),
                        None => g.body().map(|body| {
                            let mut s = cc_geom::Solid::new(e.id, e.category(), [0; 3]);
                            body.add_to(&mut s);
                            self.faceted_brep(&s.faces, level_z)
                        }),
                    };
                    let brep = shell.is_some() && swept.is_none();
                    // A slab drawn with arcs or circles: its curves (#368).
                    let curves = match &e.kind {
                        ElementKind::Foundation(f) => match &f.shape {
                            FoundationShape::Slab { boundary } => curve_profile(f.sketch.as_ref(), boundary, &[]),
                            _ => None,
                        },
                        _ => None,
                    };
                    let item = match (shell, &g.arc, &curves) {
                        (None, None, Some(curves)) => self.extrude_curves(curves, &[], position, self.dir_z, depth),
                        (Some(shell), ..) => shell,
                        // An arc strip: its outline of arcs and lines extruded.
                        (None, Some(a), _) => {
                            let (h, l, r) = (a.half, a.left, a.right);
                            let profile = self.arc_band_profile([
                                a.world(r.0, -h),
                                a.world((r.0 + r.1) * 0.5, -h),
                                a.world(r.1, -h),
                                a.world(l.1, h),
                                a.world((l.0 + l.1) * 0.5, h),
                                a.world(l.0, h),
                            ]);
                            self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, depth])
                        }
                        (None, None, None) => match g.cap.as_ref().and_then(|c| self.cap_item(c, position, depth)) {
                            // A round or ring pile cap: its true circles extruded.
                            Some(item) => item,
                            None => self.extrude_polygon(&g.footprint, position, self.dir_z, depth),
                        },
                    };
                    let area = g.area();
                    let q = vec![
                        ("Height", Quantity::Length(g.z_range.1 - g.z_range.0)),
                        ("NetVolume", Quantity::Volume(g.volume())),
                    ];
                    match kind {
                        cc_core::FoundationKind::Pad => StructureProduct::new("IFCFOOTING", "PAD_FOOTING", vec![item])
                            .quantities("Qto_FootingBaseQuantities", q),
                        cc_core::FoundationKind::Strip => {
                            let product = StructureProduct::new("IFCFOOTING", "STRIP_FOOTING", vec![item])
                                .quantities("Qto_FootingBaseQuantities", q);
                            if brep { product.brep() } else { product }
                        }
                        cc_core::FoundationKind::Slab => {
                            let q = vec![
                                ("Width", Quantity::Length(g.z_range.1 - g.z_range.0)),
                                ("NetArea", Quantity::Area(area)),
                                ("NetVolume", Quantity::Volume(g.volume())),
                            ];
                            StructureProduct::new("IFCSLAB", "BASESLAB", vec![item])
                                .quantities("Qto_SlabBaseQuantities", q)
                        }
                        cc_core::FoundationKind::PileCap => {
                            let product = StructureProduct::new("IFCFOOTING", "PILE_CAP", vec![item])
                                .quantities("Qto_FootingBaseQuantities", q);
                            // The placement and the layout, for importers to restore the cap and its piles.
                            let own = project.pile_cap(e).map(|c| {
                                let text = |s: String| Value::Typed("IFCTEXT", Box::new(s.into()));
                                let label = |s: &str| Value::Typed("IFCLABEL", Box::new(s.into()));
                                let pile_type =
                                    project.cap_pile_type(c.cap).map_or("", |t| project.type_name(t)).to_string();
                                let layout = cc_core::pile::PileCap { pile_type: None, ..c.cap.clone() };
                                let placement = cc_core::curtain::to_text(&(c.position.to_array(), c.rotation_deg));
                                let cap = cc_core::curtain::to_text(&(c.thickness, layout));
                                let props = vec![
                                    ("Placement", text(placement)),
                                    ("Cap", text(cap)),
                                    ("PileType", label(&pile_type)),
                                ];
                                (PILE_CAP_PSET, props)
                            });
                            StructureProduct { own, ..product }
                        }
                    }
                }
                (ElementKind::Pile(p), TypeData::Pile { section, kind, .. }) => {
                    let Some(g) = self.geom.piles.get(&e.id) else { continue };
                    let (z0, z1) = g.z_range;
                    let item = match *section {
                        cc_core::pile::PileSection::Round { diameter } => {
                            let center = self.point2(g.position);
                            let position2 = self.w.add("IFCAXIS2PLACEMENT2D", args![center, Value::Null]);
                            let profile = self.w.add(
                                "IFCCIRCLEPROFILEDEF",
                                args![Value::Enum("AREA"), Value::Null, position2, diameter / 2.0],
                            );
                            let position = self.placement3(Frame::at(DVec3::new(0.0, 0.0, z0 - level_z)));
                            self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, z1 - z0])
                        }
                        cc_core::pile::PileSection::Square { side } => {
                            let u = DVec2::from_angle(g.rotation_deg.to_radians());
                            let part = cc_geom::BoxPart {
                                origin: g.position,
                                u,
                                v: u.perp(),
                                u_range: (-side / 2.0, side / 2.0),
                                v_range: (-side / 2.0, side / 2.0),
                                z_range: (z0, z1),
                            };
                            self.oriented_box(&part, level_z)
                        }
                    };
                    let q = vec![
                        ("Length", Quantity::Length(g.length())),
                        ("CrossSectionArea", Quantity::Area(section.area())),
                        ("NetVolume", Quantity::Volume(g.volume())),
                    ];
                    let (predefined, construction, object_type) = pile_ifc(*kind);
                    let text = |s: String| Value::Typed("IFCTEXT", Box::new(s.into()));
                    let label = |s: &str| Value::Typed("IFCLABEL", Box::new(s.into()));
                    // The kind, section and embedment, and the cap it belongs to, for importers.
                    let mut own = vec![
                        ("Kind", label(kind.code())),
                        ("Section", text(cc_core::curtain::to_text(section))),
                        ("Embedment", text(cc_core::curtain::to_text(&p.embedment))),
                    ];
                    if let Some(r) = p.cap
                        && let Some(cap) = project.element(r.cap)
                        && let Value::Str(guid) = self.guid_of(cap.uid, &format!("element-{}", cap.id))
                    {
                        own.push(("Cap", label(&guid)));
                        own.push(("CapIndex", text(r.index.to_string())));
                    }
                    StructureProduct {
                        extra: vec![Value::Enum(construction)],
                        object_type: object_type.map(str::to_string),
                        own: Some((PILE_PSET, own)),
                        ..StructureProduct::new("IFCPILE", predefined, vec![item])
                    }
                    .quantities("Qto_PileBaseQuantities", q)
                }
                (ElementKind::Stair(s), TypeData::Stair { build, .. }) => {
                    let Some(g) = cc_geom::stair_geom(project, e, s) else { continue };
                    let items = self.pieces(e, g.pieces(build), level_z);
                    let count = |k: usize| Value::Typed("IFCCOUNTMEASURE", Box::new(Value::Int(k as i64)));
                    let length = |x: f64| Value::Typed("IFCPOSITIVELENGTHMEASURE", Box::new(Value::Real(x)));
                    let mut props = vec![
                        ("NumberOfRiser", count(g.risers)),
                        ("NumberOfTreads", count(g.risers.saturating_sub(1))),
                        ("RiserHeight", length(g.riser)),
                        ("TreadLength", length(g.tread)),
                    ];
                    if build.construction == cc_core::StairConstruction::CastInPlace {
                        props.push(("WaistThickness", length(build.waist)));
                    }
                    let winders = s.layout.winders >= 2;
                    let shape = match s.layout.shape {
                        cc_core::StairShape::Straight => "STRAIGHT_RUN_STAIR",
                        cc_core::StairShape::StraightLanding => "TWO_STRAIGHT_RUN_STAIR",
                        cc_core::StairShape::LShaped if winders => "QUARTER_WINDING_STAIR",
                        cc_core::StairShape::LShaped => "QUARTER_TURN_STAIR",
                        cc_core::StairShape::UShaped => "HALF_TURN_STAIR",
                        cc_core::StairShape::ThreeFlight => "TWO_QUARTER_TURN_STAIR",
                        cc_core::StairShape::Spiral => "SPIRAL_STAIR",
                    };
                    StructureProduct {
                        props: Some(("Pset_StairCommon", props)),
                        ..StructureProduct::new("IFCSTAIR", shape, items)
                    }
                    .brep()
                }
                (ElementKind::Ramp(r), TypeData::Ramp { thickness, .. }) => {
                    let Some(g) = cc_geom::ramp_geom(project, e, r) else { continue };
                    let items = self.pieces(e, g.pieces(*thickness), level_z);
                    let shape = match (r.layout.shape, g.check.flights) {
                        (cc_core::RampShape::Straight, 1) => "STRAIGHT_RUN_RAMP",
                        (cc_core::RampShape::Straight, 2) => "TWO_STRAIGHT_RUN_RAMP",
                        (cc_core::RampShape::LShaped, _) => "QUARTER_TURN_RAMP",
                        (cc_core::RampShape::UShaped, 2) => "HALF_TURN_RAMP",
                        (cc_core::RampShape::Spiral, _) => "SPIRAL_RAMP",
                        _ => "NOTDEFINED",
                    };
                    StructureProduct::new("IFCRAMP", shape, items).brep()
                }
                (ElementKind::Sweep(sw), TypeData::Sweep { .. }) => {
                    // Baseboards, moldings, fascias: coverings along a path.
                    let Some(faces) = cc_geom::profile_sweep::sweep_faces(project, e, sw) else { continue };
                    let items = self.pieces(e, vec![faces], level_z);
                    StructureProduct::new("IFCCOVERING", "MOLDING", items).brep()
                }
                (ElementKind::Topography(t), TypeData::Topography { material, contour_interval, major_every }) => {
                    // The terrain's earth as a closed B-rep, and what it was made
                    // from (points, boundary, base depth) for importers to restore.
                    let Some(solid) = self.geom.body_of(e.id).next() else { continue };
                    let faces: Vec<Vec<DVec3>> = solid.faces.iter().map(|f| f.verts.clone()).collect();
                    let items = self.pieces(e, vec![faces], level_z);
                    let text = |s: String| Value::Typed("IFCTEXT", Box::new(Value::Str(s)));
                    let label = |s: &str| Value::Typed("IFCLABEL", Box::new(s.into()));
                    let length = |v: f64| Value::Typed("IFCLENGTHMEASURE", Box::new(Value::Real(v)));
                    let count = |k: u32| Value::Typed("IFCCOUNTMEASURE", Box::new(Value::Int(i64::from(k))));
                    let props = vec![
                        ("Points", text(crate::point_list::encode(t.points.iter().map(|p| p.to_array().to_vec())))),
                        ("Boundary", text(crate::point_list::encode(t.boundary.iter().map(|p| p.to_array().to_vec())))),
                        ("BaseDepth", length(t.base_depth)),
                        ("Material", label(material)),
                        ("ContourInterval", length(*contour_interval)),
                        ("MajorEvery", count(*major_every)),
                    ];
                    StructureProduct {
                        props: Some((TOPOGRAPHY_PSET, props)),
                        ..StructureProduct::new("IFCGEOGRAPHICELEMENT", "TERRAIN", items)
                    }
                    .brep()
                }
                (ElementKind::Railing(r), TypeData::Railing { .. }) => {
                    let items = self.pieces(e, cc_geom::railing_pieces(project, e, r), level_z);
                    let q = vec![("Length", Quantity::Length(cc_geom::railing_length(project, e, r)))];
                    StructureProduct::new("IFCRAILING", "GUARDRAIL", items)
                        .quantities("Qto_RailingBaseQuantities", q)
                        .brep()
                }
                _ => continue,
            };
            if product.items.is_empty() {
                continue;
            }
            // Joined elements cut it: the body as it remains, and its volume.
            let mut product = product;
            if self.cut_by_join(e.id) {
                product.items = self.cut_body(e.id, level_z);
                product.representation = "Brep";
                if let Some((_, quantities)) = &mut product.quantities {
                    for (name, q) in quantities.iter_mut() {
                        if *name == "NetVolume" {
                            *q = Quantity::Volume(self.geom.volume(e.id));
                        }
                    }
                }
            }
            for &item in &product.items {
                self.styled(item, style);
            }
            let shape = self.shape_of_type(product.items, axis, product.representation);
            let mut attrs = self.element_args(e, placement, shape);
            attrs.push(Value::Enum(product.kind));
            attrs.extend(product.extra);
            // A user-defined type names itself in the object type.
            if let (Some(object_type), Some(slot)) = (product.object_type, attrs.get_mut(4)) {
                *slot = Value::Str(object_type);
            }
            let id = self.w.add(product.entity, attrs);
            self.products.insert(e.id, id);
            self.register(e, id);
            if let Some((name, props)) = product.own {
                self.property_set(&format!("own-{}-{name}", e.id), name, vec![id], props);
            }
            if matches!(ty.data, TypeData::Column { .. } | TypeData::Beam { .. }) {
                self.profile_usage(e.type_id, id);
            }
            if let Some((set, quantities)) = &product.quantities {
                self.quantities(e, set, quantities);
            }
            if let Some((name, props)) = product.props {
                let status = ifc_status(self.project, e);
                self.status_written.insert(e.id);
                self.property_set_status(&format!("pset-{}-{name}", e.id), name, vec![id], props, status);
            }
            if let ElementKind::Topography(_) = &e.kind {
                self.pads_set(e.id, id);
            }
        }
    }

    /// The body of a round or ring pile cap: its circle (or its ring) as a
    /// parametric profile extruded `depth` up from `position`; `None` for
    /// caps of straight sides (their outline is extruded as it is).
    fn cap_item(&mut self, cap: &cc_geom::pile::CapGeom, position: Id, depth: f64) -> Option<Id> {
        let profile = match cap.outline {
            cc_core::pile::CapOutline::Polygon(_) => return None,
            cc_core::pile::CapOutline::Disk { radius } => {
                let center = self.point2(cap.position);
                let position2 = self.w.add("IFCAXIS2PLACEMENT2D", args![center, Value::Null]);
                self.w.add("IFCCIRCLEPROFILEDEF", args![Value::Enum("AREA"), Value::Null, position2, radius])
            }
            cc_core::pile::CapOutline::Ring { inner, outer } => {
                let center = self.point2(cap.position);
                let position2 = self.w.add("IFCAXIS2PLACEMENT2D", args![center, Value::Null]);
                let args = args![Value::Enum("AREA"), Value::Null, position2, outer, outer - inner];
                self.w.add("IFCCIRCLEHOLLOWPROFILEDEF", args)
            }
        };
        Some(self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, depth]))
    }

    /// A terrain's building pads, which IFC4 has no class for, in
    /// [`PADS_PSET`] for importers to restore: per pad `n` (from 1),
    /// `Pad<n>Outline`, `Pad<n>Elevation`, its own `Pad<n>CutSlope` and
    /// `Pad<n>FillSlope` when it has them, and its type's name and ratios
    /// (`Pad<n>Type`, `Pad<n>TypeCutSlope`, `Pad<n>TypeFillSlope`).
    fn pads_set(&mut self, terrain: cc_core::ElementId, product: Id) {
        let project = self.project;
        let text = |s: String| Value::Typed("IFCTEXT", Box::new(Value::Str(s)));
        let label = |s: &str| Value::Typed("IFCLABEL", Box::new(s.into()));
        let length = |v: f64| Value::Typed("IFCLENGTHMEASURE", Box::new(Value::Real(v)));
        let real = |v: f64| Value::Typed("IFCREAL", Box::new(Value::Real(v)));
        let mut props: Vec<(String, Value)> = Vec::new();
        for (k, (e, p)) in project.pads_of(terrain).enumerate() {
            let n = k + 1;
            let outline = crate::point_list::encode(p.outline.iter().map(|q| q.to_array().to_vec()));
            props.push((format!("Pad{n}Outline"), text(outline)));
            props.push((format!("Pad{n}Elevation"), length(p.elevation)));
            if let Some(c) = p.cut_slope {
                props.push((format!("Pad{n}CutSlope"), real(c)));
            }
            if let Some(f) = p.fill_slope {
                props.push((format!("Pad{n}FillSlope"), real(f)));
            }
            if let Some(ty) = project.element_type(e.type_id)
                && let TypeData::Pad { cut_slope, fill_slope } = ty.data
            {
                props.push((format!("Pad{n}Type"), label(&ty.name)));
                props.push((format!("Pad{n}TypeCutSlope"), real(cut_slope)));
                props.push((format!("Pad{n}TypeFillSlope"), real(fill_slope)));
            }
        }
        let props: Vec<(&str, Value)> = props.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        self.property_set(&format!("pads-{}", terrain.0), PADS_PSET, vec![product], props);
    }

    /// Reinforcement: one `IfcReinforcingBar` per set, each bar a disk swept
    /// along its center line (stirrups closed).
    fn write_rebar(&mut self) {
        let project = self.project;
        let geom = self.geom;
        let marks = cc_geom::bar_marks::resolve(project, &geom.rebar);
        for set in geom.rebar.values() {
            let Some(e) = project.element(set.element) else { continue };
            // Shaped bars carry no role (and any imported property sets).
            let (kind, imported) = match &e.kind {
                ElementKind::Rebar(r) => match r.layout {
                    cc_core::RebarLayout::Longitudinal { .. }
                    | cc_core::RebarLayout::WallHorizontal { .. }
                    | cc_core::RebarLayout::WallVertical { .. }
                    | cc_core::RebarLayout::SlabStraight { .. }
                    | cc_core::RebarLayout::SlabRing { .. }
                    | cc_core::RebarLayout::SlabRadial { .. }
                    | cc_core::RebarLayout::StripTransverse { .. }
                    | cc_core::RebarLayout::StripLongitudinal { .. }
                    | cc_core::RebarLayout::CapBottom { .. }
                    | cc_core::RebarLayout::CapTop { .. }
                    | cc_core::RebarLayout::PileLongitudinal { .. } => ("MAIN", &[][..]),
                    cc_core::RebarLayout::Sides { .. }
                    | cc_core::RebarLayout::SlabTrim { .. }
                    | cc_core::RebarLayout::CapSides { .. } => ("EDGE", &[][..]),
                    cc_core::RebarLayout::Stirrups { .. }
                    | cc_core::RebarLayout::Ties { .. }
                    | cc_core::RebarLayout::WallTies { .. }
                    | cc_core::RebarLayout::PileSpiral { .. }
                    | cc_core::RebarLayout::PileTies { .. } => ("LIGATURE", &[][..]),
                },
                ElementKind::ShapedRebar(r) => ("NOTDEFINED", &r.properties[..]),
                _ => continue,
            };
            let Some(ty) = project.element_type(e.type_id) else { continue };
            let Some(storey) = self.storey_placement(e.level) else { continue };
            let level_z = project.level_elevation(e.level);
            let items: Vec<Id> = set
                .bars
                .iter()
                .filter(|b| b.points.len() >= 2 && b.length() > 1e-6)
                .map(|bar| {
                    let pts: Vec<Id> = directrix(bar, set.diameter)
                        .into_iter()
                        .map(|p| self.point3(DVec3::new(p.x, p.y, p.z - level_z)))
                        .collect();
                    let line = self.w.add("IFCPOLYLINE", args![pts]);
                    let n = Value::Null;
                    self.w.add("IFCSWEPTDISKSOLID", args![line, set.diameter / 2.0, n.clone(), n.clone(), n])
                })
                .collect();
            if items.is_empty() {
                continue;
            }
            let style = self.material_style(ty.main_material());
            for &item in &items {
                self.styled(item, style);
            }
            let placement = self.local_placement(Some(storey), Frame::at(DVec3::ZERO));
            let shape = self.shape_of_type(items, None, "AdvancedSweptSolid");
            let mut attrs = self.element_args(e, placement, shape);
            let area = std::f64::consts::PI * set.diameter * set.diameter / 4.0;
            attrs.extend(args![
                Value::Null,
                set.diameter,
                area,
                set.bar_length(),
                Value::Enum(kind),
                Value::Enum("TEXTURED")
            ]);
            let product = self.w.add("IFCREINFORCINGBAR", attrs);
            self.products.insert(e.id, product);
            self.register(e, product);
            // What a set says of its bars, for importers to restore ([`REBAR_PSET`]): its
            // partition and the mark given by hand; and `Mark`, the mark its bars have when
            // they all have one (an override, a frozen or a numbered mark), and its steel grade.
            let label = |s: &str| Value::Typed("IFCLABEL", Box::new(s.into()));
            let mut props: Vec<(&str, Value)> = Vec::new();
            if let Some(partition) = e.rebar_partition().map(str::trim).filter(|p| !p.is_empty()) {
                props.push(("Partition", label(partition)));
            }
            if let Some(mark) = e.rebar_bar_mark() {
                props.push(("BarMark", label(mark)));
            }
            let texts: std::collections::BTreeSet<&str> =
                marks.of_set(e.id).into_iter().map(|m| m.mark.as_str()).collect();
            if let (1, Some(mark)) = (texts.len(), texts.first()) {
                props.push(("Mark", label(mark)));
            }
            if !set.grade.is_empty() {
                props.push(("Grade", label(&set.grade)));
            }
            // A set laid out in a host: the host and the layout, for importers to
            // lay the set out again in the host they import (#368).
            if let ElementKind::Rebar(r) = &e.kind
                && let Some(host) = project.element(r.host)
                && let Value::Str(guid) = self.guid_of(host.uid, &format!("element-{}", host.id))
            {
                let layout = cc_core::Rebar { partition: String::new(), bar_mark: None, ..r.clone() };
                props.push(("Host", label(&guid)));
                props.push(("Layout", Value::Typed("IFCTEXT", Box::new(cc_core::curtain::to_text(&layout).into()))));
            }
            if !props.is_empty() {
                self.property_set(&format!("rebar-{}", e.id.0), REBAR_PSET, vec![product], props);
            }
            for (i, set) in imported.iter().enumerate() {
                if let Some(set) = self.imported_set(&format!("imported-{}-{i}", e.id), set) {
                    let gid = self.guid(&format!("imported-rel-{}-{i}", e.id));
                    let n = Value::Null;
                    self.w.add("IFCRELDEFINESBYPROPERTIES", args![gid, n.clone(), n.clone(), n, vec![product], set]);
                }
            }
        }
    }

    /// Components: one extrusion per piece in the component's own placement
    /// (insertion point and rotation), so importers recover the instance.
    fn write_components(&mut self) {
        let project = self.project;
        for e in project.elements.values() {
            let ElementKind::Component(c) = &e.kind else { continue };
            let Some(ty) = project.element_type(e.type_id) else { continue };
            let TypeData::Component { def, .. } = &ty.data else { continue };
            let Some(storey) = self.storey_placement(e.level) else { continue };
            let rot = DVec2::from_angle(c.rotation_deg.to_radians());
            let placement = self.local_placement(
                Some(storey),
                Frame::horizontal(DVec3::new(c.position.x, c.position.y, c.base_offset), rot),
            );
            let mut parts = cc_geom::resolve_instance(ty, def, e, Some(c), &[]);
            parts.retain(|p| !p.plan_only);
            // Shapes mix no representation types: with any mesh piece, all pieces are face sets.
            let tessellated = parts.iter().any(|p| !p.faces.is_empty());
            let mut items = Vec::new();
            for part in parts {
                let item = if tessellated {
                    let faces = if part.faces.is_empty() {
                        let mut s = cc_geom::Solid::new(e.id, e.category(), [0; 3]);
                        s.add_prism(&part.footprint, |_| part.z0, |_| part.z1);
                        s.faces.into_iter().map(|f| f.verts).collect()
                    } else {
                        part.faces
                    };
                    let Some(item) = self.face_set(&faces) else { continue };
                    item
                } else {
                    let profile = polygon::ccw(&part.footprint);
                    if profile.len() < 3 || part.z1 - part.z0 < 1e-6 {
                        continue;
                    }
                    let position = self.placement3(Frame::at(DVec3::new(0.0, 0.0, part.z0)));
                    self.extrude_polygon(&profile, position, self.dir_z, part.z1 - part.z0)
                };
                let style = if part.material.is_empty() {
                    self.style("Generic", [200, 200, 200], 0.0)
                } else {
                    self.material_style(&part.material)
                };
                self.styled(item, style);
                items.push(item);
            }
            if items.is_empty() {
                continue;
            }
            let shape =
                if tessellated { self.shape_of_type(items, None, "Tessellation") } else { self.shape(items, None) };
            let class = component_class(def);
            let mut attrs = self.element_args(e, placement, shape);
            attrs.resize(class.attrs, Value::Null);
            if !class.object_type.is_empty() {
                attrs[4] = Value::Str(class.object_type.clone());
            }
            if let Some(i) = class.predefined {
                attrs[i] = class.predefined_value();
            }
            let product = self.w.add(class.entity, attrs);
            self.products.insert(e.id, product);
            self.register(e, product);
            // Instance parameter values, so importers can restore overrides.
            let values = def.values(&c.overrides);
            let texts = def.texts(&c.text_overrides);
            let props: Vec<(&str, Value)> = def
                .params
                .iter()
                .filter(|p| p.instance)
                .filter_map(|p| {
                    use cc_core::ParamKind as K;
                    let typed = |measure, v| Some((p.name.as_str(), Value::Typed(measure, Box::new(v))));
                    match p.kind {
                        K::Text | K::Choice | K::Material => typed("IFCLABEL", Value::Str(texts.get(&p.name)?.clone())),
                        K::Boolean => typed("IFCBOOLEAN", Value::Bool(*values.get(&p.name)? != 0.0)),
                        K::Length => typed("IFCLENGTHMEASURE", Value::Real(*values.get(&p.name)?)),
                        // Angles are stored in radians (the file's angle unit).
                        K::Angle => typed("IFCPLANEANGLEMEASURE", Value::Real(values.get(&p.name)?.to_radians())),
                        K::Number => typed("IFCREAL", Value::Real(*values.get(&p.name)?)),
                    }
                })
                .collect();
            self.property_set(&format!("comp-{}", e.id), COMPONENT_PSET, vec![product], props);
            // Sets carried over from an imported file.
            for (i, set) in c.properties.iter().enumerate() {
                if let Some(set) = self.imported_set(&format!("imported-{}-{i}", e.id), set) {
                    let gid = self.guid(&format!("imported-rel-{}-{i}", e.id));
                    let n = Value::Null;
                    self.w.add("IFCRELDEFINESBYPROPERTIES", args![gid, n.clone(), n.clone(), n, vec![product], set]);
                }
            }
        }
    }

    /// Connections: an `IfcElementAssembly` per connection (`USERDEFINED`,
    /// its kind's code as `ObjectType`) aggregating an `IfcPlate` per plate
    /// (boxes as extruded rectangles) and an `IfcMechanicalFastener` per
    /// bolt (extruded circles, its washers too; `ANCHORBOLT` under base
    /// plates, else `BOLT`), tied to its member by an
    /// `IfcRelConnectsElements`. Connections that built nothing are left out.
    fn write_connections(&mut self) {
        let project = self.project;
        let geom = self.geom;
        let n = Value::Null;
        let material = cc_geom::connection::steel_material(project).map(str::to_string);
        for g in geom.connections.values().filter(|g| g.warning.is_none()) {
            let Some(e) = project.element(g.element) else { continue };
            let Some(storey) = self.storey_placement(e.level) else { continue };
            let level_z = project.level_elevation(e.level);
            let placement = self.local_placement(Some(storey), Frame::at(DVec3::ZERO));
            let gid = self.guid_of(e.uid, &format!("element-{}", e.id));
            let assembly = self.w.add(
                "IFCELEMENTASSEMBLY",
                args![
                    gid,
                    n.clone(),
                    project.type_name(e.type_id),
                    opt_str(&e.comments),
                    g.kind.code(),
                    placement,
                    n.clone(),
                    opt_str(&e.mark),
                    Value::Enum("NOTDEFINED"),
                    Value::Enum("USERDEFINED")
                ],
            );
            self.products.insert(e.id, assembly);
            self.register(e, assembly);
            let style = self.material_style(material.as_deref().unwrap_or("Steel"));
            let mut parts = Vec::new();
            for (i, plate) in g.plates.iter().enumerate() {
                let items: Vec<Id> = plate.blocks.iter().map(|b| self.block_solid(b, level_z)).collect();
                for &item in &items {
                    self.styled(item, style);
                }
                let local = self.local_placement(Some(placement), Frame::at(DVec3::ZERO));
                let shape = self.shape(items, None);
                let gid = self.guid(&format!("connection-plate-{}-{i}", e.id));
                let part = self.w.add(
                    "IFCPLATE",
                    args![
                        gid,
                        n.clone(),
                        PLATE,
                        n.clone(),
                        n.clone(),
                        local,
                        shape,
                        n.clone(),
                        Value::Enum("NOTDEFINED")
                    ],
                );
                self.connection_part_type(e.type_id, PLATE, "NOTDEFINED", part);
                parts.push(part);
            }
            let (name, predefined) =
                if g.kind == ConnectionKind::BasePlate { (ANCHOR_BOLT, "ANCHORBOLT") } else { (BOLT, "BOLT") };
            for (i, bolt) in g.bolts.iter().enumerate() {
                let items: Vec<Id> = std::iter::once(&bolt.shank)
                    .chain(&bolt.washers)
                    .filter_map(|r| self.rod_solid(r, level_z))
                    .collect();
                if items.is_empty() {
                    continue;
                }
                for &item in &items {
                    self.styled(item, style);
                }
                let local = self.local_placement(Some(placement), Frame::at(DVec3::ZERO));
                let shape = self.shape(items, None);
                let gid = self.guid(&format!("connection-bolt-{}-{i}", e.id));
                let part = self.w.add(
                    "IFCMECHANICALFASTENER",
                    args![
                        gid,
                        n.clone(),
                        name,
                        n.clone(),
                        n.clone(),
                        local,
                        shape,
                        n.clone(),
                        bolt.shank.diameter,
                        bolt.shank.length(),
                        Value::Enum(predefined)
                    ],
                );
                self.connection_part_type(e.type_id, name, predefined, part);
                parts.push(part);
            }
            if let Some(material) = &material {
                let m = self.material(material);
                self.associate_material(&format!("mat-connection-{}", e.id), parts.clone(), m);
            }
            if !parts.is_empty() {
                self.aggregate(&format!("agg-connection-{}", e.id), assembly, parts);
            }
            if let Some(&member) = self.products.get(&g.member) {
                let gid = self.guid(&format!("connects-{}", e.id));
                self.w.add(
                    "IFCRELCONNECTSELEMENTS",
                    args![gid, n.clone(), n.clone(), n.clone(), n.clone(), member, assembly],
                );
            }
        }
    }

    /// A connection's box as a rectangle extruded along its third axis, in
    /// the coordinates of a placement at the level's elevation.
    fn block_solid(&mut self, b: &cc_geom::connection::Block, level_z: f64) -> Id {
        let z = b.z();
        let position2 = self.w.add("IFCAXIS2PLACEMENT2D", args![self.origin2, Value::Null]);
        let profile = self
            .w
            .add("IFCRECTANGLEPROFILEDEF", args![Value::Enum("AREA"), Value::Null, position2, b.size.x, b.size.y]);
        let origin = b.center - z * (b.size.z / 2.0) - DVec3::Z * level_z;
        let position = self.placement3(Frame { origin, x: b.x, z });
        self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, b.size.z])
    }

    /// A bolt or washer as a circle extruded along it (`None` when it has no length).
    fn rod_solid(&mut self, r: &cc_geom::connection::Rod, level_z: f64) -> Option<Id> {
        let axis = (r.b - r.a).try_normalize()?;
        let profile =
            self.w.add("IFCCIRCLEPROFILEDEF", args![Value::Enum("AREA"), Value::Null, Value::Null, r.diameter / 2.0]);
        let frame = Frame { origin: r.a - DVec3::Z * level_z, x: axis.any_orthonormal_vector(), z: axis };
        let position = self.placement3(frame);
        Some(self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, r.length()]))
    }

    /// The `IfcPlateType` or `IfcMechanicalFastenerType` of a connection
    /// type's parts named `name` (written once), with `part` among its objects.
    fn connection_part_type(&mut self, type_id: ElementTypeId, name: &'static str, predefined: &'static str, part: Id) {
        let key = (type_id, name);
        if !self.member_types.contains_key(&key) {
            let n = Value::Null;
            let gid = self.guid(&format!("connection-type-{type_id}-{name}"));
            let ty_name = format!("{} - {name}", self.project.type_name(type_id));
            let mut attrs = args![
                gid,
                n.clone(),
                ty_name,
                n.clone(),
                n.clone(),
                n.clone(),
                n.clone(),
                n.clone(),
                n.clone(),
                Value::Enum(predefined)
            ];
            // IFC4 ADD2 TC1: a fastener type also has NominalDiameter and NominalLength.
            let entity = if name == PLATE {
                "IFCPLATETYPE"
            } else {
                attrs.extend(args![n.clone(), n]);
                "IFCMECHANICALFASTENERTYPE"
            };
            let t = self.w.add(entity, attrs);
            self.member_types.insert(key, (t, Vec::new()));
        }
        if let Some((_, objects)) = self.member_types.get_mut(&key) {
            objects.push(part);
        }
    }

    /// Pipes and conduits: a circle extruded along the run, placed at its
    /// start; cable trays: their open channel section extruded the same way.
    fn write_segments(&mut self) {
        let project = self.project;
        let geom = self.geom;
        for g in geom.segments.values() {
            let Some(e) = project.element(g.element) else { continue };
            let Some(s) = e.as_segment() else { continue };
            let Some(storey) = self.storey_placement(e.level) else { continue };
            let Some(axis) = (g.b - g.a).try_normalize() else { continue };
            let origin = DVec3::new(s.start.x, s.start.y, s.start_offset);
            let item = match g.tray {
                Some(t) => {
                    // Local X across the tray, Y up (Z × X), Z along the run.
                    let (side, _) = cc_geom::mep::section_frame(axis);
                    let placement = self.local_placement(Some(storey), Frame { origin, x: side, z: axis });
                    let profile = cc_geom::mep::tray_profile(t);
                    let item = self.extrude_polygon(&profile, self.identity, self.dir_z, g.length());
                    (placement, item)
                }
                None => {
                    let frame = Frame { origin, x: axis.any_orthonormal_vector(), z: axis };
                    let placement = self.local_placement(Some(storey), frame);
                    let args = args![Value::Enum("AREA"), Value::Null, Value::Null, g.diameter / 2.0];
                    let profile = self.w.add("IFCCIRCLEPROFILEDEF", args);
                    (
                        placement,
                        self.w.add("IFCEXTRUDEDAREASOLID", args![profile, self.identity, self.dir_z, g.length()]),
                    )
                }
            };
            let (placement, item) = item;
            let color = project.system_color(e);
            let name = e.systems().first().and_then(|id| project.system(*id)).map_or("Generic", |s| s.name.as_str());
            let style = self.style(&format!("system {name}"), color, 0.0);
            self.styled(item, style);
            let shape = self.shape(vec![item], None);
            let (entity, kind, qto) = match e.kind {
                ElementKind::Conduit(_) => {
                    ("IFCCABLECARRIERSEGMENT", "CONDUITSEGMENT", "Qto_CableCarrierSegmentBaseQuantities")
                }
                ElementKind::CableTray(_) => {
                    ("IFCCABLECARRIERSEGMENT", "CABLETRAYSEGMENT", "Qto_CableCarrierSegmentBaseQuantities")
                }
                // Lightning protection conductors are bare conductors.
                ElementKind::LightningConductor(_) => {
                    ("IFCCABLESEGMENT", "CONDUCTORSEGMENT", "Qto_CableSegmentBaseQuantities")
                }
                _ => ("IFCPIPESEGMENT", "RIGIDSEGMENT", "Qto_PipeSegmentBaseQuantities"),
            };
            let mut attrs = self.element_args(e, placement, shape);
            attrs.push(Value::Enum(kind));
            let product = self.w.add(entity, attrs);
            self.products.insert(e.id, product);
            self.register(e, product);
            self.quantities(e, qto, &[("Length", Quantity::Length(g.length()))]);
        }
    }

    /// Valves: `IfcValve`s whose body (as in the 3D view) is a polygonal face
    /// set placed at their center, in their pipe's system color.
    fn write_valves(&mut self) {
        let project = self.project;
        let geom = self.geom;
        for v in geom.valves.values() {
            let Some(e) = project.element(v.element) else { continue };
            let Some(storey) = self.storey_placement(e.level) else { continue };
            let level_z = project.level_elevation(e.level);
            let faces: Vec<Vec<DVec3>> = cc_geom::mep::valve(&cc_geom::ValveGeom { point: DVec3::ZERO, ..*v });
            let Some(item) = self.face_set(&faces) else { continue };
            let color = project.system_color(e);
            let pipe = project.element(v.host);
            let system = pipe.and_then(|p| p.systems().first().and_then(|id| project.system(*id)));
            let style = self.style(&format!("system {}", system.map_or("Generic", |s| s.name.as_str())), color, 0.0);
            self.styled(item, style);
            let shape = self.shape_of_type(vec![item], None, "Tessellation");
            let origin = DVec3::new(v.point.x, v.point.y, v.point.z - level_z);
            let placement = self.local_placement(Some(storey), Frame::at(origin));
            let mut attrs = self.element_args(e, placement, shape);
            attrs.push(Value::Enum(valve_type(v.kind)));
            let product = self.w.add("IFCVALVE", attrs);
            self.products.insert(e.id, product);
            self.register(e, product);
        }
    }

    /// Fittings where pipes and conduits meet: a socket (a short circular
    /// extrusion) along each branch, placed at the node; one type object per
    /// kind of fitting. Returns the written fittings with their system.
    fn write_fittings(&mut self) -> Vec<(Option<cc_core::SystemId>, Id)> {
        use cc_geom::mep_net::FittingKind as K;
        let geom = self.geom;
        let n = Value::Null;
        let mut written = Vec::new();
        let mut typed: BTreeMap<(&'static str, &'static str), Vec<Id>> = BTreeMap::new();
        let project = self.project;
        // Catalog fittings: one type per series row (its name and kind).
        let mut rows: BTreeMap<(cc_core::PipeSeriesId, usize), (String, &'static str, Vec<Id>)> = BTreeMap::new();
        for (i, f) in geom.mep.fittings.iter().enumerate() {
            let Some(storey) = self.storey_placement(f.level) else { continue };
            let level_z = self.project.level_elevation(f.level);
            if let Some(m) = f.catalog.as_ref().filter(|m| !m.pieces.is_empty())
                && let Some(series) = project.pipe_series.get(&m.series)
            {
                for (k, piece) in m.pieces.iter().enumerate() {
                    let Some(row) = series.fittings.get(piece.row) else { continue };
                    let items: Vec<Id> = piece
                        .bodies
                        .iter()
                        .filter_map(|b| {
                            let dir = (b.b - b.a).try_normalize()?;
                            let depth = b.a.distance(b.b);
                            let frame = Frame { origin: b.a - piece.at, x: dir.any_orthonormal_vector(), z: dir };
                            let position = self.placement3(frame);
                            let profile = self.w.add(
                                "IFCCIRCLEPROFILEDEF",
                                args![Value::Enum("AREA"), Value::Null, Value::Null, b.radius],
                            );
                            (b.radius > 0.0 && depth > 1e-9).then(|| {
                                self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, depth])
                            })
                        })
                        .collect();
                    if items.is_empty() {
                        continue;
                    }
                    let color = f.system.and_then(|s| self.project.system(s)).map_or([128, 128, 128], |s| s.color());
                    let style_name =
                        f.system.and_then(|s| self.project.system(s)).map_or("Generic", |s| s.name.as_str());
                    let style = self.style(&format!("system {style_name}"), color, 0.0);
                    for &item in &items {
                        self.styled(item, style);
                    }
                    let shape = self.shape(items, None);
                    let at = piece.at;
                    let placement =
                        self.local_placement(Some(storey), Frame::at(DVec3::new(at.x, at.y, at.z - level_z)));
                    let name = cc_geom::fitting_catalog::fitting_name(
                        cc_geom::fitting_catalog::english_word(row.kind),
                        row,
                        series,
                    );
                    let kind = pipe_fitting_type(row.kind);
                    let gid = self.guid(&format!("fitting-{i}-{}-{k}", f.node));
                    let product = self.w.add(
                        "IFCPIPEFITTING",
                        args![
                            gid,
                            n.clone(),
                            name.as_str(),
                            n.clone(),
                            n.clone(),
                            placement,
                            shape,
                            n.clone(),
                            Value::Enum(kind)
                        ],
                    );
                    rows.entry((m.series, piece.row)).or_insert_with(|| (name, kind, Vec::new())).2.push(product);
                    self.contained.entry(f.level).or_default().push(product);
                    written.push((f.system, product));
                }
                continue;
            }
            let pipe = f.category == cc_core::Category::Pipe;
            let conductor = f.category == cc_core::Category::LightningConductor;
            let (entity, kind, name) = match (pipe, f.kind) {
                // Lightning conductors meet in clamps: connectors, junctions where they branch.
                (_, K::Tee | K::Wye | K::Cross) if conductor => ("IFCCABLEFITTING", "JUNCTION", "Junction"),
                _ if conductor => ("IFCCABLEFITTING", "CONNECTOR", "Connector"),
                (true, K::Elbow { .. }) => ("IFCPIPEFITTING", "BEND", "Elbow"),
                (true, K::Tee | K::Wye | K::Cross) => ("IFCPIPEFITTING", "JUNCTION", "Junction"),
                (true, K::Coupling) => ("IFCPIPEFITTING", "CONNECTOR", "Coupling"),
                (true, K::Reducer) => ("IFCPIPEFITTING", "TRANSITION", "Reducer"),
                (false, K::Elbow { .. }) => ("IFCCABLECARRIERFITTING", "BEND", "Bend"),
                (false, K::Tee | K::Wye) => ("IFCCABLECARRIERFITTING", "TEE", "Tee"),
                (false, K::Cross) => ("IFCCABLECARRIERFITTING", "CROSS", "Cross"),
                (false, K::Reducer) => ("IFCCABLECARRIERFITTING", "REDUCER", "Reducer"),
                (false, K::Coupling) => ("IFCCABLECARRIERFITTING", "NOTDEFINED", "Coupling"),
            };
            // Cable tray fittings: the channel of the first run, half its width along each branch.
            let tray = f.runs.first().and_then(|r| geom.segments.get(r)).and_then(|g| g.tray);
            let items: Vec<Id> = f
                .branches
                .iter()
                .filter_map(|&(dir, d)| {
                    if let Some(t) = tray {
                        let (side, _) = cc_geom::mep::section_frame(dir);
                        let position = self.placement3(Frame { origin: DVec3::ZERO, x: side, z: dir });
                        let profile = cc_geom::mep::tray_profile(cc_geom::TraySection { width: d, ..t });
                        return (d > 0.0).then(|| self.extrude_polygon(&profile, position, self.dir_z, d * 0.5));
                    }
                    let x = dir.any_orthonormal_vector();
                    let position = self.placement3(Frame { origin: DVec3::ZERO, x, z: dir });
                    let radius = d * 0.6;
                    (radius > 0.0).then(|| {
                        let profile = self
                            .w
                            .add("IFCCIRCLEPROFILEDEF", args![Value::Enum("AREA"), Value::Null, Value::Null, radius]);
                        self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, d * 0.8])
                    })
                })
                .collect();
            if items.is_empty() {
                continue;
            }
            let color = f.system.and_then(|s| self.project.system(s)).map_or([128, 128, 128], |s| s.color());
            let style_name = f.system.and_then(|s| self.project.system(s)).map_or("Generic", |s| s.name.as_str());
            let style = self.style(&format!("system {style_name}"), color, 0.0);
            for &item in &items {
                self.styled(item, style);
            }
            let shape = self.shape(items, None);
            let origin = DVec3::new(f.point.x, f.point.y, f.point.z - level_z);
            let placement = self.local_placement(Some(storey), Frame::at(origin));
            let gid = self.guid(&format!("fitting-{i}-{}", f.node));
            let product = self.w.add(
                entity,
                args![gid, n.clone(), name, n.clone(), n.clone(), placement, shape, n.clone(), Value::Enum(kind)],
            );
            typed.entry((entity, kind)).or_default().push(product);
            self.contained.entry(f.level).or_default().push(product);
            written.push((f.system, product));
        }
        for ((entity, kind), objects) in typed {
            let type_entity = match entity {
                "IFCPIPEFITTING" => "IFCPIPEFITTINGTYPE",
                "IFCCABLEFITTING" => "IFCCABLEFITTINGTYPE",
                _ => "IFCCABLECARRIERFITTINGTYPE",
            };
            let gid = self.guid(&format!("fitting-type-{entity}-{kind}"));
            let name = format!("{} {}", crate::schema::display_name(entity), kind.to_lowercase());
            let ty = self.w.add(
                type_entity,
                args![
                    gid,
                    n.clone(),
                    name.as_str(),
                    n.clone(),
                    n.clone(),
                    n.clone(),
                    n.clone(),
                    n.clone(),
                    n.clone(),
                    Value::Enum(kind)
                ],
            );
            let gid = self.guid(&format!("fitting-deftype-{entity}-{kind}"));
            self.w.add("IFCRELDEFINESBYTYPE", args![gid, n.clone(), n.clone(), n.clone(), objects, ty]);
        }
        for ((series, row), (name, kind, objects)) in rows {
            let gid = self.guid(&format!("fitting-row-type-{}-{row}", series.0));
            let ty = self.w.add(
                "IFCPIPEFITTINGTYPE",
                args![
                    gid,
                    n.clone(),
                    name.as_str(),
                    n.clone(),
                    n.clone(),
                    n.clone(),
                    n.clone(),
                    n.clone(),
                    n.clone(),
                    Value::Enum(kind)
                ],
            );
            let gid = self.guid(&format!("fitting-row-deftype-{}-{row}", series.0));
            self.w.add("IFCRELDEFINESBYTYPE", args![gid, n.clone(), n.clone(), n.clone(), objects, ty]);
        }
        written
    }

    /// Plumbing systems and electrical circuits grouping their written members.
    fn write_systems(&mut self, fittings: &[(Option<cc_core::SystemId>, Id)]) {
        let project = self.project;
        let n = Value::Null;
        for (id, system) in &project.systems {
            let mut members: Vec<Id> =
                project.system_members(*id).filter_map(|e| self.products.get(&e.id).copied()).collect();
            // Valves belong to their pipe's system.
            members.extend(
                project
                    .system_members(*id)
                    .flat_map(|e| project.valves_of(e.id))
                    .filter_map(|(v, _)| self.products.get(&v.id).copied()),
            );
            members.extend(fittings.iter().filter(|(s, _)| *s == Some(*id)).map(|(_, p)| *p));
            if let Some(panel) = system.panel.and_then(|p| self.products.get(&p).copied()) {
                members.insert(0, panel);
            }
            if members.is_empty() {
                continue;
            }
            use cc_core::SystemKind as K;
            let (entity, kind) = match system.kind {
                K::ColdWater => ("IFCDISTRIBUTIONSYSTEM", "DOMESTICCOLDWATER"),
                K::HotWater => ("IFCDISTRIBUTIONSYSTEM", "DOMESTICHOTWATER"),
                K::Sanitary => ("IFCDISTRIBUTIONSYSTEM", "SEWAGE"),
                K::Vent => ("IFCDISTRIBUTIONSYSTEM", "VENT"),
                K::Rainwater => ("IFCDISTRIBUTIONSYSTEM", "RAINWATER"),
                K::Power => ("IFCDISTRIBUTIONCIRCUIT", "ELECTRICAL"),
                K::Lighting => ("IFCDISTRIBUTIONCIRCUIT", "LIGHTING"),
                K::Data => ("IFCDISTRIBUTIONSYSTEM", "DATA"),
                K::Lightning => ("IFCDISTRIBUTIONSYSTEM", "LIGHTNINGPROTECTION"),
            };
            let gid = self.guid(&format!("system-{id}"));
            let group = self.w.add(
                entity,
                args![
                    gid,
                    n.clone(),
                    system.name.as_str(),
                    n.clone(),
                    n.clone(),
                    opt_str(&system.code),
                    Value::Enum(kind)
                ],
            );
            let gid = self.guid(&format!("system-rel-{id}"));
            self.w.add("IFCRELASSIGNSTOGROUP", args![gid, n.clone(), n.clone(), n.clone(), members, n.clone(), group]);
        }
    }

    // --- Materials and types ---

    fn material(&mut self, name: &str) -> Id {
        if let Some(&id) = self.materials.get(name) {
            return id;
        }
        let id = self.w.add("IFCMATERIAL", args![name, Value::Null, Value::Null]);
        self.materials.insert(name.to_string(), id);
        id
    }

    /// Layer set of a layered type, or `None` for single-material types.
    fn layer_set(&mut self, type_id: ElementTypeId) -> Option<Id> {
        if let Some(&id) = self.layer_sets.get(&type_id) {
            return Some(id);
        }
        let ty = self.project.element_type(type_id)?;
        if ty.layers().is_empty() {
            return None;
        }
        let (name, layers) = (ty.name.clone(), ty.layers().to_vec());
        let layers: Vec<Id> = layers
            .iter()
            .map(|l| {
                let m = self.material(&l.material);
                let n = Value::Null;
                self.w.add("IFCMATERIALLAYER", args![m, l.thickness, n.clone(), n.clone(), n.clone(), n.clone(), n])
            })
            .collect();
        let id = self.w.add("IFCMATERIALLAYERSET", args![layers, name, Value::Null]);
        self.layer_sets.insert(type_id, id);
        Some(id)
    }

    /// Assign the layer set of `type_id` to `product`, with layers running in
    /// the negative `direction` from `offset` (one usage shared per type).
    fn layer_usage(&mut self, type_id: ElementTypeId, product: Id, direction: &'static str, offset: f64) {
        let Some(set) = self.layer_set(type_id) else { return };
        let usage = match self.layer_usages.get(&type_id) {
            Some(&usage) => usage,
            None => {
                let args = args![set, Value::Enum(direction), Value::Enum("NEGATIVE"), offset, Value::Null];
                let usage = self.w.add("IFCMATERIALLAYERSETUSAGE", args);
                self.layer_usages.insert(type_id, usage);
                usage
            }
        };
        self.usage_objects
            .entry(usage)
            .or_insert_with(|| (format!("mat-usage-layer-{type_id}"), Vec::new()))
            .1
            .push(product);
    }

    /// The IFC type object for `type_id`, created with its material on first use.
    fn element_type(&mut self, type_id: ElementTypeId) -> Option<Id> {
        if let Some(&id) = self.types.get(&type_id) {
            return Some(id);
        }
        let ty = self.project.element_type(type_id)?.clone();
        let gid = self.guid_of(ty.uid, &format!("type-{type_id}"));
        let n = Value::Null;
        let description = opt_str(&ty.info.description);
        let mut base =
            args![gid, n.clone(), ty.name.as_str(), description, n.clone(), n.clone(), n.clone(), n.clone(), n.clone()];
        // A wall type whose layers have extents of their own carries them in its property
        // sets ([`WALL_LAYERS_PSET`]), so files of this program round-trip.
        if let TypeData::Wall { layers, curtain: None, .. } = &ty.data
            && cc_core::layer_extent::any(layers)
            && let Some(slot) = base.get_mut(5)
        {
            let extents: Vec<cc_core::layer_extent::Extent> =
                layers.iter().map(cc_core::layer_extent::Extent::of).collect();
            let text = Value::Typed("IFCTEXT", Box::new(cc_core::curtain::to_text(&extents).into()));
            let prop = self.w.add("IFCPROPERTYSINGLEVALUE", args!["Extents", n.clone(), text, n.clone()]);
            let gid = self.guid(&format!("pset-wall-layers-type-{type_id}"));
            let set = self.w.add("IFCPROPERTYSET", args![gid, n.clone(), WALL_LAYERS_PSET, n.clone(), vec![prop]]);
            *slot = Value::List(vec![Value::Ref(set)]);
        }
        let (entity, extra): (&str, Vec<Value>) = match ty.data {
            // Rooms, grids, dimensions, texts, detail lines, regions, level marks,
            // imported drawings, masses, shafts, steel buildings, trusses, pads and property lines have no IFC type object.
            TypeData::Room {}
            | TypeData::RoomSeparator {}
            | TypeData::PropertyLine {}
            | TypeData::Grid { .. }
            | TypeData::Dimension { .. }
            | TypeData::Text { .. }
            | TypeData::LevelMark { .. }
            | TypeData::BarTag { .. }
            | TypeData::Tag { .. }
            | TypeData::ViewMark { .. }
            | TypeData::LevelHead { .. }
            | TypeData::CadImport {}
            | TypeData::DetailLine {}
            | TypeData::FilledRegion { .. }
            | TypeData::MaskingRegion {}
            | TypeData::Mass { .. }
            | TypeData::Shaft {}
            | TypeData::InteriorMarker {}
            | TypeData::SteelBuilding {}
            | TypeData::Truss {}
            | TypeData::Bracing {}
            | TypeData::Connection {}
            | TypeData::WallFraming {}
            | TypeData::Pad { .. } => {
                return None;
            }
            TypeData::Component { ref def, .. } => {
                let class = component_class(def);
                // Classes whose schema type object is abstract go untyped.
                let (entity, layout) = class.type_entity?;
                let sets: Vec<Id> = def
                    .ifc
                    .iter()
                    .flat_map(|ifc| ifc.properties.iter().enumerate())
                    .filter_map(|(i, set)| self.imported_set(&format!("imported-type-{type_id}-{i}"), set))
                    .collect();
                if !sets.is_empty() {
                    base[5] = Value::List(sets.into_iter().map(Value::Ref).collect());
                }
                let predefined = class.predefined_value();
                if matches!(&predefined, Value::EnumName(p) if p == "USERDEFINED") {
                    base[8] = Value::Str(class.object_type.clone());
                }
                // A native window's panels: how each opens, in the type's property sets.
                let operation = (layout == TypeLayout::Window && def.ifc.is_none() && def.opening.is_some())
                    .then(|| def.opening.as_ref().map(|o| o.operation).unwrap_or_default());
                if let Some(op) = operation {
                    let mut sets: Vec<Value> = match std::mem::replace(&mut base[5], Value::Null) {
                        Value::List(sets) => sets,
                        _ => Vec::new(),
                    };
                    for (i, (operation, position)) in op.ifc_panels().iter().enumerate() {
                        let gid = self.guid(&format!("window-panel-{type_id}-{i}"));
                        let args = args![
                            gid,
                            Value::Null,
                            format!("Panel {}", i + 1),
                            Value::Null,
                            Value::Enum(operation),
                            Value::Enum(position),
                            Value::Null,
                            Value::Null,
                            Value::Null
                        ];
                        sets.push(Value::Ref(self.w.add("IFCWINDOWPANELPROPERTIES", args)));
                    }
                    base[5] = Value::List(sets);
                }
                // A native door's leaves: how they swing, on the type and as panel properties.
                let door = (layout == TypeLayout::Door && def.ifc.is_none())
                    .then(|| def.opening.as_ref().map(|o| o.door_operation))
                    .flatten();
                if let Some(op) = door {
                    let mut sets: Vec<Value> = match std::mem::replace(&mut base[5], Value::Null) {
                        Value::List(sets) => sets,
                        _ => Vec::new(),
                    };
                    for (i, (position, share)) in op.ifc_panels().iter().enumerate() {
                        let gid = self.guid(&format!("door-panel-{type_id}-{i}"));
                        let args = args![
                            gid,
                            Value::Null,
                            format!("Panel {}", i + 1),
                            Value::Null,
                            Value::Null,
                            Value::Enum("SWINGING"),
                            *share,
                            Value::Enum(position),
                            Value::Null
                        ];
                        sets.push(Value::Ref(self.w.add("IFCDOORPANELPROPERTIES", args)));
                    }
                    base[5] = Value::List(sets);
                }
                let door_operation = Value::Enum(door.map_or("NOTDEFINED", |op| op.ifc_operation()));
                let partitioning = Value::Enum(operation.map_or("NOTDEFINED", |op| op.ifc_partitioning()));
                let extra = match layout {
                    TypeLayout::Predefined => vec![predefined],
                    TypeLayout::Plain => Vec::new(),
                    // Furniture types also state where they are assembled.
                    TypeLayout::Furniture => vec![Value::Enum("NOTDEFINED"), predefined],
                    TypeLayout::Door => vec![predefined, door_operation, Value::Null, Value::Null],
                    TypeLayout::Window => vec![predefined, partitioning, Value::Null, Value::Null],
                };
                (entity, extra)
            }
            TypeData::Pipe { .. } => ("IFCPIPESEGMENTTYPE", args![Value::Enum("RIGIDSEGMENT")]),
            TypeData::Conduit { .. } => ("IFCCABLECARRIERSEGMENTTYPE", args![Value::Enum("CONDUITSEGMENT")]),
            TypeData::CableTray { .. } => ("IFCCABLECARRIERSEGMENTTYPE", args![Value::Enum("CABLETRAYSEGMENT")]),
            TypeData::LightningConductor { .. } => ("IFCCABLESEGMENTTYPE", args![Value::Enum("CONDUCTORSEGMENT")]),
            TypeData::Valve { kind, .. } => ("IFCVALVETYPE", args![Value::Enum(valve_type(kind))]),
            TypeData::Column { .. } => ("IFCCOLUMNTYPE", args![Value::Enum("COLUMN")]),
            TypeData::Beam { .. } => ("IFCBEAMTYPE", args![Value::Enum("BEAM")]),
            TypeData::Rebar { diameter, .. } => {
                let area = std::f64::consts::PI * diameter * diameter / 4.0;
                let n = Value::Null;
                (
                    "IFCREINFORCINGBARTYPE",
                    args![Value::Enum("NOTDEFINED"), diameter, area, n.clone(), n.clone(), n.clone(), n],
                )
            }
            TypeData::Foundation { kind: cc_core::FoundationKind::Pad, .. } => {
                ("IFCFOOTINGTYPE", args![Value::Enum("PAD_FOOTING")])
            }
            TypeData::Foundation { kind: cc_core::FoundationKind::PileCap, .. } => {
                ("IFCFOOTINGTYPE", args![Value::Enum("PILE_CAP")])
            }
            TypeData::Pile { kind, .. } => {
                let (predefined, _, object_type) = pile_ifc(kind);
                if let (Some(object_type), Some(slot)) = (object_type, base.get_mut(8)) {
                    *slot = Value::Str(object_type.to_string());
                }
                ("IFCPILETYPE", args![Value::Enum(predefined)])
            }
            TypeData::Foundation { kind: cc_core::FoundationKind::Strip, .. } => {
                ("IFCFOOTINGTYPE", args![Value::Enum("STRIP_FOOTING")])
            }
            TypeData::Foundation { kind: cc_core::FoundationKind::Slab, .. } => {
                ("IFCSLABTYPE", args![Value::Enum("BASESLAB")])
            }
            TypeData::Stair { .. } => ("IFCSTAIRTYPE", args![Value::Enum("STRAIGHT_RUN_STAIR")]),
            TypeData::Ramp { .. } => ("IFCRAMPTYPE", args![Value::Enum("NOTDEFINED")]),
            TypeData::Railing { .. } => ("IFCRAILINGTYPE", args![Value::Enum("GUARDRAIL")]),
            TypeData::Wall { curtain: Some(_), .. } => ("IFCCURTAINWALLTYPE", args![Value::Enum("NOTDEFINED")]),
            TypeData::Wall { .. } => ("IFCWALLTYPE", args![Value::Enum("STANDARD")]),
            TypeData::Floor { .. } => ("IFCSLABTYPE", args![Value::Enum("FLOOR")]),
            TypeData::Ceiling { .. } => ("IFCCOVERINGTYPE", args![Value::Enum("CEILING")]),
            TypeData::Sweep { .. } => ("IFCCOVERINGTYPE", args![Value::Enum("MOLDING")]),
            TypeData::Roof { .. } => ("IFCROOFTYPE", args![Value::Enum("NOTDEFINED")]),
            TypeData::Topography { .. } => ("IFCGEOGRAPHICELEMENTTYPE", args![Value::Enum("TERRAIN")]),
            TypeData::Door { .. } => {
                ("IFCDOORTYPE", args![Value::Enum("DOOR"), Value::Enum("NOTDEFINED"), Value::Null, Value::Null])
            }
            TypeData::Window { .. } => {
                ("IFCWINDOWTYPE", args![Value::Enum("WINDOW"), Value::Enum("SINGLE_PANEL"), Value::Null, Value::Null])
            }
        };
        // A size of a pipe series carries the series and the size ([`PIPE_SERIES_PSET`]); a
        // type object holds its property sets itself.
        let project = self.project;
        if let Some((series, row)) = project.pipe_row(&ty.data) {
            let label = |s: &str| Value::Typed("IFCLABEL", Box::new(s.into()));
            let length = |v: f64| Value::Typed("IFCPOSITIVELENGTHMEASURE", Box::new(Value::Real(v)));
            let mut props = vec![("Code", label(&series.code)), ("Size", label(&row.size))];
            if !series.standard.is_empty() {
                props.push(("Standard", label(&series.standard)));
            }
            props.extend([
                ("OutsideDiameter", length(row.de)),
                ("InsideDiameter", length(row.di)),
                ("WallThickness", length(row.e)),
            ]);
            if !series.pressure.is_empty() {
                props.push(("Pressure", label(&series.pressure)));
            }
            let props: Vec<Id> = props
                .into_iter()
                .map(|(name, value)| self.w.add("IFCPROPERTYSINGLEVALUE", args![name, n.clone(), value, n.clone()]))
                .collect();
            let gid = self.guid(&format!("pset-pipe-series-{type_id}"));
            let set = self.w.add("IFCPROPERTYSET", args![gid, n.clone(), PIPE_SERIES_PSET, n.clone(), props]);
            if let Some(slot) = base.get_mut(5) {
                match slot {
                    Value::List(sets) => sets.push(Value::Ref(set)),
                    other => *other = Value::List(vec![Value::Ref(set)]),
                }
            }
        }
        let id = self.w.add(entity, base.into_iter().chain(extra).collect());
        self.types.insert(type_id, id);
        let info = &ty.info;
        let label = |s: &str| Value::Typed("IFCLABEL", Box::new(s.into()));
        let manufacturer: Vec<(&str, Value)> = [("Manufacturer", &info.manufacturer), ("ModelLabel", &info.model)]
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k, label(v)))
            .collect();
        self.property_set(&format!("mfr-{type_id}"), "Pset_ManufacturerTypeInformation", vec![id], manufacturer);
        let material = match &ty.data {
            TypeData::Door { material, .. }
            | TypeData::Window { material, .. }
            | TypeData::Ceiling { material, .. }
            | TypeData::Foundation { material, .. }
            | TypeData::Pipe { material, .. }
            | TypeData::Conduit { material, .. }
            | TypeData::Rebar { material, .. }
            | TypeData::Pile { material, .. }
            | TypeData::Topography { material, .. } => Some(self.material(material)),
            TypeData::CableTray { material, .. }
            | TypeData::Valve { material, .. }
            | TypeData::LightningConductor { material, .. }
                if !material.is_empty() =>
            {
                Some(self.material(material))
            }
            TypeData::CableTray { .. } | TypeData::Valve { .. } | TypeData::LightningConductor { .. } => None,
            TypeData::Component { def, .. } if !def.main_material().is_empty() => {
                Some(self.material(def.main_material()))
            }
            TypeData::Component { .. } => None,
            // A type whose section fails keeps its plain material.
            TypeData::Column { .. } | TypeData::Beam { .. } => self.profile_set(type_id).or_else(|| {
                let m = ty.main_material();
                (!m.is_empty()).then(|| self.material(m))
            }),
            _ => self.layer_set(type_id),
        };
        if let Some(m) = material {
            self.associate_material(&format!("mat-type-{type_id}"), vec![id], m);
        }
        Some(id)
    }

    fn associate_material(&mut self, tag: &str, objects: Vec<Id>, material: Id) {
        let gid = self.guid(tag);
        self.w.add("IFCRELASSOCIATESMATERIAL", args![gid, Value::Null, Value::Null, Value::Null, objects, material]);
    }

    /// Register `product` as an occurrence of its element's type and as contained in its level.
    fn register(&mut self, e: &Element, product: Id) {
        if self.element_type(e.type_id).is_some() {
            self.typed.entry(e.type_id).or_default().push(product);
        }
        self.contained.entry(e.level).or_default().push(product);
    }

    /// Common leading attributes of an element occurrence.
    fn element_args(&self, e: &Element, placement: Id, shape: Id) -> Vec<Value> {
        let gid = self.guid_of(e.uid, &format!("element-{}", e.id));
        let name = self.project.type_name(e.type_id);
        args![gid, Value::Null, name, opt_str(&e.comments), Value::Null, placement, shape, opt_str(&e.mark)]
    }

    fn quantities(&mut self, e: &Element, set_name: &str, quantities: &[(&str, Quantity)]) {
        let qs: Vec<Id> = quantities
            .iter()
            .map(|&(name, q)| {
                let (entity, value) = match q {
                    Quantity::Length(v) => ("IFCQUANTITYLENGTH", v),
                    Quantity::Area(v) => ("IFCQUANTITYAREA", v),
                    Quantity::Volume(v) => ("IFCQUANTITYVOLUME", v),
                };
                self.w.add(entity, args![name, Value::Null, Value::Null, value, Value::Null])
            })
            .collect();
        let gid = self.guid(&format!("qto-{}", e.id));
        let n = Value::Null;
        let set = self.w.add("IFCELEMENTQUANTITY", args![gid, n.clone(), set_name, n.clone(), n, qs]);
        let product = self.products.get(&e.id).copied();
        if let Some(product) = product {
            let gid = self.guid(&format!("qto-rel-{}", e.id));
            self.w.add(
                "IFCRELDEFINESBYPROPERTIES",
                args![gid, Value::Null, Value::Null, Value::Null, vec![product], set],
            );
        }
    }

    // --- Elements ---

    fn storey_placement(&self, level: LevelId) -> Option<Id> {
        self.storeys.get(&level).map(|s| s.1)
    }

    /// `body` (in a wall's placement) cut by the vertical plane through the
    /// plan points `left` and `right` of a mitered end, keeping the side away
    /// from `outward` along the wall (-1 at its start, 1 at its end).
    fn clip_end(&mut self, body: Id, left: DVec2, right: DVec2, outward: f64) -> Id {
        let along = (left - right).try_normalize().unwrap_or(DVec2::Y);
        let mut normal = along.perp();
        if normal.x * outward < 0.0 {
            normal = -normal;
        }
        let plane = self.placement3(Frame { origin: right.extend(0.0), x: along.extend(0.0), z: normal.extend(0.0) });
        let surface = self.w.add("IFCPLANE", args![plane]);
        // Its material on the side the normal points to: outside the wall.
        let half = self.w.add("IFCHALFSPACESOLID", args![surface, false]);
        self.w.add("IFCBOOLEANCLIPPINGRESULT", args![Value::Enum("DIFFERENCE"), body, half])
    }

    /// The half spaces that cut an attached wall's body down to its top
    /// (see [`top_cuts`]), in the wall's placement: a plane through each
    /// stretch of the top, level across the wall, its material above; one
    /// that would cut the wall elsewhere too is bounded to its stretch.
    fn top_half_spaces(&mut self, g: &WallGeom) -> Vec<Id> {
        let cuts = top_cuts(g);
        // Where the top starts and ends (a mitered end's far corner).
        let (first, last) = match (g.top_profile.first(), g.top_profile.last()) {
            (Some(a), Some(b)) if !cuts.is_empty() => (a.0, b.1),
            _ => return Vec::new(),
        };
        let mut out = Vec::with_capacity(cuts.len());
        for cut in cuts {
            let slope = cut.slope();
            let along = DVec3::new(1.0, 0.0, slope).normalize();
            let up = DVec3::new(-slope, 0.0, 1.0).normalize();
            let frame = Frame { origin: DVec3::new(cut.u0, 0.0, cut.z0 - g.base_z), x: along, z: up };
            let plane = self.placement3(frame);
            let surface = self.w.add("IFCPLANE", args![plane]);
            // Its material on the side the normal points to: above the top.
            let half = if cut.bounded {
                // Past the wall's ends and faces, so nothing is left at its edges.
                let reach = g.half + 1.0;
                let lo = if cut.u0 <= first + 1e-9 { cut.u0 - reach } else { cut.u0 };
                let hi = if cut.u1 >= last - 1e-9 { cut.u1 + reach } else { cut.u1 };
                let rect =
                    [DVec2::new(lo, -reach), DVec2::new(hi, -reach), DVec2::new(hi, reach), DVec2::new(lo, reach)];
                let boundary = self.polyline(&rect);
                self.w.add("IFCPOLYGONALBOUNDEDHALFSPACE", args![surface, false, self.identity, boundary])
            } else {
                self.w.add("IFCHALFSPACESOLID", args![surface, false])
            };
            out.push(half);
        }
        out
    }

    /// `body` less each of the half spaces `cuts`, nested.
    fn clip_by(&mut self, body: Id, cuts: &[Id]) -> Id {
        cuts.iter().fold(body, |body, &half| {
            self.w.add("IFCBOOLEANCLIPPINGRESULT", args![Value::Enum("DIFFERENCE"), body, half])
        })
    }

    fn write_wall(&mut self, id: ElementId) {
        let project = self.project;
        let Some(e) = project.element(id) else { return };
        let Some(wall) = e.as_wall() else { return };
        let geom = self.geom;
        let Some(g) = geom.walls.get(&id) else { return };
        let Some(storey) = self.storey_placement(e.level) else { return };
        let level_z = project.level_elevation(e.level);
        let placement = self.local_placement(
            Some(storey),
            Frame::horizontal(DVec3::new(g.origin.x, g.origin.y, g.base_z - level_z), g.dir),
        );
        if let Some(c) = &g.curtain {
            self.write_curtain_wall(e, wall, g, c, placement, storey, level_z);
            return;
        }
        // A spline wall: no sweep describes it, so its body is a closed shell of facets (its
        // chords, both ends capped) in the storey's frame, with no axis; its layers are its
        // type's material layer set. So is a slanted wall's: its upright body sheared, the
        // openings already through it.
        if g.spline.is_some() || g.slant != 0.0 {
            let placement = self.local_placement(Some(storey), Frame::at(DVec3::ZERO));
            let mut closed = g.clone();
            closed.start_joined = false;
            closed.end_joined = false;
            closed.face_gaps.clear();
            // Each face wound counter-clockwise seen from outside, as a shell's faces are.
            let mut faces = closed.to_solid([0; 3]).faces;
            for f in &mut faces {
                let around = (0..f.verts.len())
                    .fold(DVec3::ZERO, |sum, i| sum + f.verts[i].cross(f.verts[(i + 1) % f.verts.len()]));
                if around.dot(f.normal) < 0.0 {
                    f.verts.reverse();
                }
            }
            let body = self.faceted_brep(&faces, level_z);
            if let Some(ty) = project.element_type(e.type_id) {
                let style = self.material_style(ty.main_material());
                self.styled(body, style);
            }
            let shape = self.shape_of_type(vec![body], None, "Brep");
            let mut attrs = self.element_args(e, placement, shape);
            attrs.push(Value::Enum("NOTDEFINED"));
            let product = self.w.add("IFCWALL", attrs);
            self.products.insert(e.id, product);
            self.register(e, product);
            self.write_wall_rest(e, wall, g, placement, product);
            return;
        }

        // Swept solids, or clipped where a profiled wall meets another in a mitered end or
        // where an attached wall's top follows what it is attached to.
        let mut kind = "SweptSolid";
        let top = self.top_half_spaces(g);
        if !top.is_empty() {
            kind = "Clipping";
        }
        // Layers with extents of their own: one item per layer, each in its material.
        let layered = if g.is_banded() { self.layer_bodies(g, &top, &mut kind) } else { Vec::new() };
        let (bodies, axis) = if !layered.is_empty() {
            (layered, self.wall_axis(g))
        } else {
            let (body, axis) = self.wall_body(e, g, &top, &mut kind);
            (vec![body], axis)
        };
        let shape = self.shape_of_type(bodies, Some(axis), kind);
        let mut attrs = self.element_args(e, placement, shape);
        attrs.push(Value::Enum("STANDARD"));
        let product = self.w.add("IFCWALL", attrs);
        self.products.insert(e.id, product);
        self.register(e, product);
        self.write_wall_rest(e, wall, g, placement, product);
    }

    /// The body of a wall whose layers span it whole, in its main
    /// material, and its axis; cut by the half spaces `top` (an attached
    /// wall's, see [`Self::top_half_spaces`]).
    fn wall_body(&mut self, e: &Element, g: &WallGeom, top: &[Id], kind: &mut &'static str) -> (Id, Id) {
        let project = self.project;
        let h = g.half;
        // A wall with an elevation profile: the outline swept across the wall, clipped at mitered ends.
        let (body, axis) = if let Some(outline) = g.profile_outline().filter(|_| g.arc.is_none()) {
            let pts: Vec<DVec2> = outline.iter().map(|p| DVec2::new(p.x, p.y - g.base_z)).collect();
            // The outline's plane is the wall's axis plane (x along the wall, y up), swept from its left face to its right.
            let position = self.placement3(Frame { origin: DVec3::new(0.0, h, 0.0), x: DVec3::X, z: -DVec3::Y });
            let mut body = self.extrude_polygon(&pts, position, self.dir_z, 2.0 * h);
            let (u0, u1) = (pts.first().map_or(0.0, |p| p.x), pts.iter().map(|p| p.x).fold(f64::MIN, f64::max));
            for ((ul, ur), end, outward) in [(g.start_ext, u0, -1.0), (g.end_ext, u1, 1.0)] {
                if (ul - end).abs() < 1e-9 && (ur - end).abs() < 1e-9 {
                    continue;
                }
                body = self.clip_end(body, DVec2::new(ul, h), DVec2::new(ur, -h), outward);
                *kind = "Clipping";
            }
            let axis_start = self.origin2;
            let axis_end = self.point2(DVec2::new(g.length, 0.0));
            (body, self.w.add("IFCPOLYLINE", args![vec![axis_start, axis_end]]))
        } else if let Some(arc) = g.arc {
            // An arc wall: its outline of arcs and lines extruded, its axis a trimmed circle.
            let left = (g.start_ext.0, g.end_ext.0);
            let right = (g.start_ext.1, g.end_ext.1);
            let profile = self.wall_outline_profile(g, left, right, (h, -h));
            let depth = g.top_z - g.base_z;
            let body = self.w.add("IFCEXTRUDEDAREASOLID", args![profile, self.identity, self.dir_z, depth]);
            let center = self.point2(wall_local(g, arc.center));
            let position = self.w.add("IFCAXIS2PLACEMENT2D", args![center, Value::Null]);
            let circle = self.w.add("IFCCIRCLE", args![position, arc.radius]);
            let end = self.point2(wall_local(g, g.world(g.length, 0.0)));
            let sense = arc.sweep >= 0.0;
            let axis = self
                .w
                .add("IFCTRIMMEDCURVE", args![circle, vec![self.origin2], vec![end], sense, Value::Enum("CARTESIAN")]);
            (body, axis)
        } else {
            // With the tip an end carries at a junction of walls, in outline order.
            let mut profile = vec![DVec2::new(g.start_ext.1, -h), DVec2::new(g.end_ext.1, -h)];
            profile.extend(&g.end_tip);
            profile.extend([DVec2::new(g.end_ext.0, h), DVec2::new(g.start_ext.0, h)]);
            profile.extend(&g.start_tip);
            let body = self.extrude_polygon(&profile, self.identity, self.dir_z, g.top_z - g.base_z);
            let axis_start = self.origin2;
            let axis_end = self.point2(DVec2::new(g.length, 0.0));
            (body, self.w.add("IFCPOLYLINE", args![vec![axis_start, axis_end]]))
        };
        let body = self.clip_by(body, top);
        if let Some(ty) = project.element_type(e.type_id) {
            let style = self.material_style(ty.main_material());
            self.styled(body, style);
        }
        (body, axis)
    }

    /// A wall's axis: its body centerline from its start, a polyline or a trimmed circle.
    fn wall_axis(&mut self, g: &WallGeom) -> Id {
        match g.arc {
            Some(arc) => {
                let center = self.point2(wall_local(g, arc.center));
                let position = self.w.add("IFCAXIS2PLACEMENT2D", args![center, Value::Null]);
                let circle = self.w.add("IFCCIRCLE", args![position, arc.radius]);
                let end = self.point2(wall_local(g, g.world(g.length, 0.0)));
                let sense = arc.sweep >= 0.0;
                let args = args![circle, vec![self.origin2], vec![end], sense, Value::Enum("CARTESIAN")];
                self.w.add("IFCTRIMMEDCURVE", args)
            }
            None => {
                let axis_start = self.origin2;
                let axis_end = self.point2(DVec2::new(g.length, 0.0));
                self.w.add("IFCPOLYLINE", args![vec![axis_start, axis_end]])
            }
        }
    }

    /// The body of a wall whose layers have extents of their own (see
    /// `cc_core::layer_extent`): one item per layer, in the layer's material.
    /// With an elevation profile, each stretch where the layer stands is its
    /// outline in the wall's elevation plane swept across the layer and
    /// clipped at mitered ends it reaches (a clipped body has every item
    /// clipped, as its representation type asks: the others at an end they do
    /// not reach, which leaves them whole); otherwise the layer's strip of the
    /// footprint extruded from its bottom to its top, cut by the half spaces
    /// `top` of an attached wall (every item, the body being clipped).
    /// Openings stay voids.
    fn layer_bodies(&mut self, g: &WallGeom, top: &[Id], kind: &mut &'static str) -> Vec<Id> {
        let h = g.half;
        let last = g.layers.len().saturating_sub(1);
        let across = |(ul, ur): (f64, f64), v: f64| if h > 1e-12 { ur + (ul - ur) * (v + h) / (2.0 * h) } else { ul };
        // Each item, whether it is clipped, and its material.
        let mut items: Vec<(Id, bool, String)> = Vec::new();
        for (k, (v_from, v_to, material)) in g.layers.clone().into_iter().enumerate() {
            let v_hi = if k == 0 { h } else { v_from };
            let v_lo = if k == last { -h } else { v_to };
            let Some(extent) = g.layer_extents.get(k).copied().filter(|_| v_hi - v_lo > 1e-9) else { continue };
            if g.is_profiled() && g.arc.is_none() {
                for outline in g.layer_outlines(k) {
                    let pts: Vec<DVec2> = outline.iter().map(|p| DVec2::new(p.x, p.y - g.base_z)).collect();
                    let frame = Frame { origin: DVec3::new(0.0, v_hi, 0.0), x: DVec3::X, z: -DVec3::Y };
                    let position = self.placement3(frame);
                    let mut body = self.extrude_polygon(&pts, position, self.dir_z, v_hi - v_lo);
                    let (u0, u1) = pts.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.x), hi.max(p.x)));
                    // A mitered end the outline reaches cuts it.
                    let mut clipped = false;
                    for ((ul, ur), end, outward) in [(g.start_ext, u0, -1.0), (g.end_ext, u1, 1.0)] {
                        let (lo, hi) = (ul.min(ur), ul.max(ur));
                        let reaches = if outward < 0.0 { end <= hi + 1e-9 } else { end >= lo - 1e-9 };
                        if hi - lo < 1e-9 || !reaches {
                            continue;
                        }
                        body = self.clip_end(body, DVec2::new(ul, h), DVec2::new(ur, -h), outward);
                        clipped = true;
                    }
                    items.push((body, clipped, material.clone()));
                }
            } else if let Some((z0, z1)) = extent.range(g.base_z, g.top_z) {
                let dz = z0 - g.base_z;
                let position =
                    if dz.abs() < 1e-12 { self.identity } else { self.placement3(Frame::at(DVec3::new(0.0, 0.0, dz))) };
                let body = if g.arc.is_some() {
                    let left = (across(g.start_ext, v_hi), across(g.end_ext, v_hi));
                    let right = (across(g.start_ext, v_lo), across(g.end_ext, v_lo));
                    let profile = self.wall_outline_profile(g, left, right, (v_hi, v_lo));
                    self.w.add("IFCEXTRUDEDAREASOLID", args![profile, position, self.dir_z, z1 - z0])
                } else {
                    let strip = [
                        DVec2::new(across(g.start_ext, v_lo), v_lo),
                        DVec2::new(across(g.end_ext, v_lo), v_lo),
                        DVec2::new(across(g.end_ext, v_hi), v_hi),
                        DVec2::new(across(g.start_ext, v_hi), v_hi),
                    ];
                    self.extrude_polygon(&strip, position, self.dir_z, z1 - z0)
                };
                items.push((body, false, material));
            }
        }
        // Where one item is clipped, all are: the others at a mitered end, beyond which they lie.
        let mitered = [(g.start_ext, -1.0), (g.end_ext, 1.0)].into_iter().find(|((ul, ur), _)| (ul - ur).abs() > 1e-9);
        if let (true, Some(((ul, ur), outward))) = (items.iter().any(|i| i.1), mitered) {
            *kind = "Clipping";
            for item in items.iter_mut().filter(|i| !i.1) {
                item.0 = self.clip_end(item.0, DVec2::new(ul, h), DVec2::new(ur, -h), outward);
            }
        }
        let mut out = Vec::with_capacity(items.len());
        for (body, _, material) in items {
            let body = self.clip_by(body, top);
            let style = self.material_style(&material);
            self.styled(body, style);
            out.push(body);
        }
        out
    }

    /// What follows a wall's body: its layer set, property sets, quantities, openings and recesses.
    fn write_wall_rest(&mut self, e: &Element, wall: &cc_core::Wall, g: &WallGeom, placement: Id, product: Id) {
        let project = self.project;
        let h = g.half;
        // Layers are listed from the left face (+Y) towards the right (a spline wall has no
        // axis to place them from: its type's layer set stands for it).
        if g.spline.is_none() && g.slant == 0.0 {
            self.layer_usage(e.type_id, product, "AXIS2", h);
        }

        let ty = project.element_type(e.type_id);
        let mut props = vec![
            ("Reference", Value::Typed("IFCIDENTIFIER", Box::new(project.type_name(e.type_id).into()))),
            ("LoadBearing", Value::Typed("IFCBOOLEAN", Box::new(wall.structural.into()))),
        ];
        if let Some(function) = ty.and_then(|t| t.wall_function()) {
            props.push(("IsExternal", Value::Typed("IFCBOOLEAN", Box::new(function.is_external().into()))));
        }
        if let Some(rating) = ty.map(|t| t.info.fire_rating.clone()).filter(|r| !r.is_empty()) {
            props.push(("FireRating", Value::Typed("IFCLABEL", Box::new(rating.into()))));
        }
        let status = ifc_status(project, e);
        self.status_written.insert(e.id);
        self.property_set_status(&format!("wall-{}", e.id), "Pset_WallCommon", vec![product], props, status);

        let opening_area: f64 = g.openings.iter().map(|o| (o.u1 - o.u0) * (o.z1 - o.z0)).sum();
        let thickness = 2.0 * h;
        let height = project.wall_height(e, wall);
        let length = project.wall_length(e, wall);
        // A profiled wall's face is its profile's, and its height its highest point over its lowest.
        let profile = wall.profile.as_ref().filter(|_| g.is_profiled());
        // An attached wall's face runs up to its top, and its height is its highest point's.
        let (gross, full_height) = match (profile, top_face(g)) {
            (Some(p), _) => (p.area(), p.z_range().1 - p.z_range().0),
            (None, Some(face)) => face,
            (None, None) => (length * height, height),
        };
        // A slanted wall's faces are longer up their slope.
        let factor = wall.slant_area_factor();
        let (gross, opening_area) = (gross * factor, opening_area * factor);
        // An upright wall whose end follows a slanted wall is written as its standard swept
        // body, without what the end slides over: its volume is that body's.
        let net_volume = self.geom.volume(e.id) - if g.slant == 0.0 { g.pulled_volume() } else { 0.0 };
        self.quantities(
            e,
            "Qto_WallBaseQuantities",
            &[
                ("Length", Quantity::Length(length)),
                ("Height", Quantity::Length(full_height)),
                ("Width", Quantity::Length(thickness)),
                ("GrossSideArea", Quantity::Area(gross)),
                ("NetSideArea", Quantity::Area((gross - opening_area).max(0.0))),
                ("NetVolume", Quantity::Volume(net_volume)),
            ],
        );
        if let Some(p) = profile {
            let props = vec![
                ("Profile", Value::Typed("IFCTEXT", Box::new(cc_core::curtain::to_text(p).into()))),
                ("Height", Value::Typed("IFCLENGTHMEASURE", Box::new(Value::Real(height)))),
                ("Width", Value::Typed("IFCPOSITIVELENGTHMEASURE", Box::new(Value::Real(thickness)))),
            ];
            self.property_set(&format!("wall-profile-{}", e.id), WALL_PROFILE_PSET, vec![product], props);
        }
        // Its layers stepped (see `layer_bodies`): its nominal height and width, the extents being its type's.
        if g.is_banded() {
            let props = vec![
                ("Height", Value::Typed("IFCLENGTHMEASURE", Box::new(Value::Real(height)))),
                ("Width", Value::Typed("IFCPOSITIVELENGTHMEASURE", Box::new(Value::Real(thickness)))),
            ];
            self.property_set(&format!("wall-layers-{}", e.id), WALL_LAYERS_PSET, vec![product], props);
        }

        for o in g.openings.clone() {
            self.write_opening(g, placement, product, &o);
        }
        for r in g.recesses.clone() {
            self.write_recess(g, placement, product, &r);
        }
    }

    /// A curtain wall: an `IfcCurtainWall` (its axis only) aggregating an
    /// `IfcPlate` per panel and an `IfcMember` per mullion piece, each a B-rep
    /// in its material and typed by an `IfcPlateType` or `IfcMemberType` per
    /// curtain type and kind; the type's grid and the wall's adjustments go in
    /// [`CURTAIN_PSET`] so importers can rebuild the wall.
    #[allow(clippy::too_many_arguments)]
    fn write_curtain_wall(
        &mut self,
        e: &Element,
        wall: &cc_core::Wall,
        g: &WallGeom,
        c: &cc_geom::curtain::CurtainGeom,
        placement: Id,
        storey: Id,
        level_z: f64,
    ) {
        use cc_core::curtain::{CurtainPanel, GridAxis};
        let project = self.project;
        let n = Value::Null;
        // The axis: the body centerline, a polyline or a trimmed circle.
        let axis = match g.arc {
            Some(arc) => {
                let center = self.point2(wall_local(g, arc.center));
                let position = self.w.add("IFCAXIS2PLACEMENT2D", args![center, Value::Null]);
                let circle = self.w.add("IFCCIRCLE", args![position, arc.radius]);
                let end = self.point2(wall_local(g, g.world(g.length, 0.0)));
                let sense = arc.sweep >= 0.0;
                self.w.add(
                    "IFCTRIMMEDCURVE",
                    args![circle, vec![self.origin2], vec![end], sense, Value::Enum("CARTESIAN")],
                )
            }
            None => {
                let end = self.point2(DVec2::new(g.length, 0.0));
                self.w.add("IFCPOLYLINE", args![vec![self.origin2, end]])
            }
        };
        let rep = self.w.add("IFCSHAPEREPRESENTATION", args![self.axis_ctx, "Axis", "Curve2D", vec![axis]]);
        let shape = self.w.add("IFCPRODUCTDEFINITIONSHAPE", args![n.clone(), n.clone(), vec![rep]]);
        let mut attrs = self.element_args(e, placement, shape);
        attrs.push(Value::Enum("NOTDEFINED"));
        let product = self.w.add("IFCCURTAINWALL", attrs);
        self.products.insert(e.id, product);
        self.register(e, product);

        let ty = project.element_type(e.type_id);
        let mut props =
            vec![("Reference", Value::Typed("IFCIDENTIFIER", Box::new(project.type_name(e.type_id).into())))];
        if let Some(function) = ty.and_then(|t| t.wall_function()) {
            props.push(("IsExternal", Value::Typed("IFCBOOLEAN", Box::new(function.is_external().into()))));
        }
        let status = ifc_status(project, e);
        self.status_written.insert(e.id);
        self.property_set_status(&format!("curtain-{}", e.id), "Pset_CurtainWallCommon", vec![product], props, status);
        if let Some(system) = ty.and_then(|t| t.curtain()) {
            let text = |s: String| Value::Typed("IFCTEXT", Box::new(s.into()));
            let props = vec![
                ("System", text(cc_core::curtain::to_text(system))),
                ("Edits", text(cc_core::curtain::to_text(&wall.curtain))),
                ("Height", Value::Typed("IFCLENGTHMEASURE", Box::new(Value::Real(g.top_z - g.base_z)))),
                ("Bulge", Value::Typed("IFCREAL", Box::new(Value::Real(wall.bulge)))),
            ];
            self.property_set(&format!("curtain-grid-{}", e.id), CURTAIN_PSET, vec![product], props);
        }

        // Panels and mullions as (faces, material, entity, name, predefined type).
        let solid = || cc_geom::Solid::new(e.id, cc_core::Category::Wall, [0; 3]);
        let mut pieces: Vec<(Vec<cc_geom::Face>, String, &'static str, &'static str, &'static str)> = Vec::new();
        for p in &c.panels {
            let Some(cell) = c.layout.panels.get(p.cell) else { continue };
            match &cell.panel {
                CurtainPanel::Glass { thickness, material } | CurtainPanel::Solid { thickness, material } => {
                    let mut s = solid();
                    let (d, nrm) = p.frame();
                    let t = thickness * 0.5;
                    s.add_box(p.start, d, nrm, 0.0, p.width(), -t, t, p.z.0, p.z.1);
                    let name = if cell.panel.is_glazed() { "Glass Panel" } else { "Solid Panel" };
                    pieces.push((s.faces, material.clone(), "IFCPLATE", name, "CURTAIN_PANEL"));
                }
                CurtainPanel::Empty => {}
                CurtainPanel::Component { .. } => {
                    let mut s = solid();
                    for part in p.parts.iter().filter(|q| !q.plan_only && !q.void) {
                        if part.faces.is_empty() {
                            s.add_prism(&part.footprint, |_| part.z0, |_| part.z1);
                        } else {
                            s.add_polygons(part.faces.clone());
                        }
                    }
                    let material = p.parts.first().map_or(String::new(), |q| q.material.clone());
                    pieces.push((s.faces, material, "IFCPLATE", "Component Panel", "CURTAIN_PANEL"));
                }
            }
        }
        for m in &c.mullions {
            let Some(layout) = c.layout.mullions.get(m.piece) else { continue };
            let mut s = solid();
            s.add_prism(&m.footprint, |_| m.z.0, |_| m.z.1);
            let name = match (layout.border, layout.axis) {
                (true, _) => "Border Mullion",
                (false, GridAxis::Vertical) => "Vertical Mullion",
                (false, GridAxis::Horizontal) => "Horizontal Mullion",
            };
            pieces.push((s.faces, layout.mullion.material.clone(), "IFCMEMBER", name, "MULLION"));
        }

        let mut parts = Vec::with_capacity(pieces.len());
        let mut by_material: BTreeMap<String, Vec<Id>> = BTreeMap::new();
        for (i, (faces, material, entity, name, kind)) in pieces.into_iter().enumerate() {
            if faces.is_empty() {
                continue;
            }
            let local = self.local_placement(Some(storey), Frame::at(DVec3::ZERO));
            let body = self.faceted_brep(&faces, level_z);
            let style = self.material_style(&material);
            self.styled(body, style);
            let shape = self.shape_of_type(vec![body], None, "Brep");
            let gid = self.guid(&format!("curtain-part-{}-{i}", e.id));
            let part = self.w.add(
                entity,
                args![gid, n.clone(), name, n.clone(), n.clone(), local, shape, n.clone(), Value::Enum(kind)],
            );
            parts.push(part);
            if !material.is_empty() {
                by_material.entry(material).or_default().push(part);
            }
            let key = (e.type_id, name);
            if !self.member_types.contains_key(&key) {
                let gid = self.guid(&format!("curtain-type-{}-{name}", e.type_id));
                let ty_name = format!("{} - {name}", project.type_name(e.type_id));
                let type_entity = if entity == "IFCPLATE" { "IFCPLATETYPE" } else { "IFCMEMBERTYPE" };
                let t = self.w.add(
                    type_entity,
                    args![
                        gid,
                        n.clone(),
                        ty_name,
                        n.clone(),
                        n.clone(),
                        n.clone(),
                        n.clone(),
                        n.clone(),
                        n.clone(),
                        Value::Enum(kind)
                    ],
                );
                self.member_types.insert(key, (t, Vec::new()));
            }
            if let Some((_, objects)) = self.member_types.get_mut(&key) {
                objects.push(part);
            }
        }
        for (material, objects) in by_material {
            let m = self.material(&material);
            self.associate_material(&format!("mat-curtain-{}-{material}", e.id), objects, m);
        }
        if !parts.is_empty() {
            self.aggregate(&format!("agg-curtain-{}", e.id), product, parts);
        }
    }

    /// A niche: an `IfcOpeningElement` `RECESS` voiding its wall from the
    /// face it is in to its depth (not through the wall), with its sizes in
    /// [`NICHE_PSET`]. It has no filling.
    fn write_recess(&mut self, g: &WallGeom, wall_placement: Id, wall: Id, r: &cc_geom::Recess) {
        let project = self.project;
        let Some(e) = project.element(r.element) else { return };
        let (width, height) = (r.u1 - r.u0, r.z1 - r.z0);
        let (face, back) = r.across(g.half);
        // Past the face it opens, so the cut is clean; exactly to its back.
        let out = face + r.side * OPENING_CLEARANCE;
        let (placement, body) = match g.arc {
            Some(arc) => {
                let at = Frame::at(DVec3::new(0.0, 0.0, r.z0 - g.base_z));
                let placement = self.local_placement(Some(wall_placement), at);
                // The center is to the left of an arc turning counter-clockwise: stop short of it.
                let toward_center = if arc.sweep >= 0.0 { 1.0 } else { -1.0 };
                let out = if r.side == toward_center { r.side * out.abs().min(arc.radius - 1e-3) } else { out };
                let vs = (out.max(back), out.min(back));
                let profile = self.wall_outline_profile(g, (r.u0, r.u1), (r.u0, r.u1), vs);
                (placement, self.w.add("IFCEXTRUDEDAREASOLID", args![profile, self.identity, self.dir_z, height]))
            }
            None => {
                let at = Frame::at(DVec3::new(r.u0, 0.0, r.z0 - g.base_z));
                let placement = self.local_placement(Some(wall_placement), at);
                let (lo, hi) = (out.min(back), out.max(back));
                (placement, self.extrude_box(DVec3::new(0.0, lo, 0.0), DVec3::new(width, hi, height)))
            }
        };
        let shape = self.shape(vec![body], None);
        let gid = self.guid(&format!("recess-{}", e.id));
        let n = Value::Null;
        let name = project.type_name(e.type_id);
        let opening = self.w.add(
            "IFCOPENINGELEMENT",
            args![gid, n.clone(), name, n.clone(), n.clone(), placement, shape, n, Value::Enum("RECESS")],
        );
        let gid = self.guid(&format!("voids-{}", e.id));
        self.w.add("IFCRELVOIDSELEMENT", args![gid, Value::Null, Value::Null, Value::Null, wall, opening]);
        let length = |v: f64| Value::Typed("IFCLENGTHMEASURE", Box::new(Value::Real(v)));
        let props = vec![
            ("Width", length(width)),
            ("Height", length(height)),
            ("Depth", length(r.depth)),
            ("Sill", length(r.z0 - g.base_z)),
            ("Face", Value::Typed("IFCLABEL", Box::new(if r.side > 0.0 { "LEFT" } else { "RIGHT" }.into()))),
            ("Volume", Value::Typed("IFCVOLUMEMEASURE", Box::new(Value::Real(g.recess_volume(r))))),
        ];
        self.property_set(&format!("niche-{}", e.id), NICHE_PSET, vec![opening], props);
    }

    fn write_opening(&mut self, g: &WallGeom, wall_placement: Id, wall: Id, o: &cc_geom::Opening) {
        let project = self.project;
        let Some(e) = project.element(o.element) else { return };
        let Some(ty) = project.element_type(e.type_id) else { return };
        let (width, height) = (o.u1 - o.u0, o.z1 - o.z0);
        let reach = g.half + OPENING_CLEARANCE;

        let (placement, body, fill_frame) = match g.arc {
            // In an arc wall the opening is a sector through the wall (between
            // concentric arcs and the radial jambs); the filling is square to
            // the wall at the opening's center.
            Some(arc) => {
                let at = Frame::at(DVec3::new(0.0, 0.0, o.z0 - g.base_z));
                let placement = self.local_placement(Some(wall_placement), at);
                // Towards the center the opening stops short of it.
                let inward = reach.min(arc.radius - 1e-3);
                let vs = if arc.sweep >= 0.0 { (inward, -reach) } else { (reach, -inward) };
                let profile = self.wall_outline_profile(g, (o.u0, o.u1), (o.u0, o.u1), vs);
                let body = self.w.add("IFCEXTRUDEDAREASOLID", args![profile, self.identity, self.dir_z, height]);
                let (origin, dir, _) = g.frame_at((o.u0 + o.u1) * 0.5);
                let jamb = wall_local(g, origin + dir * o.u0);
                let x = DVec2::new(dir.dot(g.dir), dir.dot(g.normal));
                (placement, body, Frame::horizontal(DVec3::new(jamb.x, jamb.y, 0.0), x))
            }
            None => {
                // Through a slanted wall the opening leans with it: its foot moved as the wall's at
                // its sill, extruded along the lean.
                let lean = g.slant * (o.z0 - g.base_z);
                let at = Frame::at(DVec3::new(o.u0, lean, o.z0 - g.base_z));
                let placement = self.local_placement(Some(wall_placement), at);
                let (min, max) = (DVec3::new(0.0, -reach, 0.0), DVec3::new(width, reach, height));
                let body = if g.slant == 0.0 {
                    self.extrude_box(min, max)
                } else {
                    self.extrude_box_along(min, max, DVec3::new(0.0, g.slant, 1.0))
                };
                (placement, body, Frame::at(DVec3::ZERO))
            }
        };
        let shape = self.shape(vec![body], None);
        let gid = self.guid(&format!("opening-{}", e.id));
        let n = Value::Null;
        // A wall opening is the opening alone, named after its type.
        let plain = matches!(e.kind, ElementKind::WallOpening(_));
        let name = if plain { project.type_name(e.type_id) } else { "Opening" };
        let opening = self.w.add(
            "IFCOPENINGELEMENT",
            args![gid, n.clone(), name, n.clone(), n.clone(), placement, shape, n, Value::Enum("OPENING")],
        );
        let gid = self.guid(&format!("voids-{}", e.id));
        self.w.add("IFCRELVOIDSELEMENT", args![gid, Value::Null, Value::Null, Value::Null, wall, opening]);
        // A curtain wall standing in the wall is written on its own: the wall only opens.
        if matches!(e.kind, ElementKind::Wall(_)) {
            return;
        }
        // A wall opening has no filling: its sizes go in a property set of the opening.
        if plain {
            let length = |v: f64| Value::Typed("IFCLENGTHMEASURE", Box::new(Value::Real(v)));
            let props = vec![("Width", length(width)), ("Height", length(height)), ("Sill", length(o.z0 - g.base_z))];
            self.property_set(&format!("wall-opening-{}", e.id), WALL_OPENING_PSET, vec![opening], props);
            return;
        }

        // The filling shares the opening's frame.
        let fill_placement = self.local_placement(Some(placement), fill_frame);
        let frame_style = self.style("Frame", FRAME_COLOR, 0.0);
        let mut parts = opening_parts(project, e, width, height, g.half);
        parts.retain(|p| !p.plan_only);
        // Shapes mix no representation types: with any faceted piece, all pieces are face sets. In
        // a slanted wall every piece leans as the wall does above the opening's foot.
        let slant = if g.arc.is_none() { g.slant } else { 0.0 };
        let tessellated = slant != 0.0 || parts.iter().any(|p| !p.faces.is_empty());
        let mut items = Vec::new();
        for part in parts {
            let item = if tessellated {
                let faces = if part.faces.is_empty() {
                    let mut s = cc_geom::Solid::new(e.id, e.category(), [0; 3]);
                    s.add_prism(&part.footprint, |_| part.z0, |_| part.z1);
                    s.faces.into_iter().map(|f| f.verts).collect()
                } else {
                    part.faces
                };
                let faces: Vec<Vec<DVec3>> = faces
                    .into_iter()
                    .map(|f| f.into_iter().map(|v| DVec3::new(v.x, v.y + slant * v.z, v.z)).collect())
                    .collect();
                let Some(item) = self.face_set(&faces) else { continue };
                item
            } else {
                let profile = polygon::ccw(&part.footprint);
                if profile.len() < 3 || part.z1 - part.z0 < 1e-6 {
                    continue;
                }
                let position = self.placement3(Frame::at(DVec3::new(0.0, 0.0, part.z0)));
                self.extrude_polygon(&profile, position, self.dir_z, part.z1 - part.z0)
            };
            let style = if part.material.is_empty() { frame_style } else { self.material_style(&part.material) };
            self.styled(item, style);
            items.push(item);
        }
        let shape = if tessellated { self.shape_of_type(items, None, "Tessellation") } else { self.shape(items, None) };
        let (type_w, type_h) = ty.opening_size().unwrap_or((width, height));
        let mut attrs = self.element_args(e, fill_placement, shape);
        attrs.extend(args![type_h, type_w]);
        let (entity, set_name) = match e.kind {
            ElementKind::Door(ref host) => {
                // The hand as placed: a flipped hand swaps it.
                let operation = native_door(ty)
                    .map(|op| if host.flip_hand { op.mirrored() } else { op })
                    .map_or("NOTDEFINED", |op| op.ifc_operation());
                attrs.extend(args![Value::Enum("DOOR"), Value::Enum(operation), Value::Null]);
                ("IFCDOOR", "Qto_DoorBaseQuantities")
            }
            _ => {
                let partitioning = ty.window_operation().ifc_partitioning();
                attrs.extend(args![Value::Enum("WINDOW"), Value::Enum(partitioning), Value::Null]);
                ("IFCWINDOW", "Qto_WindowBaseQuantities")
            }
        };
        let product = self.w.add(entity, attrs);
        self.products.insert(e.id, product);
        self.register(e, product);
        let gid = self.guid(&format!("fills-{}", e.id));
        self.w.add("IFCRELFILLSELEMENT", args![gid, Value::Null, Value::Null, Value::Null, opening, product]);
        self.quantities(
            e,
            set_name,
            &[
                ("Width", Quantity::Length(type_w)),
                ("Height", Quantity::Length(type_h)),
                ("Area", Quantity::Area(type_w * type_h)),
            ],
        );
    }

    /// Profile of the part of an arc wall whose left side spans `left` and
    /// right side `right` (along the centerline), between the concentric
    /// arcs `v.0` (left) and `v.1` (right) of the centerline, in the wall
    /// placement coordinates: an `IfcIndexedPolyCurve` of two arcs and two lines.
    fn wall_outline_profile(&mut self, g: &WallGeom, left: (f64, f64), right: (f64, f64), v: (f64, f64)) -> Id {
        let pts = [
            g.world(right.0, v.1),
            g.world((right.0 + right.1) * 0.5, v.1),
            g.world(right.1, v.1),
            g.world(left.1, v.0),
            g.world((left.0 + left.1) * 0.5, v.0),
            g.world(left.0, v.0),
        ];
        self.arc_band_profile(pts.map(|p| wall_local(g, p)))
    }

    /// A closed profile of two arcs and two lines through `pts` (in the
    /// placement's coordinates): an arc through the first three points, a
    /// line to the fourth, an arc through the last three and a line back.
    /// A haunched strip footing's body as its section swept exactly, so
    /// importers read it back as a strip (#435): along an arc, the section
    /// revolved about the arc's vertical axis (an `IfcRevolvedAreaSolid`);
    /// straight, the section extruded level along the strip. `None` when the
    /// strip slopes, its ends are cut at an angle by joins, or the section has
    /// holes; those stay closed shells.
    fn strip_sweep(&mut self, g: &cc_geom::BeamGeom, level_z: f64) -> Option<Id> {
        let section = &g.section;
        if !g.is_square() || g.slope.abs() > 1e-12 || !section.holes.is_empty() || section.outer.len() < 3 {
            return None;
        }
        let (u0, u1) = (g.start_ext.0, g.end_ext.0);
        let z0 = g.z_range.0 - level_z;
        if !(u1 - u0 > 1e-6 && z0.is_finite()) {
            return None;
        }
        let area = Value::Enum("AREA");
        match &g.arc {
            Some(a) => {
                // In the plane of the axis and the radius at the first end (counter-clockwise
                // in plan): x out from the axis, y up; the revolution turns about local y.
                let sign = a.sign();
                let (t0, t1) = (a.angle_at(u0), a.angle_at(u1));
                let (start, sweep) = (t0.min(t1), (t1 - t0).abs());
                let radial = DVec2::from_angle(start);
                let pts: Vec<DVec2> = section.outer.iter().map(|p| DVec2::new(a.radius - sign * p.x, p.y)).collect();
                if pts.iter().any(|p| !(p.x > 1e-6 && p.is_finite())) || sweep.is_nan() || sweep <= 1e-6 {
                    return None;
                }
                let curve = self.polyline(&pts);
                let profile = self.w.add("IFCARBITRARYCLOSEDPROFILEDEF", args![area, Value::Null, curve]);
                let x = DVec3::new(radial.x, radial.y, 0.0);
                let frame = Frame { origin: DVec3::new(a.center.x, a.center.y, z0), x, z: x.cross(DVec3::Z) };
                let position = self.placement3(frame);
                let location = self.origin3;
                let up = self.w.add("IFCDIRECTION", args![reals(&[0.0, 1.0, 0.0])]);
                let axis = self.w.add("IFCAXIS1PLACEMENT", args![location, up]);
                Some(self.w.add("IFCREVOLVEDAREASOLID", args![profile, position, axis, sweep]))
            }
            None => {
                // Square to the strip: x across it (to its left), y up, extruded along it.
                let start = g.world(u0, 0.0);
                let dir = DVec3::new(g.dir.x, g.dir.y, 0.0);
                let frame = Frame { origin: DVec3::new(start.x, start.y, z0), x: DVec3::Z.cross(dir), z: dir };
                let position = self.placement3(frame);
                Some(self.extrude_polygon(&section.outer, position, self.dir_z, u1 - u0))
            }
        }
    }

    fn arc_band_profile(&mut self, pts: [DVec2; 6]) -> Id {
        let coords: Vec<Value> = pts.iter().map(|q| reals(&[q.x, q.y])).collect();
        let list = self.w.add("IFCCARTESIANPOINTLIST2D", args![coords]);
        let index = |kind: &'static str, ids: &[i64]| {
            Value::Typed(kind, Box::new(Value::List(ids.iter().map(|&i| Value::Int(i)).collect())))
        };
        let segments = vec![
            index("IFCARCINDEX", &[1, 2, 3]),
            index("IFCLINEINDEX", &[3, 4]),
            index("IFCARCINDEX", &[4, 5, 6]),
            index("IFCLINEINDEX", &[6, 1]),
        ];
        let curve = self.w.add("IFCINDEXEDPOLYCURVE", args![list, segments, false]);
        self.w.add("IFCARBITRARYCLOSEDPROFILEDEF", args![Value::Enum("AREA"), Value::Null, curve])
    }

    /// Floors, ceilings and roofs: extruded sketches.
    fn write_sketched(&mut self, id: ElementId) {
        let project = self.project;
        let Some(e) = project.element(id) else { return };
        let Some(ty) = project.element_type(e.type_id) else { return };
        let Some(storey) = self.storey_placement(e.level) else { return };
        let thickness = ty.thickness();
        if thickness < 1e-6 {
            return;
        }

        let (frame, profile, dir, depth, entity, kind) = match &e.kind {
            ElementKind::Floor(f) => {
                let z = f.height_offset - thickness;
                (Frame::at(DVec3::new(0.0, 0.0, z)), polygon::ccw(&f.boundary), DVec3::Z, thickness, "IFCSLAB", "FLOOR")
            }
            ElementKind::Ceiling(c) => {
                let z = c.height_offset;
                (
                    Frame::at(DVec3::new(0.0, 0.0, z)),
                    polygon::ccw(&c.boundary),
                    DVec3::Z,
                    thickness,
                    "IFCCOVERING",
                    "CEILING",
                )
            }
            // Pitched roofs, any roof with openings, and roofs joins change, as their computed solid.
            ElementKind::Roof(r)
                if matches!(r.shape, RoofShape::Gable { .. } | RoofShape::Hip { .. })
                    || !r.holes.is_empty()
                    || !r.cuts.is_empty()
                    || self.geom.roof_joins.get(&id).is_some_and(|j| j.active()) =>
            {
                self.write_pitched_roof(e, r, storey);
                return;
            }
            ElementKind::Roof(r) => {
                let fp = cc_geom::roofs::outline(r).points;
                match r.shape {
                    RoofShape::Flat => (
                        Frame::at(DVec3::new(0.0, 0.0, r.base_offset)),
                        fp,
                        DVec3::Z,
                        thickness,
                        "IFCROOF",
                        "FLAT_ROOF",
                    ),
                    RoofShape::Gable { .. } | RoofShape::Hip { .. } => return,
                    RoofShape::Shed { slope, direction_deg } => {
                        // The profile lies on the sloped underside; the extrusion is vertical,
                        // which is oblique in the profile's frame.
                        let a = direction_deg.to_radians();
                        let d = DVec2::new(a.cos(), a.sin());
                        let across = d.perp();
                        let min = cc_geom::roofs::shed_low(r, d);
                        let stretch = (1.0 + slope * slope).sqrt();
                        let c = 1.0 / stretch;
                        let frame = Frame {
                            origin: DVec3::new(0.0, 0.0, r.base_offset - slope * min),
                            x: DVec3::new(d.x * c, d.y * c, slope * c),
                            z: DVec3::new(-slope * c * d.x, -slope * c * d.y, c),
                        };
                        let profile = fp.iter().map(|p| DVec2::new(p.dot(d) * stretch, p.dot(across))).collect();
                        (frame, profile, DVec3::new(slope * c, 0.0, c), thickness * stretch, "IFCROOF", "SHED_ROOF")
                    }
                }
            }
            _ => return,
        };
        if profile.len() < 3 {
            return;
        }
        let (placement, shape) = if self.cut_by_join(id) {
            // Joined elements cut it: the body as it remains.
            let placement = self.local_placement(Some(storey), Frame::at(DVec3::ZERO));
            let items = self.cut_body(id, project.level_elevation(e.level));
            let style = self.material_style(ty.main_material());
            items.iter().for_each(|&item| self.styled(item, style));
            (placement, self.shape_of_type(items, None, "Brep"))
        } else {
            let placement = self.local_placement(Some(storey), frame);
            let dir = self.direction(dir);
            // An outline drawn with arcs or circles, in plan coordinates: its curves (#368).
            let curves = match &e.kind {
                ElementKind::Floor(f) => curve_profile(f.sketch.as_ref(), &f.boundary, &f.openings),
                ElementKind::Ceiling(c) => curve_profile(c.sketch.as_ref(), &c.boundary, &[]),
                ElementKind::Roof(r) if matches!(r.shape, RoofShape::Flat) && r.overhang == 0.0 => {
                    curve_profile(r.sketch.as_ref(), &r.footprint, &r.holes)
                }
                _ => None,
            };
            // Floor openings and shaft cuts: voids of the profile, clockwise
            // (only the cuts when the curves draw the openings).
            let holes: Vec<&Vec<DVec2>> = match &e.kind {
                ElementKind::Floor(f) if curves.is_some() => f.cuts.iter().collect(),
                ElementKind::Floor(f) => f.all_openings().collect(),
                ElementKind::Ceiling(c) => c.cuts.iter().collect(),
                _ => Vec::new(),
            };
            let voids: Vec<Vec<DVec2>> = match &e.kind {
                ElementKind::Floor(_) | ElementKind::Ceiling(_) => holes
                    .into_iter()
                    .map(|o| {
                        let mut o = polygon::ccw(o);
                        o.reverse();
                        o
                    })
                    .filter(|o| o.len() >= 3)
                    .collect(),
                _ => Vec::new(),
            };
            let body = match &curves {
                Some(curves) => self.extrude_curves(curves, &voids, self.identity, dir, depth),
                None => self.extrude_polygon_with_voids(&profile, &voids, self.identity, dir, depth),
            };
            let style = self.material_style(ty.main_material());
            self.styled(body, style);
            (placement, self.shape(vec![body], None))
        };
        let mut attrs = self.element_args(e, placement, shape);
        attrs.push(Value::Enum(kind));
        let product = self.w.add(entity, attrs);
        self.products.insert(e.id, product);
        self.register(e, product);

        let volume = self.geom.volume(e.id);
        match &e.kind {
            ElementKind::Floor(f) => {
                // Layers are listed top first: start at the top face and go down.
                self.layer_usage(e.type_id, product, "AXIS3", thickness);
                let area = f.area();
                self.quantities(
                    e,
                    "Qto_SlabBaseQuantities",
                    &[
                        ("Width", Quantity::Length(thickness)),
                        ("Perimeter", Quantity::Length(polygon::perimeter(&f.boundary))),
                        ("NetArea", Quantity::Area(area)),
                        ("NetVolume", Quantity::Volume(volume)),
                    ],
                );
            }
            ElementKind::Ceiling(c) => {
                let area = (polygon::area(&c.boundary) - c.cuts.iter().map(|h| polygon::area(h)).sum::<f64>()).max(0.0);
                self.quantities(
                    e,
                    "Qto_CoveringBaseQuantities",
                    &[("Width", Quantity::Length(thickness)), ("NetArea", Quantity::Area(area))],
                );
            }
            ElementKind::Roof(r) => {
                let projected = cc_geom::roofs::plan_area(r);
                let slope = match r.shape {
                    RoofShape::Flat => 0.0,
                    RoofShape::Shed { slope, .. } | RoofShape::Gable { slope, .. } | RoofShape::Hip { slope } => slope,
                };
                let gross = projected * (1.0 + slope * slope).sqrt();
                self.quantities(
                    e,
                    "Qto_RoofBaseQuantities",
                    &[("GrossArea", Quantity::Area(gross)), ("ProjectedArea", Quantity::Area(projected))],
                );
                if let TypeData::Roof { covering, framing, .. } = &ty.data {
                    let level_z = project.level_elevation(e.level);
                    self.write_roof_framing(e, product, storey, level_z, *covering, framing);
                }
            }
            _ => {}
        }
    }

    /// Gable and hip roofs (and roofs with openings) as a faceted B-rep of the computed roof solid.
    fn write_pitched_roof(&mut self, e: &Element, r: &cc_core::Roof, storey: Id) {
        let project = self.project;
        let geom = self.geom;
        let Some(ty) = project.element_type(e.type_id) else { return };
        let level_z = project.level_elevation(e.level);
        let faces: Vec<cc_geom::Face> = geom.body_of(e.id).flat_map(|s| s.faces.iter().cloned()).collect();
        if faces.is_empty() {
            return;
        }
        let placement = self.local_placement(Some(storey), Frame::at(DVec3::ZERO));
        let body = self.faceted_brep(&faces, level_z);
        let style = self.material_style(ty.main_material());
        self.styled(body, style);
        let shape = self.shape_of_type(vec![body], None, "Brep");
        let kind = match r.shape {
            RoofShape::Hip { .. } => "HIP_ROOF",
            RoofShape::Gable { .. } => "GABLE_ROOF",
            RoofShape::Shed { .. } => "SHED_ROOF",
            RoofShape::Flat => "FLAT_ROOF",
        };
        let mut attrs = self.element_args(e, placement, shape);
        attrs.push(Value::Enum(kind));
        let product = self.w.add("IFCROOF", attrs);
        self.products.insert(e.id, product);
        self.register(e, product);
        let slope = match r.shape {
            RoofShape::Gable { slope, .. } | RoofShape::Hip { slope } | RoofShape::Shed { slope, .. } => slope,
            RoofShape::Flat => 0.0,
        };
        // A roof a join changed counts the part it keeps.
        let (projected, gross) = match geom.roof_joins.get(&e.id).filter(|j| j.active()) {
            Some(j) => (j.plan_area, j.sloped_area),
            None => {
                let projected = cc_geom::roofs::plan_area(r);
                (projected, projected * (1.0 + slope * slope).sqrt())
            }
        };
        self.quantities(
            e,
            "Qto_RoofBaseQuantities",
            &[("GrossArea", Quantity::Area(gross)), ("ProjectedArea", Quantity::Area(projected))],
        );
        self.roof_join_set(e, product);
        if let TypeData::Roof { covering, framing, .. } = &ty.data {
            self.write_roof_framing(e, product, storey, level_z, *covering, framing);
        }
    }

    /// A roof's join in [`ROOF_JOIN_PSET`]: the GlobalId of the roof it is
    /// joined to (`JoinedTo`), and whether a join changed its body
    /// (`Joined`: joined, or cut by a roof joined to it), so importers keep
    /// that body as it is.
    fn roof_join_set(&mut self, e: &Element, roof: Id) {
        let Some(j) = self.geom.roof_joins.get(&e.id) else { return };
        let label = |s: Value| Value::Typed("IFCLABEL", Box::new(s));
        let mut props = vec![("Joined", Value::Typed("IFCBOOLEAN", Box::new(j.active().into())))];
        if let Some(to) = j.to.and_then(|t| self.project.element(t)) {
            props.push(("JoinedTo", label(self.guid_of(to.uid, &format!("element-{}", to.id)))));
        }
        self.property_set(&format!("roof-join-{}", e.id), ROOF_JOIN_PSET, vec![roof], props);
    }

    /// A roof's covering and framing: the type's choices in [`ROOFING_PSET`]
    /// (so importers can restore them) and each framing member as an
    /// `IfcMember` (purlin, rafter, batten, or chord, post and strut of a
    /// truss) aggregated in the roof, as a B-rep in the framing's material.
    fn write_roof_framing(
        &mut self,
        e: &Element,
        roof: Id,
        storey: Id,
        level_z: f64,
        covering: Option<cc_core::roofing::TileKind>,
        framing: &cc_core::roofing::RoofFraming,
    ) {
        use cc_core::roofing::FramingSystem;
        use cc_geom::roof_framing::{MemberKind, TrussPart};
        if covering.is_none() && framing.system == FramingSystem::None {
            return;
        }
        let label = |s: &str| Value::Typed("IFCLABEL", Box::new(s.into()));
        let length = |v: f64| Value::Typed("IFCLENGTHMEASURE", Box::new(Value::Real(v)));
        let mut props = vec![("FramingSystem", label(framing.system.code()))];
        if let Some(c) = covering {
            props.push(("Covering", label(c.code())));
        }
        if !framing.material.is_empty() {
            props.push(("FramingMaterial", label(&framing.material)));
        }
        let sizes = [framing.purlin, framing.rafter, framing.batten, framing.truss];
        for ((_, w, h), size) in ROOFING_SIZES.iter().zip(sizes) {
            props.push((w, length(size.width)));
            props.push((h, length(size.height)));
        }
        props.push(("PurlinSpacing", length(framing.purlin_spacing)));
        props.push(("RafterSpacing", length(framing.rafter_spacing)));
        props.push(("TrussSpacing", length(framing.truss_spacing)));
        self.property_set(&format!("roofing-{}", e.id), ROOFING_PSET, vec![roof], props);

        let geom = self.geom;
        let Some(g) = geom.roof_framing.get(&e.id) else { return };
        if g.members.is_empty() {
            return;
        }
        let style = self.material_style(&framing.material);
        let mut members = Vec::with_capacity(g.members.len());
        for (i, m) in g.members.iter().enumerate() {
            let (name, kind, object_type) = match (m.kind, m.truss) {
                (MemberKind::Purlin, _) => ("Purlin", "PURLIN", None),
                (MemberKind::Rafter, _) => ("Rafter", "RAFTER", None),
                (MemberKind::Batten, _) => ("Batten", "USERDEFINED", Some("BATTEN")),
                (MemberKind::Truss, Some(TrussPart::Post)) => ("King Post", "POST", None),
                (MemberKind::Truss, Some(TrussPart::Strut)) => ("Strut", "STRUT", None),
                (MemberKind::Truss, Some(TrussPart::Tie)) => ("Tie", "CHORD", None),
                (MemberKind::Truss, _) => ("Top Chord", "CHORD", None),
            };
            let placement = self.local_placement(Some(storey), Frame::at(DVec3::ZERO));
            let body = self.faceted_brep(&m.faces(), level_z);
            self.styled(body, style);
            let shape = self.shape_of_type(vec![body], None, "Brep");
            let gid = self.guid(&format!("framing-{}-{i}", e.id));
            let n = Value::Null;
            let object_type = object_type.map_or(n.clone(), |t| t.into());
            let member = self.w.add(
                "IFCMEMBER",
                args![
                    gid,
                    n.clone(),
                    name,
                    n.clone(),
                    object_type.clone(),
                    placement,
                    shape,
                    n.clone(),
                    Value::Enum(kind)
                ],
            );
            members.push(member);
            let key = (e.type_id, name);
            if !self.member_types.contains_key(&key) {
                let gid = self.guid(&format!("member-type-{}-{name}", e.type_id));
                let ty_name = format!("{} - {name}", self.project.type_name(e.type_id));
                let t = self.w.add(
                    "IFCMEMBERTYPE",
                    args![
                        gid,
                        n.clone(),
                        ty_name,
                        n.clone(),
                        n.clone(),
                        n.clone(),
                        n.clone(),
                        n.clone(),
                        object_type.clone(),
                        Value::Enum(kind)
                    ],
                );
                self.member_types.insert(key, (t, Vec::new()));
            }
            if let Some((_, objects)) = self.member_types.get_mut(&key) {
                objects.push(member);
            }
        }
        if !framing.material.is_empty() {
            let material = self.material(&framing.material);
            self.associate_material(&format!("mat-framing-{}", e.id), members.clone(), material);
        }
        self.aggregate(&format!("agg-framing-{}", e.id), roof, members);
    }

    // --- Relationships collected while writing elements ---

    fn write_relationships(&mut self) {
        let n = Value::Null;
        for (type_id, objects) in std::mem::take(&mut self.typed) {
            let Some(&ty) = self.types.get(&type_id) else { continue };
            let gid = self.guid(&format!("deftype-{type_id}"));
            self.w.add("IFCRELDEFINESBYTYPE", args![gid, n.clone(), n.clone(), n.clone(), objects, ty]);
        }
        for ((type_id, name), (ty, objects)) in std::mem::take(&mut self.member_types) {
            let gid = self.guid(&format!("deftype-member-{type_id}-{name}"));
            self.w.add("IFCRELDEFINESBYTYPE", args![gid, n.clone(), n.clone(), n.clone(), objects, ty]);
        }
        for (usage, (tag, objects)) in std::mem::take(&mut self.usage_objects) {
            self.associate_material(&tag, objects, usage);
        }
        for (level, objects) in std::mem::take(&mut self.contained) {
            let Some(&(storey, _)) = self.storeys.get(&level) else { continue };
            let gid = self.guid(&format!("contains-{level}"));
            self.w
                .add("IFCRELCONTAINEDINSPATIALSTRUCTURE", args![gid, n.clone(), n.clone(), n.clone(), objects, storey]);
        }
    }
}

/// An IFC product written by `write_structure`: entity, predefined type, body
/// items and optional base quantities and property set.
struct StructureProduct {
    entity: &'static str,
    kind: &'static str,
    items: Vec<Id>,
    /// Representation type of the items: `SweptSolid` or `Brep`.
    representation: &'static str,
    quantities: Option<(&'static str, Vec<(&'static str, Quantity)>)>,
    props: Option<(&'static str, Vec<(&'static str, Value)>)>,
    /// A property set of this program's own, for importers to restore the element.
    own: Option<(&'static str, Vec<(&'static str, Value)>)>,
    /// Attributes after the predefined type (a pile's construction type).
    extra: Vec<Value>,
    /// The object type of a user-defined predefined type.
    object_type: Option<String>,
}

impl StructureProduct {
    fn new(entity: &'static str, kind: &'static str, items: Vec<Id>) -> Self {
        Self {
            entity,
            kind,
            items,
            representation: "SweptSolid",
            quantities: None,
            props: None,
            own: None,
            extra: Vec::new(),
            object_type: None,
        }
    }

    fn quantities(mut self, set: &'static str, quantities: Vec<(&'static str, Quantity)>) -> Self {
        self.quantities = Some((set, quantities));
        self
    }

    fn brep(mut self) -> Self {
        self.representation = "Brep";
        self
    }
}

#[derive(Debug, Clone, Copy)]
enum Quantity {
    Length(f64),
    Area(f64),
    Volume(f64),
}

/// The `IfcValveTypeEnum` of a valve kind: gate and ball valves isolate,
/// check valves let the flow one way, globe valves regulate it.
fn valve_type(kind: cc_core::ValveKind) -> &'static str {
    match kind {
        cc_core::ValveKind::Gate | cc_core::ValveKind::Ball => "ISOLATING",
        cc_core::ValveKind::Check => "CHECK",
        cc_core::ValveKind::Globe => "REGULATING",
    }
}

/// The center line a bar is swept along. A closed stirrup starts in the
/// middle of its first side and stops one diameter short of it, so the swept
/// disk never meets itself.
fn directrix(bar: &cc_geom::rebar::Bar, diameter: f64) -> Vec<DVec3> {
    let pts = &bar.points;
    if !bar.closed || pts.len() < 2 {
        return pts.clone();
    }
    let (a, b) = (pts[0], pts[1]);
    let mid = (a + b) * 0.5;
    let back = (a - b).normalize_or_zero() * diameter.min(a.distance(b) * 0.25);
    std::iter::once(mid).chain(pts[1..].iter().copied()).chain([a, mid + back]).collect()
}

/// The outline of an annular sector with a hollow (`r_in` above 0) as
/// curves, placed as its type places the section (mirrored across the Y
/// axis, then turned by `rotation_deg`): the outer arc, a radial side, the
/// inner arc and the other side, counter-clockwise. `None` for other shapes,
/// a circular sector and invalid values.
fn sector_curves(shape: &ProfileShape, rotation_deg: f64, mirror: bool) -> Option<Vec<SketchCurve>> {
    let ProfileShape::AnnularSector { r_in, r_out, sweep } = *shape else { return None };
    let center = shape.sector_center()?;
    if !(r_in > 0.0 && r_out > r_in && sweep > 0.0 && rotation_deg.is_finite()) {
        return None;
    }
    let half = sweep.to_radians() / 2.0;
    let at = |r: f64, side: f64| center + DVec2::new(side * r * half.sin(), r * half.cos());
    let turn = DVec2::from_angle(rotation_deg.to_radians());
    // Mirroring a shape symmetric about the Y axis leaves it as it is.
    let place = |p: DVec2| turn.rotate(if mirror { DVec2::new(-p.x, p.y) } else { p });
    let (out_r, out_l, in_l, in_r) = (at(r_out, 1.0), at(r_out, -1.0), at(r_in, -1.0), at(r_in, 1.0));
    let bulge = (sweep.to_radians() / 4.0).tan();
    let [out_r, out_l, in_l, in_r] = [out_r, out_l, in_l, in_r].map(place);
    Some(vec![
        SketchCurve::Arc { a: out_r, b: out_l, bulge },
        SketchCurve::Line { a: out_l, b: in_l },
        SketchCurve::Arc { a: in_l, b: in_r, bulge: -bulge },
        SketchCurve::Line { a: in_r, b: out_r },
    ])
}

/// Whether a shape is an annular sector written with its arcs ([`sector_curves`]).
fn is_hollow_sector(shape: &ProfileShape) -> bool {
    matches!(*shape, ProfileShape::AnnularSector { r_in, r_out, sweep } if r_in > 0.0 && r_out > r_in && sweep > 0.0)
}

/// Whether the ends of `curves` are corners of `outline` (within 0.01 mm),
/// so the curves draw the section the type places.
fn on_outline(curves: &[SketchCurve], outline: &SectionOutline) -> bool {
    let near = |p: DVec2| outline.outer.iter().any(|q| q.distance(p) <= 1e-5);
    curves.iter().all(|c| match *c {
        SketchCurve::Arc { a, b, .. } | SketchCurve::Line { a, b } => near(a) && near(b),
        _ => false,
    })
}

/// The area of a type's section as [`Exporter::type_profile`] writes it:
/// exact when it is a parametric profile (circles, root and corner radii
/// written as such) or an annular sector (written with its arcs),
/// else its outline's, whose arcs are chords there too.
fn section_area(project: &Project, data: &TypeData) -> f64 {
    let (TypeData::Column { profile_mirror, .. } | TypeData::Beam { profile_mirror, .. }) = data else { return 0.0 };
    let Some(section) = project.type_section(data) else { return 0.0 };
    let parametric = section
        .profile
        .and_then(|p| project.profile(p))
        .is_some_and(|d| (!*profile_mirror && parametric_profile(&d.shape).is_some()) || is_hollow_sector(&d.shape));
    let exact = if parametric { project.exact_section_area(data) } else { None };
    exact.unwrap_or_else(|| section.outline.properties(0.0).area)
}

/// Whether a section is a plain rectangle square to its axes (written as a
/// box rather than as a swept profile).
fn is_box(outline: &SectionOutline) -> bool {
    let (lo, hi) = outline.bbox();
    let size = hi - lo;
    outline.holes.is_empty()
        && outline.outer.len() == 4
        && (polygon::area(&outline.outer).abs() - size.x * size.y).abs() <= 1e-9 * (size.x * size.y).max(1e-12)
}

/// The IFC4 parametric profile of a shape: its entity and the attributes
/// after `ProfileType`, `ProfileName` and `Position`. `None` for shapes IFC
/// has no parametric profile for (asymmetric I, cold-formed channels, Z and
/// hat sections, concrete T and L, chamfered rectangles and sketches; a
/// lipped channel IFC's rules refuse), which are written as their outline.
/// Radii of zero are left unset.
fn parametric_profile(shape: &ProfileShape) -> Option<(&'static str, Vec<Value>)> {
    let r = |v: f64| if v > 0.0 { Value::Real(v) } else { Value::Null };
    let n = || Value::Null;
    Some(match *shape {
        ProfileShape::I { d, bf, tw, tf, r: fillet } => {
            ("IFCISHAPEPROFILEDEF", vec![bf.into(), d.into(), tw.into(), tf.into(), r(fillet), n(), n()])
        }
        ProfileShape::Channel { d, bf, tw, tf, r: fillet } => {
            ("IFCUSHAPEPROFILEDEF", vec![d.into(), bf.into(), tw.into(), tf.into(), r(fillet), n(), n()])
        }
        ProfileShape::T { d, bf, tw, tf, r: fillet } => {
            ("IFCTSHAPEPROFILEDEF", vec![d.into(), bf.into(), tw.into(), tf.into(), r(fillet), n(), n(), n(), n()])
        }
        ProfileShape::Angle { h, b, t, r: fillet } => {
            ("IFCLSHAPEPROFILEDEF", vec![h.into(), b.into(), t.into(), r(fillet), n(), n()])
        }
        // IFC's rules: wall thinner than half the width and a quarter of the
        // depth, lips shorter than half the depth, the bends inside the walls.
        ProfileShape::ColdLippedU { d, bf, lip, t, ri }
            if t < bf / 2.0 && t < d / 4.0 && lip < d / 2.0 && ri <= bf / 2.0 - t && ri <= d / 2.0 - t =>
        {
            ("IFCCSHAPEPROFILEDEF", vec![d.into(), bf.into(), t.into(), lip.into(), r(ri)])
        }
        ProfileShape::RectTube { h, b, t, ro } => {
            ("IFCRECTANGLEHOLLOWPROFILEDEF", vec![b.into(), h.into(), t.into(), r((ro - t).max(0.0)), r(ro)])
        }
        ProfileShape::RoundTube { d, t } => ("IFCCIRCLEHOLLOWPROFILEDEF", vec![(d / 2.0).into(), t.into()]),
        ProfileShape::Rect { b, h, chamfer: 0.0 } => ("IFCRECTANGLEPROFILEDEF", vec![b.into(), h.into()]),
        ProfileShape::Round { d } => ("IFCCIRCLEPROFILEDEF", vec![(d / 2.0).into()]),
        _ => return None,
    })
}

/// Property set with the instance parameter values of components.
pub const COMPONENT_PSET: &str = "ConstructCAD_Parameters";
/// Property set of the design option an element belongs to (`OptionSet`,
/// `Option`, `Primary`).
pub const DESIGN_OPTION_PSET: &str = "ConstructCAD_DesignOption";

/// Property set of an element's construction phases (`PhaseCreated`, `PhaseDemolished`).
pub const PHASING_PSET: &str = "ConstructCAD_Phasing";
/// Property set of a curtain wall's grid: the type's `System` and the wall's
/// `Edits` as text (see `cc_core::curtain::to_text`), its `Height` and `Bulge`.
pub const CURTAIN_PSET: &str = "ConstructCAD_Curtain";
/// Property set of a wall's elevation profile (see `cc_core::wall_profile`):
/// the `Profile` as text (see `cc_core::curtain::to_text`; `u` along the
/// wall's axis from its start, `z` above its base), its nominal `Height` and
/// its `Width`, so import rebuilds the wall.
pub const WALL_PROFILE_PSET: &str = "ConstructCAD_WallProfile";
/// Property set of a wall type whose layers have vertical extents of their own
/// (see `cc_core::layer_extent`): its `Extents`, one `(base_offset, height)`
/// per layer in the order of its layer set, as text (see
/// `cc_core::curtain::to_text`); on each of its walls, their nominal `Height`
/// and `Width`, so import rebuilds the walls whose body is one item per layer.
pub const WALL_LAYERS_PSET: &str = "ConstructCAD_WallLayers";
/// Property set of a roof's covering and framing (see `write_roof_framing`).
pub const ROOFING_PSET: &str = "ConstructCAD_Roofing";
/// Property set of a roof joined to another, or cut by one (see
/// `cc_core::Roof::join_to`): `JoinedTo`, the GlobalId of the roof it is
/// joined to, and `Joined`, whether a join changed its body (then written
/// as it is, and imported so).
pub const ROOF_JOIN_PSET: &str = "ConstructCAD_RoofJoin";
/// `Category` of the material profile of a cold-formed section (rolled and
/// cold-formed steel share their materials).
pub const COLD_FORMED_CATEGORY: &str = "ColdFormed";
/// A terrain's points, boundary, base depth and type settings, for importers
/// to rebuild it as terrain (points as `x y z` and the boundary as `x y`,
/// separated by `;`).
pub const TOPOGRAPHY_PSET: &str = "ConstructCAD_Topography";
/// The building pads of a terrain (see `Exporter::pads_set`).
pub const PADS_PSET: &str = "ConstructCAD_Pads";
/// Property set of a pile cap: its `Placement` (position in plan and
/// rotation in degrees), its `Cap` (thickness and `cc_core::pile::PileCap`
/// without the pile type) as text (see `cc_core::curtain::to_text`), and the
/// name of its piles' type (`PileType`).
pub const PILE_CAP_PSET: &str = "ConstructCAD_PileCap";
/// Property set of a pile: its `Kind` (`cc_core::pile::PileKind::code`), its
/// `Section` and `Embedment` as text, and for a pile of a cap the cap's
/// GlobalId (`Cap`) and the pile's place in its layout (`CapIndex`).
pub const PILE_PSET: &str = "ConstructCAD_Pile";

/// Property set of a pipe segment type that is a size of a pipe series:
/// the series' `Code`, the `Size`, `Standard`, `OutsideDiameter`,
/// `InsideDiameter`, `WallThickness` and `Pressure`.
pub const PIPE_SERIES_PSET: &str = "ConstructCAD_PipeSeries";

/// The `IfcPipeFittingTypeEnum` of a catalog fitting kind.
fn pipe_fitting_type(kind: cc_core::FittingRowKind) -> &'static str {
    use cc_core::FittingRowKind as K;
    match kind {
        K::Elbow => "BEND",
        K::Tee | K::Wye | K::Cross => "JUNCTION",
        K::Coupling => "CONNECTOR",
        K::Reducer => "TRANSITION",
    }
}

/// The `IfcPileTypeEnum`, `IfcPileConstructionEnum` and, for a user-defined
/// type, the object type of a pile kind: bored piles are bored and cast in
/// place, precast and steel piles driven; augered and micro piles, cast in
/// place, have no predefined type of their own.
pub fn pile_ifc(kind: cc_core::pile::PileKind) -> (&'static str, &'static str, Option<&'static str>) {
    use cc_core::pile::PileKind as K;
    match kind {
        K::Bored => ("BORED", "CAST_IN_PLACE", None),
        K::ContinuousFlightAuger => ("USERDEFINED", "CAST_IN_PLACE", Some("CONTINUOUS_FLIGHT_AUGER")),
        K::Micro => ("USERDEFINED", "CAST_IN_PLACE", Some("MICROPILE")),
        K::PrecastDriven => ("DRIVEN", "PRECAST_CONCRETE", None),
        K::Steel => ("DRIVEN", "PREFAB_STEEL", None),
        K::Other => ("NOTDEFINED", "NOTDEFINED", None),
    }
}
/// What a reinforcement set says of its bars: `Partition`, `BarMark` (a mark
/// given by hand), `Mark` (the mark its bars have, when they all have one)
/// and `Grade` (see `Exporter::write_rebar`); a set laid out in a host also
/// its host's GlobalId (`Host`) and its `cc_core::Rebar` as text (`Layout`).
pub const REBAR_PSET: &str = "ConstructCAD_Rebar";

/// The framing's member sizes in [`ROOFING_PSET`]: member, width and height properties.
pub const ROOFING_SIZES: [(&str, &str, &str); 4] = [
    ("Purlin", "PurlinWidth", "PurlinHeight"),
    ("Rafter", "RafterWidth", "RafterHeight"),
    ("Batten", "BattenWidth", "BattenHeight"),
    ("Truss", "TrussWidth", "TrussHeight"),
];
/// Property set of the project's phases, in time order (properties `1`, `2`…).
pub const PHASES_PSET: &str = "ConstructCAD_Phases";

/// An element's IFC `Status` relative to the project's last phase (an
/// element demolished before it reads as demolished); `None` for
/// annotations and projects without phases.
pub fn ifc_status(project: &Project, e: &Element) -> Option<cc_core::PhaseStatus> {
    let last = project.phases.len().checked_sub(1)?;
    match project.phase_state_at(e, last) {
        cc_core::PhaseState::Status(st) => Some(st),
        cc_core::PhaseState::Absent => Some(cc_core::PhaseStatus::Demolished),
        cc_core::PhaseState::Unphased => None,
    }
}

/// The IFC4 common property set holding the `Status` of an element's
/// class (building elements as this program writes them; components and
/// building services keep theirs in [`PHASING_PSET`] only).
fn common_pset(project: &Project, e: &Element) -> Option<&'static str> {
    Some(match &e.kind {
        ElementKind::Wall(_) => "Pset_WallCommon",
        ElementKind::Door(_) => "Pset_DoorCommon",
        ElementKind::Window(_) => "Pset_WindowCommon",
        ElementKind::Floor(_) => "Pset_SlabCommon",
        ElementKind::Ceiling(_) => "Pset_CoveringCommon",
        ElementKind::Roof(_) => "Pset_RoofCommon",
        ElementKind::Column(_) => "Pset_ColumnCommon",
        ElementKind::Beam(_) => "Pset_BeamCommon",
        ElementKind::Stair(_) => "Pset_StairCommon",
        ElementKind::Ramp(_) => "Pset_RampCommon",
        ElementKind::Pile(_) => "Pset_PileCommon",
        ElementKind::Railing(_) => "Pset_RailingCommon",
        ElementKind::Sweep(_) => "Pset_CoveringCommon",
        ElementKind::Foundation(_) => match project.element_type(e.type_id).map(|t| &t.data) {
            Some(TypeData::Foundation { kind: cc_core::FoundationKind::Slab, .. }) => "Pset_SlabCommon",
            _ => "Pset_FootingCommon",
        },
        _ => return None,
    })
}

/// IFC entity and predefined type of a component kind.
/// How a component is written: its stored IFC class when the schema table
/// knows it, a proxy naming the class otherwise, or a class from its kind.
struct WrittenClass {
    entity: &'static str,
    attrs: usize,
    predefined: Option<usize>,
    /// Predefined type to write (empty: `NOTDEFINED`).
    value: String,
    object_type: String,
    type_entity: Option<(&'static str, TypeLayout)>,
}

impl WrittenClass {
    fn predefined_value(&self) -> Value {
        // A user-defined type must name itself in the object type.
        if self.value.is_empty() || (self.value == "USERDEFINED" && self.object_type.is_empty()) {
            Value::Enum("NOTDEFINED")
        } else {
            Value::EnumName(self.value.clone())
        }
    }
}

/// How the leaves of a native door type (one this program made, not an
/// imported class) swing; `None` for anything else.
fn native_door(ty: &cc_core::ElementType) -> Option<cc_core::DoorOperation> {
    match &ty.data {
        TypeData::Component { def, .. } if def.kind == cc_core::ComponentKind::Door && def.ifc.is_none() => {
            def.opening.as_ref().map(|o| o.door_operation)
        }
        _ => None,
    }
}

fn component_class(def: &cc_core::ComponentDef) -> WrittenClass {
    let written = |class: &ElementClass, value: &str, object_type: &str| WrittenClass {
        entity: class.entity,
        attrs: class.attrs,
        predefined: class.predefined,
        value: value.to_string(),
        object_type: object_type.to_string(),
        type_entity: class.type_entity,
    };
    let proxy = element_class("IFCBUILDINGELEMENTPROXY");
    match (&def.ifc, proxy) {
        (Some(ifc), _) if let Some(class) = element_class(&ifc.entity) => {
            written(class, &ifc.predefined, &ifc.object_type)
        }
        (Some(ifc), Some(proxy)) => written(proxy, "USERDEFINED", &crate::schema::display_name(&ifc.entity)),
        _ => {
            let (entity, kind, object_type) = component_entity(def);
            match element_class(entity) {
                Some(class) => written(class, kind, object_type),
                None => WrittenClass {
                    entity,
                    attrs: 9,
                    predefined: Some(8),
                    value: kind.to_string(),
                    object_type: object_type.to_string(),
                    type_entity: None,
                },
            }
        }
    }
}

/// An imported value with its IFC type (a value whose type name is unusable
/// becomes a label holding its text).
fn typed_value(v: &cc_core::properties::IfcValue) -> Value {
    use cc_core::properties::Atom;
    let inner = match &v.value {
        Atom::Text(s) => Value::Str(s.clone()),
        Atom::Real(x) if x.is_finite() => Value::Real(*x),
        Atom::Real(_) => return Value::Null,
        Atom::Integer(i) => Value::Int(*i),
        Atom::Bool(b) => Value::Bool(*b),
        Atom::Enum(e) => Value::EnumName(e.clone()),
    };
    if crate::step::is_type_name(&v.measure) {
        Value::TypedName(v.measure.clone(), Box::new(inner))
    } else {
        let text = match &v.value {
            Atom::Text(s) | Atom::Enum(s) => s.clone(),
            Atom::Real(x) => x.to_string(),
            Atom::Integer(i) => i.to_string(),
            Atom::Bool(b) => b.to_string(),
        };
        Value::Typed("IFCLABEL", Box::new(Value::Str(text)))
    }
}

/// IFC entity, predefined type and object type (for `USERDEFINED`) of a
/// native component: by its device kind for electrical, communications and
/// lightning protection devices, else by its component kind. IFC4 has no
/// class of its own for air terminals and earth electrodes: they are
/// protective devices of a user-defined type.
fn component_entity(def: &cc_core::ComponentDef) -> (&'static str, &'static str, &'static str) {
    use cc_core::DeviceKind as D;
    if let Some(device) = def.mep.and_then(|m| m.device()) {
        return match device {
            D::Outlet | D::DedicatedOutlet => ("IFCOUTLET", "POWEROUTLET", ""),
            D::Switch => ("IFCSWITCHINGDEVICE", "TOGGLESWITCH", ""),
            D::CeilingLight | D::WallLight => ("IFCLIGHTFIXTURE", "POINTSOURCE", ""),
            D::Panel => ("IFCELECTRICDISTRIBUTIONBOARD", "DISTRIBUTIONBOARD", ""),
            D::DataOutlet => ("IFCOUTLET", "DATAOUTLET", ""),
            D::Rack => ("IFCCOMMUNICATIONSAPPLIANCE", "USERDEFINED", "RACK"),
            D::AirTerminal => ("IFCPROTECTIVEDEVICE", "USERDEFINED", "AIRTERMINAL"),
            D::EarthElectrode => ("IFCPROTECTIVEDEVICE", "USERDEFINED", "EARTHELECTRODE"),
        };
    }
    let (entity, kind) = match def.kind {
        cc_core::ComponentKind::Furniture | cc_core::ComponentKind::Casework => ("IFCFURNITURE", "NOTDEFINED"),
        cc_core::ComponentKind::Plumbing => ("IFCSANITARYTERMINAL", "NOTDEFINED"),
        cc_core::ComponentKind::Lighting => ("IFCLIGHTFIXTURE", "NOTDEFINED"),
        cc_core::ComponentKind::Electrical => ("IFCBUILDINGELEMENTPROXY", "NOTDEFINED"),
        // Niches and wall openings are written as their walls' openings, never as products of their own.
        cc_core::ComponentKind::Generic
        | cc_core::ComponentKind::TitleBlock
        | cc_core::ComponentKind::Detail
        | cc_core::ComponentKind::Niche
        | cc_core::ComponentKind::WallOpening => ("IFCBUILDINGELEMENTPROXY", "NOTDEFINED"),
        cc_core::ComponentKind::Door => ("IFCDOOR", "DOOR"),
        cc_core::ComponentKind::Window => ("IFCWINDOW", "WINDOW"),
    };
    (entity, kind, "")
}

/// Current UTC time as `YYYY-MM-DDThh:mm:ss`.
fn now_utc() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days since 1970-01-01 to civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cc_core::Category;
    use std::collections::HashSet;

    /// Round sections export their exact area (they are written as circle
    /// profiles; their outlines are chorded), the column quantity with it.
    #[test]
    fn round_sections_export_their_exact_area() {
        let p = cc_core::from_ron(include_str!("../tests/fixtures/structure.ccad")).unwrap();
        let mut round = 0;
        for ty in p.types.values() {
            if !p.section_is_round(&ty.data) {
                continue;
            }
            let Some(exact) = p.exact_section_area(&ty.data) else { continue };
            round += 1;
            assert!((section_area(&p, &ty.data) - exact).abs() < 1e-12, "{}", ty.name);
        }
        assert!(round >= 2, "the fixture has a round column and a round tube");
    }

    fn sample() -> Project {
        cc_core::from_ron(include_str!("../../../examples/casa_simples.ccad")).unwrap()
    }

    fn export_sample() -> String {
        let options = ExportOptions { time_stamp: Some("2026-01-01T00:00:00".into()), file_name: "casa.ifc".into() };
        export(&sample(), &options)
    }

    fn count(text: &str, entity: &str) -> usize {
        text.matches(&format!("={entity}(")).count()
    }

    #[test]
    fn exports_every_element() {
        let project = sample();
        let text = export_sample();
        assert!(text.contains("FILE_SCHEMA(('IFC4'));"));
        assert!(text.contains("FILE_NAME('casa.ifc','2026-01-01T00:00:00',"));
        assert_eq!(count(&text, "IFCPROJECT"), 1);
        assert_eq!(count(&text, "IFCBUILDINGSTOREY"), project.levels.len());
        assert_eq!(count(&text, "IFCWALL"), project.elements_of(Category::Wall).count());
        let doors = project.elements_of(Category::Door).count();
        let windows = project.elements_of(Category::Window).count();
        assert!(doors > 0 && windows > 0);
        assert_eq!(count(&text, "IFCDOOR"), doors);
        assert_eq!(count(&text, "IFCWINDOW"), windows);
        assert_eq!(count(&text, "IFCOPENINGELEMENT"), doors + windows);
        assert_eq!(count(&text, "IFCRELFILLSELEMENT"), doors + windows);
        assert_eq!(count(&text, "IFCSLAB"), project.elements_of(Category::Floor).count());
        assert_eq!(count(&text, "IFCCOVERING"), project.elements_of(Category::Ceiling).count());
        assert_eq!(count(&text, "IFCROOF"), project.elements_of(Category::Roof).count());
        assert_eq!(count(&text, "IFCSPACE"), project.elements_of(Category::Room).count());
    }

    #[test]
    fn references_are_defined_and_ids_unique() {
        const ROOTED: &[&str] = &[
            "IFCPROJECT",
            "IFCSITE",
            "IFCBUILDING",
            "IFCBUILDINGSTOREY",
            "IFCWALL",
            "IFCOPENINGELEMENT",
            "IFCDOOR",
            "IFCWINDOW",
            "IFCSLAB",
            "IFCCOVERING",
            "IFCROOF",
            "IFCELEMENTQUANTITY",
        ];
        let text = export_sample();
        let data = &text[text.find("DATA;\n").unwrap()..];
        let mut defined = HashSet::new();
        let mut guids = HashSet::new();
        for line in data.lines().filter(|l| l.starts_with('#')) {
            let (name, rest) = line.split_once('=').unwrap();
            assert!(defined.insert(name.to_string()), "duplicate {name}");
            let (entity, args) = rest.split_once('(').unwrap();
            let rooted = entity.starts_with("IFCREL") || entity.ends_with("TYPE") || ROOTED.contains(&entity);
            if rooted {
                let gid = &args[1..23];
                assert_eq!(&args[23..24], "'", "{line}");
                assert!(guids.insert(gid.to_string()), "duplicate GlobalId {gid} in {line}");
            }
        }
        for line in data.lines().filter(|l| l.starts_with('#')) {
            let body = line.split_once('=').unwrap().1;
            let bytes = body.as_bytes();
            let mut i = 0;
            let mut in_str = false;
            while i < bytes.len() {
                match bytes[i] {
                    b'\'' => in_str = !in_str,
                    b'#' if !in_str => {
                        let end = (i + 1..bytes.len()).find(|&j| !bytes[j].is_ascii_digit()).unwrap_or(bytes.len());
                        let name = &body[i..end];
                        assert!(defined.contains(name), "undefined {name} in {line}");
                        i = end;
                        continue;
                    }
                    _ => {}
                }
                i += 1;
            }
        }
    }

    #[test]
    fn global_ids_come_from_persistent_ids() {
        let project = sample();
        let text = export(&project, &ExportOptions::default());
        let wall = project.elements_of(Category::Wall).next().unwrap();
        assert!(text.contains(&format!("IFCWALL('{}'", encode(wall.uid.0))));
        assert!(text.contains(&format!("IFCPROJECT('{}'", encode(project.info.uid.0))));
        assert!(text.contains("'Pset_WallCommon'"));
    }

    #[test]
    fn export_is_deterministic() {
        assert_eq!(export_sample(), export_sample());
    }

    #[test]
    fn non_ascii_names_are_encoded() {
        let text = export_sample();
        assert!(text.is_ascii());
        // "Térreo", the ground level of the sample.
        assert!(text.contains(r"'T\X2\00E9\X0\rreo'"));
    }

    #[test]
    fn time_stamp_format() {
        let ts = now_utc();
        assert_eq!(ts.len(), 19);
        assert_eq!(&ts[4..5], "-");
        assert_eq!(&ts[10..11], "T");
    }
}
