//! How elevations and sections show the levels: hide a level in one view,
//! choose which ends of its line carry a head, move a head up or down with
//! an elbow so the heads of levels close together do not overlap.

use super::edit;
use crate::error::{EngineError, Result};
use crate::refs::{self, Ref, finite};
use crate::registry::{Command, CommandKind};
use crate::session::Session;
use crate::t;
use cc_core::level_head::{
    LevelHead, LevelHeadStyle, LevelHeads, MAX_ELBOW, MAX_EXTENT, is_level_head_type, shows_levels,
};
use cc_core::tag::{TagSymbol, is_detail_component};
use cc_core::{ElementType, ElementTypeId, LevelId, Project, TypeData, View};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Adjust how an elevation or a section shows some levels, in one undo
/// step: hide them in this view (`hidden`) or show them again, put their
/// heads at the `end` of the line (the right, the default), at its
/// `start`, at `both` ends or at `none`, and move a head up (or down,
/// negative) from its line by an elbow (`elbow` for the end head,
/// `start_elbow` for the start head, meters in the view; `0` puts it back
/// on the line), with `elbow_at`/`start_elbow_at` saying how far back
/// along the line from the head the kink reaches the head's height
/// (meters in the view; `null`: the default, a few paper millimeters).
/// `end` and `start` drag the line's right and left ends to an x of the
/// view's drawing (meters; `null`: back past what the view draws): give
/// several levels to keep their ends aligned, as Revit does. `reset` puts
/// the levels back as the view draws them by
/// default before the other fields apply. Each view keeps its own
/// settings; the category *Levels* of the view's graphics hides them all.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct LevelHeadSet {
    /// Elevation or section id or name.
    pub view: Ref,
    /// The levels (ids or names).
    pub levels: Vec<Ref>,
    /// Hide the levels in this view, or show them again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// Which ends carry a head: `end`, `start`, `both` or `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heads: Option<String>,
    /// How far the end head is moved up from the line, meters in the view (negative: down).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elbow: Option<f64>,
    /// How far the start head is moved up from the line, meters in the view (negative: down).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_elbow: Option<f64>,
    /// Where the kink of the end head's elbow reaches its height, meters back along the line from the head (`null`: the default).
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub elbow_at: Option<Option<f64>>,
    /// The same for the start head.
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub start_elbow_at: Option<Option<f64>>,
    /// Where the line ends on the right, x in the view's drawing, meters (`null`: past what the view draws).
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub end: Option<Option<f64>>,
    /// Where the line ends on the left, x in the view's drawing, meters (`null`: past what the view draws).
    #[serde(default, deserialize_with = "refs::nullable", skip_serializing_if = "Option::is_none")]
    pub start: Option<Option<f64>>,
    /// Put the levels back as the view draws them by default, before the other fields apply.
    #[serde(default)]
    pub reset: bool,
}

fn extent(v: Option<Option<f64>>, what: &str) -> Result<Option<Option<f64>>> {
    match v {
        Some(Some(x)) => {
            let x = finite(x, what)?;
            if x.abs() > MAX_EXTENT {
                return Err(EngineError::invalid(format!("{what} stays within {MAX_EXTENT} m of the view's origin")));
            }
            Ok(Some(Some(x)))
        }
        other => Ok(other),
    }
}

fn elbow_at(v: Option<Option<f64>>, what: &str) -> Result<Option<Option<f64>>> {
    match v {
        Some(Some(a)) if !(a.is_finite() && (0.0..=MAX_ELBOW).contains(&a)) => {
            Err(EngineError::invalid(format!("{what} is from 0 to {MAX_ELBOW} m")))
        }
        other => Ok(other),
    }
}

fn elbow(v: f64, what: &str) -> Result<f64> {
    let v = finite(v, what)?;
    if v.abs() > MAX_ELBOW {
        return Err(EngineError::invalid(format!("{what} stays within {MAX_ELBOW} m of the line")));
    }
    Ok(v)
}

impl Command for LevelHeadSet {
    const NAME: &'static str = "level_head_set";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let view = refs::view(p, &self.view)?;
        let current = p.view(view).ok_or_else(|| EngineError::not_found("view"))?;
        if !shows_levels(&current.kind) {
            return Err(EngineError::invalid("levels are drawn in elevations and sections"));
        }
        if self.levels.is_empty() {
            return Err(EngineError::invalid("give one level or more"));
        }
        let heads = match &self.heads {
            Some(code) => Some(
                LevelHeads::from_code(code)
                    .ok_or_else(|| EngineError::invalid(format!("heads is end, start, both or none, not {code:?}")))?,
            ),
            None => None,
        };
        let end_elbow = self.elbow.map(|v| elbow(v, "elbow")).transpose()?;
        let start_elbow = self.start_elbow.map(|v| elbow(v, "start_elbow")).transpose()?;
        let (end, start) = (extent(self.end, "end")?, extent(self.start, "start")?);
        let (end_at, start_at) =
            (elbow_at(self.elbow_at, "elbow_at")?, elbow_at(self.start_elbow_at, "start_elbow_at")?);
        let mut changed: Vec<(LevelId, LevelHead)> = Vec::new();
        for r in &self.levels {
            let level = refs::level(p, r)?;
            let mut h = if self.reset { LevelHead::default() } else { head(current, level) };
            if let Some(hidden) = self.hidden {
                h.hidden = hidden;
            }
            if let Some(heads) = heads {
                h.heads = heads;
            }
            if let Some(e) = end_elbow {
                h.elbow = e;
            }
            if let Some(e) = start_elbow {
                h.start_elbow = e;
            }
            if let Some(x) = end {
                h.end = x;
            }
            if let Some(x) = start {
                h.start = x;
            }
            if let Some(a) = end_at {
                h.elbow_at = a;
            }
            if let Some(a) = start_at {
                h.start_elbow_at = a;
            }
            changed.push((level, h));
        }
        edit(s, t!("tx-set-level-head"), |e| {
            let v = e.view_mut(view).ok_or_else(|| EngineError::not_found("view"))?;
            for (level, h) in &changed {
                if h.is_default() {
                    v.level_heads.remove(level);
                } else {
                    v.level_heads.insert(*level, *h);
                }
            }
            Ok(())
        })?;
        let p = s.project();
        let levels: Vec<Value> =
            changed.iter().filter_map(|(level, _)| p.view(view).map(|v| head_json(p, v, *level))).collect();
        Ok(json!({ "view": view.0, "levels": levels }))
    }
}

/// How `view` shows `level`.
pub fn head(view: &View, level: LevelId) -> LevelHead {
    view.level_heads.get(&level).copied().unwrap_or_default()
}

fn head_json(p: &Project, view: &View, level: LevelId) -> Value {
    let h = head(view, level);
    json!({
        "id": level.0,
        "name": p.level(level).map(|l| l.name.clone()),
        "hidden": h.hidden,
        "heads": h.heads.code(),
        "elbow": h.elbow,
        "start_elbow": h.start_elbow,
        "elbow_at": h.elbow_at,
        "start_elbow_at": h.start_elbow_at,
        "end": h.end,
        "start": h.start,
        "head_type": p.level_head_type_for(level).map(|t| json!({"id": t.id.0, "name": t.name})),
    })
}

/// How an elevation or a section shows each level, for `view_get` (`null`
/// for views that draw no levels).
pub fn view_level_heads_json(p: &Project, view: &View) -> Value {
    if !shows_levels(&view.kind) {
        return Value::Null;
    }
    p.levels.iter().map(|l| head_json(p, view, l.id)).collect()
}

/// A level head type by id or name.
pub(crate) fn level_head_type(p: &Project, r: &Ref) -> Result<ElementTypeId> {
    let id = match r {
        Ref::Name(n) => {
            let found: Vec<_> = p.level_head_types().filter(|t| t.name.trim() == n.trim()).map(|t| t.id).collect();
            match found[..] {
                [id] => id,
                [] => return Err(EngineError::not_found(format!("no level head type named '{n}'"))),
                _ => return Err(EngineError::invalid(format!("several level head types are named '{n}'"))),
            }
        }
        r => refs::element_type(p, r)?,
    };
    if !is_level_head_type(p.element_type(id)) {
        return Err(EngineError::invalid(format!("type {} is not a level head type", id.0)));
    }
    Ok(id)
}

/// The style is within its limits and a component symbol is a detail component.
fn check_style(p: &Project, style: &LevelHeadStyle) -> Result<()> {
    if style.clone().repair() > 0 {
        return Err(EngineError::invalid(format!(
            "a level head style has a symbol from 0 to {} mm, texts of at most {} characters from {} to {} mm \
             high and a line weight from {} to {} mm",
            cc_core::level_head::MAX_SYMBOL,
            cc_core::view_mark::MAX_TEXT,
            cc_core::view_mark::MIN_TEXT_SIZE,
            cc_core::view_mark::MAX_TEXT_SIZE,
            cc_core::tag::MIN_PEN,
            cc_core::tag::MAX_PEN,
        )));
    }
    if let TagSymbol::Component(id) = style.symbol
        && !is_detail_component(p.element_type(id))
    {
        return Err(EngineError::invalid(format!("type {} is not a detail component", id.0)));
    }
    Ok(())
}

/// Create a level head type: how the heads of levels are drawn at the ends
/// of their lines in elevations and sections (the level head "family"). `style`
/// changes the default (the heads views have always drawn), shaped like
/// `params.style` in `type_get`: `symbol` (`Triangle`, pointing down to the
/// line; `Circle`, a datum target with two quarters filled; `Diamond`;
/// `None`, the texts alone; or `{"Component": id}` of a detail component
/// drawn at paper size, a component meter being 1000 paper mm, its origin
/// on the head's point and its texts' fields filled in), `size` (the
/// symbol's height, paper mm), `name` (above the line) and `elevation`
/// (below it), each `{text, size}` with `{Name}` and `{Elevation}`, and
/// `color` ([r, g, b]) and `line_weight` (mm) of the level's line and head.
/// A level uses its own type (`level_set` `head_type`), else the project's
/// first, else the default style; `type_set` changes a level head type.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct LevelHeadTypeCreate {
    /// Type name (default: the language's name for a level head).
    #[serde(default)]
    pub name: Option<String>,
    /// Fields of the style to change from the default.
    #[serde(default)]
    pub style: Option<Value>,
}

impl Command for LevelHeadTypeCreate {
    const NAME: &'static str = "level_head_type_create";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let base = LevelHeadStyle::default();
        let style: LevelHeadStyle = match &self.style {
            Some(patch) => {
                super::patch_value(&base, patch).map_err(|e| EngineError::invalid(format!("style: {}", e.message)))?
            }
            None => base,
        };
        check_style(p, &style)?;
        let taken = |n: &str| p.level_head_types().any(|t| t.name.trim() == n.trim());
        let name = match &self.name {
            Some(n) if n.trim().is_empty() || taken(n) => {
                return Err(EngineError::invalid(format!("the name '{n}' is empty or already used")));
            }
            Some(n) => n.trim().to_string(),
            None => {
                let base = crate::i18n::tr("tpl-level-head");
                (1..1000)
                    .map(|i| if i == 1 { base.clone() } else { format!("{base} {i}") })
                    .find(|n| !taken(n))
                    .unwrap_or(base)
            }
        };
        let id = super::edit(s, t!("tx-create-level-head-type"), |e| {
            let id = ElementTypeId(e.alloc_id());
            let data = TypeData::LevelHead { style };
            Ok(e.add_type(ElementType { id, name, data, info: Default::default(), uid: Default::default() }))
        })?;
        Ok(super::types::type_out(s, id))
    }
}
