//! Modifying elements: delete, move, copy/array, rotate, mirror, pin, flip,
//! joins, trim/extend, split, offset, align, end points.

use super::{edit, ids_json, view_lines};
use crate::error::{EngineError, Result};
use crate::refs::{self, Point, finite, point};
use crate::registry::{Command, CommandKind};
use crate::session::Session;
use crate::t;
use cc_core::{ElementId, ElementKind, PlanTransform, Project};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Refuse to edit a pinned element.
pub(crate) fn not_pinned(p: &Project, id: ElementId) -> Result<()> {
    if p.is_pinned(id) { Err(EngineError::rejected(t!("msg-pinned-skipped", "count" => 1))) } else { Ok(()) }
}

/// Split `ids` into free and pinned elements (pinned ones are not changed).
fn unpinned(p: &Project, ids: Vec<ElementId>) -> (Vec<ElementId>, Vec<ElementId>) {
    ids.into_iter().partition(|id| !p.is_pinned(*id))
}

fn transform(s: &mut Session, ids: &[u64], t: PlanTransform, tx: String) -> Result<Value> {
    let ids = refs::elements(s.project(), ids)?;
    let (free, pinned) = unpinned(s.project(), ids);
    let changed = edit(s, tx, |e| Ok(e.transform_elements(&free, &t)))?;
    Ok(json!({ "changed": ids_json(&changed), "pinned_skipped": ids_json(&pinned) }))
}

fn copy(s: &mut Session, ids: &[u64], transforms: &[PlanTransform], tx: String) -> Result<Value> {
    let ids = refs::elements(s.project(), ids)?;
    let created = edit(s, tx, |e| Ok(e.copy_elements(&ids, transforms)))?;
    Ok(json!({ "created": ids_json(&created) }))
}

/// Delete elements (doors and windows of deleted walls go too, piles with their caps; pinned
/// elements stay, and so do the piles of a cap that is not deleted).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsDelete {
    /// Element ids.
    pub ids: Vec<u64>,
}

impl Command for ElementsDelete {
    const NAME: &'static str = "elements_delete";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let ids = refs::elements(s.project(), &self.ids)?;
        // A cap's piles go only with their cap (it would put them back).
        let owned = super::piles::owned_piles(s.project(), &ids);
        let ids: Vec<_> = ids.into_iter().filter(|id| !owned.contains(id)).collect();
        let (free, pinned) = unpinned(s.project(), ids);
        edit(s, t!("tx-delete"), |e| {
            for id in &free {
                e.remove_element(*id);
            }
            Ok(())
        })?;
        Ok(json!({
            "deleted": ids_json(&free),
            "pinned_skipped": ids_json(&pinned),
            "cap_piles_skipped": ids_json(&owned),
        }))
    }
}

/// Move elements by `delta` (walls take their doors and windows; doors and
/// windows alone slide along their wall).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsMove {
    /// Element ids.
    pub ids: Vec<u64>,
    /// Displacement `[dx, dy]` in meters.
    pub delta: Point,
}

impl Command for ElementsMove {
    const NAME: &'static str = "elements_move";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        transform(s, &self.ids, PlanTransform::translate(point(self.delta)?), t!("tx-move"))
    }
}

/// Move elements as a view shows them: `delta` runs along the view's own
/// right and up. In plans that is [`ElementsMove`]. In elevations and
/// sections the elements of the model go along the view in plan and up or
/// down in height: walls, columns, stairs and sweeps whole, doors and windows within their
/// wall (never under its base). What a view holds (text notes, dimensions,
/// detail lines, pictures, imported drawings) moves in that view only. A
/// dimension tied to elements that stay keeps measuring them: its line
/// moves. Returns the elements `changed`, the pinned ones left
/// (`pinned_skipped`) and those that cannot move this way (`skipped`).
/// With `copy`, the elements stay and copies of them go there instead
/// (`created`); walls take copies of their doors and windows along, and a
/// dimension copied without what it measures is free of it.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsNudge {
    /// The 2D view (id or name) the directions are of.
    pub view: refs::Ref,
    /// Element ids.
    pub ids: Vec<u64>,
    /// Displacement `[right, up]` in the view's coordinates, meters.
    pub delta: Point,
    /// Move copies, keeping the originals.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub copy: bool,
    /// With `copy`, a linear array of that many copies spaced by `delta` (default 1, at most 1000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// Elements sorted by how a move as a view shows them goes.
#[derive(Default)]
struct Shift {
    /// What the view holds: moved in it.
    flat: Vec<ElementId>,
    /// Elements of the model: moved in plan by `across`.
    plan: Vec<ElementId>,
    across: DVec2,
    /// Elements raised or lowered, and dimensions whose line moves.
    kinds: Vec<(ElementId, ElementKind)>,
    skipped: Vec<ElementId>,
}

impl Shift {
    /// `ids` moved by `delta` along the right and up of view `view_id`.
    fn new(p: &Project, view_id: cc_core::ViewId, ids: &[ElementId], delta: DVec2) -> Self {
        // What the delta is to the model: a move in plan and a rise.
        let model = p.view(view_id).and_then(|view| match view.projection() {
            Some(projection) => Some((projection.right * delta.x, delta.y)),
            None => view.is_plan().then_some((delta, 0.0)),
        });
        let moving: BTreeSet<ElementId> = ids.iter().copied().collect();
        let mut out = Shift { across: model.map_or(DVec2::ZERO, |(across, _)| across), ..Default::default() };
        for id in ids.iter().copied() {
            let Some(element) = p.element(id) else { continue };
            match (element.owner_view(), model) {
                (Some(owner), _) if owner != view_id => out.skipped.push(id),
                (Some(_), _) => match &element.kind {
                    ElementKind::Dimension(d) if tied(d, &moving) => match line_moved(d, delta) {
                        Some(d) => out.kinds.push((id, ElementKind::Dimension(d))),
                        None => out.skipped.push(id),
                    },
                    _ => out.flat.push(id),
                },
                (None, None) => out.skipped.push(id),
                (None, Some((across, rise))) => {
                    let hosted = element.as_hosted().is_some_and(|h| moving.contains(&h.host));
                    // Doors and windows go up with their wall.
                    let lifted = if rise == 0.0 || hosted { None } else { lifted(&element.kind, rise) };
                    if across != DVec2::ZERO {
                        out.plan.push(id);
                    } else if lifted.is_none() && !hosted {
                        out.skipped.push(id);
                    }
                    out.kinds.extend(lifted.map(|kind| (id, kind)));
                }
            }
        }
        out
    }

    /// Moves them; returns what changed.
    fn apply(self, e: &mut cc_core::EditCtx<'_>, delta: DVec2) -> BTreeSet<ElementId> {
        let mut changed = BTreeSet::new();
        // The kinds first: they were made from the elements as they are.
        for (id, kind) in self.kinds {
            if let Some(element) = e.element_mut(id) {
                element.kind = kind;
                changed.insert(id);
            }
        }
        // The dimensions among these go with all they measure.
        changed.extend(transform_flat(e, &self.flat, None, &PlanTransform::translate(delta)));
        if self.across != DVec2::ZERO {
            changed.extend(e.transform_elements(&self.plan, &PlanTransform::translate(self.across)));
        }
        changed
    }
}

/// Transform what a view holds, in its coordinates. A dimension that goes
/// with all it measures, which the caller moves apart from it, keeps hold
/// of it: every one here, or with `moving` those that measure only these.
fn transform_flat(
    e: &mut cc_core::EditCtx<'_>,
    ids: &[ElementId],
    moving: Option<&BTreeSet<ElementId>>,
    t: &PlanTransform,
) -> Vec<ElementId> {
    let measured = |id: &ElementId, e: &cc_core::EditCtx<'_>| match &e.project().element(*id)?.kind {
        ElementKind::Dimension(d) => Some((*id, d.clone())),
        _ => None,
    };
    let dimensions: Vec<_> = ids.iter().filter_map(|id| measured(id, e)).collect();
    let changed = e.transform_elements(ids, t);
    for (id, mut before) in dimensions {
        if moving.is_some_and(|moving| tied(&before, moving)) {
            continue;
        }
        if let Some(ElementKind::Dimension(d)) = e.element_mut(id).map(|x| &mut x.kind) {
            for (now, was) in d.all_refs_mut().zip(before.all_refs_mut()) {
                *now = *was;
            }
        }
    }
    changed.into_iter().collect()
}

/// `ids` without, and then only, the dimensions of view `view_id` that
/// measure something else: a copy of one would measure what the original
/// does, and goes free instead.
fn part_loose(p: &Project, view_id: cc_core::ViewId, ids: Vec<ElementId>) -> (Vec<ElementId>, Vec<ElementId>) {
    let moving: BTreeSet<ElementId> = ids.iter().copied().collect();
    ids.into_iter().partition(|id| {
        !p.element(*id).is_some_and(|x| {
            x.owner_view() == Some(view_id) && matches!(&x.kind, ElementKind::Dimension(d) if tied(d, &moving))
        })
    })
}

/// `count` copies of `ids`, each moved by `delta` from the one before as
/// view `view_id` shows them (see [`ElementsNudge`]).
fn copy_in_view(
    s: &mut Session,
    view_id: cc_core::ViewId,
    ids: Vec<ElementId>,
    delta: DVec2,
    count: u32,
) -> Result<Value> {
    let p = s.project();
    let (rest, loose) = part_loose(p, view_id, ids);
    // What cannot go there is not copied: its copy would lie on it.
    let skipped = Shift::new(p, view_id, &rest, delta).skipped;
    let rest: Vec<_> = rest.into_iter().filter(|id| !skipped.contains(id)).collect();
    let tx = if count > 1 { t!("tx-array") } else { t!("tx-copy") };
    let created = edit(s, tx, |e| {
        let mut all = Vec::new();
        for k in 1..=count {
            let delta = delta * f64::from(k);
            let created = e.copy_elements(&rest, &[PlanTransform::IDENTITY]);
            Shift::new(e.project(), view_id, &created, delta).apply(e, delta);
            all.extend(created);
            all.extend(e.copy_elements(&loose, &[PlanTransform::translate(delta)]));
        }
        Ok(all)
    })?;
    Ok(json!({ "created": ids_json(&created), "skipped": ids_json(&skipped) }))
}

impl Command for ElementsNudge {
    const NAME: &'static str = "elements_nudge";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let view_id = refs::view(p, &self.view)?;
        let delta = point(self.delta)?;
        let ids = refs::elements(p, &self.ids)?;
        if self.copy {
            return copy_in_view(s, view_id, ids, delta, self.count.unwrap_or(1).clamp(1, 1000));
        }
        let (free, pinned) = unpinned(p, ids);
        let mut shift = Shift::new(p, view_id, &free, delta);
        let skipped = std::mem::take(&mut shift.skipped);
        let changed = edit(s, t!("tx-move"), |e| Ok(shift.apply(e, delta).into_iter().collect::<Vec<_>>()))?;
        Ok(json!({
            "changed": ids_json(&changed),
            "pinned_skipped": ids_json(&pinned),
            "skipped": ids_json(&skipped),
        }))
    }
}

/// Whether a dimension measures something that is not among `moving`.
fn tied(d: &cc_core::Dimension, moving: &BTreeSet<ElementId>) -> bool {
    d.clone().all_refs_mut().flatten().any(|r| r.element().is_none_or(|id| !moving.contains(&id)))
}

/// `d` with its line moved by `delta`, its ends where they are: away from
/// them, or an angle's arc along its middle. `None` for a radius or a diameter.
fn line_moved(d: &cc_core::Dimension, delta: DVec2) -> Option<Box<cc_core::Dimension>> {
    let mut d = d.clone();
    d.offset = match d.kind {
        cc_core::DimensionKind::Angular { vertex, .. } => {
            let ray = |p: DVec2| (p - vertex).normalize_or_zero();
            let moved = d.offset + delta.dot((ray(d.a) + ray(d.b)).try_normalize()?);
            if moved <= 0.0 {
                return None;
            }
            moved
        }
        _ => d.offset + delta.dot(d.direction()?.perp()),
    };
    Some(Box::new(d))
}

/// `kind` moved up whole by `dz`; `None` for what has no height of its own
/// (a wall with a profile or attached to a roof, what its host places).
pub(super) fn lifted(kind: &ElementKind, dz: f64) -> Option<ElementKind> {
    let top = |top: &mut cc_core::WallTop| {
        if let cc_core::WallTop::Level { offset, .. } = top {
            *offset += dz;
        }
    };
    let mut kind = kind.clone();
    match &mut kind {
        ElementKind::Wall(w) => {
            if w.profile.is_some() || w.attach_top.is_some() {
                return None;
            }
            w.base_offset += dz;
            top(&mut w.top);
        }
        ElementKind::Column(c) => {
            c.base_offset += dz;
            top(&mut c.top);
        }
        ElementKind::Door(h) | ElementKind::Window(h) | ElementKind::Niche(h) | ElementKind::WallOpening(h) => {
            h.sill_height = (h.sill_height + dz).max(h.sill_height.min(0.0));
        }
        ElementKind::Pipe(run) | ElementKind::Conduit(run) | ElementKind::CableTray(run) => {
            run.start_offset += dz;
            run.end_offset += dz;
        }
        ElementKind::Sweep(s) => s.base_offset += dz,
        // A stair's railing goes up with its stair.
        ElementKind::Railing(r) if r.stair.is_none() => r.base_offset += dz,
        ElementKind::Stair(s) => {
            s.base_offset += dz;
            top(&mut s.top);
        }
        ElementKind::Ramp(r) => {
            r.base_offset += dz;
            top(&mut r.top);
        }
        ElementKind::Mass(m) => m.base_offset += dz,
        _ => return raised(&kind, false, dz),
    }
    Some(kind)
}

/// A rotation or a mirror as a view shows it, in the view's coordinates.
struct Turn {
    view: cc_core::ViewId,
    /// Where the model is in the view (`None`: it shows none).
    frame: Option<cc_core::Projection>,
    t: PlanTransform,
}

/// How an element goes with a [`Turn`].
enum Turned {
    /// The view holds it: transformed in it.
    Flat,
    /// Moved or mirrored in plan along the view, and changed to this if given.
    Plan(Option<ElementKind>),
    /// Changed to this.
    Kind(ElementKind),
}

impl Turn {
    /// Where plan point `at`, at elevation `z`, goes.
    fn point(&self, frame: &cc_core::Projection, at: DVec2, z: f64) -> (DVec2, f64) {
        let from = frame.project(at, z);
        let to = self.t.apply(from);
        (at + frame.right * (to.x - from.x), to.y)
    }

    /// What the turn is in plan, when it keeps vertical lines vertical.
    fn plan(&self, frame: &cc_core::Projection) -> PlanTransform {
        let x = self.t.translation.x;
        if self.t.apply_vector(DVec2::X).x > 0.0 {
            PlanTransform::translate(frame.right * x)
        } else {
            PlanTransform::mirror_across(frame.origin + frame.right * (x * 0.5), frame.right.perp())
        }
    }

    /// How element `id` goes when `moving` go; `None` when it cannot: it
    /// would have to lean or stand on its head and has no way to.
    fn of(&self, p: &Project, id: ElementId, moving: &BTreeSet<ElementId>) -> Option<Turned> {
        let element = p.element(id)?;
        if let Some(owner) = element.owner_view() {
            return (owner == self.view).then_some(Turned::Flat);
        }
        let frame = self.frame.as_ref()?;
        let up = self.t.apply_vector(DVec2::Y);
        let level = up.x.abs() < 1e-9;
        if level && up.y > 0.0 {
            let rise = self.t.translation.y;
            let hosted = element.as_hosted().is_some_and(|h| moving.contains(&h.host));
            if rise.abs() < 1e-9 || hosted {
                return Some(Turned::Plan(None));
            }
            return lifted(&element.kind, rise).map(|kind| Turned::Plan(Some(kind)));
        }
        let base = p.level_elevation(element.level);
        match &element.kind {
            ElementKind::Beam(b) => self.beam(p, element, b, frame, level),
            // Their bodies are the same either way up: what spans `lo` to
            // `hi` spans the mirrored heights.
            ElementKind::Column(c) if level => {
                let (lo, hi) = p.column_span(element, c);
                lifted(&element.kind, self.t.translation.y - lo - hi).map(|kind| Turned::Plan(Some(kind)))
            }
            ElementKind::Pipe(run) | ElementKind::Conduit(run) => {
                let mut run = run.clone();
                for (at, z) in [(&mut run.start, &mut run.start_offset), (&mut run.end, &mut run.end_offset)] {
                    let to = self.point(frame, *at, base + *z);
                    (*at, *z) = (to.0, to.1 - base);
                }
                Some(Turned::Kind(match &element.kind {
                    ElementKind::Pipe(_) => ElementKind::Pipe(run),
                    _ => ElementKind::Conduit(run),
                }))
            }
            _ => None,
        }
    }

    /// A beam leaning or upside down. One along the view turns with its
    /// ends, its section square to it; another only goes on its head.
    fn beam(
        &self,
        p: &Project,
        element: &cc_core::Element,
        b: &cc_core::Beam,
        frame: &cc_core::Projection,
        level: bool,
    ) -> Option<Turned> {
        use cc_core::BeamVertical::{Bottom, Center, Top};
        let section = p.element_type(element.type_id).and_then(|t| p.type_section(&t.data));
        // Whether the section is the same mirrored over: across, and up and down.
        let same = |flip: DVec2| section.as_ref().is_none_or(|s| symmetric(&s.outline, flip));
        let over = |v: cc_core::BeamVertical| match v {
            Top => Bottom,
            Center => Center,
            Bottom => Top,
        };
        let base = p.level_elevation(element.level);
        let mut out = b.clone();
        let run = b.end - b.start;
        if b.arc().is_some() || run.dot(frame.right.perp()).abs() > 1e-6 * run.length() {
            let mirrored = self.t.apply_vector(DVec2::X).x < 0.0;
            if !level || !same(DVec2::new(1.0, -1.0)) || (mirrored && !same(DVec2::new(-1.0, 1.0))) {
                return None;
            }
            let sum = self.t.translation.y - 2.0 * base;
            out.top_offset = sum - b.top_offset;
            out.end_offset = b.end_offset.map(|end| sum - end);
            out.vertical = over(b.vertical);
            return Some(Turned::Plan(Some(ElementKind::Beam(out))));
        }
        let (a, za) = self.point(frame, b.start, base + b.top_offset);
        let (c, zc) = self.point(frame, b.end, base + b.end_offset.unwrap_or(b.top_offset));
        // Plumb, it would be a column.
        if a.distance(c) < 0.01 * b.true_length() {
            return None;
        }
        (out.start, out.end) = (a, c);
        let (mut from, mut to) = (za - base, zc - base);
        // It keeps running the way it did, and so its sides.
        if (c - a).dot(run) < 0.0 {
            (out.start, out.end) = (c, a);
            (from, to) = (to, from);
            (out.join_start, out.join_end) = (b.join_end, b.join_start);
        }
        out.top_offset = from;
        out.end_offset = ((to - from).abs() > 1e-9).then_some(to);
        let along = DVec2::new(run.dot(frame.right), b.rise());
        let up = if along.x > 0.0 { along.perp() } else { -along.perp() };
        if self.t.apply_vector(up).y < 0.0 {
            if !same(DVec2::new(1.0, -1.0)) {
                return None;
            }
            out.vertical = over(b.vertical);
        }
        Some(Turned::Kind(ElementKind::Beam(out)))
    }

    /// Turns `ids`; returns what changed.
    fn apply(&self, e: &mut cc_core::EditCtx<'_>, ids: &[ElementId]) -> BTreeSet<ElementId> {
        let moving: BTreeSet<ElementId> = ids.iter().copied().collect();
        let (mut flat, mut plan, mut kinds) = (Vec::new(), Vec::new(), Vec::new());
        for id in ids.iter().copied() {
            match self.of(e.project(), id, &moving) {
                Some(Turned::Flat) => flat.push(id),
                Some(Turned::Plan(kind)) => {
                    plan.push(id);
                    kinds.extend(kind.map(|k| (id, k)));
                }
                Some(Turned::Kind(kind)) => kinds.push((id, kind)),
                None => {}
            }
        }
        let mut changed = BTreeSet::new();
        for (id, kind) in kinds {
            if let Some(element) = e.element_mut(id) {
                element.kind = kind;
                changed.insert(id);
            }
        }
        changed.extend(transform_flat(e, &flat, Some(&moving), &self.t));
        if let Some(frame) = &self.frame {
            changed.extend(e.transform_elements(&plan, &self.plan(frame)));
        }
        changed
    }
}

/// Whether a section's outline is the same with its coordinates times
/// `flip` (1 or -1 each) about the middle of its box.
fn symmetric(outline: &cc_core::SectionOutline, flip: DVec2) -> bool {
    let (lo, hi) = outline.bbox();
    let middle = (lo + hi) * 0.5;
    let points: Vec<DVec2> = outline.outer.iter().chain(outline.holes.iter().flatten()).copied().collect();
    points.iter().all(|p| {
        let over = middle + (*p - middle) * flip;
        points.iter().any(|q| q.distance(over) < 1e-5)
    })
}

/// Transform `ids` by `t` as view `view` shows them, or copies of them. All
/// go or, when one cannot, none.
fn turn_in_view(
    s: &mut Session,
    view: &refs::Ref,
    ids: &[u64],
    t: PlanTransform,
    copies: bool,
    tx: String,
) -> Result<Value> {
    let p = s.project();
    let view_id = refs::view(p, view)?;
    let view = p.view(view_id).ok_or_else(|| EngineError::not_found("view"))?;
    if view.is_plan() {
        return if copies { copy(s, ids, &[t], tx) } else { transform(s, ids, t, tx) };
    }
    let turn = Turn { view: view_id, frame: view.projection(), t };
    let ids = refs::elements(p, ids)?;
    let (ids, pinned) = if copies { (ids, Vec::new()) } else { unpinned(p, ids) };
    let moving: BTreeSet<ElementId> = ids.iter().copied().collect();
    if !ids.iter().all(|id| turn.of(p, *id, &moving).is_some()) {
        return Err(EngineError::rejected(t!("msg-turn-fixed")));
    }
    if copies {
        let (rest, loose) = part_loose(p, view_id, ids);
        let created = edit(s, tx, |e| {
            let mut created = e.copy_elements(&rest, &[PlanTransform::IDENTITY]);
            turn.apply(e, &created);
            created.extend(e.copy_elements(&loose, &[t]));
            Ok(created)
        })?;
        return Ok(json!({ "created": ids_json(&created) }));
    }
    let changed = edit(s, tx, |e| Ok(turn.apply(e, &ids).into_iter().collect::<Vec<_>>()))?;
    Ok(json!({ "changed": ids_json(&changed), "pinned_skipped": ids_json(&pinned) }))
}

/// Copy elements by `delta`; with `count` > 1, a linear array of that many
/// copies spaced by `delta`.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsCopy {
    /// Element ids.
    pub ids: Vec<u64>,
    /// Displacement `[dx, dy]` of the first copy, meters (the next ones repeat it).
    pub delta: Point,
    /// Number of copies (default 1, at most 1000).
    #[serde(default)]
    pub count: Option<u32>,
}

impl Command for ElementsCopy {
    const NAME: &'static str = "elements_copy";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let delta = point(self.delta)?;
        let count = self.count.unwrap_or(1).clamp(1, 1000);
        let transforms: Vec<PlanTransform> =
            (1..=count).map(|k| PlanTransform::translate(delta * f64::from(k))).collect();
        let tx = if count > 1 { t!("tx-array") } else { t!("tx-copy") };
        copy(s, &self.ids, &transforms, tx)
    }
}

/// Center of the elements' extents in plan.
fn center_of(s: &mut Session, ids: &[ElementId]) -> Option<DVec2> {
    extents_of(s, ids).map(|(lo, hi)| (lo + hi) * 0.5)
}

/// Rotate elements by `angle` degrees (counter-clockwise) about `center`
/// (default: the center of their extents); with `copy`, rotated copies.
/// With `view`, an elevation or a section, they turn as it shows them, about
/// `center` in its coordinates `[across, elevation]`: straight beams along
/// the view, pipes and conduits by any angle, other beams and columns
/// upside down (180), and what the view holds. Refused when one of them
/// cannot turn so (a wall, a door, a roof).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsRotate {
    /// Element ids.
    pub ids: Vec<u64>,
    /// Angle in degrees, counter-clockwise.
    pub angle: f64,
    /// Center of rotation (default: the center of the elements' extents).
    #[serde(default)]
    pub center: Option<Point>,
    /// Rotate copies, keeping the originals.
    #[serde(default)]
    pub copy: bool,
    /// The 2D view (id or name) to turn them in (default: in plan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<refs::Ref>,
}

impl Command for ElementsRotate {
    const NAME: &'static str = "elements_rotate";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let ids = refs::elements(s.project(), &self.ids)?;
        let center = match self.center {
            Some(c) => point(c)?,
            None if self.view.is_some() => return Err(EngineError::invalid("give a center in the view")),
            None => center_of(s, &ids).ok_or_else(|| EngineError::invalid("give a center"))?,
        };
        let t = PlanTransform::rotate_about(center, finite(self.angle, "angle")?.to_radians());
        if let Some(view) = &self.view {
            return turn_in_view(s, view, &self.ids, t, self.copy, t!("tx-rotate"));
        }
        if self.copy { copy(s, &self.ids, &[t], t!("tx-rotate")) } else { transform(s, &self.ids, t, t!("tx-rotate")) }
    }
}

/// Mirror elements across an axis: two points, or the line of a wall, grid,
/// beam or railing (`axis_element`). Copies by default (`copy: false` moves them).
/// With `view`, an elevation or a section, the `axis` is in its coordinates
/// `[across, elevation]`: across a vertical one any element goes to the other
/// side; a level or sloped one takes what `elements_rotate` turns there.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsMirror {
    /// Element ids.
    pub ids: Vec<u64>,
    /// Two points of the axis.
    #[serde(default)]
    pub axis: Option<[Point; 2]>,
    /// Id of an element whose line is the axis.
    #[serde(default)]
    pub axis_element: Option<u64>,
    /// Keep the originals and mirror copies (default true).
    #[serde(default)]
    pub copy: Option<bool>,
    /// The 2D view (id or name) the `axis` is in (default: in plan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<refs::Ref>,
}

impl Command for ElementsMirror {
    const NAME: &'static str = "elements_mirror";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let (a, b) = match (self.axis, self.axis_element) {
            (Some([a, b]), _) => (point(a)?, point(b)?),
            (None, Some(_)) if self.view.is_some() => return Err(EngineError::invalid("give an axis in the view")),
            (None, Some(id)) => {
                let e = p.element(refs::element(p, id)?).ok_or_else(|| EngineError::not_found("element"))?;
                match &e.kind {
                    ElementKind::Wall(w) => p.wall_axis(e, w),
                    _ => {
                        cc_core::wall_ops::line_of(e).ok_or_else(|| EngineError::invalid("the element has no line"))?
                    }
                }
            }
            (None, None) => return Err(EngineError::invalid("give an axis or an axis_element")),
        };
        if a.distance(b) < 1e-9 {
            return Err(EngineError::invalid("the axis has no length"));
        }
        let t = PlanTransform::mirror_across(a, b - a);
        if let Some(view) = &self.view {
            return turn_in_view(s, view, &self.ids, t, self.copy.unwrap_or(true), t!("tx-mirror"));
        }
        if self.copy.unwrap_or(true) {
            copy(s, &self.ids, &[t], t!("tx-mirror"))
        } else {
            transform(s, &self.ids, t, t!("tx-mirror"))
        }
    }
}

/// Pin elements (they cannot be moved or deleted) or unpin them.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsPin {
    /// Element ids.
    pub ids: Vec<u64>,
    /// `true` to pin, `false` to unpin.
    pub pinned: bool,
}

impl Command for ElementsPin {
    const NAME: &'static str = "elements_pin";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let ids = refs::elements(s.project(), &self.ids)?;
        let tx = if self.pinned { t!("tx-pin") } else { t!("tx-unpin") };
        let changed = edit(s, tx, |e| Ok(e.set_pinned(&ids, self.pinned)))?;
        Ok(json!({ "changed": changed }))
    }
}

/// Flip a door or window to the other side of its wall (`facing`) and/or to the other jamb (`hand`).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementFlip {
    /// Id of the door or window.
    pub id: u64,
    /// Flip to the other side of the wall.
    #[serde(default)]
    pub facing: bool,
    /// Flip the hinge to the other jamb.
    #[serde(default)]
    pub hand: bool,
}

impl Command for ElementFlip {
    const NAME: &'static str = "element_flip";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::element(s.project(), self.id)?;
        not_pinned(s.project(), id)?;
        edit(s, t!("tx-modify"), |e| {
            let h = e
                .element_mut(id)
                .and_then(|x| x.as_hosted_mut())
                .ok_or_else(|| EngineError::invalid("not a door or window"))?;
            h.flip_facing ^= self.facing;
            h.flip_hand ^= self.hand;
            Ok(())
        })?;
        Ok(super::created(s, id))
    }
}

/// Flip walls: swap their exterior and interior sides, their location line
/// staying where it is (the Space key on selected walls). The wall is
/// walked the other way: its layers mirror about the location line (a wall
/// located by a finish face keeps that face on the line, its body goes to
/// the other side); arcs keep their circle and splines their curve; its
/// doors, windows and niches stay in place facing the same way; its
/// profile and curtain grid stay in place along it (a curtain grid its type
/// lays out from one end becomes the wall's own lines); its reinforcement
/// stays on the faces looking the same way, its vertical bars at the same
/// stations; dimensions keep their points. One
/// undo step; pinned walls are left alone. A wall that cannot be flipped
/// (an arc or spline too tight for its body on the other side) fails the
/// command and nothing changes.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WallFlip {
    /// Ids of the walls.
    pub walls: Vec<u64>,
}

/// A wall that cannot be flipped, as a command error.
fn flip_error(id: ElementId, e: cc_core::wall_flip::FlipError) -> EngineError {
    match e {
        cc_core::wall_flip::FlipError::NotWall => EngineError::invalid(format!("element {} is not a wall", id.0)),
        e => EngineError::rejected(format!("wall {} cannot be flipped: {e}", id.0)),
    }
}

/// What a flip keeps in place that only the walls' derived geometry knows
/// (see `cc_core::wall_flip`): the offsets that keep vertical bar sets at
/// their stations, and the own grid lines that keep a curtain wall's type
/// grid where it is when its layout is not the same counted from the other
/// end (a fixed distance justified at the start or the end).
#[derive(Default)]
struct FlipKeep {
    offsets: Vec<(ElementId, f64)>,
    lines: Vec<(ElementId, Vec<f64>)>,
}

/// What flipping `walls` must keep in place, from the geometry before the flip.
fn flip_keep(s: &mut Session, walls: &[ElementId]) -> FlipKeep {
    let (p, geom) = s.project_and_geometry();
    let mut keep = FlipKeep::default();
    for id in walls {
        let (Some(e), Some(g)) = (p.element(*id), geom.walls.get(id)) else { continue };
        let Some(w) = e.as_wall() else { continue };
        for (bar, r) in p.rebar_of(*id) {
            if let Some(offset) = cc_geom::flipped_vertical_offset(g, r) {
                keep.offsets.push((bar.id, offset));
            }
        }
        // A curtain wall laid out by its type's vertical grid.
        let system = p.element_type(e.type_id).and_then(|t| t.curtain());
        let (Some(system), Some(curtain), None) = (system, g.curtain.as_ref(), &w.curtain.vertical) else { continue };
        let (Some(&lo), Some(&hi)) = (curtain.layout.u.first(), curtain.layout.u.last()) else { continue };
        let along = p.flipped_along(e, w);
        let mut kept: Vec<f64> =
            curtain.layout.interior(cc_core::curtain::GridAxis::Vertical).iter().map(|u| along(*u)).collect();
        kept.sort_by(f64::total_cmp);
        let laid = system.vertical.lines(along(hi), along(lo));
        let same = laid.len() == kept.len() && laid.iter().zip(&kept).all(|(a, b)| (a - b).abs() < 1e-9);
        if !same {
            keep.lines.push((*id, kept));
        }
    }
    keep
}

/// Flip `walls` in this edit, keeping in place what `keep` says.
fn flip_walls(e: &mut cc_core::EditCtx, walls: &[ElementId], keep: &FlipKeep) -> Result<Vec<ElementId>> {
    let changed = e.flip_walls(walls).map_err(|(id, err)| flip_error(id, err))?;
    for (id, value) in &keep.offsets {
        if let Some(ElementKind::Rebar(r)) = e.element_mut(*id).map(|x| &mut x.kind)
            && let cc_core::RebarLayout::WallVertical { offset, .. } = &mut r.layout
        {
            *offset = *value;
        }
    }
    for (id, lines) in &keep.lines {
        if let Some(ElementKind::Wall(w)) = e.element_mut(*id).map(|x| &mut x.kind) {
            w.curtain.vertical = Some(lines.clone());
        }
    }
    Ok(changed)
}

impl Command for WallFlip {
    const NAME: &'static str = "wall_flip";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let ids = refs::elements(s.project(), &self.walls)?;
        for id in &ids {
            s.project().check_wall_flip(*id).map_err(|e| flip_error(*id, e))?;
        }
        let (free, pinned) = unpinned(s.project(), ids);
        let changed = if free.is_empty() {
            Vec::new()
        } else {
            let keep = flip_keep(s, &free);
            edit(s, t!("tx-wall-flip"), |e| flip_walls(e, &free, &keep))?
        };
        Ok(json!({ "changed": ids_json(&changed), "walls": ids_json(&free), "pinned_skipped": ids_json(&pinned) }))
    }
}

/// Allow or disallow joining at one end of a wall or beam. A wall end joins
/// other walls; a beam end stops at the face of a structural column it lies
/// in, or meets other beams at the same depth (mitered corners, butt joints).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WallJoin {
    /// Wall or beam id.
    pub id: u64,
    /// `start` or `end`.
    pub end: String,
    /// `true` to allow joining at that end, `false` to keep it free.
    pub joined: bool,
}

fn at_start(end: &str) -> Result<bool> {
    match end {
        "start" => Ok(true),
        "end" => Ok(false),
        other => Err(EngineError::invalid(format!("end must be 'start' or 'end', not '{other}'"))),
    }
}

impl Command for WallJoin {
    const NAME: &'static str = "wall_join";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::element(s.project(), self.id)?;
        let start = at_start(&self.end)?;
        let name = match s.project().element(id).map(|x| &x.kind) {
            Some(ElementKind::Beam(_)) => t!("tx-beam-join"),
            _ => t!("tx-wall-join"),
        };
        edit(s, name, |e| match e.element_mut(id).map(|x| &mut x.kind) {
            Some(ElementKind::Wall(w)) => {
                *(if start { &mut w.join_start } else { &mut w.join_end }) = self.joined;
                Ok(())
            }
            Some(ElementKind::Beam(b)) => {
                *(if start { &mut b.join_start } else { &mut b.join_end }) = self.joined;
                Ok(())
            }
            _ => Err(EngineError::invalid("not a wall or beam")),
        })?;
        Ok(super::created(s, id))
    }
}

/// Join the geometry of two elements that touch or overlap (walls, floors,
/// ceilings, roofs, columns, beams, stairs, railings, components). Where they
/// overlap, one cuts the other: structural columns and beams cut walls,
/// floors, ceilings and roofs; floors, ceilings and roofs cut walls; walls
/// cut architectural columns; between equals the first cuts the second. The
/// shared volume is counted once, and plans and sections draw two elements
/// cut in the same material as one piece.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeometryJoin {
    /// The first element.
    pub first: u64,
    /// The second element.
    pub second: u64,
}

/// The two elements of a join, checked: distinct, with a body.
fn join_pair(p: &Project, first: u64, second: u64) -> Result<(ElementId, ElementId)> {
    let (a, b) = (refs::element(p, first)?, refs::element(p, second)?);
    if a == b {
        return Err(EngineError::invalid(t!("msg-join-same")));
    }
    for id in [a, b] {
        if !p.element(id).is_some_and(|e| cc_core::can_join_geometry(e.category())) {
            return Err(EngineError::invalid(t!("msg-join-category")));
        }
    }
    Ok((a, b))
}

/// Whether two elements' bodies touch or overlap.
fn bodies_meet(geom: &cc_geom::ModelGeometry, a: ElementId, b: ElementId) -> bool {
    let bounds =
        |id| geom.solids_of(id).filter_map(cc_geom::Solid::bounds).reduce(|(lo, hi), (l, h)| (lo.min(l), hi.max(h)));
    let (Some((alo, ahi)), Some((blo, bhi))) = (bounds(a), bounds(b)) else { return false };
    let eps = glam::DVec3::splat(1e-6);
    alo.cmple(bhi + eps).all() && blo.cmple(ahi + eps).all()
}

impl Command for GeometryJoin {
    const NAME: &'static str = "geometry_join";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let (a, b) = join_pair(s.project(), self.first, self.second)?;
        if !bodies_meet(s.geometry(), a, b) {
            return Err(EngineError::invalid(t!("msg-join-apart")));
        }
        let p = s.project();
        let priority = |id| p.element(id).map_or(0, cc_core::join_priority);
        let (cutting, cut) = if priority(b) > priority(a) { (b, a) } else { (a, b) };
        edit(s, t!("tx-join-geometry"), |e| {
            e.set_joined(cutting, cut, true);
            Ok(())
        })?;
        Ok(json!({"cutting": cutting.0, "cut": cut.0}))
    }
}

/// Unjoin the geometry of two joined elements: each keeps its whole body again.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeometryUnjoin {
    /// The first element.
    pub first: u64,
    /// The second element.
    pub second: u64,
}

impl Command for GeometryUnjoin {
    const NAME: &'static str = "geometry_unjoin";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let (a, b) = join_pair(s.project(), self.first, self.second)?;
        let Some((cutting, cut)) = s.project().join_of(a, b) else {
            return Err(EngineError::not_found(t!("msg-join-none")));
        };
        edit(s, t!("tx-unjoin-geometry"), |e| {
            e.set_joined(cutting, cut, false);
            Ok(())
        })?;
        Ok(json!({"unjoined": [a.0, b.0]}))
    }
}

/// Group elements: selecting one of them selects them all, so they move,
/// copy and rotate together. Elements already in a group leave it.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupCreate {
    /// The elements (at least two).
    pub ids: Vec<u64>,
    /// Group name (default: "Group N").
    #[serde(default)]
    pub name: Option<String>,
}

impl Command for GroupCreate {
    const NAME: &'static str = "group_create";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let members: std::collections::BTreeSet<ElementId> = refs::elements(p, &self.ids)?.into_iter().collect();
        if members.len() < 2 {
            return Err(EngineError::invalid(t!("msg-group-two")));
        }
        let name = match self.name {
            Some(n) => group_name(p, &n, None)?,
            None => (1..)
                .map(|n| t!("group-default-name", "n" => n))
                .find(|n| p.group_named(n).is_none())
                .unwrap_or_default(),
        };
        let mut id = cc_core::GroupId(0);
        edit(s, t!("tx-group"), |e| {
            id = e.add_group(name.clone(), members.clone());
            Ok(())
        })?;
        Ok(json!({"id": id.0, "name": name, "members": members.iter().map(|m| m.0).collect::<Vec<_>>()}))
    }
}

/// Ungroup: the group goes, its elements stay.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupUngroup {
    /// Group id (see `groups_list`, or `group` in `element_get`).
    pub group: u64,
}

impl Command for GroupUngroup {
    const NAME: &'static str = "group_ungroup";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = cc_core::GroupId(self.group);
        let Some(group) = s.project().groups.get(&id).cloned() else {
            return Err(EngineError::not_found(t!("msg-group-missing")));
        };
        edit(s, t!("tx-ungroup"), |e| {
            e.remove_group(id);
            Ok(())
        })?;
        Ok(json!({"ungrouped": group.members.iter().map(|m| m.0).collect::<Vec<_>>()}))
    }
}

/// A group's name as given, trimmed: refused when empty or taken by a group
/// other than `except`.
fn group_name(p: &Project, name: &str, except: Option<cc_core::GroupId>) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(EngineError::invalid(t!("msg-group-name")));
    }
    match p.group_named(name) {
        Some(other) if Some(other) != except => Err(EngineError::invalid(t!("msg-group-name-taken", "name" => name))),
        _ => Ok(name.to_string()),
    }
}

/// The group a reference names: its id, or its name.
pub(crate) fn group_ref(p: &Project, r: &crate::refs::Ref) -> Result<cc_core::GroupId> {
    let found = match r {
        crate::refs::Ref::Id(id) => Some(cc_core::GroupId(*id)).filter(|g| p.groups.contains_key(g)),
        crate::refs::Ref::Name(name) => p.group_named(name),
    };
    found.ok_or_else(|| EngineError::not_found(t!("msg-group-missing")))
}

/// Rename a group. Names are unique and not empty.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupRename {
    /// Group id or name (see `groups_list`).
    pub group: crate::refs::Ref,
    /// The new name, unique among the project's groups.
    pub name: String,
}

impl Command for GroupRename {
    const NAME: &'static str = "group_rename";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = group_ref(s.project(), &self.group)?;
        let name = group_name(s.project(), &self.name, Some(id))?;
        edit(s, t!("tx-group-rename"), |e| {
            e.rename_group(id, name.clone());
            Ok(())
        })?;
        Ok(json!({"id": id.0, "name": name}))
    }
}

/// Add elements to a group. An element in another group moves into this
/// one (a group left empty goes); elements already in it are ignored.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupAdd {
    /// Group id or name (see `groups_list`).
    pub group: crate::refs::Ref,
    /// The elements to add.
    pub ids: Vec<u64>,
}

impl Command for GroupAdd {
    const NAME: &'static str = "group_add";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let id = group_ref(p, &self.group)?;
        let members = p.groups.get(&id).map(|g| g.members.clone()).unwrap_or_default();
        let added: std::collections::BTreeSet<ElementId> =
            refs::elements(p, &self.ids)?.into_iter().filter(|m| !members.contains(m)).collect();
        if added.is_empty() {
            return Err(EngineError::invalid(t!("msg-group-nothing-new")));
        }
        edit(s, t!("tx-group-add"), |e| {
            e.add_to_group(id, &added);
            Ok(())
        })?;
        let added: Vec<ElementId> = added.into_iter().collect();
        Ok(json!({"id": id.0, "added": ids_json(&added)}))
    }
}

/// Take elements out of a group; a group left empty is deleted.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupRemove {
    /// Group id or name (see `groups_list`).
    pub group: crate::refs::Ref,
    /// The elements to take out, all members of the group.
    pub ids: Vec<u64>,
}

impl Command for GroupRemove {
    const NAME: &'static str = "group_remove";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let id = group_ref(p, &self.group)?;
        let members = p.groups.get(&id).map(|g| g.members.clone()).unwrap_or_default();
        let removed: std::collections::BTreeSet<ElementId> = refs::elements(p, &self.ids)?.into_iter().collect();
        if removed.is_empty() || !removed.is_subset(&members) {
            return Err(EngineError::invalid(t!("msg-group-not-member")));
        }
        edit(s, t!("tx-group-remove"), |e| {
            e.remove_from_group(id, &removed);
            Ok(())
        })?;
        let deleted = !s.project().groups.contains_key(&id);
        let removed: Vec<ElementId> = removed.into_iter().collect();
        Ok(json!({"id": id.0, "removed": ids_json(&removed), "group_deleted": deleted}))
    }
}

fn yes() -> bool {
    true
}

/// Delete a group and its elements (pinned elements stay, ungrouped); with
/// `elements: false`, only the group goes, as `group_ungroup` does.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupDelete {
    /// Group id or name (see `groups_list`).
    pub group: crate::refs::Ref,
    /// Delete the group's elements too (default true).
    #[serde(default = "yes")]
    pub elements: bool,
}

impl Command for GroupDelete {
    const NAME: &'static str = "group_delete";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let id = group_ref(p, &self.group)?;
        let members: Vec<ElementId> =
            p.groups.get(&id).map(|g| g.members.iter().copied().collect()).unwrap_or_default();
        let (free, pinned) = if self.elements {
            // A cap's piles go only with their cap (it would put them back).
            let owned = super::piles::owned_piles(p, &members);
            unpinned(p, members.into_iter().filter(|m| !owned.contains(m)).collect())
        } else {
            (Vec::new(), Vec::new())
        };
        edit(s, t!("tx-group-delete"), |e| {
            e.remove_group(id);
            for m in &free {
                e.remove_element(*m);
            }
            Ok(())
        })?;
        Ok(json!({"deleted": ids_json(&free), "pinned_skipped": ids_json(&pinned)}))
    }
}

/// The plan extents of elements: their solids, wall lines and room points.
fn extents_of(s: &mut Session, ids: &[ElementId]) -> Option<(DVec2, DVec2)> {
    let mut pts: Vec<DVec2> = Vec::new();
    let geom = s.geometry().clone();
    let p = s.project();
    for id in ids {
        for solid in geom.solids_of(*id) {
            if let Some((lo, hi)) = solid.bounds() {
                pts.extend([lo.truncate(), hi.truncate()]);
            }
        }
        let Some(e) = p.element(*id) else { continue };
        if let Some((a, b)) = cc_core::wall_ops::line_of(e) {
            pts.extend([a, b]);
        }
        if let ElementKind::Room(r) = &e.kind {
            pts.push(r.position);
        }
    }
    pts.iter()
        .filter(|q| q.is_finite())
        .fold(None, |acc: Option<(DVec2, DVec2)>, q| Some(acc.map_or((*q, *q), |(lo, hi)| (lo.min(*q), hi.max(*q)))))
}

/// A group's base point: the low corner of its members' plan extents.
pub(crate) fn group_base(s: &mut Session, id: cc_core::GroupId) -> Option<DVec2> {
    let members: Vec<ElementId> = s.project().groups.get(&id)?.members.iter().copied().collect();
    extents_of(s, &members).map(|(lo, _)| lo)
}

/// Place a copy of a group's elements as a new group, like a component:
/// moved by `delta`, or with the group's base point (the low corner of its
/// plan extents, see `groups_list`) at `position`; on `level` when given
/// (as `elements_paste` does). The doors and windows of copied walls come
/// along. The new group is named after the original with a number
/// ("Kitchen 2") unless `name` is given, and remembers the group it was
/// placed from (`source` in `groups_list`); the copies are not linked to it.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupPlace {
    /// Group id or name (see `groups_list`).
    pub group: crate::refs::Ref,
    /// Displacement `[dx, dy]` of the copy, meters (or give `position`).
    #[serde(default)]
    pub delta: Option<Point>,
    /// Where the copy's base point goes, `[x, y]` in meters (or give `delta`).
    #[serde(default)]
    pub position: Option<Point>,
    /// Level id or name to place the copy on (default: each element's own level).
    #[serde(default)]
    pub level: Option<crate::refs::Ref>,
    /// The new group's name (default: the original's name and a number).
    #[serde(default)]
    pub name: Option<String>,
}

impl Command for GroupPlace {
    const NAME: &'static str = "group_place";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = group_ref(s.project(), &self.group)?;
        let delta = match (self.delta, self.position) {
            (Some(d), None) => point(d)?,
            (None, Some(at)) => {
                let base = group_base(s, id).ok_or_else(|| EngineError::invalid(t!("msg-group-no-extent")))?;
                point(at)? - base
            }
            _ => return Err(EngineError::invalid(t!("msg-group-place-where"))),
        };
        let p = s.project();
        let level = self.level.as_ref().map(|l| refs::level(p, l)).transpose()?;
        let Some(group) = p.groups.get(&id) else {
            return Err(EngineError::not_found(t!("msg-group-missing")));
        };
        // Copies of copies point at the original, while it exists.
        let source = group.source.filter(|g| p.groups.contains_key(g)).unwrap_or(id);
        let name = match &self.name {
            Some(n) => group_name(p, n, None)?,
            None => {
                let base = p.groups.get(&source).map_or(group.name.as_str(), |g| g.name.as_str()).to_string();
                (2..).map(|n| format!("{base} {n}")).find(|n| p.group_named(n).is_none()).unwrap_or(base)
            }
        };
        let members: Vec<ElementId> = group.members.iter().copied().collect();
        let set = p.copy_set(&members);
        let t = PlanTransform::translate(delta);
        let mut new_id = cc_core::GroupId(0);
        let created = edit(s, t!("tx-group-place"), |e| {
            let created = e.paste_elements(&set, &[t], level);
            if created.is_empty() {
                return Err(EngineError::rejected(t!("msg-paste-nothing")));
            }
            new_id = e.add_group(name.clone(), created.iter().copied().collect());
            e.set_group_source(new_id, Some(source));
            Ok(created)
        })?;
        Ok(json!({"id": new_id.0, "name": name, "source": source.0, "created": ids_json(&created)}))
    }
}

/// Trim or extend two linear elements (walls, beams, grids) to meet at a
/// corner; each pick point marks the part of its element to keep. Arc walls
/// meet lines and other arcs where their circles cross them. Two detail
/// lines meet where their lines, circles or ellipses cross. With `view`, an
/// elevation or a section, the picks are points of it and the lines those it
/// shows: straight beams, columns, pipes and the like, straight sweeps and
/// walls seen end on (by their height) meet where the lines they are placed
/// by cross there.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrimCorner {
    /// First element id.
    pub a: u64,
    /// A point on the part of `a` to keep.
    pub pick_a: Point,
    /// Second element id.
    pub b: u64,
    /// A point on the part of `b` to keep.
    pub pick_b: Point,
    /// The elevation or section (id or name) the points are in (default: in plan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<refs::Ref>,
}

impl Command for TrimCorner {
    const NAME: &'static str = "trim_corner";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let (a, b) = (refs::element(s.project(), self.a)?, refs::element(s.project(), self.b)?);
        not_pinned(s.project(), a)?;
        not_pinned(s.project(), b)?;
        let (pa, pb) = (point(self.pick_a)?, point(self.pick_b)?);
        match view_lines::projected(s, self.view.as_ref())? {
            Some(view) => view_lines::corner(s, view, (a, pa), (b, pb))?,
            None => edit(s, t!("tx-trim"), |e| Ok(e.trim_corner(a, pa, b, pb)?))?,
        }
        Ok(json!({ "changed": [a.0, b.0] }))
    }
}

/// Trim or extend a linear element to the line of a reference element (the
/// circle of an arc wall); the pick point marks the part to keep. Arc walls
/// trim and extend along their circle. A detail line trims or extends to
/// another detail line (also a circle or an ellipse) or to the line of a
/// wall, beam or grid. With `view`, an elevation or a section, the picks are
/// points of it and the boundary is the line drawn there of any element
/// nearest to `reference_pick` (a column's face, a beam's underside): beams,
/// pipes and the like and straight sweeps get longer or shorter along their
/// slope, columns higher or lower, walls longer by a plumb line and higher
/// by a level one.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrimExtend {
    /// Element to trim or extend.
    pub id: u64,
    /// A point on the part to keep.
    pub pick: Point,
    /// Id of the element whose line is the boundary.
    pub reference: u64,
    /// The elevation or section (id or name) the points are in (default: in plan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<refs::Ref>,
    /// With `view`, the point near the line of `reference` to trim to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_pick: Option<Point>,
}

fn path(s: &Session, id: u64) -> Result<cc_core::wall_ops::Path> {
    let p = s.project();
    let e = p.element(refs::element(p, id)?).ok_or_else(|| EngineError::not_found("element"))?;
    // A spline wall is no boundary to trim to yet.
    if cc_core::wall_ops::is_spline(e) {
        return Err(cc_core::wall_ops::EditError::Spline.into());
    }
    cc_core::wall_ops::path_of(e).ok_or_else(|| EngineError::invalid(format!("element {id} has no line")))
}

impl Command for TrimExtend {
    const NAME: &'static str = "trim_extend";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::element(s.project(), self.id)?;
        not_pinned(s.project(), id)?;
        let pick = point(self.pick)?;
        if let Some(view) = view_lines::projected(s, self.view.as_ref())? {
            let reference = refs::element(s.project(), self.reference)?;
            return view_lines::trim(s, view, id, pick, reference, self.reference_pick);
        }
        // A detail line trims to any curve: another detail line's (a circle,
        // an ellipse) or the line of a wall, beam or grid.
        if matches!(s.project().element(id).map(|e| &e.kind), Some(ElementKind::DetailLine(_))) {
            let p = s.project();
            let boundary = p
                .element(refs::element(p, self.reference)?)
                .and_then(cc_core::wall_ops::curve_of)
                .ok_or_else(|| EngineError::invalid(format!("element {} has no line", self.reference)))?;
            edit(s, t!("tx-trim"), |e| Ok(e.trim_detail(id, pick, &boundary)?))?;
            return Ok(super::created(s, id));
        }
        let reference = path(s, self.reference)?;
        edit(s, t!("tx-trim"), |e| Ok(e.trim_to(id, pick, reference)?))?;
        Ok(super::created(s, id))
    }
}

/// Split a linear element (wall, beam, grid) or a detail line at a point;
/// returns the new element. A detail circle or whole ellipse splits into
/// halves, from the point and from the one opposite. With `view`, an
/// elevation or a section, the point is one of it: columns split by their
/// height, pipes and the like and straight sweeps too, and a wall seen end
/// on into one above the other (when it has no openings).
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementSplit {
    /// Element id.
    pub id: u64,
    /// Where to split (projected on the element's line).
    pub point: Point,
    /// The elevation or section (id or name) the points are in (default: in plan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<refs::Ref>,
}

impl Command for ElementSplit {
    const NAME: &'static str = "element_split";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::element(s.project(), self.id)?;
        not_pinned(s.project(), id)?;
        let at = point(self.point)?;
        let new = match view_lines::projected(s, self.view.as_ref())? {
            Some(view) => view_lines::split(s, view, id, at)?,
            None => edit(s, t!("tx-split"), |e| Ok(e.split(id, at)?))?,
        };
        Ok(json!({ "original": id.0, "created": new.0 }))
    }
}

/// Copy a linear element parallel at `distance` (positive: to the left of
/// its direction). Detail lines too: an arc's or a circle's copy is
/// concentric (positive: towards the center of a circle); ellipses have no
/// offset. With `view`, an elevation or a section, the copy goes square to
/// the line it shows, to the side of `toward`: a beam up or down, a column
/// sideways; what is seen end on goes away from its middle, level or plumb.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementOffset {
    /// Element id.
    pub id: u64,
    /// Offset distance, meters: positive to the left of start→end, negative to the right.
    pub distance: f64,
    /// The elevation or section (id or name) to offset in (default: in plan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<refs::Ref>,
    /// With `view`, a point of it on the side the copy goes to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toward: Option<Point>,
}

impl Command for ElementOffset {
    const NAME: &'static str = "element_offset";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::element(s.project(), self.id)?;
        let d = finite(self.distance, "distance")?;
        let new = match view_lines::projected(s, self.view.as_ref())? {
            Some(view) => view_lines::offset(s, view, id, d, self.toward)?,
            None => edit(s, t!("tx-offset"), |e| Ok(e.offset_copy(id, d)?))?,
        };
        Ok(super::created(s, new))
    }
}

/// Align an element onto a line of a reference element, in plan: the edge
/// picked on the element (a wall's face, a column's side) moves onto the
/// line picked on the reference: a face or side, the center of a wall or an
/// object, a grid, a detail line or a line of an imported drawing (or the
/// location line of an element picked without a point). When the two are not
/// parallel the element first turns about the picked point of its edge. An
/// arc wall moves onto the circle of a concentric arc wall (its radius
/// changes). Alignment is in plan, so the elements may be on different
/// levels (a column above onto the face of the column below). With `view`
/// an elevation or a section, the picks are points of that view and the
/// lines those drawn there: by vertical lines (a wall's face cut, a beam's
/// side) the element moves across the view until its line lies on the
/// reference's; by horizontal lines (a beam's underside, a wall's top) a
/// wall's or column's top or bottom, whichever is picked, rises or drops
/// onto the reference's line, and other elements move up or down whole.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementAlign {
    /// Element to move.
    pub id: u64,
    /// Element whose line it moves onto.
    pub reference: u64,
    /// Plan point `[x, y]` near the side, line or center of `id` that moves onto the reference
    /// line (the one nearest to it). Without it a linear element moves its location line, and
    /// other elements their insertion point, onto the line.
    #[serde(default)]
    pub pick: Option<Point>,
    /// Plan point `[x, y]` near the line of `reference` to align to (the nearest of its sides,
    /// such as a wall face, its lines and its center). Without it the reference's location line is used,
    /// which a column or component does not have.
    #[serde(default)]
    pub reference_pick: Option<Point>,
    /// The view the picks were made in. An elevation or a section takes the picks as points of
    /// that view (both needed); a plan, or none, as plan points. The lines drawn of imported
    /// drawings and regions are found only with it.
    #[serde(default)]
    pub view: Option<refs::Ref>,
}

/// The line of element `id` that Align uses in plan: the one of
/// [`crate::align::in_plan`] with a pick, else its location line.
fn align_path(
    project: &Project,
    geom: &cc_geom::ModelGeometry,
    drawing: Option<&cc_views::Drawing2D>,
    id: ElementId,
    pick: Option<DVec2>,
) -> Option<cc_core::wall_ops::Path> {
    let picked = pick.and_then(|at| crate::align::in_plan(project, geom, drawing, id, at)).map(|l| l.path);
    picked.or_else(|| project.element(id).and_then(cc_core::wall_ops::path_of))
}

/// Where a door, window or opening moves along its wall so that the point
/// `on` of it comes onto the line through `r0` along `v`.
fn slide(p: &Project, id: ElementId, on: DVec2, (r0, v): (DVec2, DVec2)) -> Result<Option<PlanTransform>> {
    let Some(host) = p.element(id).and_then(|e| e.as_hosted()).map(|h| h.host) else { return Ok(None) };
    let wall = p.element(host).and_then(|e| e.as_wall()).ok_or_else(|| EngineError::not_found("wall"))?;
    let (dir, n) = (wall.direction(), v.perp());
    let across = dir.dot(n);
    if across.abs() < 1e-6 {
        return Err(cc_core::wall_ops::EditError::Parallel.into());
    }
    Ok(Some(PlanTransform::translate(dir * ((r0 - on).dot(n) / across))))
}

/// The turn (radians, within ±90°) that makes direction `from` parallel to `to`.
fn turn_to_parallel(from: DVec2, to: DVec2) -> f64 {
    let angle = from.perp_dot(to).atan2(from.dot(to));
    let half = std::f64::consts::FRAC_PI_2;
    if angle > half {
        angle - std::f64::consts::PI
    } else if angle <= -half {
        angle + std::f64::consts::PI
    } else {
        angle
    }
}

impl Command for ElementAlign {
    const NAME: &'static str = "element_align";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        use cc_core::wall_ops::{EditError, Path};
        let id = refs::element(s.project(), self.id)?;
        not_pinned(s.project(), id)?;
        let reference_id = refs::element(s.project(), self.reference)?;
        let pick = self.pick.map(point).transpose()?;
        let reference_pick = self.reference_pick.map(point).transpose()?;
        // Spline walls are neither aligned nor aligned to.
        if [id, reference_id].iter().any(|x| s.project().element(*x).is_some_and(cc_core::wall_ops::is_spline)) {
            return Err(EditError::Spline.into());
        }
        let mut drawing = None;
        if let Some(view) = &self.view {
            let view = refs::view(s.project(), view)?;
            let level_view = |v: &&cc_core::View| {
                use cc_core::ViewKind::*;
                matches!(v.kind, Elevation { .. } | Section { .. } | InteriorElevation { .. })
            };
            drawing = s.drawing(view);
            if let Some(frame) = s.project().view(view).filter(level_view).and_then(cc_views::view_frame) {
                let (Some(pick), Some(reference_pick)) = (pick, reference_pick) else {
                    return Err(EngineError::invalid(
                        "aligning in an elevation or a section needs pick and reference_pick",
                    ));
                };
                return align_in_view(s, view, &frame, (id, pick), (reference_id, reference_pick));
            }
        }
        s.geometry();
        let (project, geom, drawing) = (&s.doc.project, s.geom(), drawing.as_deref());
        let reference = align_path(project, geom, drawing, reference_id, reference_pick).ok_or_else(|| {
            EngineError::invalid(format!(
                "element {} has no line: give reference_pick near the edge to align to",
                self.reference
            ))
        })?;
        let moved = align_path(project, geom, drawing, id, pick);
        // Arc walls onto concentric arcs.
        if let (Some(Path::Arc(_)), Path::Arc(_)) = (&moved, &reference) {
            edit(s, t!("tx-align"), |e| Ok(e.align_to(id, reference)?))?;
            return Ok(super::created(s, id));
        }
        align_flat(s, id, moved, pick, reference)
    }
}

/// Align the line `moved` of element `id` (its insertion point without one),
/// picked at `pick`, onto the line `reference`, in plan or on the sheet of
/// the view that holds the element.
fn align_flat(
    s: &mut Session,
    id: ElementId,
    moved: Option<cc_core::wall_ops::Path>,
    pick: Option<DVec2>,
    reference: cc_core::wall_ops::Path,
) -> Result<Value> {
    use cc_core::wall_ops::{EditError, Path};
    let Path::Line(r0, r1) = reference else { return Err(EditError::Curved.into()) };
    let v = (r1 - r0).normalize_or_zero();
    if v == DVec2::ZERO {
        return Err(EditError::Degenerate.into());
    }
    // The point of the element that lands on the reference line, and the
    // direction of its edge (none for a lone insertion point).
    let (on, dir) = match moved {
        Some(Path::Line(a, b)) => {
            let u = (b - a).normalize_or_zero();
            if u == DVec2::ZERO {
                return Err(EditError::Degenerate.into());
            }
            let at = pick.map_or(a, |p| a + u * (p - a).dot(u));
            (at, Some(u))
        }
        Some(Path::Arc(_)) => return Err(EditError::Curved.into()),
        None => (insertion_point(s, id)?, None),
    };
    let turn = dir.map_or(0.0, |u| turn_to_parallel(u, v));
    let n = v.perp();
    let shift = n * (r0 - on).dot(n);
    let mut t = PlanTransform::translate(shift);
    if turn.abs() > 1e-9 {
        t = PlanTransform::rotate_about(on, turn).then(t);
    }
    // What a wall holds only goes along it.
    if let Some(along) = slide(s.project(), id, on, (r0, v))? {
        t = along;
    }
    edit(s, t!("tx-align"), |e| {
        e.transform_elements(&[id], &t);
        Ok(())
    })?;
    Ok(super::created(s, id))
}

/// Align a section on a line of a reference element, in plan: the section's
/// line turns (by less than a right angle, so the section keeps looking the
/// same way as near as it can) about the point picked on it, then moves
/// across onto the line picked on the reference (a wall's face or location
/// line, a detail line, a stair's edge, a column's side: what
/// `element_align` takes), at any angle. Its length, depth and split are
/// kept, and its detail views follow it; one undo step.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SectionAlign {
    /// The section view (id or name) whose line moves.
    pub section: refs::Ref,
    /// Element whose line it moves onto.
    pub reference: u64,
    /// Plan point `[x, y]` on the section's line that stays put while it
    /// turns (default: the line's middle).
    #[serde(default)]
    pub pick: Option<Point>,
    /// Plan point `[x, y]` near the line of `reference` to align to (the edge of its plan outline
    /// nearest to it). Without it the reference's location line is used.
    #[serde(default)]
    pub reference_pick: Option<Point>,
    /// The plan the pick was made in (default: none): the lines drawn there of imported drawings
    /// and regions can be aligned to as well.
    #[serde(default)]
    pub view: Option<refs::Ref>,
}

impl Command for SectionAlign {
    const NAME: &'static str = "section_align";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        use cc_core::wall_ops::{EditError, Path};
        let p = s.project();
        let view = refs::view(p, &self.section)?;
        let v = p.view(view).ok_or_else(|| EngineError::not_found("view"))?;
        let cc_core::ViewKind::Section { start, end, .. } = v.kind else {
            return Err(EngineError::invalid("only a section's line is aligned this way"));
        };
        if v.is_detail() {
            return Err(EngineError::invalid("a detail view follows its parent section"));
        }
        let reference_id = refs::element(p, self.reference)?;
        if p.element(reference_id).is_some_and(cc_core::wall_ops::is_spline) {
            return Err(EditError::Spline.into());
        }
        let pick = self.pick.map(point).transpose()?;
        let reference_pick = self.reference_pick.map(point).transpose()?;
        let plan = self.view.as_ref().map(|v| refs::view(s.project(), v)).transpose()?;
        let drawing = plan.and_then(|v| s.drawing(v));
        s.geometry();
        let drawing = drawing.as_deref();
        let reference =
            align_path(&s.doc.project, s.geom(), drawing, reference_id, reference_pick).ok_or_else(|| {
                EngineError::invalid(format!(
                    "element {} has no line: give reference_pick near the edge to align to",
                    self.reference
                ))
            })?;
        let Path::Line(r0, r1) = reference else { return Err(EditError::Curved.into()) };
        let (Some(dir), Some(u)) = ((r1 - r0).try_normalize(), (end - start).try_normalize()) else {
            return Err(EditError::Degenerate.into());
        };
        let on = pick.map_or((start + end) * 0.5, |p| start + u * (p - start).dot(u));
        let turn = DVec2::from_angle(turn_to_parallel(u, dir));
        let n = dir.perp();
        let shift = n * (r0 - on).dot(n);
        let moved = |q: DVec2| on + turn.rotate(q - on) + shift;
        let (a, b) = (moved(start), moved(end));
        if !(a.is_finite() && b.is_finite()) {
            return Err(EditError::Degenerate.into());
        }
        edit(s, t!("tx-align"), |e| {
            let v = e.view_mut(view).ok_or_else(|| EngineError::not_found("view"))?;
            if let cc_core::ViewKind::Section { start, end, .. } = &mut v.kind {
                (*start, *end) = (a, b);
            }
            Ok(())
        })?;
        Ok(json!({ "view": view.0, "start": a.to_array(), "end": b.to_array() }))
    }
}

/// Whether a line of a view runs up and down it (within a hundredth of a degree).
pub(super) fn upright(a: DVec2, b: DVec2) -> bool {
    let d = b - a;
    d.y.abs() > 1e-12 && (d.x / d.y).abs() < 2e-4
}

/// Whether a line of a view runs across it (within a hundredth of a degree).
pub(super) fn level(a: DVec2, b: DVec2) -> bool {
    upright(DVec2::new(a.y, a.x), DVec2::new(b.y, b.x))
}

/// The thinnest an element is left by aligning its top or bottom, meters.
pub(super) const MIN_ALIGNED_HEIGHT: f64 = 0.01;

/// `kind` with its top (or bottom) raised by `dz`: walls and columns
/// stretch (their other end stays), other elements move up or down whole.
/// `None` for what has no height to change this way (a wall with a profile,
/// the top of a wall attached to a roof).
pub(super) fn raised(kind: &ElementKind, top: bool, dz: f64) -> Option<ElementKind> {
    use cc_core::WallTop;
    let stretch = |base_offset: &mut f64, height: &mut f64, wall_top: &mut WallTop| {
        if top {
            match wall_top {
                WallTop::Unconnected => *height += dz,
                WallTop::Level { offset, .. } => *offset += dz,
            }
        } else {
            *base_offset += dz;
            if *wall_top == WallTop::Unconnected {
                *height -= dz;
            }
        }
    };
    let mut kind = kind.clone();
    match &mut kind {
        ElementKind::Wall(w) => {
            if w.profile.is_some() || (top && w.attach_top.is_some()) {
                return None;
            }
            stretch(&mut w.base_offset, &mut w.height, &mut w.top);
        }
        ElementKind::Column(c) => stretch(&mut c.base_offset, &mut c.height, &mut c.top),
        ElementKind::Beam(b) => {
            b.top_offset += dz;
            if let Some(end) = &mut b.end_offset {
                *end += dz;
            }
        }
        ElementKind::Floor(f) => f.height_offset += dz,
        ElementKind::Ceiling(c) => c.height_offset += dz,
        ElementKind::Roof(r) => r.base_offset += dz,
        ElementKind::Foundation(f) => f.top_offset += dz,
        ElementKind::Component(c) => c.base_offset += dz,
        _ => return None,
    }
    Some(kind)
}

/// Align in an elevation or a section: the line of `id` nearest to its pick
/// goes onto the line of the reference nearest to its pick. Vertical lines
/// move the element in plan along the view's horizontal axis; horizontal
/// ones raise or lower it ([`raised`]: the top or the bottom picked, of a
/// wall or a column).
fn align_in_view(
    s: &mut Session,
    view: cc_core::ViewId,
    frame: &cc_views::Frame,
    (id, pick): (ElementId, DVec2),
    (reference, reference_pick): (ElementId, DVec2),
) -> Result<Value> {
    let drawing = s.drawing(view).ok_or_else(|| EngineError::not_found("view"))?;
    let line = |e: ElementId, at: DVec2| match crate::align::in_view(s.project(), &drawing, e, at) {
        Some(crate::align::AlignLine { path: cc_core::wall_ops::Path::Line(a, b), center }) => Ok((a, b, center)),
        _ => Err(EngineError::invalid(format!("element {} is not drawn in the view", e.0))),
    };
    let (m0, m1, center) = line(id, pick)?;
    let (r0, r1, _) = line(reference, reference_pick)?;
    // What the view itself holds moves on its sheet.
    if s.project().element(id).is_some_and(|e| e.owner_view().is_some()) {
        use cc_core::wall_ops::Path;
        return align_flat(s, id, Some(Path::Line(m0, m1)), Some(pick), Path::Line(r0, r1));
    }
    if level(m0, m1) && level(r0, r1) {
        return align_height(s, frame, id, (m0, m1, center), (r0, r1));
    }
    if !upright(m0, m1) || !upright(r0, r1) {
        return Err(EngineError::rejected(t!("msg-align-view-vertical")));
    }
    let right = frame.right.truncate();
    // Only views looking level (elevations, sections), whose horizontal axis lies in plan.
    if right.length() < 1e-9 || frame.right.z.abs() > 1e-9 || frame.forward.z.abs() > 1e-9 {
        return Err(EngineError::rejected(t!("msg-align-view-vertical")));
    }
    let dx = (r0.x + r1.x - m0.x - m1.x) * 0.5;
    if dx.abs() < 1e-12 {
        return Ok(super::created(s, id));
    }
    let t = PlanTransform::translate(right * (dx / right.length_squared()));
    edit(s, t!("tx-align"), |e| {
        e.transform_elements(&[id], &t);
        Ok(())
    })?;
    Ok(super::created(s, id))
}

/// Align the horizontal line `moved` of `id` onto the horizontal line
/// `onto`, both of a view through `frame`: the element's top or bottom,
/// whichever the line is nearer to, rises or drops by the difference; by
/// its middle (the third of `moved`) it goes up or down whole.
fn align_height(
    s: &mut Session,
    frame: &cc_views::Frame,
    id: ElementId,
    (a, b, center): (DVec2, DVec2, bool),
    onto: (DVec2, DVec2),
) -> Result<Value> {
    let z = |(a, b): (DVec2, DVec2)| frame.unproject((a + b) * 0.5, 0.0).z;
    let moved = (a, b);
    let dz = z(onto) - z(moved);
    if !dz.is_finite() || frame.up.z < 1.0 - 1e-9 {
        return Err(EngineError::rejected(t!("msg-align-view-vertical")));
    }
    if dz.abs() < 1e-12 {
        return Ok(super::created(s, id));
    }
    let bounds =
        s.geometry().solids_of(id).filter_map(|solid| solid.bounds()).reduce(|(a, b), (c, d)| (a.min(c), b.max(d)));
    let (lo, hi) = bounds.ok_or_else(|| EngineError::invalid(format!("element {} has no body to align by", id.0)))?;
    let at = z(moved);
    let top = (at - hi.z).abs() <= (at - lo.z).abs();
    let element = s.project().element(id).ok_or_else(|| EngineError::not_found("element"))?;
    // Doors and windows move within their wall, by their sill.
    let hosted = element.as_hosted().map(|h| h.sill_height);
    let kind = if center || hosted.is_some() { lifted(&element.kind, dz) } else { raised(&element.kind, top, dz) };
    let kind = kind.filter(|k| match (hosted, k) {
        (
            Some(sill),
            ElementKind::Door(h) | ElementKind::Window(h) | ElementKind::Niche(h) | ElementKind::WallOpening(h),
        ) => (h.sill_height - sill - dz).abs() < 1e-9,
        _ => true,
    });
    let kind = kind.ok_or_else(|| EngineError::rejected(t!("msg-align-view-height")))?;
    // Walls and columns stretch: they must keep some height.
    let stretches = !center && matches!(kind, ElementKind::Wall(_) | ElementKind::Column(_));
    let (bottom, top_z) = if top { (lo.z, hi.z + dz) } else { (lo.z + dz, hi.z) };
    if stretches && top_z - bottom < MIN_ALIGNED_HEIGHT {
        return Err(EngineError::rejected(t!("msg-align-view-too-low")));
    }
    edit(s, t!("tx-align"), |e| {
        let x = e.element_mut(id).ok_or_else(|| EngineError::not_found("element"))?;
        x.kind = kind;
        Ok(())
    })?;
    Ok(super::created(s, id))
}

/// Where an element without a location line stands in plan: a column's or
/// component's position, else the center of its outline.
fn insertion_point(s: &mut Session, id: ElementId) -> Result<DVec2> {
    match s.project().element(id).map(|e| &e.kind) {
        Some(ElementKind::Column(c)) => return Ok(c.position),
        Some(ElementKind::Component(c)) => return Ok(c.position),
        _ => {}
    }
    let solids = s.geometry().solids_of(id).filter_map(|solid| solid.bounds());
    let bounds = solids.reduce(|(a, b), (c, d)| (a.min(c), b.max(d)));
    let (lo, hi) =
        bounds.ok_or_else(|| EngineError::invalid(format!("element {} has no outline to align by", id.0)))?;
    Ok(DVec2::new(lo.x + hi.x, lo.y + hi.y) * 0.5)
}

/// Move one end of a wall, beam or grid. The ends of walls joined there
/// follow, unless `joined` is false.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementMoveEnd {
    /// Element id.
    pub id: u64,
    /// `start` or `end`.
    pub end: String,
    /// New position of that end.
    pub point: Point,
    /// Whether the ends of walls joined with that end move with it (default true).
    #[serde(default = "yes")]
    pub joined: bool,
}

impl Command for ElementMoveEnd {
    const NAME: &'static str = "element_move_end";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = refs::element(s.project(), self.id)?;
        not_pinned(s.project(), id)?;
        let start = at_start(&self.end)?;
        let to = point(self.point)?;
        let joined = self.joined;
        edit(s, t!("tx-modify"), |e| {
            Ok(if joined { e.move_endpoint(id, start, to) } else { e.move_endpoint_alone(id, start, to) }?)
        })?;
        Ok(super::created(s, id))
    }
}

/// Give grids the extents of a reference grid, so their bubbles line up:
/// each grid parallel to the reference (within 1°) has its ends moved along
/// its own line onto the lines through the reference's ends perpendicular
/// to it (each end to the reference end on its side). Grids that are not
/// parallel and pinned grids are left alone.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GridsAlignEnds {
    /// Id of the reference grid.
    pub reference: u64,
    /// Ids of the grids to align (default: every other grid parallel to the reference).
    #[serde(default)]
    pub grids: Vec<u64>,
    /// Which ends move: `both` (default), `start` (the bubble end) or `end`.
    #[serde(default)]
    pub ends: Option<String>,
}

impl Command for GridsAlignEnds {
    const NAME: &'static str = "grids_align_ends";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let grid_of = |id: ElementId| match p.element(id).map(|e| &e.kind) {
            Some(ElementKind::Grid(g)) => Ok(g),
            _ => Err(EngineError::invalid(format!("element {} is not a grid", id.0))),
        };
        let reference_id = refs::element(p, self.reference)?;
        let reference = grid_of(reference_id)?.clone();
        let (start, end) = match self.ends.as_deref().unwrap_or("both") {
            "both" => (true, true),
            "start" => (true, false),
            "end" => (false, true),
            other => return Err(EngineError::invalid(format!("ends must be 'both', 'start' or 'end', not '{other}'"))),
        };
        let ids: Vec<ElementId> = if self.grids.is_empty() {
            super::create::grids(p).map(|(id, _)| id).collect()
        } else {
            let ids = refs::elements(p, &self.grids)?;
            for id in &ids {
                grid_of(*id)?;
            }
            ids
        };
        let ids: Vec<ElementId> = ids.into_iter().filter(|id| *id != reference_id).collect();
        let (free, pinned) = unpinned(p, ids);
        let mut lines: Vec<(ElementId, (DVec2, DVec2))> = Vec::new();
        let mut not_parallel: Vec<ElementId> = Vec::new();
        for id in free {
            let Ok(g) = grid_of(id) else { continue };
            match cc_core::grid::aligned_ends(g, &reference, start, end) {
                Some((a, b)) if g.start.distance(a) > 1e-9 || g.end.distance(b) > 1e-9 => lines.push((id, (a, b))),
                Some(_) => {}
                None => not_parallel.push(id),
            }
        }
        // Explicit ids that are not parallel are reported; by default they are just other grids.
        if self.grids.is_empty() {
            not_parallel.clear();
        }
        let changed: Vec<ElementId> = lines.iter().map(|(id, _)| *id).collect();
        if !lines.is_empty() {
            edit(s, t!("tx-align-grid-ends"), |e| {
                for (id, (a, b)) in &lines {
                    if let Some(ElementKind::Grid(g)) = e.element_mut(*id).map(|el| &mut el.kind) {
                        (g.start, g.end) = (*a, *b);
                    }
                }
                Ok(())
            })?;
        }
        Ok(json!({
            "changed": ids_json(&changed),
            "pinned_skipped": ids_json(&pinned),
            "not_parallel": ids_json(&not_parallel),
        }))
    }
}

/// Turn elements a quarter: components and columns rotate 90° about their
/// insertion point; doors and windows flip to the other side of their wall;
/// walls swap their exterior and interior sides as `wall_flip` does, their
/// doors, windows and niches going with them, selected or not (the Space
/// key on a selection), in the same undo step. Others, pinned elements and
/// walls that cannot be flipped (`not_flipped`) are left alone.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsTurn {
    /// Element ids.
    pub ids: Vec<u64>,
}

impl Command for ElementsTurn {
    const NAME: &'static str = "elements_turn";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let ids = refs::elements(s.project(), &self.ids)?;
        let (free, pinned) = unpinned(s.project(), ids);
        let (walls, free): (Vec<ElementId>, Vec<ElementId>) =
            free.into_iter().partition(|id| s.project().element(*id).is_some_and(|e| e.as_wall().is_some()));
        let (walls, not_flipped): (Vec<ElementId>, Vec<ElementId>) =
            walls.into_iter().partition(|id| s.project().check_wall_flip(*id).is_ok());
        // Doors, windows and niches of a flipped wall go with it.
        let with_wall = |id: &ElementId| {
            s.project().element(*id).and_then(|e| e.as_hosted()).is_some_and(|h| walls.contains(&h.host))
        };
        let turnable: Vec<ElementId> = free
            .into_iter()
            .filter(|id| {
                matches!(
                    s.project().element(*id).map(|e| &e.kind),
                    Some(
                        ElementKind::Component(_)
                            | ElementKind::Column(_)
                            | ElementKind::Door(_)
                            | ElementKind::Window(_)
                            | ElementKind::Niche(_)
                            | ElementKind::WallOpening(_)
                    )
                ) && !with_wall(id)
            })
            .collect();
        if turnable.is_empty() && walls.is_empty() {
            return Ok(
                json!({ "changed": [], "pinned_skipped": ids_json(&pinned), "not_flipped": ids_json(&not_flipped) }),
            );
        }
        let name = if turnable.is_empty() { t!("tx-wall-flip") } else { t!("tx-rotate") };
        let keep = flip_keep(s, &walls);
        edit(s, name, |e| {
            flip_walls(e, &walls, &keep)?;
            for id in &turnable {
                let Some(el) = e.element_mut(*id) else { continue };
                match &mut el.kind {
                    ElementKind::Component(c) => c.rotation_deg = (c.rotation_deg + 90.0).rem_euclid(360.0),
                    ElementKind::Column(c) => c.rotation_deg = (c.rotation_deg + 90.0).rem_euclid(360.0),
                    ElementKind::Door(h)
                    | ElementKind::Window(h)
                    | ElementKind::Niche(h)
                    | ElementKind::WallOpening(h) => h.flip_facing = !h.flip_facing,
                    _ => {}
                }
            }
            Ok(())
        })?;
        let changed: Vec<ElementId> = walls.into_iter().chain(turnable).collect();
        Ok(json!({
            "changed": ids_json(&changed),
            "pinned_skipped": ids_json(&pinned),
            "not_flipped": ids_json(&not_flipped),
        }))
    }
}

/// The elements as a portable set for `elements_paste`: doors and windows of
/// the given walls come along. The set keeps type, level and view ids, so it
/// pastes into this project or one sharing them.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsExport {
    /// Element ids.
    pub ids: Vec<u64>,
}

impl Command for ElementsExport {
    const NAME: &'static str = "elements_export";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        let ids = refs::elements(s.project(), &self.ids)?;
        let set = s.project().copy_set(&ids);
        Ok(json!({ "elements": serde_json::to_value(set).map_err(|e| EngineError::invalid(e.to_string()))? }))
    }
}

/// Paste a set from `elements_export` moved by `delta`, on `level` when
/// given (else on their own levels). Elements whose type, level, view or
/// wall does not exist here are skipped. Returns the new ids.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElementsPaste {
    /// The `elements` of an `elements_export` result.
    pub elements: Value,
    /// Displacement `[dx, dy]`, meters (default: none).
    #[serde(default)]
    pub delta: Option<Point>,
    /// Level id or name to paste on (default: each element's own level).
    #[serde(default)]
    pub level: Option<crate::refs::Ref>,
    /// View id or name to paste the elements drawn in a view into (detail
    /// lines, filled and masking regions, text notes, dimensions, level
    /// marks, detail components and imported drawings), at the same drawing
    /// coordinates and on its level (default: each one's own view). Every
    /// such element must be one the view takes. Elements of the model ignore it.
    #[serde(default)]
    pub view: Option<crate::refs::Ref>,
}

impl Command for ElementsPaste {
    const NAME: &'static str = "elements_paste";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let mut set: Vec<cc_core::Element> = serde_json::from_value(self.elements)
            .map_err(|e| EngineError::invalid(format!("invalid elements: {e}")))?;
        let t = PlanTransform::translate(self.delta.map(point).transpose()?.unwrap_or(DVec2::ZERO));
        let level = self.level.as_ref().map(|l| refs::level(s.project(), l)).transpose()?;
        if let Some(view) = &self.view {
            let view = refs::view(s.project(), view)?;
            retarget(s.project(), &mut set, view)?;
        }
        let created = edit(s, t!("tx-paste"), |e| Ok(e.paste_elements(&set, &[t], level)))?;
        Ok(json!({ "created": ids_json(&created) }))
    }
}

/// Move the view-owned elements of a copied set (see
/// [`cc_core::Element::owner_view`]) into `view`, onto its level (or the
/// lowest). Refused unless the view takes every one of them, as the
/// commands that create them would. A dimension moved between views that
/// do not share a drawing frame (two plans) stops measuring elements and
/// stays where it is drawn.
pub(crate) fn retarget(p: &Project, set: &mut [cc_core::Element], view: cc_core::ViewId) -> Result<()> {
    let target = p.view(view).ok_or_else(|| EngineError::not_found("view"))?;
    let level =
        target.level().or_else(|| p.levels.first().map(|l| l.id)).ok_or_else(|| EngineError::rejected("no levels"))?;
    for e in set.iter_mut() {
        let Some(from) = e.owner_view() else { continue };
        if !view_takes(target, &e.kind) {
            let category = refs::category_name(e.category());
            return Err(EngineError::invalid(format!("the view '{}' does not take {category} elements", target.name)));
        }
        let same_frame = from == view || (target.is_plan() && p.view(from).is_some_and(|v| v.is_plan()));
        if let ElementKind::Dimension(d) = &mut e.kind
            && !same_frame
        {
            for r in d.all_refs_mut() {
                *r = None;
            }
        }
        e.set_owner_view(view);
        e.level = level;
    }
    Ok(())
}

/// Whether `view` takes a view-owned element of this kind, as the command
/// that creates it would.
fn view_takes(view: &cc_core::View, e: &ElementKind) -> bool {
    use cc_core::ViewKind as V;
    match e {
        ElementKind::Text(_) => !matches!(view.kind, V::Schedule { .. } | V::Sheet { .. }),
        ElementKind::Dimension(_) => view.takes_dimensions(),
        ElementKind::BarTag(_) => super::bar_marks::takes_tags(view),
        ElementKind::LevelMark(_) => {
            matches!(view.kind, V::FloorPlan { .. } | V::CeilingPlan { .. } | V::Elevation { .. } | V::Section { .. })
        }
        _ => cc_views::hosts_cad(&view.kind),
    }
}

/// Attach the tops of walls to a roof, ceiling or floor (`top`), or take
/// them off it (`detach`). Under the element a wall rises or drops to its
/// underside, following its slope (a gable wall ends in a triangle);
/// elsewhere it keeps its own top. The walls follow the element when it
/// changes.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WallAttach {
    /// Wall ids.
    pub ids: Vec<u64>,
    /// The roof, ceiling or floor to attach the tops to.
    #[serde(default)]
    pub top: Option<u64>,
    /// Take the tops off what they are attached to.
    #[serde(default)]
    pub detach: bool,
}

impl Command for WallAttach {
    const NAME: &'static str = "wall_attach";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        let target = match (self.top, self.detach) {
            (Some(_), true) => return Err(EngineError::invalid("give top or detach, not both")),
            (None, false) => {
                return Err(EngineError::invalid("give the roof, ceiling or floor to attach to, or detach"));
            }
            (Some(t), false) => {
                let t = refs::element(p, t)?;
                match p.element(t).map(|e| &e.kind) {
                    Some(ElementKind::Roof(_) | ElementKind::Ceiling(_) | ElementKind::Floor(_)) => Some(t),
                    _ => return Err(EngineError::invalid(format!("element {} is not a roof, ceiling or floor", t.0))),
                }
            }
            (None, true) => None,
        };
        if self.ids.is_empty() {
            return Err(EngineError::invalid("no walls given"));
        }
        let mut walls = Vec::with_capacity(self.ids.len());
        for id in &self.ids {
            let id = refs::element(p, *id)?;
            match p.element(id).map(|e| &e.kind) {
                Some(ElementKind::Wall(w)) if w.spline.is_some() && target.is_some() => {
                    return Err(EngineError::invalid(format!(
                        "wall {} is a spline wall: its top is not attached to a roof, ceiling or floor yet",
                        id.0
                    )));
                }
                Some(ElementKind::Wall(w)) if !w.cross_section.is_vertical() && target.is_some() => {
                    return Err(EngineError::invalid(format!(
                        "wall {} is a slanted wall: its top is not attached to a roof, ceiling or floor",
                        id.0
                    )));
                }
                Some(ElementKind::Wall(w)) if w.profile.is_some() && target.is_some() => {
                    return Err(EngineError::invalid(format!(
                        "wall {} has an elevation profile, which sets its top: remove it (wall_profile_remove) to attach the top",
                        id.0
                    )));
                }
                Some(ElementKind::Wall(_)) => {}
                _ => return Err(EngineError::invalid(format!("element {} is not a wall", id.0))),
            }
            walls.push(id);
        }
        edit(s, t!("tx-wall-attach"), |e| {
            for id in &walls {
                if let Some(ElementKind::Wall(w)) = e.element_mut(*id).map(|x| &mut x.kind) {
                    w.attach_top = target;
                }
            }
            Ok(())
        })?;
        Ok(json!({ "ids": walls.iter().map(|id| id.0).collect::<Vec<_>>(), "top": target.map(|t| t.0) }))
    }
}
