//! Changing element parameters (the Properties panel).

use super::{created, edit, ids_json, patch_variant};
use crate::error::{EngineError, Result};
use crate::refs::{self, Ref};
use crate::registry::{Command, CommandKind};
use crate::session::Session;
use crate::t;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Change an element: its level (doors and windows of a wall follow it),
/// type (of the same category), mark, comments, and any of its `params`
/// as `element_get` shows them (merged: only the fields given change, e.g.
/// `{"height": 2.8}` for a wall or `{"shape": {"Gable": {"slope": 0.5,
/// "ridge_deg": 0}}}` for a roof). The edit is refused if it would leave the
/// model invalid, or if `params` names a field the element does not have.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementSet {
    /// Element id.
    pub id: u64,
    /// New level id or name.
    #[serde(default)]
    pub level: Option<Ref>,
    /// New type id or name (same category).
    #[serde(default, rename = "type")]
    pub type_ref: Option<Ref>,
    /// New mark.
    #[serde(default)]
    pub mark: Option<String>,
    /// New comments.
    #[serde(default)]
    pub comments: Option<String>,
    /// Fields of the element's parameters to change.
    #[serde(default)]
    pub params: Option<Value>,
}

impl Command for ElementSet {
    const NAME: &'static str = "element_set";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let id = refs::element(p, self.id)?;
        let element = p.element(id).ok_or_else(|| EngineError::not_found("element"))?.clone();
        let level = self.level.as_ref().map(|l| refs::level(p, l)).transpose()?;
        let type_id = self.type_ref.as_ref().map(|t| refs::type_of(p, element.category(), Some(t))).transpose()?;
        let kind = self.params.as_ref().map(|patch| patched(p, &element, patch, type_id)).transpose()?;
        // A spline wall given another type alone: the curve must fit the new thickness.
        if let (Some(t), None, cc_core::ElementKind::Wall(w)) = (type_id, &kind, &element.kind) {
            super::wall_spline::check_wall(p, Some(id), t, w)?;
            super::wall_slant::check_wall(p, Some(id), t, w)?;
        }
        let hosted: Vec<_> = p.hosted_by(id).map(|h| h.id).collect();
        edit(s, t!("tx-modify"), |e| {
            if let Some(level) = level {
                for h in hosted.iter().copied().chain([id]) {
                    if let Some(x) = e.element_mut(h) {
                        x.level = level;
                    }
                }
            }
            let x = e.element_mut(id).ok_or_else(|| EngineError::not_found("element"))?;
            if let Some(t) = type_id {
                x.type_id = t;
            }
            if let Some(m) = self.mark {
                x.mark = m;
            }
            if let Some(c) = self.comments {
                x.comments = c;
            }
            if let Some(k) = kind {
                x.kind = k;
            }
            Ok(())
        })?;
        Ok(created(s, id))
    }
}

/// `kind` with `patch` merged into its parameters as `element_set` merges
/// them (an imported drawing keeps its drawing), before any checks.
pub(crate) fn patch_kind(kind: &cc_core::ElementKind, patch: &Value) -> Result<cc_core::ElementKind> {
    match kind {
        cc_core::ElementKind::CadImport(c) => super::cad::patch(c, patch),
        kind => patch_variant(kind, patch),
    }
}

/// `element`'s kind with `patch` merged into its parameters, checked (with
/// its type, or `type_id` when it changes too).
fn patched(
    p: &cc_core::Project,
    element: &cc_core::Element,
    patch: &Value,
    type_id: Option<cc_core::ElementTypeId>,
) -> Result<cc_core::ElementKind> {
    let mut kind = match &element.kind {
        // The drawing read from the file is not a parameter.
        cc_core::ElementKind::CadImport(c) => super::cad::patch(c, patch)?,
        // A style may be given by its code.
        kind @ cc_core::ElementKind::DetailLine(_) => patch_variant(kind, &super::detail::normalize_patch(p, patch)?)?,
        // A boundary style may be given by its code (or "none").
        kind @ (cc_core::ElementKind::FilledRegion(_) | cc_core::ElementKind::MaskingRegion(_)) => {
            patch_variant(kind, &super::region::normalize_patch(p, patch)?)?
        }
        // A pile's length stands for its toe; a pile cap's piles follow their cap.
        kind @ cc_core::ElementKind::Pile(_) => patch_variant(kind, &super::piles::normalize_patch(element, patch)?)?,
        kind => patch_variant(kind, patch)?,
    };
    if std::mem::discriminant(&kind) != std::mem::discriminant(&element.kind) {
        return Err(EngineError::invalid("params cannot change the element's category"));
    }
    // A mass's own material: an existing one (an empty name or null gives it its type's again).
    if let cc_core::ElementKind::Mass(m) = &mut kind {
        m.material = match m.material.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(name) => Some(refs::material(p, &Ref::Name(name.to_string()))?),
        };
    }
    if let Some(new) = kind.member_host() {
        if let Some(old) = element.kind.member_host()
            && new.member_list() != old.member_list()
        {
            return Err(EngineError::invalid(
                "a host keeps its own members: change its parameters, or edit a member to detach it",
            ));
        }
        new.check_parameters(p).map_err(EngineError::invalid)?;
    }
    match &kind {
        cc_core::ElementKind::BarTag(t) => super::bar_marks::check_tag(p, t)?,
        cc_core::ElementKind::Wall(w) => {
            super::create::check_bulge(w.bulge)?;
            super::create::check_arc(p, type_id.unwrap_or(element.type_id), w)?;
            super::wall_spline::check_wall(p, Some(element.id), type_id.unwrap_or(element.type_id), w)?;
            super::wall_slant::check_wall(p, Some(element.id), type_id.unwrap_or(element.type_id), w)?;
        }
        // Doors, windows and niches stay out of spline walls.
        cc_core::ElementKind::Door(h)
        | cc_core::ElementKind::Window(h)
        | cc_core::ElementKind::Niche(h)
        | cc_core::ElementKind::WallOpening(h) => {
            super::wall_spline::refuse(p, h.host, "doors, windows and niches are not placed in spline walls yet")?;
        }
        cc_core::ElementKind::Beam(b) => {
            super::create::check_bulge(b.bulge)?;
            super::create::check_beam_arc(p, type_id.unwrap_or(element.type_id), b)?;
        }
        cc_core::ElementKind::Foundation(f) => {
            if let cc_core::FoundationShape::Strip { bulge, .. } = f.shape {
                super::create::check_bulge(bulge)?;
            }
            super::foundation::check_strip_arc(p, type_id.unwrap_or(element.type_id), &f.shape)?;
        }
        cc_core::ElementKind::Roof(r) => {
            super::create::check_roof_holes(r)?;
            super::create::check_roof_edges(r)?;
            // A join set by hand: to another roof, with no loop (one that does not meet just stays inactive).
            if let Some(to) = r.join_to
                && !matches!(&element.kind, cc_core::ElementKind::Roof(old) if old.join_to == Some(to))
            {
                super::roof_join::check(p, element.id, to)?;
            }
        }
        cc_core::ElementKind::Floor(f) => super::create::check_openings(&f.boundary, &f.openings)?,
        cc_core::ElementKind::DetailLine(l) => {
            if let cc_core::ElementKind::DetailLine(old) = &element.kind {
                super::detail::check(old, l)?;
            }
        }
        cc_core::ElementKind::FilledRegion(r) | cc_core::ElementKind::MaskingRegion(r) => {
            if let cc_core::ElementKind::FilledRegion(old) | cc_core::ElementKind::MaskingRegion(old) = &element.kind {
                super::region::check(old, r)?;
            }
        }
        cc_core::ElementKind::DetailComponent(c) => {
            if let cc_core::ElementKind::DetailComponent(old) = &element.kind {
                super::detail_component::check(old, c)?;
            }
        }
        cc_core::ElementKind::WallFraming(f) => {
            if let cc_core::ElementKind::WallFraming(old) = &element.kind
                && old.wall != f.wall
            {
                return Err(EngineError::invalid("a framing stays on its wall: delete it and frame the other wall"));
            }
            f.check_size(p).map_err(EngineError::invalid)?;
        }
        cc_core::ElementKind::Connection(c) => {
            if let cc_core::ElementKind::Connection(old) = &element.kind {
                super::connection::check(old, c)?;
            }
        }
        cc_core::ElementKind::Pile(pile) => super::piles::check(pile)?,
        // Only a column's vertical bars are staggered; ties limited to faces the column has.
        cc_core::ElementKind::Rebar(r) => {
            if let cc_core::RebarLayout::Ties { faces, .. } = &r.layout
                && !faces.is_empty()
            {
                super::rebar::check_tie_faces(p, r.host, faces)?;
            }
            if let Some(splice) = r.splice
                && !splice.stagger.is_none()
            {
                let column = matches!(p.element(r.host).map(|h| &h.kind), Some(cc_core::ElementKind::Column(_)));
                if !column || !matches!(r.layout, cc_core::RebarLayout::Longitudinal { .. }) {
                    return Err(EngineError::invalid("a stagger goes with the vertical bars of a column"));
                }
                if splice.lengths_are_valid() {
                    super::rebar::check_stagger(&splice)?;
                }
            }
        }
        _ => {}
    }
    Ok(kind)
}

/// Change several elements at once, in one undo step: a new level (doors
/// and windows of a wall follow it), the same `params` merged into each
/// (as `element_set` takes them, e.g. `{"base_offset": -1.5}` for columns),
/// and the same mark or comments. Every element must take the change, or
/// none changes.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsSet {
    /// Element ids.
    pub ids: Vec<u64>,
    /// New level id or name.
    #[serde(default)]
    pub level: Option<Ref>,
    /// Fields of the elements' parameters to change.
    #[serde(default)]
    pub params: Option<Value>,
    /// New mark of every element.
    #[serde(default)]
    pub mark: Option<String>,
    /// New comments of every element.
    #[serde(default)]
    pub comments: Option<String>,
}

impl Command for ElementsSet {
    const NAME: &'static str = "elements_set";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let ids = refs::elements(p, &self.ids)?;
        if ids.is_empty() {
            return Err(EngineError::invalid("no elements given"));
        }
        let level = self.level.as_ref().map(|l| refs::level(p, l)).transpose()?;
        let mut kinds = Vec::new();
        if let Some(patch) = &self.params {
            for id in &ids {
                let element = p.element(*id).ok_or_else(|| EngineError::not_found("element"))?;
                let kind = patched(p, element, patch, None)
                    .map_err(|e| EngineError { message: format!("element {}: {}", id.0, e.message), ..e })?;
                kinds.push((*id, kind));
            }
        }
        let hosted: Vec<cc_core::ElementId> = if level.is_some() {
            ids.iter().flat_map(|id| p.hosted_by(*id).map(|h| h.id)).collect()
        } else {
            Vec::new()
        };
        edit(s, t!("tx-modify"), |e| {
            if let Some(level) = level {
                for id in hosted.iter().chain(&ids) {
                    if let Some(x) = e.element_mut(*id) {
                        x.level = level;
                    }
                }
            }
            for (id, kind) in kinds {
                if let Some(x) = e.element_mut(id) {
                    x.kind = kind;
                }
            }
            for id in &ids {
                if let Some(x) = e.element_mut(*id) {
                    if let Some(mark) = &self.mark {
                        x.mark.clone_from(mark);
                    }
                    if let Some(comments) = &self.comments {
                        x.comments.clone_from(comments);
                    }
                }
            }
            Ok(())
        })?;
        Ok(json!({ "changed": ids_json(&ids) }))
    }
}

/// Give elements a type (all must be of the type's category), like Match Type.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsSetType {
    /// Element ids.
    pub ids: Vec<u64>,
    /// Type id or name.
    #[serde(rename = "type")]
    pub type_ref: Ref,
}

impl Command for ElementsSetType {
    const NAME: &'static str = "elements_set_type";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let ids = refs::elements(p, &self.ids)?;
        let type_id = refs::element_type(p, &self.type_ref)?;
        let category = p.element_type(type_id).map(|t| t.category());
        if ids.iter().any(|id| p.element(*id).map(|e| e.category()) != category) {
            return Err(EngineError::invalid("every element must be of the type's category"));
        }
        edit(s, t!("tx-change-type"), |e| {
            for id in &ids {
                if let Some(x) = e.element_mut(*id) {
                    x.type_id = type_id;
                }
            }
            Ok(())
        })?;
        Ok(json!({ "changed": ids_json(&ids) }))
    }
}
