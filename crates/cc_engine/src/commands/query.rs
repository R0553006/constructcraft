//! Reading the model: categories, levels, types, elements, views, materials, schedules.

use super::variant;
use crate::error::{EngineError, Result};
use crate::refs::{self, Ref};
use crate::registry::{Command, CommandKind};
use crate::session::Session;
use crate::t;
use cc_core::{Category, ElementId, ElementKind, ViewCategory, ViewId};
use cc_geom::polygon;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// `FloorPlan` → `floor_plan`.
pub(crate) fn snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

pub(crate) fn view_category(name: &str) -> Result<ViewCategory> {
    ViewCategory::ALL
        .into_iter()
        .find(|c| snake(&format!("{c:?}")) == name.trim().to_ascii_lowercase())
        .ok_or_else(|| EngineError::invalid(format!("unknown view category '{name}'")))
}

fn to_json<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

/// Element categories with their display names and how many elements and types each has.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CategoriesList {}

impl Command for CategoriesList {
    const NAME: &'static str = "categories_list";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        Ok(Category::NAMED
            .into_iter()
            .map(|c| {
                json!({
                    "category": refs::category_name(c),
                    "label": crate::i18n::tr(c.key()),
                    "elements": p.elements.values().filter(|e| e.category() == c).count(),
                    "types": p.types_of(c).count(),
                })
            })
            .collect())
    }
}

/// Levels from the lowest, with their elevations (meters).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LevelsList {}

impl Command for LevelsList {
    const NAME: &'static str = "levels_list";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        Ok(s.project().levels.iter().map(|l| json!({"id": l.id.0, "name": l.name, "elevation": l.elevation})).collect())
    }
}

/// Types, optionally of one category.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TypesList {
    /// Category name (`wall`, `door`, `component`…).
    #[serde(default)]
    pub category: Option<String>,
}

impl Command for TypesList {
    const NAME: &'static str = "types_list";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let category = self.category.as_deref().map(refs::category).transpose()?;
        let p = s.project();
        Ok(p.types
            .values()
            .filter(|t| category.is_none_or(|c| t.category() == c))
            .map(|t| {
                json!({
                    "id": t.id.0,
                    "name": t.name,
                    "category": refs::category_name(t.category()),
                    "default": p.default_type(t.category()) == Some(t.id),
                    "in_use": p.elements.values().filter(|e| e.type_id == t.id).count(),
                })
            })
            .collect())
    }
}

pub(crate) fn type_json(s: &Session, id: cc_core::ElementTypeId) -> Option<Value> {
    let t = s.project().element_type(id)?;
    // A title block's pictures show as a summary, not their bytes.
    let params = match &t.data {
        cc_core::TypeData::Component { component, def } => {
            json!({ "component": component, "def": super::sheets::def_json(def) })
        }
        data => variant(to_json(data)).1,
    };
    // A column or beam type shows its profile by name (null without one).
    let mut params = params;
    if let (cc_core::TypeData::Column { profile, .. } | cc_core::TypeData::Beam { profile, .. }, Some(o)) =
        (&t.data, params.as_object_mut())
    {
        let name = profile.and_then(|id| s.project().profile(id)).map(|f| f.name.clone());
        o.insert("profile".into(), json!(name));
    }
    // A pipe type shows its series by code, and derived sizes.
    let mut derived = serde_json::Map::new();
    if let (cc_core::TypeData::Pipe { series: Some(id), .. }, Some(o)) = (&t.data, params.as_object_mut()) {
        let code = s.project().pipe_series_by_id(*id).map(|x| x.code.clone());
        o.insert("series".into(), json!(code));
    }
    super::pipes::type_derived(s.project(), t, &mut derived);
    let mut out = json!({
        "id": t.id.0,
        "name": t.name,
        "category": refs::category_name(t.category()),
        "params": params,
        "info": to_json(&t.info),
    });
    if let (false, Some(o)) = (derived.is_empty(), out.as_object_mut()) {
        o.insert("derived".into(), Value::Object(derived));
    }
    Some(out)
}

/// A type with all its parameters (`params`, editable with `type_set`) and identity data (`info`).
/// A title block's pictures show as `format`, `width`, `height` (pixels) and `bytes`, not their
/// bytes; `component_sheet_piece_set` replaces them.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TypeGet {
    /// Type id or name.
    #[serde(rename = "type")]
    pub type_ref: Ref,
}

impl Command for TypeGet {
    const NAME: &'static str = "type_get";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::element_type(s.project(), &self.type_ref)?;
        type_json(s, id).ok_or_else(|| EngineError::not_found("type"))
    }
}

/// Elements, optionally of one category, level and/or type, or only those
/// shown in a view (all the instances of a type visible in it, for example),
/// with a short summary each.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsList {
    /// Category name (`wall`, `door`, `component`…); see `categories_list`.
    #[serde(default)]
    pub category: Option<String>,
    /// Level id or name.
    #[serde(default)]
    pub level: Option<Ref>,
    /// Type id or name: only its instances.
    #[serde(default, rename = "type")]
    pub type_ref: Option<Ref>,
    /// View id or name: only the elements the view shows.
    #[serde(default)]
    pub view: Option<Ref>,
}

impl Command for ElementsList {
    const NAME: &'static str = "elements_list";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let category = self.category.as_deref().map(refs::category).transpose()?;
        let level = self.level.as_ref().map(|l| refs::level(p, l)).transpose()?;
        let type_id = self.type_ref.as_ref().map(|t| refs::element_type(p, t)).transpose()?;
        let shown: Option<std::collections::BTreeSet<ElementId>> = match &self.view {
            Some(v) => {
                let view = refs::view(p, v)?;
                // A schedule draws as a table (for sheets) that shows no element: `schedule_table` lists them.
                if matches!(p.view(view).map(|v| &v.kind), Some(cc_core::ViewKind::Schedule { .. })) {
                    return Err(EngineError::invalid(t!("msg-view-not-graphical")));
                }
                let drawing = s.drawing(view).ok_or_else(|| EngineError::invalid(t!("msg-view-not-graphical")))?;
                Some(drawing.prims.iter().filter_map(cc_views::Prim::element).collect())
            }
            None => None,
        };
        let p = s.project();
        Ok(p.elements
            .values()
            .filter(|e| category.is_none_or(|c| e.category() == c) && level.is_none_or(|l| e.level == l))
            .filter(|e| type_id.is_none_or(|t| e.type_id == t))
            .filter(|e| shown.as_ref().is_none_or(|ids| ids.contains(&e.id)))
            .map(|e| {
                json!({
                    "id": e.id.0,
                    "category": refs::category_name(e.category()),
                    "type": p.type_name(e.type_id),
                    "level": p.level_name(e.level),
                    "mark": e.mark,
                })
            })
            .collect())
    }
}

/// Full description of an element: everything `element_set` can change, plus derived values.
pub(crate) fn element_json(s: &mut Session, id: ElementId) -> Option<Value> {
    let e = s.project().element(id)?.clone();
    let params = super::cad::params(&e.kind);
    // A bar tag's text, as its view writes it.
    let tag_text = match &e.kind {
        ElementKind::BarTag(t) => super::bar_marks::tag_text(s, t),
        _ => None,
    };
    // The marks of a reinforcement set's bars, each once.
    let bar_marks: Vec<String> = {
        let (p, g) = s.project_and_geometry();
        match g.rebar.contains_key(&id) {
            true => cc_geom::bar_marks::resolve(p, &g.rebar).of_set(id).into_iter().map(|m| m.mark.clone()).collect(),
            false => Vec::new(),
        }
    };
    // The walls an interior elevation marker can show, clockwise from north.
    // A property line's table, area and misclosure.
    let property_line = match &e.kind {
        ElementKind::PropertyLine(l) => Some(super::property_line::report(s.project(), l)),
        _ => None,
    };
    let marker_walls = match &e.kind {
        ElementKind::InteriorMarker(m) => {
            let phase = s.doc.creation_phase;
            let (p, g) = s.project_and_geometry();
            let faces = cc_views::interior::wall_faces(p, g, e.level, m, phase);
            Some(json!(faces.iter().map(|f| json!({ "wall": f.wall.0, "length": f.length })).collect::<Vec<_>>()))
        }
        _ => None,
    };
    let p = s.project();
    let mut derived = serde_json::Map::new();
    match &e.kind {
        ElementKind::Wall(w) => {
            derived.insert("length".into(), json!(p.wall_length(&e, w)));
            if let Some(arc) = w.arc() {
                // The location line's circle and the turn from start to end.
                derived.insert("center".into(), json!(arc.center.to_array()));
                derived.insert("radius".into(), json!(arc.radius));
                derived.insert("sweep".into(), json!(arc.sweep.to_degrees()));
            }
            // A spline wall's curve: segments, least radii, knots (`length` is its centerline's).
            if let Some(spline) = super::wall_spline::derived(p, &e, w) {
                derived.insert("spline".into(), spline);
            }
            // A slanted wall's lean: angle, how far its top stands out, thickness square to its faces.
            if let Some(slant) = super::wall_slant::derived(p, &e, w) {
                derived.insert("slant".into(), slant);
            }
            derived.insert("height".into(), json!(p.wall_height(&e, w)));
            derived.insert("thickness".into(), json!(p.thickness_of(&e)));
            // The face of its elevation profile: area, lowest and highest points above its base, span.
            if let Some(profile) = &w.profile {
                derived.insert("profile".into(), super::wall_profile::derived(profile));
            }
        }
        ElementKind::Beam(b) => {
            derived.insert("length".into(), json!(b.length()));
            if b.end_offset.is_some() || b.arc().is_some() {
                derived.insert("true_length".into(), json!(b.true_length()));
            }
            if let Some(arc) = b.arc() {
                // The location line's circle and the turn from start to end.
                derived.insert("center".into(), json!(arc.center.to_array()));
                derived.insert("radius".into(), json!(arc.radius));
                derived.insert("sweep".into(), json!(arc.sweep.to_degrees()));
            }
        }
        ElementKind::Foundation(f) if matches!(f.shape, cc_core::FoundationShape::Strip { .. }) => {
            derived.insert("length".into(), json!(f.shape.strip_length()));
            if let Some(arc) = f.shape.arc() {
                // The centerline's circle and the turn from start to end.
                derived.insert("center".into(), json!(arc.center.to_array()));
                derived.insert("radius".into(), json!(arc.radius));
                derived.insert("sweep".into(), json!(arc.sweep.to_degrees()));
            }
        }
        ElementKind::Railing(r) => {
            derived.insert("length".into(), json!(cc_geom::railing_length(p, &e, r)));
        }
        ElementKind::Sweep(sw) => {
            derived.insert("length".into(), json!(sw.length()));
        }
        ElementKind::SteelBuilding(b) => super::steel_building::derived(p, b, &mut derived),
        ElementKind::WallFraming(f) => super::wall_framing::derived(p, f, &mut derived),
        ElementKind::Truss(t) => super::framing::derived(t, &mut derived),
        ElementKind::Bracing(b) => super::bracing::derived(b, &mut derived),
        ElementKind::InteriorMarker(_) => {
            derived.insert("views".into(), super::interior::marker_views(p, e.id));
            if let Some(walls) = marker_walls {
                derived.insert("walls".into(), walls);
            }
        }
        ElementKind::Shaft(sh) => {
            let (bottom, top) = p.shaft_span(&e, sh);
            derived.insert("bottom".into(), json!(bottom));
            derived.insert("top".into(), json!(top));
            derived.insert("area".into(), json!(cc_geom::polygon::area(&sh.outline)));
            // The floors, ceilings and roofs it cuts.
            let cuts: Vec<u64> =
                p.elements.values().filter(|o| o.shaft_cuts().contains(&sh.outline)).map(|o| o.id.0).collect();
            derived.insert("cuts".into(), json!(cuts));
        }
        ElementKind::Stair(st) => {
            if let Some(g) = cc_geom::stair_geom(p, &e, st) {
                derived.insert("run".into(), json!(g.run()));
                derived.insert("check".into(), json!(g.check));
            }
        }
        ElementKind::Ramp(r) => {
            if let Some(g) = cc_geom::ramp_geom(p, &e, r) {
                derived.insert("run".into(), json!(g.run()));
                derived.insert("check".into(), json!(g.check));
            }
        }
        ElementKind::BarTag(_) => {
            if let Some(text) = &tag_text {
                derived.insert("text".into(), json!(text));
            }
        }
        ElementKind::LevelMark(m) => {
            if let (Some(view), Some(ty)) = (p.view(m.view), p.element_type(e.type_id)) {
                if let Some(levels) = cc_geom::level_mark::levels(p, view, m) {
                    derived.insert("finished".into(), json!(levels.finished));
                    derived.insert("raw".into(), json!(levels.raw));
                }
                if let Some(texts) = cc_views::level_marks::texts(p, view, m, &ty.data) {
                    derived.insert("texts".into(), json!(texts));
                }
            }
        }
        ElementKind::Pipe(_)
        | ElementKind::Conduit(_)
        | ElementKind::CableTray(_)
        | ElementKind::LightningConductor(_) => {
            let seg = e.as_segment()?;
            if let ElementKind::LightningConductor(c) = &e.kind {
                derived.insert("role".into(), json!(c.role.name()));
                let diameter = p.element_type(e.type_id).and_then(|t| t.diameter()).unwrap_or(0.0);
                derived.insert("section_mm2".into(), json!(std::f64::consts::PI * (diameter * 500.0).powi(2)));
            }
            derived.insert("length".into(), json!(seg.length()));
            derived.insert("slope".into(), json!(seg.slope()));
            let systems: Vec<Value> = seg
                .systems
                .iter()
                .filter_map(|id| p.system(*id).map(|sys| json!({"id": id.0, "name": sys.name, "code": sys.code})))
                .collect();
            derived.insert("systems".into(), json!(systems));
        }
        ElementKind::CadImport(c) => super::cad::derived(c, &mut derived),
        ElementKind::DetailLine(l) => {
            let length: f64 = l.curve.points().windows(2).map(|w| w[0].distance(w[1])).sum();
            derived.insert("length".into(), json!(length));
            derived.insert("style_name".into(), json!(l.style.code(&p.line_styles)));
        }
        ElementKind::DetailComponent(_) => super::detail_component::derived(p, &e, &mut derived),
        ElementKind::FilledRegion(r) | ElementKind::MaskingRegion(r) => {
            derived.insert("area".into(), json!(r.area()));
            derived.insert("perimeter".into(), json!(r.perimeter()));
            derived.insert("boundary_name".into(), json!(r.boundary.map(|b| b.code(&p.line_styles))));
        }
        ElementKind::Component(c) => {
            if let Some(mep) = p.mep_data(&e) {
                derived.insert("mep".into(), to_json(&mep));
            }
            if let Some(sys) = c.system.and_then(|id| p.system(id)) {
                derived.insert("system_name".into(), json!(sys.name));
            }
            if let Some(cc_core::TypeData::Component { def, .. }) = p.element_type(e.type_id).map(|t| &t.data)
                && def.has_script()
            {
                let errors = super::component_script::script_errors(p, e.type_id, def, Some(e.id));
                derived.insert("script_errors".into(), json!(errors));
            }
        }
        _ => {}
    }
    // A column's or beam's section: its profile and properties (mass with its material's density).
    if matches!(e.kind, ElementKind::Column(_) | ElementKind::Beam(_))
        && let Some(sec) = p.element_type(e.type_id).and_then(|t| super::profiles::section(p, &t.data))
    {
        let props = &sec.properties;
        derived.insert(
            "section".into(),
            json!({
                "profile": sec.profile,
                "area": props.area,
                "linear_mass": sec.has_density.then_some(props.linear_mass),
                "ix": props.ix,
                "iy": props.iy,
                "wx": props.wx,
                "wy": props.wy,
            }),
        );
    }
    // A column's faces, in the order `rebar_create` takes bars face by face.
    if matches!(e.kind, ElementKind::Column(_))
        && let Some(ty) = p.element_type(e.type_id)
    {
        let names = cc_geom::rebar::column_face_names(p, &ty.data);
        let faces: Vec<Value> = cc_geom::rebar::column_faces(p, &ty.data, 0.0)
            .iter()
            .zip(names)
            .enumerate()
            .map(|(i, (f, name))| json!({"index": i, "name": name, "curved": f.is_curved(), "length": f.length()}))
            .collect();
        if !faces.is_empty() {
            derived.insert("faces".into(), json!(faces));
        }
    }
    let pinned = p.is_pinned(id);
    let (phase_created, phase_demolished) = super::phases::element_phases_json(p, &e);
    let design_option = super::design_options::option_ref_json(p, e.design_option);
    let joined_with: Vec<u64> = p.joined_with(id).map(|j| j.0).collect();
    let group = p.group_of(id).map(|g| g.0);
    let level = json!({"id": e.level.0, "name": p.level_name(e.level)});
    let type_ = json!({"id": e.type_id.0, "name": p.type_name(e.type_id)});
    let roof_type = match &e.kind {
        ElementKind::Roof(_) => s.project().element_type(e.type_id).map(|t| t.data.clone()),
        _ => None,
    };
    let pad_ids: Vec<ElementId> = p.pads_of(id).map(|(e, _)| e.id).collect();
    if let Some((cables, length)) = p.outlet_cable(&e) {
        // A data outlet: its cables to the rack and the estimated length of each.
        derived.insert("cables".into(), json!(cables));
        derived.insert("cable_length".into(), json!(length));
    }
    // A pipe: its type's inside diameter, wall, series and size.
    if let (ElementKind::Pipe(_), Some(t)) = (&e.kind, p.element_type(e.type_id)) {
        super::pipes::type_derived(p, t, &mut derived);
    }
    super::piles::derived(p, &e, &mut derived);
    // The pile caps a beam may be framed into.
    let caps: std::collections::BTreeSet<ElementId> = match &e.kind {
        ElementKind::Beam(_) => p.elements.values().filter(|x| p.pile_cap(x).is_some()).map(|x| x.id).collect(),
        _ => Default::default(),
    };
    let type_layers: Vec<cc_core::Layer> = p.element_type(e.type_id).map(|t| t.layers().to_vec()).unwrap_or_default();
    let geom = s.element_geometry(id);
    if geom.solids_of(id).next().is_some() {
        derived.insert("volume".into(), json!(geom.volume(id)));
    }
    // A pipe: its length less the laying lengths of its catalog fittings.
    if let (ElementKind::Pipe(_), Some(cut)) = (&e.kind, geom.pipe_cut_length(id)) {
        derived.insert("cut_length".into(), json!(cut));
    }
    // A layered wall's layers: material, thickness, net volume and their lowest and highest
    // points above the wall's base (each layer's own extent, see `cc_core::layer_extent`).
    if let Some(w) = geom.walls.get(&id).filter(|w| w.curtain.is_none() && !w.layers.is_empty()) {
        let volumes = w.layer_volumes();
        let layers: Vec<Value> = type_layers
            .iter()
            .enumerate()
            .map(|(k, l)| {
                let range = w.layer_range(k);
                json!({
                    "material": l.material,
                    "thickness": l.thickness,
                    "volume": volumes.get(k).copied().unwrap_or(0.0),
                    "base": range.map(|r| r.0 - w.base_z),
                    "top": range.map(|r| r.1 - w.base_z),
                })
            })
            .collect();
        derived.insert("layers".into(), json!(layers));
    }
    // A niche: its recess as the wall cut it (none when it overlaps another opening).
    if let ElementKind::Niche(h) = &e.kind
        && let Some((wall, r)) = geom.walls.get(&h.host).and_then(|w| w.recess_of(id).map(|r| (w, r)))
    {
        derived.insert("width".into(), json!(r.u1 - r.u0));
        derived.insert("height".into(), json!(r.z1 - r.z0));
        derived.insert("depth".into(), json!(r.depth));
        derived.insert("face".into(), json!(if r.side > 0.0 { "left" } else { "right" }));
        derived.insert("volume".into(), json!(wall.recess_volume(r)));
    }
    // A wall opening: the hole as the wall was cut (none when it lies outside a profiled wall).
    if let ElementKind::WallOpening(h) = &e.kind
        && let Some((wall, o)) =
            geom.walls.get(&h.host).and_then(|w| w.openings.iter().find(|o| o.element == id).map(|o| (w, o)))
    {
        derived.insert("width".into(), json!(o.u1 - o.u0));
        derived.insert("height".into(), json!(o.z1 - o.z0));
        derived.insert("sill".into(), json!(o.z0 - wall.base_z));
        derived.insert("area".into(), json!((o.u1 - o.u0) * (o.z1 - o.z0)));
    }
    // A foundation's plan area, exact for arc strips and slabs drawn with curves.
    if let Some(f) = geom.foundations.get(&id) {
        derived.entry("area").or_insert_with(|| json!(f.area()));
    }
    if let Some(g) = geom.topographies.get(&id) {
        super::topography::derived(g, &mut derived);
        // The earthworks of its pads.
        let pads: Vec<&cc_geom::pad::PadGeom> = pad_ids.iter().filter_map(|p| geom.pads.get(p)).collect();
        if let (false, Some(Value::Object(t))) = (pads.is_empty(), derived.get_mut("topography")) {
            t.insert("cut".into(), json!(pads.iter().map(|g| g.cut).sum::<f64>()));
            t.insert("fill".into(), json!(pads.iter().map(|g| g.fill).sum::<f64>()));
        }
    }
    if let Some(g) = geom.pads.get(&id) {
        super::pad::derived(g, &mut derived);
    }
    if let Some(beam) = geom.beams.get(&id) {
        // Where each end is framed: a column's face, other beams, or free.
        let framing = |end: cc_geom::BeamEnd| match end {
            cc_geom::BeamEnd::Free => json!("free"),
            cc_geom::BeamEnd::Beam => json!("beam"),
            // A tie beam framed into a pile cap's face.
            cc_geom::BeamEnd::Column(c) if caps.contains(&c) => json!({"pile_cap": c.0}),
            cc_geom::BeamEnd::Column(c) => json!({"column": c.0}),
        };
        derived.insert("cut_length".into(), json!(beam.cut_length()));
        derived.insert("start_join".into(), framing(beam.start));
        derived.insert("end_join".into(), framing(beam.end));
    }
    if let Some(v) = geom.valves.get(&id) {
        // Where the valve sits, its kind and its pipe's diameter.
        derived.insert("point".into(), json!(v.point.to_array()));
        derived.insert("kind".into(), json!(v.kind.name()));
        derived.insert("diameter".into(), json!(v.diameter));
        // Unit direction of the stem.
        derived.insert("stem".into(), json!(v.up.to_array()));
    }
    if let Some(c) = geom.connections.get(&id) {
        super::connection::derived(c, &mut derived);
    }
    if let Some(t) = geom.segments.get(&id).and_then(|g| g.tray) {
        derived.insert("width".into(), json!(t.width));
        derived.insert("height".into(), json!(t.height));
        derived.insert("style".into(), json!(t.style.name()));
    }
    if let Some(set) = geom.rebar.get(&id) {
        derived.insert("count".into(), json!(set.count()));
        derived.insert("bar_length".into(), json!(set.bar_length()));
        derived.insert("total_length".into(), json!(set.total_length()));
        derived.insert("weight".into(), json!(set.weight()));
        // The bars by length (to the millimeter), longest first: a slab's bars each have their own.
        let mut lengths: std::collections::BTreeMap<i64, usize> = std::collections::BTreeMap::new();
        for bar in &set.bars {
            *lengths.entry((bar.length() * 1000.0).round() as i64).or_default() += 1;
        }
        let bars: Vec<Value> =
            lengths.iter().rev().map(|(mm, count)| json!({"length": *mm as f64 / 1000.0, "count": count})).collect();
        derived.insert("bars".into(), json!(bars));
        // The marks of its bars, in the order they first have them, and what a meter of bar weighs.
        derived.insert("marks".into(), json!(bar_marks));
        derived.insert("mass_per_meter".into(), json!(set.mass_per_meter()));
    }
    if let Some(lines) = geom.roof_ridges.get(&id) {
        // Ridges, hips and valleys in plan.
        derived.insert("ridges".into(), json!(lines.iter().map(|(a, b)| [[a.x, a.y], [b.x, b.y]]).collect::<Vec<_>>()));
    }
    if let ElementKind::Roof(r) = &e.kind {
        // A join counts the part each roof keeps.
        let join = geom.roof_joins.get(&id);
        let plan_area = join.filter(|j| j.active()).map_or_else(|| cc_geom::roofs::plan_area(r), |j| j.plan_area);
        derived.insert("plan_area".into(), json!(plan_area));
        if let Some(j) = join {
            derived.insert("join".into(), super::roof_join::join_json(j));
        }
        if let (Some(cc_core::TypeData::Roof { covering, framing, .. }), Some(g)) =
            (&roof_type, geom.roof_framing.get(&id))
        {
            let (covering, framing, g) = (*covering, framing, g);
            derived.insert("roofing".into(), super::roofing::roof_json(covering, framing.system, g));
        }
    }
    if let ElementKind::RoomSeparator(l) = &e.kind {
        derived.insert("length".into(), json!(l.length()));
    }
    if let Some(report) = property_line {
        derived.insert("property_line".into(), report);
    }
    if let Some(boundary) = geom.rooms.get(&id) {
        derived.insert("area".into(), json!(polygon::area(boundary)));
        derived.insert("perimeter".into(), json!(polygon::perimeter(boundary)));
        // The area times the room's height, as schedules and `{Volume}` in room tags give it.
        if let ElementKind::Room(r) = &e.kind {
            derived.insert("volume".into(), json!(polygon::area(boundary) * r.height));
        }
        derived.insert("boundary".into(), json!(boundary.iter().map(|q| [q.x, q.y]).collect::<Vec<_>>()));
    }
    if let Some(g) = geom.masses.get(&id).cloned() {
        derived.insert("volume".into(), json!(g.volume));
        derived.insert("floor_area".into(), json!(g.floor_area()));
        derived.insert("floors".into(), json!(super::mass::floors_json(s.project(), &g)));
    }
    Some(json!({
        "id": id.0,
        "category": refs::category_name(e.category()),
        "level": level,
        "type": type_,
        "mark": e.mark,
        "comments": e.comments,
        "pinned": pinned,
        "phase_created": phase_created,
        "phase_demolished": phase_demolished,
        "design_option": design_option,
        "joined_with": joined_with,
        "group": group,
        "params": params,
        "derived": derived,
    }))
}

/// An element with all its parameters (`params`, editable with `element_set`) and derived values
/// (length, height, thickness, volume, room area and perimeter; for beams the length after joins
/// and what each end is framed into; for columns and beams the `section`: profile name, area,
/// mass per length with the material's density (null without one), `ix`, `iy`, `wx`, `wy`).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementGet {
    /// Element id.
    pub id: u64,
}

impl Command for ElementGet {
    const NAME: &'static str = "element_get";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::element(s.project(), self.id)?;
        element_json(s, id).ok_or_else(|| EngineError::not_found("element"))
    }
}

pub(crate) fn view_json(s: &Session, id: ViewId) -> Option<Value> {
    let v = s.project().view(id)?;
    let (_, params) = variant(to_json(&v.kind));
    let (phase, phase_filter) = super::phases::view_phase_json(s.project(), v);
    let (crop, callout) = super::callout::view_callout_json(s.project(), v);
    Some(json!({
        "id": v.id.0,
        "name": v.name,
        "category": snake(&format!("{:?}", v.category())),
        "scale": v.scale,
        "scale_text": cc_core::scale::label(s.project().measurement_system(), v.scale),
        "detail": v.detail.name(),
        "visual_style": v.style().name(),
        "params": params,
        "template": v.template.map(|t| t.0),
        "phase": phase,
        "phase_filter": phase_filter,
        "design_options": super::design_options::view_options_json(s.project(), v),
        "crop": crop,
        "crop_settings": if v.kind.croppable() { crate::commands::views::crop_settings_arg(&v.crop_settings) } else { Value::Null },
        "callout": callout,
        "sun": super::sun::view_sun_json(s.project(), v),
        "render": serde_json::to_value(&v.render).unwrap_or(Value::Null),
        "shading": if v.kind.takes_sun() { serde_json::to_value(v.shading).unwrap_or(Value::Null) } else { Value::Null },
        "tag_types": super::tags::view_tag_types_json(s.project(), v),
        "mark_type": super::view_marks::view_mark_type_json(s.project(), v),
        "hidden_section_heads": super::view_marks::hidden_section_heads_json(v),
        "section_lines": super::view_marks::section_lines_json(v),
        "level_heads": super::level_heads::view_level_heads_json(s.project(), v),
        "rebar": v.shows_rebar(),
        "fitting_tags": v.takes_fitting_tags().then_some(v.fitting_tags),
    }))
}

/// Views (plans, ceiling plans, elevations, sections, 3D, legends, drafting views, schedules, sheets),
/// optionally of one category.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewsList {
    /// `floor_plan`, `ceiling_plan`, `three_d`, `elevation`, `section`, `legend`, `drafting`, `schedule`,
    /// `diagram` or `sheet`.
    #[serde(default)]
    pub category: Option<String>,
}

impl Command for ViewsList {
    const NAME: &'static str = "views_list";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let category = self.category.as_deref().map(view_category).transpose()?;
        Ok(s.project()
            .views
            .values()
            .filter(|v| category.is_none_or(|c| v.category() == c))
            .map(|v| json!({"id": v.id.0, "name": v.name, "category": snake(&format!("{:?}", v.category()))}))
            .collect())
    }
}

/// A view with all its parameters (`params`, editable with `view_set`), its
/// `scale` denominator and `scale_text`, the scale as the project writes it
/// (`1:50`, or `1/4" = 1'-0"` in imperial projects), and its `sun`: null,
/// or the settings `view_set` takes plus `derived` (azimuth and altitude,
/// `above_horizon`, the current frame's `date` and `time`, `sunrise` and
/// `sunset`, the number of `frames`, `site_known` and whether it is the
/// `conventional` sun), and its `shading` (`ambient` and `shadow`, null for
/// views that take no sun).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewGet {
    /// View id or name.
    pub view: Ref,
}

impl Command for ViewGet {
    const NAME: &'static str = "view_get";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::view(s.project(), &self.view)?;
        view_json(s, id).ok_or_else(|| EngineError::not_found("view"))
    }
}

/// Materials with their colors and how many types use each.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialsList {}

impl Command for MaterialsList {
    const NAME: &'static str = "materials_list";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        Ok(p.materials
            .iter()
            .enumerate()
            .map(|(i, m)| {
                json!({
                    "index": i,
                    "name": m.name,
                    "color": m.color,
                    "used_by_types": p.material_users(&m.name).len(),
                })
            })
            .collect())
    }
}

/// A material with all its fields (editable with `material_set`).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialGet {
    /// Material name (or index in `materials_list`).
    pub material: Ref,
}

impl Command for MaterialGet {
    const NAME: &'static str = "material_get";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let name = refs::material(s.project(), &self.material)?;
        s.project()
            .material(&name)
            .map(super::materials::material_json)
            .ok_or_else(|| EngineError::not_found("material"))
    }
}

/// A schedule table as JSON: translated headers, rows (with their element;
/// group headings marked `heading`), totals and any table under it (`summary`, with its `caption`).
fn table_json(table: &cc_views::Table, cell: &dyn Fn(&cc_views::Cell) -> String) -> Value {
    let rows: Vec<Value> = table
        .rows
        .iter()
        .map(|r| {
            let mut row = json!({"element": r.element.0, "cells": r.cells.iter().map(cell).collect::<Vec<_>>()});
            if r.heading {
                row["heading"] = json!(true);
            }
            if r.footer {
                row["footer"] = json!(true);
            }
            row
        })
        .collect();
    let mut out = json!({
        "headers": table.header_texts(&|key| crate::i18n::tr(key)),
        "rows": rows,
        "totals": table.totals,
    });
    if let Some(caption) = table.caption {
        out["caption"] = json!(crate::i18n::tr(caption));
    }
    if let Some(summary) = &table.summary {
        out["summary"] = table_json(summary, cell);
    }
    out
}
/// The table of a schedule view: headers, one row per element (with its id) and totals,
/// formatted with the project units.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleTable {
    /// Schedule view id or name.
    pub view: Ref,
}

impl Command for ScheduleTable {
    const NAME: &'static str = "schedule_table";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::view(s.project(), &self.view)?;
        let table = s.schedule(id).ok_or_else(|| EngineError::invalid("not a schedule view"))?;
        let cell = |c: &cc_views::Cell| match c {
            cc_views::Cell::Text(t) => t.clone(),
            cc_views::Cell::Key(k) => crate::i18n::tr(k),
        };
        Ok(table_json(&table, &cell))
    }
}

/// The project's groups, by name: id, name, members, the group each was
/// placed from (`source`, or null) and its base point (`base`, the low
/// corner of its members' plan extents, where `group_place` puts `position`).
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupsList {}

impl Command for GroupsList {
    const NAME: &'static str = "groups_list";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let mut groups: Vec<(cc_core::GroupId, cc_core::Group)> =
            s.project().groups.iter().map(|(id, g)| (*id, g.clone())).collect();
        groups.sort_by(|a, b| a.1.name.cmp(&b.1.name).then(a.0.cmp(&b.0)));
        let mut out = Vec::new();
        for (id, g) in groups {
            let base = super::modify::group_base(s, id).map(|b| [b.x, b.y]);
            out.push(json!({
                "id": id.0,
                "name": g.name,
                "members": g.members.iter().map(|m| m.0).collect::<Vec<_>>(),
                "source": g.source.map(|s| s.0),
                "base": base,
            }));
        }
        Ok(Value::Array(out))
    }
}

/// Measure between two points of a view (meters on its plane: plan
/// coordinates in plans): the distance, its horizontal and vertical parts
/// and its angle. When both points lie on lines (`line_a`, `line_b`, each two
/// points) that are parallel, the distance between the lines is given too.
/// Nothing is created.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Measure {
    /// First point `[x, y]`.
    pub a: [f64; 2],
    /// Second point `[x, y]`.
    pub b: [f64; 2],
    /// The line the first point was taken on, as two points.
    #[serde(default)]
    pub line_a: Option<[[f64; 2]; 2]>,
    /// The line the second point was taken on, as two points.
    #[serde(default)]
    pub line_b: Option<[[f64; 2]; 2]>,
}

impl Command for Measure {
    const NAME: &'static str = "measure";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, _: &mut Session) -> Result<Value> {
        let a = refs::point(self.a)?;
        let b = refs::point(self.b)?;
        let d = b - a;
        let mut out = json!({
            "distance": d.length(),
            "dx": d.x,
            "dy": d.y,
            "angle": d.y.atan2(d.x).to_degrees().rem_euclid(360.0),
        });
        let line = |l: Option<[[f64; 2]; 2]>| -> Result<Option<(glam::DVec2, glam::DVec2)>> {
            l.map(|[p, q]| Ok((refs::point(p)?, refs::point(q)?))).transpose()
        };
        if let (Some((p, q)), Some((r, t))) = (line(self.line_a)?, line(self.line_b)?) {
            let (u, v) = ((q - p).normalize_or_zero(), (t - r).normalize_or_zero());
            if u != glam::DVec2::ZERO && u.perp_dot(v).abs() < 1e-6 {
                out["between_lines"] = json!((r - p).perp_dot(u).abs());
            }
        }
        Ok(out)
    }
}
