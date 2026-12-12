//! Views and sheets: create, change, duplicate, delete, place on sheets.

use super::query::view_json;
use super::{edit, merge, patch_variant};
use crate::error::{EngineError, Result};
use crate::refs::{self, Point, Ref, ScaleArg, point, positive};
use crate::registry::{Command, CommandKind};
use crate::session::Session;
use crate::t;
use cc_core::{
    CameraState, CropSettings, Direction, Project, RenderSettings, ShadingSettings, SheetSize, View, ViewCategory,
    ViewId, ViewKind, Viewport,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) fn view_out(s: &Session, id: ViewId) -> Value {
    view_json(s, id).unwrap_or(json!({ "id": id.0 }))
}

/// Create a view. `kind` is `floor_plan` or `ceiling_plan` (with `level`),
/// `section` (with `start`, `end` and optional `depth`), `elevation` (with
/// `direction`: north, south, east or west), `structural_plan` (with `level`:
/// a formwork plan of the structure, tagged), `plumbing_plan`,
/// `electrical_plan`, `communications_plan` and `lightning_plan` (with
/// `level`: the pipes, the conduits and devices, the structured cabling, or
/// the lightning protection, over the architecture, tagged), `three_d`, `analytical` (a 3D
/// view of the analytical model), `rebar` (a 3D view of the reinforcement), `legend` (all types),
/// `drafting` (a 2D view independent of the model, showing only the text,
/// dimensions and imported drawings placed in it; 1:10 by default), `schedule` (with `category`), `panel_diagram` (with `panel`: the
/// single-line diagram and load schedule of a distribution board; default
/// the only board) or `sheet` (with the paper and title block of the last sheet created and
/// the next number in its numbering, `E-01` → `E-02`; the first sheet is A3, ANSI B in
/// imperial projects, numbered `A101`, with the first title block type; `size`, `number`
/// and `title_block` choose them).
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct ViewCreate {
    /// `floor_plan`, `ceiling_plan`, `structural_plan`, `plumbing_plan`, `electrical_plan`,
    /// `communications_plan`, `lightning_plan`, `section`, `elevation`, `three_d`, `analytical`, `rebar`, `legend`, `drafting`, `schedule`, `panel_diagram` or `sheet`.
    pub kind: String,
    /// View name (default: by kind).
    #[serde(default)]
    pub name: Option<String>,
    /// Plans: level id or name (default: the lowest).
    #[serde(default)]
    pub level: Option<Ref>,
    /// Schedules: the category scheduled (default `wall`).
    #[serde(default)]
    pub category: Option<String>,
    /// Sections: start of the cut line.
    #[serde(default)]
    pub start: Option<Point>,
    /// Sections: end of the cut line.
    #[serde(default)]
    pub end: Option<Point>,
    /// Section depth beyond the cut line, meters (default 8).
    #[serde(default)]
    pub depth: Option<f64>,
    /// Elevations: `north`, `south` (default), `east` or `west`.
    #[serde(default)]
    pub direction: Option<String>,
    /// Scale: the denominator (e.g. 50 for 1:50), or text such as `"1:50"`
    /// or an imperial label like `"1/4\" = 1'-0\""` (48).
    #[serde(default)]
    pub scale: Option<ScaleArg>,
    /// Distribution board element id, for a panel diagram.
    #[serde(default)]
    pub panel: Option<u64>,
    /// Sheets: paper, `"A0"`…`"A4"`, `"ANSI A"`…`"ANSI E"`, `"ARCH A"`…`"ARCH E1"`, `"ARCH E"`,
    /// or `{width, height}` in millimeters (50 to 5000) (default: that of the last sheet created).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<super::sheets::SizeArg>,
    /// Sheets: the sheet number, not used by another sheet (default: the next in the
    /// numbering of the last sheet created).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    /// Sheets: the title block type (id or name), or `null` for none (default: that of
    /// the last sheet created).
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub title_block: Option<Option<Ref>>,
}

fn count(p: &Project, c: ViewCategory) -> usize {
    p.views_of(c).count()
}

/// The kind of the sheet created last (the highest id), if any.
fn last_sheet(p: &Project) -> Option<&ViewKind> {
    p.views.values().rev().map(|v| &v.kind).find(|k| matches!(k, ViewKind::Sheet { .. }))
}

/// The sheet numbered `number` (trimmed), if any.
fn sheet_with_number(p: &Project, number: &str) -> Option<ViewId> {
    let number = number.trim();
    p.views.values().find(|v| matches!(&v.kind, ViewKind::Sheet { number: n, .. } if n.trim() == number)).map(|v| v.id)
}

/// The number of a new sheet: the one after the last sheet created's
/// (`E-01` → `E-02`, `A099` → `A100`: its prefix and its trailing number plus
/// one, as many digits at least), skipping numbers in use. Without a last
/// sheet, or when its number does not end in digits, `A101` onward.
pub(crate) fn next_sheet_number(p: &Project) -> String {
    let last = match last_sheet(p) {
        Some(ViewKind::Sheet { number, .. }) => number.trim(),
        _ => "",
    };
    let digits = last.len() - last.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (prefix, tail) = last.split_at_checked(last.len() - digits).unwrap_or((last, ""));
    let (prefix, start, width) = match tail.parse::<u64>() {
        Ok(n) if digits > 0 && digits <= 18 => (prefix, n + 1, digits),
        _ => ("A", count(p, ViewCategory::Sheet) as u64 + 101, 0),
    };
    // One of the first `sheets + 1` candidates is free.
    let candidates = count(p, ViewCategory::Sheet) as u64 + 1;
    (start..start.saturating_add(candidates))
        .map(|n| format!("{prefix}{n:0width$}"))
        .find(|n| sheet_with_number(p, n).is_none())
        .unwrap_or_else(|| format!("{prefix}{start:0width$}"))
}

impl Command for ViewCreate {
    const NAME: &'static str = "view_create";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let given_scale = self.scale.as_ref().map(ScaleArg::ratio).transpose()?;
        if self.kind != "sheet" && (self.size.is_some() || self.number.is_some() || self.title_block.is_some()) {
            return Err(EngineError::invalid("size, number and title_block are for sheets"));
        }
        let (name, scale, kind, tx) = match self.kind.as_str() {
            "floor_plan" | "ceiling_plan" => {
                let level = refs::level_or_first(p, self.level.as_ref())?;
                let kind =
                    if self.kind == "floor_plan" { ViewKind::floor_plan(level) } else { ViewKind::ceiling_plan(level) };
                (p.level_name(level).to_string(), 50, kind, t!("tx-new-view"))
            }
            "structural_plan" => {
                let level = refs::level_or_first(p, self.level.as_ref())?;
                let kind = ViewKind::FloorPlan {
                    level,
                    cut_height: 1.2,
                    structural: true,
                    structure_tags: true,
                    mep: None,
                    underlay: Default::default(),
                };
                let name = t!("default-structural-plan-name", "level" => p.level_name(level));
                (name, 50, kind, t!("tx-new-view"))
            }
            "plumbing_plan" | "electrical_plan" | "communications_plan" | "lightning_plan" => {
                let level = refs::level_or_first(p, self.level.as_ref())?;
                let level_name = p.level_name(level);
                use cc_core::MepDiscipline as D;
                let (discipline, name) = match self.kind.as_str() {
                    "plumbing_plan" => (D::Plumbing, t!("default-plumbing-plan-name", "level" => level_name)),
                    "electrical_plan" => (D::Electrical, t!("default-electrical-plan-name", "level" => level_name)),
                    "communications_plan" => {
                        (D::Communications, t!("default-communications-plan-name", "level" => level_name))
                    }
                    _ => (D::Lightning, t!("default-lightning-plan-name", "level" => level_name)),
                };
                let kind = ViewKind::FloorPlan {
                    level,
                    cut_height: 1.2,
                    structural: false,
                    structure_tags: false,
                    mep: Some(discipline),
                    underlay: Default::default(),
                };
                (name, 50, kind, t!("tx-new-view"))
            }
            "section" => {
                let (Some(a), Some(b)) = (self.start, self.end) else {
                    return Err(EngineError::invalid("a section needs start and end"));
                };
                let (start, end) = (point(a)?, point(b)?);
                if start.distance(end) < 1e-3 {
                    return Err(EngineError::invalid("the section line has no length"));
                }
                let depth = positive(self.depth.unwrap_or(8.0), "depth")?;
                let n = count(p, ViewCategory::Section) + 1;
                let name = t!("default-section-name", "n" => n);
                (name, 50, ViewKind::Section { start, end, depth, segments: None }, t!("tx-create-section"))
            }
            "elevation" => {
                let d = self.direction.as_deref().unwrap_or("south");
                let direction: Direction = serde_json::from_value(Value::String(capitalized(d)))
                    .map_err(|_| EngineError::invalid(format!("unknown direction '{d}'")))?;
                let key = match direction {
                    Direction::North => "tpl-elev-north",
                    Direction::South => "tpl-elev-south",
                    Direction::East => "tpl-elev-east",
                    Direction::West => "tpl-elev-west",
                };
                (crate::i18n::tr(key), 100, ViewKind::Elevation { direction }, t!("tx-new-view"))
            }
            "three_d" => {
                let n = count(p, ViewCategory::ThreeD) + 1;
                (
                    t!("default-3d-name", "n" => n),
                    100,
                    ViewKind::ThreeD { camera: CameraState::default(), home: None, analytical: false, rebar: false },
                    t!("tx-new-view"),
                )
            }
            "analytical" => {
                let n = count(p, ViewCategory::ThreeD) + 1;
                (
                    t!("default-analytical-name", "n" => n),
                    100,
                    ViewKind::ThreeD { camera: CameraState::default(), home: None, analytical: true, rebar: false },
                    t!("tx-new-view"),
                )
            }
            "rebar" => {
                let n = count(p, ViewCategory::ThreeD) + 1;
                (
                    t!("default-rebar-view-name", "n" => n),
                    50,
                    ViewKind::ThreeD { camera: CameraState::default(), home: None, analytical: false, rebar: true },
                    t!("tx-new-view"),
                )
            }
            "legend" => {
                let types = p.types.keys().copied().collect();
                let n = count(p, ViewCategory::Legend) + 1;
                (t!("default-legend-name", "n" => n), 50, ViewKind::Legend { types }, t!("tx-new-view"))
            }
            "drafting" => {
                let n = count(p, ViewCategory::Drafting) + 1;
                (t!("default-drafting-name", "n" => n), 10, ViewKind::Drafting {}, t!("tx-new-view"))
            }
            "schedule" => {
                let category = refs::category(self.category.as_deref().unwrap_or("wall"))?;
                if !cc_core::Category::SCHEDULABLE.contains(&category) {
                    return Err(EngineError::invalid("this category has no schedules"));
                }
                let name = t!("default-schedule-name", "category" => crate::i18n::tr(category.key()));
                (name, 1, ViewKind::Schedule { category, def: Default::default() }, t!("tx-new-view"))
            }
            "panel_diagram" => {
                let boards: Vec<&cc_core::Element> = p
                    .elements
                    .values()
                    .filter(|e| p.mep_data(e).and_then(|m| m.device()) == Some(cc_core::DeviceKind::Panel))
                    .collect();
                let board = match self.panel {
                    Some(id) => boards
                        .iter()
                        .find(|e| e.id.0 == id)
                        .copied()
                        .ok_or_else(|| EngineError::invalid(t!("msg-not-a-panel", "id" => id)))?,
                    None => match boards[..] {
                        [only] => only,
                        _ => return Err(EngineError::invalid(t!("msg-choose-panel"))),
                    },
                };
                let label =
                    if board.mark.is_empty() { p.type_name(board.type_id).to_string() } else { board.mark.clone() };
                let name = t!("default-diagram-name", "panel" => label);
                (name, 50, ViewKind::Diagram { panel: board.id }, t!("tx-new-view"))
            }
            "sheet" => {
                // The last sheet created sets the paper, title block and numbering.
                let last = last_sheet(p);
                let (mut size, portrait, mut title_block) = match last {
                    Some(ViewKind::Sheet { size, portrait, title_block, .. }) => {
                        let tb = match title_block {
                            Some(t) if p.title_blocks().contains(t) => Some(*t),
                            Some(_) => p.title_blocks().first().copied(),
                            None => None,
                        };
                        (*size, *portrait, tb)
                    }
                    _ => (SheetSize::default_for(p.measurement_system()), false, p.title_blocks().first().copied()),
                };
                if let Some(arg) = &self.size {
                    size = arg.size()?;
                }
                match &self.title_block {
                    Some(Some(r)) => title_block = Some(super::sheets::title_block_type(p, r)?),
                    Some(None) => title_block = None,
                    None => {}
                }
                let number = match self.number.as_deref().map(str::trim) {
                    Some("") => return Err(EngineError::invalid("the sheet number is empty")),
                    Some(n) => {
                        if let Some(other) = sheet_with_number(p, n) {
                            return Err(EngineError::invalid(format!(
                                "the sheet number '{n}' is already used by {}",
                                sheet_label(p, other)
                            )));
                        }
                        n.to_string()
                    }
                    None => next_sheet_number(p),
                };
                let kind = ViewKind::Sheet {
                    number,
                    size,
                    portrait,
                    viewports: Vec::new(),
                    title_block,
                    fields: Default::default(),
                    issue_date: String::new(),
                };
                (t!("default-sheet-name"), 1, kind, t!("tx-new-sheet"))
            }
            other => return Err(EngineError::invalid(format!("unknown view kind '{other}'"))),
        };
        let name = self.name.unwrap_or(name);
        let scale = given_scale.unwrap_or(scale).max(1);
        let id = edit(s, tx, |e| {
            let id = ViewId(e.alloc_id());
            Ok(e.add_view(View::new(id, name, scale, kind)))
        })?;
        Ok(view_out(s, id))
    }
}

fn capitalized(s: &str) -> String {
    let lower = s.trim().to_ascii_lowercase();
    let mut c = lower.chars();
    c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
}

/// Change a view: name, scale, phase and phase filter, and its `params` as
/// `view_get` shows them (merged: cut height, section depth, legend types,
/// schedule fields, sort, filter and totals, sheet number and size,
/// viewport positions…), the crop, the sun, the render settings and the shading.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct ViewSet {
    pub view: Ref,
    /// New name. A plan's name is its own: its level and the level's other
    /// plans keep theirs.
    #[serde(default)]
    pub name: Option<String>,
    /// Scale: the denominator (e.g. 100 for 1:100), or text such as
    /// `"1:100"` or an imperial label like `"1/8\" = 1'-0\""` (96).
    #[serde(default)]
    pub scale: Option<ScaleArg>,
    /// Fields of the view's parameters to change, shaped like `params` in `view_get`.
    /// A 3D view's `camera` takes `projection`: `Perspective` or `Orthographic` (parallel,
    /// seeing at its target the height the perspective sees there); its `home` is the camera
    /// the view cube's home goes back to (`null`: the default view, framing the model).
    #[serde(default)]
    pub params: Option<Value>,
    /// Phase the view shows (id or name; plans, elevations, sections, 3D views, schedules).
    #[serde(default)]
    pub phase: Option<Ref>,
    /// Detail level: `coarse` (layered elements cut as one plain region;
    /// component pieces set for it), `medium` or `fine`.
    #[serde(default)]
    pub detail: Option<String>,
    /// Visual style: `wireframe` (every edge, no faces), `hidden_line` (white
    /// faces), `shaded` (white faces greyed by the light, with the sun's
    /// shadows), `consistent_colors` (material colors, unlit),
    /// `textures` (appearance colors and surface patterns), or `default`
    /// (plans hidden line, other views shaded).
    #[serde(default)]
    pub visual_style: Option<String>,
    /// Phase filter (id or name), or `null` for none (every status by category).
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub phase_filter: Option<Option<Ref>>,
    /// Crop rectangle: two opposite corners in the view's drawing
    /// coordinates (plans, sections and elevations draw nothing of the model
    /// outside it), or `null` to show everything. A 3D view's crop goes with
    /// its camera: meters across and up the screen about the camera's target,
    /// so it stays put as the view orbits and pans. For a detail view this is
    /// its callout in the parent; for a drafting view a callout points to,
    /// it moves that callout.
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub crop: Option<Option<[Point; 2]>>,
    /// How the view uses its crop (plans, sections and elevations): the
    /// fields to change, shaped like `crop_settings` in `view_get`:
    /// `active` (Clip to Crop: the crop clips the model; off, it is kept but
    /// clips nothing), `visible` (Show Crop Outline: its boundary shows in
    /// the view, never on sheets or exports unless `printed`), `annotation`
    /// (Annotation Margin: annotations are kept within a second boundary
    /// `offsets` outside the crop, and dropped whole beyond it, instead of
    /// being cut at the crop), `offsets` (`left`, `bottom`, `right`, `top`,
    /// paper millimeters, 0 to 200; default 10), `printed`, `rotation` (turns
    /// the view: the crop turns this far counter-clockwise about its center
    /// on the model and the view is drawn turned back, so the crop stays
    /// upright and the model shows turned; degrees, -180 to 180; its breaks
    /// stay where they were on the crop), `shape` (Edit
    /// Crop Shape: a simple polygon `[[x, y], …]` of 3 to 256 points the view is
    /// clipped to instead, its bounds becoming the crop; `null` goes back to
    /// the rectangle; moving the crop moves it, resizing it drops it),
    /// `breaks` (view breaks, at most 8: `{"axis": "vertical" | "horizontal",
    /// "start", "end"}` in meters of the turned view, strips left out where the view is
    /// placed on sheets, the parts on either side drawn 6 mm apart) and
    /// `far_clip` (elevations: nothing farther than this from the marker in
    /// plan, meters, 0.1 to 10000; `null` draws all). None of it moves
    /// the view's marks in other views.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop_settings: Option<Value>,
    /// The view's sun (plans, ceiling plans, 3D views, elevations and
    /// sections): the fields to change, shaped like `sun` in `view_get`
    /// (a view without a sun starts from a still sun on 2026-06-21 at
    /// 10:00), `{"preset": name}` to take a preset, or `null` to remove it.
    /// With `shadows`, the sun casts shadows in 3D views and, in the
    /// shaded, consistent colors and textures styles, in plans, elevations
    /// and sections (a floor plan from the whole model, a section from
    /// what lies beyond its line, neither onto what is indoors; ceiling
    /// plans draw none).
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub sun: Option<Option<super::sun::SunArg>>,
    /// The view's photorealistic render settings (3D views only): the fields
    /// to change, shaped like `render` in `view_get` (`samples` 1 to 16384,
    /// `max_depth` 1 to 64, `width`/`height` 16 to 8192 pixels and at most
    /// 7680x4320 in all, `fov_deg` 10 to 120, `exposure` -10 to 10 stops,
    /// `tone_map` `Filmic` or `Standard` (or lowercase), `clamp` 0 (off) to 1000, `clay`,
    /// and `environment` with `sky_strength` and `sun_strength` 0 to 100,
    /// `ground_color` [r, g, b] and `ground_plane`); a view without settings
    /// starts from the defaults. `null` removes them.
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub render: Option<Option<Value>>,
    /// How the view shades faces and casts shadows in the shaded,
    /// consistent colors and textures styles (plans, ceiling plans, 3D
    /// views, elevations and sections; not photorealistic renders): the
    /// fields to change, shaped like `shading` in `view_get`: `ambient`,
    /// the light of a face turned away from the light, 0.3 (dark grey) to
    /// 1 (no shading; default 0.6), and `shadow`, how dark cast shadows
    /// are, 0 (none) to 1 (black; default 0.55, a shaded shadow's grey
    /// being `1 - shadow`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shading: Option<Value>,
    /// Floor and ceiling plans: the tag type the plan tags each target
    /// with, by target (`door`, `window`, `room`, `column`, `beam`,
    /// `foundation`): a tag type id or name, or `null` to use the
    /// project's first tag type of the target. Targets left out keep theirs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_types: Option<std::collections::BTreeMap<String, Option<Ref>>>,
    /// Sections and elevations: the view mark type (id or name, of the
    /// view's kind) their mark in plans is drawn with, or `null` for the
    /// project's first of the kind (see `view_mark_type_create`).
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub mark_type: Option<Option<Ref>>,
    /// Show the reinforcement: in a floor plan, elevation or section, every bar within the
    /// view's range drawn over the model (bars the cut plane crosses as dots as wide as the
    /// bar, the rest as thin lines, up to the plan's level below or the section's depth); in a
    /// 3D view, its own reinforcement switch (its `rebar` parameter).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebar: Option<bool>,
    /// Services floor plans: label each fitting of the plan's discipline
    /// with its catalog piece's name (else its kind and size; a fitting the
    /// catalog has no piece for in red, circled, with why). `fitting_tags`
    /// lists them and `fitting_tag_set` moves, turns or hides them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fitting_tags: Option<bool>,
}

/// The render settings `patch` makes of `current` (the defaults when none):
/// a merge patch over their serde form, refused when it names an unknown
/// field or leaves a value out of range.
pub(crate) fn apply_render(current: Option<&RenderSettings>, patch: &Value) -> Result<RenderSettings> {
    let base = current.cloned().unwrap_or_default();
    let mut value = serde_json::to_value(&base).map_err(|e| EngineError::invalid(e.to_string()))?;
    known_fields(&value, patch, "render")?;
    merge(&mut value, patch);
    let settings: RenderSettings =
        serde_json::from_value(value).map_err(|e| EngineError::invalid(format!("render: {e}")))?;
    if !settings.is_valid() {
        return Err(EngineError::invalid(t!("msg-render-range")));
    }
    Ok(settings)
}

/// Crop settings as `view_set` takes them, every field written out (those
/// the saved form leaves out at their default too), so that as a patch
/// they also set a rotation back to 0 or take away a shape, far clip or
/// the last break.
pub fn crop_settings_arg(settings: &CropSettings) -> Value {
    let mut value = serde_json::to_value(settings).unwrap_or_default();
    if let Value::Object(map) = &mut value {
        for (key, empty) in [("far_clip", Value::Null), ("rotation", 0.0.into()), ("shape", Value::Null)] {
            map.entry(key).or_insert(empty);
        }
        map.entry("breaks").or_insert_with(|| Value::Array(Vec::new()));
    }
    value
}

/// The crop settings `patch` makes of `current`: a merge patch over their
/// serde form, refused when it names an unknown field or leaves an offset out of range.
pub(crate) fn apply_crop_settings(current: &CropSettings, patch: &Value) -> Result<CropSettings> {
    let value = crop_settings_arg(current);
    known_fields(&value, patch, "crop_settings")?;
    let mut value = value;
    merge(&mut value, patch);
    let settings: CropSettings =
        serde_json::from_value(value).map_err(|e| EngineError::invalid(format!("crop_settings: {e}")))?;
    if !settings.is_valid() {
        return Err(EngineError::invalid(format!(
            "crop_settings: offsets run from 0 to {} mm, far_clip from {} to {} m, rotation from -180 to 180 \
             degrees; a shape is a simple polygon of 3 to {} points; at most {} breaks, each from start to a \
             larger end",
            cc_core::callout::MAX_ANNOTATION_OFFSET,
            cc_core::callout::MIN_FAR_CLIP,
            cc_core::callout::MAX_FAR_CLIP,
            cc_core::callout::MAX_SHAPE_POINTS,
            cc_core::callout::MAX_BREAKS,
        )));
    }
    Ok(settings)
}

/// The shading `patch` makes of `current`: a merge patch over its serde
/// form, refused when it names an unknown field or leaves a value out of range.
pub(crate) fn apply_shading(current: &ShadingSettings, patch: &Value) -> Result<ShadingSettings> {
    let mut value = serde_json::to_value(current).map_err(|e| EngineError::invalid(e.to_string()))?;
    known_fields(&value, patch, "shading")?;
    merge(&mut value, patch);
    let shading: ShadingSettings =
        serde_json::from_value(value).map_err(|e| EngineError::invalid(format!("shading: {e}")))?;
    if !shading.is_valid() {
        return Err(EngineError::invalid(t!("msg-shading-range")));
    }
    Ok(shading)
}

/// Every key of `patch` is a field of `form` (objects, recursively).
fn known_fields(form: &Value, patch: &Value, path: &str) -> Result<()> {
    let (Value::Object(f), Value::Object(p)) = (form, patch) else {
        return match patch {
            Value::Object(_) if !form.is_object() => Err(EngineError::invalid(format!("{path}: not an object"))),
            _ if form.is_object() => Err(EngineError::invalid(format!("{path}: expected an object"))),
            _ => Ok(()),
        };
    };
    for (k, v) in p {
        let field = f.get(k).ok_or_else(|| EngineError::invalid(format!("{path}: unknown field '{k}'")))?;
        known_fields(field, v, &format!("{path}.{k}"))?;
    }
    Ok(())
}

impl Command for ViewSet {
    const NAME: &'static str = "view_set";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let id = refs::view(p, &self.view)?;
        let view = p.view(id).ok_or_else(|| EngineError::not_found("view"))?.clone();
        let kind = self.params.as_ref().map(|patch| patch_variant(&view.kind, patch)).transpose()?;
        if kind.as_ref().is_some_and(|k| std::mem::discriminant(k) != std::mem::discriminant(&view.kind)) {
            return Err(EngineError::invalid("params cannot change the kind of view"));
        }
        // An underlay shows levels of the project.
        if let Some(u) = kind.as_ref().and_then(|k| k.underlay())
            && u.clone().repair(|l| p.levels.iter().any(|x| x.id == l)) > 0
        {
            return Err(EngineError::not_found("level"));
        }
        if let Some(n) = &self.name
            && n.trim().is_empty()
        {
            return Err(EngineError::invalid("the name is empty"));
        }
        // A sheet's viewport titles within their limits.
        if let Some(ViewKind::Sheet { viewports, .. }) = &kind
            && viewports.iter().any(|vp| !vp.is_valid())
        {
            return Err(EngineError::invalid(format!(
                "a viewport's title_offset is at most {} mm each way and its title_line {}–{} mm",
                cc_core::MAX_TITLE_OFFSET,
                cc_core::MIN_TITLE_LINE,
                cc_core::MAX_TITLE_LINE
            )));
        }
        // A schedule's definition within its limits.
        if let Some(ViewKind::Schedule { def, .. }) = &kind
            && let Some(message) = def.check()
        {
            return Err(EngineError::invalid(message));
        }
        // A sheet's viewports split within their limits.
        if let Some(ViewKind::Sheet { viewports, .. }) = &kind
            && let Some(message) = viewports.iter().find_map(Viewport::check)
        {
            return Err(EngineError::invalid(message));
        }
        let scale = self.scale.as_ref().map(ScaleArg::ratio).transpose()?;
        let phase = self.phase.as_ref().map(|r| refs::phase(p, r)).transpose()?;
        let detail = self.detail.as_deref().map(refs::detail_level).transpose()?;
        let visual_style = self.visual_style.as_deref().map(refs::visual_style).transpose()?;
        if visual_style.is_some() && !cc_core::ViewTemplate::applies_to(&view.kind) {
            return Err(EngineError::invalid("this view does not show the model"));
        }
        let phase_filter = match &self.phase_filter {
            Some(Some(r)) => Some(Some(refs::phase_filter(p, r)?)),
            Some(None) => Some(None),
            None => None,
        };
        if (phase.is_some() || phase_filter.is_some()) && !view.kind.is_phased() {
            return Err(EngineError::invalid("this view has no phase"));
        }
        let crop = match self.crop {
            Some(Some(c)) => Some(Some(super::callout::crop_box(c)?)),
            Some(None) => Some(None),
            None => None,
        };
        let callout_of_drafting = view.is_drafting() && view.callout.is_some();
        if crop.is_some() && !view.kind.croppable() && !callout_of_drafting {
            return Err(EngineError::invalid("this view cannot be cropped"));
        }
        if crop == Some(None) && view.callout.is_some() {
            return Err(EngineError::invalid(t!("msg-callout-needs-rect")));
        }
        let crop_settings = match &self.crop_settings {
            Some(_) if !view.kind.croppable() => return Err(EngineError::invalid("this view cannot be cropped")),
            Some(patch) => {
                let s = apply_crop_settings(&view.crop_settings, patch)?;
                if matches!(view.kind, ViewKind::ThreeD { .. }) && !cc_core::callout::crop_settings_fit_3d(&s) {
                    return Err(EngineError::invalid(
                        "a 3D view's crop turns with its camera: it takes no rotation, shape or breaks",
                    ));
                }
                Some(s)
            }
            None => None,
        };
        let sun = match &self.sun {
            Some(_) if !view.kind.takes_sun() => return Err(EngineError::invalid(t!("msg-sun-view"))),
            Some(Some(arg)) => Some(Some(super::sun::apply_sun(p, view.sun.as_ref(), arg)?)),
            Some(None) => Some(None),
            None => None,
        };
        let render = match &self.render {
            Some(_) if !view.kind.takes_render() => return Err(EngineError::invalid(t!("msg-render-view"))),
            Some(Some(patch)) => Some(Some(apply_render(view.render.as_ref(), patch)?)),
            Some(None) => Some(None),
            None => None,
        };
        let shading = match &self.shading {
            Some(_) if !view.kind.takes_sun() => return Err(EngineError::invalid(t!("msg-shading-view"))),
            Some(patch) => Some(apply_shading(&view.shading, patch)?),
            None => None,
        };
        if self.rebar.is_some() && !view.kind.takes_rebar() && !matches!(view.kind, ViewKind::ThreeD { .. }) {
            return Err(EngineError::invalid("reinforcement shows in floor plans, elevations, sections and 3D views"));
        }
        if self.fitting_tags == Some(true) && !view.takes_fitting_tags() {
            return Err(EngineError::invalid("fittings are labelled in services floor plans"));
        }
        let tag_types =
            self.tag_types.as_ref().map(|patch| super::tags::apply_view_tag_types(p, &view, patch)).transpose()?;
        let mark_type = self
            .mark_type
            .as_ref()
            .map(|r| super::view_marks::apply_view_mark_type(p, &view, r.as_ref()))
            .transpose()?;
        // Properties the view's template controls stay as the template has them.
        if let Some(t) = view.template.and_then(|t| p.template(t)) {
            let mut new = view.clone();
            if let Some(f) = phase_filter {
                new.phase_filter = f;
            }
            if let Some(sc) = scale {
                new.scale = sc;
            }
            if let Some(k) = &kind {
                new.kind = k.clone();
            }
            if let Some(d) = detail {
                new.detail = d;
            }
            if let Some(st) = visual_style {
                new.visual_style = st;
            }
            let mut kept = new.clone();
            t.apply(&mut kept);
            if kept != new {
                return Err(EngineError::rejected(t!("msg-controlled-by-template", "template" => t.name.clone())));
            }
        }
        edit(s, t!("tx-modify-view"), |e| {
            let v = e.view_mut(id).ok_or_else(|| EngineError::not_found("view"))?;
            if let Some(n) = self.name {
                v.name = n.trim().to_string();
            }
            if let Some(sc) = scale {
                v.scale = sc;
            }
            if let Some(k) = kind {
                v.kind = k;
            }
            if let Some(ph) = phase {
                v.phase = ph;
            }
            if let Some(d) = detail {
                v.detail = d;
            }
            if let Some(st) = visual_style {
                v.visual_style = st;
            }
            if let Some(f) = phase_filter {
                v.phase_filter = f;
            }
            let old_crop = v.crop;
            match crop {
                Some(Some(rect)) if callout_of_drafting => {
                    v.set_callout_rect(rect);
                }
                Some(c) => v.crop = c,
                None => {}
            }
            if let Some(settings) = crop_settings {
                // Turning the view keeps its breaks where they were on the
                // crop (they are measured in the turned view).
                let breaks_set = self.crop_settings.as_ref().is_some_and(|p| p.get("breaks").is_some());
                let old = std::mem::replace(&mut v.crop_settings, settings);
                if let Some(rect) = v.crop.filter(|_| !breaks_set && old.rotation != v.crop_settings.rotation) {
                    let d = v.crop_settings.frame_bounds(rect).center() - old.frame_bounds(rect).center();
                    for b in &mut v.crop_settings.breaks {
                        let shift = b.along(d);
                        b.start += shift;
                        b.end += shift;
                    }
                }
            }
            // An edited crop shape: moved with its rectangle; a rectangle
            // resized or removed goes back to a rectangle; and the crop is
            // the rectangle around the shape.
            let shape_set = self.crop_settings.as_ref().is_some_and(|p| p.get("shape").is_some());
            if crop.is_some() && !shape_set && v.crop_settings.shape.is_some() {
                match (old_crop, v.crop) {
                    (Some(a), Some(b)) if (a.size() - b.size()).abs().max_element() < 1e-9 => {
                        let d = b.min - a.min;
                        if let Some(s) = &mut v.crop_settings.shape {
                            s.iter_mut().for_each(|p| *p += d);
                        }
                    }
                    _ => v.crop_settings.shape = None,
                }
            }
            if let Some(s) = &v.crop_settings.shape {
                let (lo, hi) = s.iter().fold((s[0], s[0]), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
                v.crop = Some(cc_core::CropBox::new(lo, hi));
            }
            if let Some(sun) = sun {
                v.sun = sun;
            }
            if let Some(render) = render {
                v.render = render;
            }
            if let Some(shading) = shading {
                v.shading = shading;
            }
            if let Some(tag_types) = tag_types {
                v.tag_types = tag_types;
            }
            if let Some(mark_type) = mark_type {
                v.mark_type = mark_type;
            }
            if let Some(on) = self.rebar {
                match &mut v.kind {
                    ViewKind::ThreeD { rebar, .. } => *rebar = on,
                    _ => v.rebar = on,
                }
            }
            if let Some(on) = self.fitting_tags {
                v.fitting_tags = on;
            }
            Ok(())
        })?;
        Ok(view_out(s, id))
    }
}

/// Copy a view (a copied sheet starts without viewports), in one undo step.
/// With `detailing`, what is drawn in it comes along: detail lines, filled
/// and masking regions, text notes, dimensions (still measuring the same
/// elements), level marks, detail components and imported drawings; the
/// result lists them in `copied`.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewDuplicate {
    /// The view to copy (id or name).
    pub view: Ref,
    /// Copy the elements drawn in the view too (default: only the view).
    #[serde(default)]
    pub detailing: bool,
}

impl Command for ViewDuplicate {
    const NAME: &'static str = "view_duplicate";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let id = refs::view(p, &self.view)?;
        let mut v = p.view(id).cloned().ok_or_else(|| EngineError::not_found("view"))?;
        v.name = t!("copy-of", "name" => v.name);
        // A callout stands for one view: the copy keeps the crop only.
        v.callout = None;
        if let ViewKind::Sheet { viewports, number, .. } = &mut v.kind {
            // A view can be placed on only one sheet.
            viewports.clear();
            number.push('a');
        }
        let mut set = match self.detailing {
            true => {
                let owned: Vec<_> = p.elements.values().filter(|e| e.owner_view() == Some(id)).map(|e| e.id).collect();
                p.copy_set(&owned)
            }
            false => Vec::new(),
        };
        let (new, copied) = edit(s, t!("tx-duplicate-view"), |e| {
            v.id = ViewId(e.alloc_id());
            let new = e.add_view(v);
            // The copies take the new view and keep their places.
            for el in &mut set {
                el.set_owner_view(new);
            }
            let copied = e.paste_elements(&set, &[cc_core::PlanTransform::IDENTITY], None);
            Ok((new, copied))
        })?;
        let mut out = view_out(s, new);
        if self.detailing
            && let Some(o) = out.as_object_mut()
        {
            o.insert("copied".into(), json!(copied.iter().map(|c| c.0).collect::<Vec<_>>()));
        }
        Ok(out)
    }
}

/// Delete a view (and its viewports on sheets; dimensions drawn in it go too).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ViewDelete {
    pub view: Ref,
}

impl Command for ViewDelete {
    const NAME: &'static str = "view_delete";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::view(s.project(), &self.view)?;
        edit(s, t!("tx-delete-view"), |e| {
            e.remove_view(id);
            Ok(())
        })?;
        Ok(json!({ "deleted": id.0 }))
    }
}

/// The sheet that shows `view`, if any.
pub fn sheet_of(project: &Project, view: ViewId) -> Option<ViewId> {
    project.views.values().find_map(|v| match &v.kind {
        ViewKind::Sheet { viewports, .. } if viewports.iter().any(|vp| vp.view == view) => Some(v.id),
        _ => None,
    })
}

pub(crate) fn sheet(p: &Project, r: &Ref) -> Result<ViewId> {
    let id = refs::view(p, r)?;
    match p.view(id).map(|v| &v.kind) {
        Some(ViewKind::Sheet { .. }) => Ok(id),
        _ => Err(EngineError::invalid("not a sheet")),
    }
}

/// "A102 - Name": how a sheet is named in messages.
fn sheet_label(p: &Project, sheet: ViewId) -> String {
    match p.view(sheet) {
        Some(View { name, kind: ViewKind::Sheet { number, .. }, .. }) if !number.is_empty() => {
            format!("{number} - {name}")
        }
        Some(v) => v.name.clone(),
        None => String::new(),
    }
}

/// Place a view on a sheet at `center` (paper millimeters; default left of
/// center). A view can be on only one sheet; sheets cannot be placed. With
/// `move_from_sheet`, a view already on another sheet is moved here.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheetPlaceView {
    pub sheet: Ref,
    pub view: Ref,
    /// Center of the viewport on the sheet, paper millimeters.
    #[serde(default)]
    pub center: Option<Point>,
    /// Move the view here when it is already on another sheet (one undo
    /// step), instead of refusing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub move_from_sheet: bool,
}

impl Command for SheetPlaceView {
    const NAME: &'static str = "sheet_place_view";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let sheet_id = sheet(p, &self.sheet)?;
        let view = refs::view(p, &self.view)?;
        if !p.view(view).is_some_and(|v| v.placeable()) {
            return Err(EngineError::invalid("this view cannot be placed on a sheet"));
        }
        let from = sheet_of(p, view);
        if let Some(from) = from
            && (from == sheet_id || !self.move_from_sheet)
        {
            return Err(EngineError::rejected(t!("msg-view-already-placed", "sheet" => sheet_label(p, from))));
        }
        let center = self.center.map(point).transpose()?;
        let paper = p.view(sheet_id).and_then(|v| v.paper_mm()).unwrap_or(glam::DVec2::new(420.0, 297.0));
        edit(s, t!("tx-place-view"), |e| {
            if let Some(ViewKind::Sheet { viewports, .. }) = from.and_then(|f| e.view_mut(f)).map(|v| &mut v.kind) {
                viewports.retain(|vp| vp.view != view);
            }
            if let Some(ViewKind::Sheet { viewports, .. }) = e.view_mut(sheet_id).map(|v| &mut v.kind) {
                let center = center.unwrap_or(paper * glam::DVec2::new(0.4, 0.55));
                viewports.push(Viewport::new(view, center));
            }
            Ok(())
        })?;
        Ok(view_out(s, sheet_id))
    }
}

/// Change a view's viewport on a sheet: move it (`center`), and split a
/// schedule into columns side by side (`max_height`, `columns`): the rows
/// that do not fit a column continue at the top of the next one to the
/// right, each column with the schedule's title and headers, the totals
/// and a bending schedule's summary only at the end of the last; a group
/// heading stays with the row after it, and each column holds at least one
/// row. The viewport's extent on the sheet is all its columns. One undo
/// step; returns the sheet.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheetViewportSet {
    /// The sheet: id or name.
    pub sheet: Ref,
    /// The view placed on it: id or name.
    pub view: Ref,
    /// Center of the viewport on the sheet, paper millimeters.
    #[serde(default)]
    pub center: Option<Point>,
    /// Schedules: the tallest column, paper millimeters with the title and
    /// headers (10 to 5000), or `null` for no limit.
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub max_height: Option<Option<f64>>,
    /// Schedules: the rows balanced over this many columns (1 to 50; more
    /// when a column would be taller than `max_height`), or `null` for one.
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub columns: Option<Option<u32>>,
}

impl Command for SheetViewportSet {
    const NAME: &'static str = "sheet_viewport_set";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let sheet_id = sheet(p, &self.sheet)?;
        let view = refs::view(p, &self.view)?;
        let Some(ViewKind::Sheet { viewports, .. }) = p.view(sheet_id).map(|v| &v.kind) else {
            return Err(EngineError::invalid("not a sheet"));
        };
        let index = viewports
            .iter()
            .position(|vp| vp.view == view)
            .ok_or_else(|| EngineError::not_found("the view is not on this sheet"))?;
        let mut vp = viewports.get(index).cloned().ok_or_else(|| EngineError::not_found("viewport"))?;
        let splits = self.max_height.is_some() || self.columns.is_some();
        if splits && !matches!(p.view(view).map(|v| &v.kind), Some(ViewKind::Schedule { .. })) {
            return Err(EngineError::invalid("only schedules split into columns"));
        }
        if let Some(c) = self.center {
            vp.center = point(c)?;
        }
        if let Some(h) = self.max_height {
            vp.max_height = h;
        }
        if let Some(c) = self.columns {
            vp.columns = c;
        }
        if let Some(message) = vp.check() {
            return Err(EngineError::invalid(message));
        }
        edit(s, t!("tx-modify-view"), |e| {
            if let Some(ViewKind::Sheet { viewports, .. }) = e.view_mut(sheet_id).map(|v| &mut v.kind)
                && let Some(slot) = viewports.get_mut(index)
            {
                *slot = vp;
            }
            Ok(())
        })?;
        Ok(view_out(s, sheet_id))
    }
}

/// Remove a view from a sheet.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SheetRemoveViewport {
    pub sheet: Ref,
    pub view: Ref,
}

impl Command for SheetRemoveViewport {
    const NAME: &'static str = "sheet_remove_viewport";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let sheet_id = sheet(p, &self.sheet)?;
        let view = refs::view(p, &self.view)?;
        edit(s, t!("tx-remove-viewport"), |e| match e.view_mut(sheet_id).map(|v| &mut v.kind) {
            Some(ViewKind::Sheet { viewports, .. }) if viewports.iter().any(|vp| vp.view == view) => {
                viewports.retain(|vp| vp.view != view);
                Ok(())
            }
            _ => Err(EngineError::not_found("the view is not on this sheet")),
        })?;
        Ok(view_out(s, sheet_id))
    }
}
