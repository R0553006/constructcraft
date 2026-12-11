//! Wall openings (issue #567): plain rectangular holes through a wall (a
//! passage with no door leaf or frame), hosted like doors and windows. A
//! wall opening type is a component of `ComponentKind::WallOpening` with an
//! opening and no pieces (`cc_core::openings::wall_opening_def`); the wall's
//! geometry opens through there as it does for a door (`cc_geom::Opening`).
//!
//! A wall opening's size is its type's: `wall_opening_create` and
//! `wall_opening_set` given a width or a height pick the wall opening type
//! of that size, or make one in the same undo step.

use super::create::{HostedArgs, hosted_at};
use super::{created, edit};
use crate::error::{EngineError, Result};
use crate::refs::{self, Ref};
use crate::registry::{Command, CommandKind};
use crate::session::Session;
use crate::t;
use cc_core::openings::{self, OpeningNames};
use cc_core::units::INCH;
use cc_core::{Category, ElementId, ElementKind, ElementType, ElementTypeId, MeasurementSystem, Project, TypeData};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Refuses an opening `width` wide centered `offset` along wall `host`
/// that would reach past either end of it (along the body centerline, as
/// openings are placed).
fn inside_wall(p: &Project, host: ElementId, offset: f64, width: f64) -> Result<()> {
    let e = p.element(host).ok_or_else(|| EngineError::not_found("wall"))?;
    let w = e.as_wall().ok_or_else(|| EngineError::invalid(format!("element {} is not a wall", host.0)))?;
    let (start, end) = p.wall_axis(e, w);
    let length = cc_core::Wall { start, end, ..w.clone() }.length();
    let half = width * 0.5;
    if offset - half < -SAME || offset + half > length + SAME {
        return Err(EngineError::rejected(format!(
            "the wall opening would reach past an end of its wall ({length:.3} m long)"
        )));
    }
    Ok(())
}

/// Widths and heights a wall opening type may have, meters.
const SIZE: (f64, f64) = (0.05, 20.0);
/// Sills a wall opening may have, meters.
pub const SILL: (f64, f64) = (0.0, 10.0);
/// Sizes closer than this are the same, meters.
const SAME: f64 = 1e-6;

/// Width, height and sill of a wall opening type made with no sizes given:
/// a passage 90 x 210 cm from the floor (3'-0" x 7'-0" in imperial projects).
fn default_sizes(p: &Project) -> (f64, f64, f64) {
    if p.measurement_system() == MeasurementSystem::Imperial {
        (36.0 * INCH, 84.0 * INCH, 0.0)
    } else {
        (0.9, 2.1, 0.0)
    }
}

fn in_range(v: f64, (lo, hi): (f64, f64), what: &str) -> Result<f64> {
    let v = refs::finite(v, what)?;
    if (lo..=hi).contains(&v) {
        Ok(v)
    } else {
        Err(EngineError::invalid(format!("{what} must be between {lo} and {hi} m")))
    }
}

/// A wall opening type of these sizes, named `name` or after its sizes (not yet in the project).
fn opening_type(
    p: &Project,
    name: Option<String>,
    (width, height, sill): (f64, f64, f64),
) -> Result<(String, TypeData)> {
    let (width, height) = (in_range(width, SIZE, "width")?, in_range(height, SIZE, "height")?);
    let sill = in_range(sill, SILL, "sill")?;
    let names = OpeningNames::new(&|key: &str| crate::i18n::tr(key));
    let component = names.wall_opening.clone();
    let def = openings::wall_opening_def(&names, (width, height, sill));
    let taken = |name: &str| p.types_of(Category::WallOpening).any(|t| t.name.trim() == name);
    let name = match name.map(|n| n.trim().to_string()) {
        Some(name) if name.is_empty() || taken(&name) => {
            return Err(EngineError::invalid(format!("the name '{name}' is empty or already used")));
        }
        Some(name) => name,
        None => {
            let base = if p.measurement_system() == MeasurementSystem::Imperial {
                let l = cc_views::format::length;
                format!("{component} {} x {}", l(width), l(height))
            } else {
                format!("{component} {:.0}x{:.0}", width * 100.0, height * 100.0)
            };
            let mut name = base.clone();
            let mut i = 1;
            while taken(&name) && i < 10_000 {
                i += 1;
                name = format!("{base} ({i})");
            }
            name
        }
    };
    Ok((name, TypeData::Component { component, def }))
}

/// Whether `ty` is a wall opening type `size` wide and tall.
fn has_size(ty: &ElementType, (width, height): (f64, f64)) -> bool {
    ty.opening_size().is_some_and(|(w, h)| (w - width).abs() < SAME && (h - height).abs() < SAME)
}

/// The type a wall opening takes: an existing one, or one to make (its name and data).
enum Pick {
    Existing(ElementTypeId),
    New(String, Box<TypeData>),
}

impl Pick {
    /// The type's id, made in this edit when it is new.
    fn id(self, e: &mut cc_core::EditCtx) -> ElementTypeId {
        match self {
            Pick::Existing(id) => id,
            Pick::New(name, data) => {
                let id = ElementTypeId(e.alloc_id());
                e.add_type(ElementType { id, name, data: *data, info: Default::default(), uid: Default::default() })
            }
        }
    }

    /// The type as it will be, to place the opening with.
    fn probe(&self, p: &Project) -> Result<ElementType> {
        let data = match self {
            Pick::Existing(id) => p.element_type(*id).ok_or_else(|| EngineError::not_found("type"))?.data.clone(),
            Pick::New(_, data) => (**data).clone(),
        };
        Ok(ElementType {
            id: ElementTypeId(0),
            name: String::new(),
            data,
            info: Default::default(),
            uid: Default::default(),
        })
    }
}

/// The wall opening type of `size`: `preferred` when it is that size, else
/// the first wall opening type of that size, else a new one whose new
/// openings stand `sill` above the wall's base.
fn type_of_size(p: &Project, preferred: Option<ElementTypeId>, size: (f64, f64), sill: f64) -> Result<Pick> {
    let fits = |id: ElementTypeId| p.element_type(id).is_some_and(|t| has_size(t, size));
    if let Some(id) = preferred.filter(|id| fits(*id)) {
        return Ok(Pick::Existing(id));
    }
    if let Some(t) = p.types_of(Category::WallOpening).find(|t| has_size(t, size)) {
        return Ok(Pick::Existing(t.id));
    }
    let (name, data) = opening_type(p, None, (size.0, size.1, sill))?;
    Ok(Pick::New(name, Box::new(data)))
}

/// Create a wall opening type: a plain hole `width` wide and `height` tall
/// through a wall, with no door, window or frame in it, its bottom `sill`
/// above the wall's base by default. Place wall openings with
/// `wall_opening_create`.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct WallOpeningTypeCreate {
    /// Type name, unique among wall opening types (default: the component's name and its width and height, in
    /// centimeters; in feet and inches in imperial projects).
    #[serde(default)]
    pub name: Option<String>,
    /// Width along the wall, meters (default 0.9; 3'-0" in imperial projects).
    #[serde(default)]
    pub width: Option<f64>,
    /// Height, meters (default 2.1; 7'-0" in imperial projects).
    #[serde(default)]
    pub height: Option<f64>,
    /// Height of its bottom above the wall's base in new wall openings, meters (default 0: from the floor).
    #[serde(default)]
    pub sill: Option<f64>,
}

impl Command for WallOpeningTypeCreate {
    const NAME: &'static str = "wall_opening_type_create";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let d = default_sizes(p);
        let sizes = (self.width.unwrap_or(d.0), self.height.unwrap_or(d.1), self.sill.unwrap_or(d.2));
        let (name, data) = opening_type(p, self.name, sizes)?;
        let id = edit(s, t!("tx-create-wall-opening-type"), |e| Ok(Pick::New(name, Box::new(data)).id(e)))?;
        Ok(super::query::type_json(s, id).unwrap_or_else(|| json!({ "id": id.0 })))
    }
}

/// Place a wall opening in a wall: a plain rectangular hole through it (a
/// passage with no door leaf or frame), centered on the wall unless `offset`
/// or `point` is given. Its size is its type's: given `width` or `height`,
/// it takes the wall opening type of that size (the other one from `type`,
/// or the first wall opening type), made in the same undo step when the
/// project has none. A project with no wall opening type gets a default one
/// (90 x 210 cm from the floor; 3'-0" x 7'-0" in imperial projects). The
/// wall opens through as it does for a door: plans show a gap where the cut
/// passes through the opening, 3D views, elevations and sections a hole.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct WallOpeningCreate {
    /// Id of the host wall; omit it to use the wall nearest `point`.
    #[serde(default)]
    pub wall: Option<u64>,
    /// Distance along the wall from its start to the opening's center, meters.
    #[serde(default)]
    pub offset: Option<f64>,
    /// A point near the wall: the opening is centered at its projection.
    #[serde(default)]
    pub point: Option<crate::refs::Point>,
    /// Height of its bottom above the wall's base, meters (default: the type's; 0 from the floor).
    #[serde(default)]
    pub sill: Option<f64>,
    /// Width along the wall, meters (default: the type's).
    #[serde(default)]
    pub width: Option<f64>,
    /// Height, meters (default: the type's).
    #[serde(default)]
    pub height: Option<f64>,
    /// Wall opening type id or name (default: the first wall opening type; one is made when the project has
    /// none).
    #[serde(default, rename = "type")]
    pub type_ref: Option<Ref>,
}

impl Command for WallOpeningCreate {
    const NAME: &'static str = "wall_opening_create";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let asked = match &self.type_ref {
            Some(r) => Some(refs::type_of(p, Category::WallOpening, Some(r))?),
            None => p.types_of(Category::WallOpening).next().map(|t| t.id),
        };
        let (dw, dh, dsill) = default_sizes(p);
        let base = asked.and_then(|id| p.element_type(id)).and_then(|t| t.opening_size());
        let sill = self.sill.map(|v| in_range(v, SILL, "sill")).transpose()?;
        let pick = match (asked, self.width, self.height) {
            (Some(id), None, None) => Pick::Existing(id),
            (_, w, h) => {
                let (bw, bh) = base.unwrap_or((dw, dh));
                let size = (in_range(w.unwrap_or(bw), SIZE, "width")?, in_range(h.unwrap_or(bh), SIZE, "height")?);
                type_of_size(p, asked, size, sill.unwrap_or(dsill))?
            }
        };
        let probe = pick.probe(p)?;
        if probe.category() != Category::WallOpening {
            return Err(EngineError::invalid("not a wall opening type"));
        }
        let args = HostedArgs {
            wall: self.wall,
            offset: self.offset,
            point: self.point,
            sill,
            type_ref: None,
            flip_facing: None,
            flip_hand: None,
        };
        let (hosted, level) = hosted_at(p, &args, &probe)?;
        let id = edit(s, t!("tx-create-wall-opening"), |e| {
            let type_id = pick.id(e);
            Ok(super::add_element(e, level, type_id, ElementKind::WallOpening(hosted)))
        })?;
        Ok(created(s, id))
    }
}

/// Change the size or the sill of wall openings. A new `width` or `height`
/// gives each opening the wall opening type of its new size (its type when
/// that is the size already, else the first of that size, else a new one
/// made in the same undo step), so the other openings of its old type keep
/// theirs. `sill` moves the openings up or down in their walls, `offset`
/// along them: with a new `width` it says where the resized opening's
/// center goes, so one jamb can move while the other stays (one undo step
/// for a jamb dragged in a view). An opening is never put past an end of
/// its wall.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct WallOpeningSet {
    /// Ids of the wall openings.
    pub ids: Vec<u64>,
    /// New width along the wall, meters.
    #[serde(default)]
    pub width: Option<f64>,
    /// New height, meters.
    #[serde(default)]
    pub height: Option<f64>,
    /// New height of the bottom above the wall's base, meters.
    #[serde(default)]
    pub sill: Option<f64>,
    /// New distance from the wall's start to the opening's center, along
    /// the wall, meters; the opening must lie wholly inside its wall.
    #[serde(default)]
    pub offset: Option<f64>,
}

impl Command for WallOpeningSet {
    const NAME: &'static str = "wall_opening_set";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let width = self.width.map(|v| in_range(v, SIZE, "width")).transpose()?;
        let height = self.height.map(|v| in_range(v, SIZE, "height")).transpose()?;
        let sill = self.sill.map(|v| in_range(v, SILL, "sill")).transpose()?;
        let offset = self.offset.map(|v| refs::finite(v, "offset")).transpose()?;
        // Each opening's new type, if its size changes; types made here are shared by openings of the same size.
        let mut changes: Vec<(ElementId, Option<usize>)> = Vec::new();
        let mut picks: Vec<((f64, f64), Pick)> = Vec::new();
        for &raw in &self.ids {
            let id = refs::element(p, raw)?;
            let e = p.element(id).ok_or_else(|| EngineError::not_found("element"))?;
            let ElementKind::WallOpening(h) = &e.kind else {
                return Err(EngineError::invalid(format!("element {raw} is not a wall opening")));
            };
            let current = p.element_type(e.type_id).and_then(|t| t.opening_size());
            if let Some(o) = offset {
                let Some((cw, _)) = current else {
                    return Err(EngineError::invalid(format!("wall opening {raw} has no size")));
                };
                inside_wall(p, h.host, o, width.unwrap_or(cw))?;
            }
            let pick = match (width, height, current) {
                (None, None, _) => None,
                (w, h_, Some((cw, ch))) => {
                    let size = (w.unwrap_or(cw), h_.unwrap_or(ch));
                    if (size.0 - cw).abs() < SAME && (size.1 - ch).abs() < SAME {
                        None
                    } else if let Some(i) =
                        picks.iter().position(|(z, _)| (z.0 - size.0).abs() < SAME && (z.1 - size.1).abs() < SAME)
                    {
                        Some(i)
                    } else {
                        let mut pick = type_of_size(p, Some(e.type_id), size, h.sill_height.clamp(SILL.0, SILL.1))?;
                        // Two new types of different sizes may not share a name.
                        if let Pick::New(name, _) = &mut pick {
                            let base = name.clone();
                            let mut i = 1;
                            while picks.iter().any(|(_, q)| matches!(q, Pick::New(n, _) if n == name)) && i < 10_000 {
                                i += 1;
                                *name = format!("{base} ({i})");
                            }
                        }
                        picks.push((size, pick));
                        Some(picks.len() - 1)
                    }
                }
                (_, _, None) => return Err(EngineError::invalid(format!("wall opening {raw} has no size"))),
            };
            changes.push((id, pick));
        }
        edit(s, t!("tx-modify"), |e| {
            let ids: Vec<ElementTypeId> = picks.into_iter().map(|(_, pick)| pick.id(e)).collect();
            for (id, pick) in &changes {
                let Some(x) = e.element_mut(*id) else { continue };
                if let Some(t) = pick.and_then(|i| ids.get(i)) {
                    x.type_id = *t;
                }
                if let Some(h) = x.as_hosted_mut() {
                    if let Some(v) = sill {
                        h.sill_height = v;
                    }
                    if let Some(o) = offset {
                        h.offset = o;
                    }
                }
            }
            Ok(())
        })?;
        let changed: Vec<u64> = changes.iter().map(|(id, _)| id.0).collect();
        Ok(json!({ "changed": changed }))
    }
}
