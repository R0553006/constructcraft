//! The handles of a selected wall opening (issue #627). A wall opening is a
//! hole with no body of its own: in plans, elevations, sections and 3D views
//! the one selected alone shows its outline and handles. Its jambs change
//! its width (the other jamb stays), its sill and head (not in plans) its
//! sill and height, and a drag inside it (or on its middle handle) moves it
//! along its wall (and up or down, but in plans). Every drag snaps to the
//! wall's ends and the edges of its other openings, else to round values,
//! shows temporary dimensions to its neighbours, and ends in one
//! `wall_opening_set` (one undo step), the command the palette uses.

use crate::modify3d::Frame;
use crate::paint::{HIGHLIGHT, PREVIEW, Xf};
use crate::state::AppState;
use crate::t;
use crate::tools::{Drag, SNAP_PX, TEMP_DIM, Tool, dim_text, label, round_step};
use cc_core::{ElementId, ElementKind, Projection, ViewId, ViewKind};
use cc_engine::commands::wall_opening::WallOpeningSet;
use cc_geom::WallGeom;
use cc_views::{Drawing2D, format};
use egui::{CursorIcon, Painter, PointerButton, Pos2, Response, Stroke, Ui};
use glam::{DVec2, DVec3};

/// The narrowest and the widest (and tallest) an opening is made, meters
/// (the sizes `wall_opening_set` takes).
const MIN_SIZE: f64 = 0.05;
const MAX_SIZE: f64 = 20.0;
/// How near the pointer (screen points) a handle is grabbed.
const GRAB_PX: f32 = 7.0;

/// What a drag holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The jamb toward the wall's start.
    StartJamb,
    /// The jamb toward the wall's end.
    EndJamb,
    Sill,
    Head,
    /// The whole opening.
    Body,
}

/// A drag of a handle under way: the opening, the part, the view and where
/// it was grabbed, wall-local `(u, z)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Held {
    pub id: ElementId,
    pub part: Part,
    pub view: ViewId,
    grab: (f64, f64),
}

/// The wall opening selected alone, as built: its wall, its hole and the
/// other openings of the wall.
#[derive(Debug, Clone)]
pub struct Hole {
    pub id: ElementId,
    pub g: WallGeom,
    pub u: (f64, f64),
    pub z: (f64, f64),
    /// Its sill above its wall's base, as stored.
    pub sill: f64,
    /// The other openings and niches of the wall: `(u0, u1, z0, z1)`.
    others: Vec<(f64, f64, f64, f64)>,
}

impl Hole {
    /// The wall opening selected alone in `view` (none when pinned or in a wall the view does not build).
    pub fn selected(state: &AppState, view: ViewId) -> Option<Hole> {
        let [id] = state.selection.iter().copied().collect::<Vec<_>>()[..] else { return None };
        let project = state.project();
        let ElementKind::WallOpening(h) = &project.element(id)?.kind else { return None };
        if project.is_pinned(id) {
            return None;
        }
        let (g, o) = state.session.geom_for(view).hole_of(id)?;
        let openings = g.openings.iter().filter(|x| x.element != id).map(|x| (x.u0, x.u1, x.z0, x.z1));
        let others = openings.chain(g.recesses.iter().map(|r| (r.u0, r.u1, r.z0, r.z1))).collect();
        Some(Hole { id, g: g.clone(), u: (o.u0, o.u1), z: (o.z0, o.z1), sill: h.sill_height, others })
    }

    fn mid(&self) -> (f64, f64) {
        ((self.u.0 + self.u.1) * 0.5, (self.z.0 + self.z.1) * 0.5)
    }

    /// Points along the wall a jamb lines up with: the wall's ends and the
    /// edges and centers of its other openings.
    fn u_marks(&self) -> Vec<f64> {
        let mut out = vec![0.0, self.g.length];
        for (u0, u1, ..) in &self.others {
            out.extend([*u0, (u0 + u1) * 0.5, *u1]);
        }
        out
    }

    /// Heights a sill or a head lines up with: the wall's base and top and
    /// the sills and heads of its other openings.
    fn z_marks(&self) -> Vec<f64> {
        let mut out = vec![self.g.base_z, self.g.top_z];
        for (.., z0, z1) in &self.others {
            out.extend([*z0, *z1]);
        }
        out
    }
}

/// How the view shows the wall: wall-local `(u, z)` to the screen and back.
#[derive(Clone, Copy)]
enum Face {
    /// A floor plan: `z` does not show; the wall as cut (a slanted wall moved by `lean`).
    Plan { xf: Xf, lean: DVec2 },
    /// An elevation or a section: the wall's direction at the opening runs
    /// `k` drawing units across per meter, through `x0` at its middle `u0`.
    Elevation { xf: Xf, right: DVec2, k: f64, x0: f64, u0: f64 },
    /// A 3D view, on the face `v` (± half the thickness) toward the camera;
    /// the opening's middle is at `um` along the wall.
    ThreeD { frame: Frame, v: f64, um: f64 },
}

impl Face {
    /// How 2D `view` shows the wall of `hole`; none in other views or for a wall seen edge on.
    fn of_view(state: &AppState, view: ViewId, xf: Xf, hole: &Hole) -> Option<Face> {
        let project = state.project();
        let v = project.view(view)?;
        match v.kind {
            ViewKind::FloorPlan { level, cut_height, .. } => {
                let cut = project.level_elevation(level) + cut_height;
                Some(Face::Plan { xf, lean: hole.g.lean_at(cut) })
            }
            ViewKind::Elevation { .. } | ViewKind::Section { .. } | ViewKind::InteriorElevation { .. } => {
                let p: Projection = v.projection()?;
                let (um, _) = hole.mid();
                let k = hole.g.tangent(um).dot(p.right);
                // A wall seen (nearly) edge on shows no width to drag.
                if k.abs() < 0.2 {
                    return None;
                }
                let x0 = p.project(hole.g.world(um, 0.0), 0.0).x;
                Some(Face::Elevation { xf, right: p.right, k, x0, u0: um })
            }
            _ => None,
        }
    }

    /// How 3D view `frame` shows the wall of `hole`: on its face toward the camera.
    fn of_frame(frame: Frame, hole: &Hole) -> Face {
        let (um, zm) = hole.mid();
        let n = hole.g.normal_at(um);
        let at = hole.g.world(um, 0.0).extend(zm);
        let toward = (frame.camera.eye() - at).truncate().dot(n);
        Face::ThreeD { frame, v: if toward >= 0.0 { hole.g.half } else { -hole.g.half }, um }
    }

    fn vertical(&self) -> bool {
        !matches!(self, Face::Plan { .. })
    }

    /// The world point of wall-local `(u, z)` on this face (plans: on the centerline).
    fn world(&self, g: &WallGeom, u: f64, z: f64) -> DVec3 {
        let v = match self {
            Face::ThreeD { v, .. } => *v,
            _ => 0.0,
        };
        (g.world(u, v) + g.lean_at(z)).extend(z)
    }

    fn screen(&self, g: &WallGeom, u: f64, z: f64) -> Option<Pos2> {
        match self {
            Face::Plan { xf, lean } => Some(xf.to_screen(g.world(u, 0.0) + *lean)),
            Face::Elevation { xf, right, k, x0, u0 } => {
                let x = x0 + k * (u - u0) + g.lean_at(z).dot(*right);
                Some(xf.to_screen(DVec2::new(x, z)))
            }
            Face::ThreeD { frame, .. } => frame.screen(self.world(g, u, z)),
        }
    }

    /// The wall-local `(u, z)` under screen point `p` (plans keep `z_plan`).
    fn local(&self, g: &WallGeom, p: Pos2, z_plan: f64) -> Option<(f64, f64)> {
        let out = match self {
            Face::Plan { xf, lean } => (g.local(xf.to_world(p) - *lean).0, z_plan),
            Face::Elevation { xf, right, k, x0, u0 } => {
                let w = xf.to_world(p);
                (u0 + (w.x - x0 - g.lean_at(w.y).dot(*right)) / k, w.y)
            }
            Face::ThreeD { frame, v, um } => {
                // Where the pointer's ray meets the vertical plane of the face, square
                // to the wall at the opening's middle.
                let ray = frame.ray(p);
                let n = g.normal_at(*um).extend(0.0);
                let at = g.world(*um, *v).extend(0.0);
                let denom = ray.dir.dot(n);
                if denom.abs() < 1e-9 {
                    return None;
                }
                let t = (at - ray.origin).dot(n) / denom;
                if t <= 0.0 {
                    return None;
                }
                let hit = ray.origin + ray.dir * t;
                (g.local(hit.truncate() - g.lean_at(hit.z)).0, hit.z)
            }
        };
        (out.0.is_finite() && out.1.is_finite()).then_some(out)
    }

    /// Screen points per meter on the face near `(u, z)`.
    fn ppm(&self, g: &WallGeom, u: f64, z: f64) -> f64 {
        match self {
            Face::Plan { xf, .. } | Face::Elevation { xf, .. } => xf.scale,
            Face::ThreeD { frame, .. } => frame.ppm_at(self.world(g, u, z)),
        }
        .max(1e-9)
    }
}

/// Where the handles of `hole` are, wall-local.
fn handles(hole: &Hole, face: &Face) -> Vec<(Part, f64, f64)> {
    let (um, zm) = hole.mid();
    let mut out = vec![(Part::StartJamb, hole.u.0, zm), (Part::EndJamb, hole.u.1, zm), (Part::Body, um, zm)];
    if face.vertical() {
        out.extend([(Part::Sill, um, hole.z.0), (Part::Head, um, hole.z.1)]);
    }
    out
}

/// The handle of `hole` within reach of screen point `p`.
fn handle_at(hole: &Hole, face: &Face, p: Pos2) -> Option<Part> {
    handles(hole, face)
        .into_iter()
        .filter_map(|(part, u, z)| Some((part, face.screen(&hole.g, u, z)?.distance(p))))
        .filter(|(_, d)| *d <= GRAB_PX)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(part, _)| part)
}

/// `value` lined up with the nearest of `marks` within `r`, else rounded to `step` from `origin`.
fn snapped(value: f64, marks: &[f64], r: f64, step: f64, origin: f64) -> (f64, bool) {
    let near = marks.iter().copied().filter(|m| (m - value).abs() <= r).min_by(|a, b| {
        let (da, db) = ((a - value).abs(), (b - value).abs());
        da.total_cmp(&db)
    });
    match near {
        Some(m) => (m, true),
        None if step > 0.0 => (origin + ((value - origin) / step).round() * step, false),
        None => (value, false),
    }
}

/// The opening's hole after dragging `part` from `grab` to `to` (wall-local
/// `(u, z)`): `(u0, u1, z0, z1)`, snapped (`r` and `step` in meters) and kept
/// inside the wall and the sizes the opening may have.
pub fn dragged(hole: &Hole, part: Part, grab: (f64, f64), to: (f64, f64), r: f64, step: f64) -> (f64, f64, f64, f64) {
    let ((u0, u1), (z0, z1)) = (hole.u, hole.z);
    let length = hole.g.length;
    // The wall's base, which the sill is measured from.
    let (base, top) = (z0 - hole.sill, hole.g.top_z.max(z1));
    match part {
        Part::StartJamb => {
            let (u, _) = snapped(to.0, &hole.u_marks(), r, step, 0.0);
            let u = u.clamp((u1 - MAX_SIZE).max(0.0), u1 - MIN_SIZE);
            (u, u1, z0, z1)
        }
        Part::EndJamb => {
            let (u, _) = snapped(to.0, &hole.u_marks(), r, step, 0.0);
            let u = u.clamp(u0 + MIN_SIZE, (u0 + MAX_SIZE).min(length));
            (u0, u, z0, z1)
        }
        Part::Sill => {
            let (z, _) = snapped(to.1, &hole.z_marks(), r, step, base);
            let z = z.clamp(base.max(z1 - MAX_SIZE), z1 - MIN_SIZE);
            (u0, u1, z, z1)
        }
        Part::Head => {
            let (z, _) = snapped(to.1, &hole.z_marks(), r, step, base);
            let z = z.clamp(z0 + MIN_SIZE, (z0 + MAX_SIZE).min(top.max(z0 + MIN_SIZE)));
            (u0, u1, z0, z)
        }
        Part::Body => {
            let width = u1 - u0;
            // The edge or the middle nearest a mark lines up with it.
            let du = to.0 - grab.0;
            let marks = hole.u_marks();
            let mid = (u0 + u1) * 0.5;
            let best = [(u0, 0.0), (mid, width * 0.5), (u1, width)]
                .into_iter()
                .filter_map(|(at, from_start)| {
                    let moved = at + du;
                    let (m, hit) = snapped(moved, &marks, r, 0.0, 0.0);
                    hit.then_some(((m - moved).abs(), m - from_start))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            // Else moved by a round distance.
            let round = |d: f64| if step > 0.0 { (d / step).round() * step } else { d };
            let start = match best {
                Some((_, start)) => start,
                None => u0 + round(du),
            };
            let start = start.clamp(0.0, (length - width).max(0.0));
            // Up or down (not in plans, where the pointer keeps its height): the sill or
            // the head lines up with a mark, else it moves by a round distance.
            let dz = to.1 - grab.1;
            let z = if dz == 0.0 {
                z0
            } else {
                let zmarks = hole.z_marks();
                let (s0, h0) = snapped(z0 + dz, &zmarks, r, 0.0, 0.0);
                let (s1, h1) = snapped(z1 + dz, &zmarks, r, 0.0, 0.0);
                match (h0, h1) {
                    (true, true) if (s1 - z1 - dz).abs() < (s0 - z0 - dz).abs() => s1 - (z1 - z0),
                    (true, _) => s0,
                    (_, true) => s1 - (z1 - z0),
                    _ => z0 + round(dz),
                }
            };
            let z = z.max(base);
            (start, start + width, z, z + (z1 - z0))
        }
    }
}

/// The command a drag ending at `(u0, u1, z0, z1)` runs: only what changed; none when nothing did.
pub fn command(hole: &Hole, (u0, u1, z0, z1): (f64, f64, f64, f64)) -> Option<WallOpeningSet> {
    let differs = |a: f64, b: f64| (a - b).abs() > 1e-9;
    let (width, height) = (u1 - u0, z1 - z0);
    let mut c = WallOpeningSet { ids: vec![hole.id.0], ..Default::default() };
    if differs(width, hole.u.1 - hole.u.0) {
        c.width = Some(width);
    }
    if differs(height, hole.z.1 - hole.z.0) {
        c.height = Some(height);
    }
    if differs(z0, hole.z.0) {
        c.sill = Some((hole.sill + z0 - hole.z.0).max(0.0));
    }
    if differs((u0 + u1) * 0.5, (hole.u.0 + hole.u.1) * 0.5) {
        c.offset = Some((u0 + u1) * 0.5);
    }
    (c.width.is_some() || c.height.is_some() || c.sill.is_some() || c.offset.is_some()).then_some(c)
}

/// Draw the outline of `(u0, u1, z0, z1)` (in plans the gap through the wall).
fn outline(painter: &Painter, face: &Face, g: &WallGeom, (u0, u1, z0, z1): (f64, f64, f64, f64), stroke: Stroke) {
    match face {
        Face::Plan { xf, lean } => {
            let pts: Vec<Pos2> = g.outline((u0, u1), (u0, u1)).iter().map(|p| xf.to_screen(*p + *lean)).collect();
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Face::Elevation { .. } => {
            let corners = [(u0, z0), (u1, z0), (u1, z1), (u0, z1)];
            let pts: Option<Vec<Pos2>> = corners.iter().map(|(u, z)| face.screen(g, *u, *z)).collect();
            if let Some(pts) = pts {
                painter.add(egui::Shape::closed_line(pts, stroke));
            }
        }
        Face::ThreeD { frame, v, .. } => {
            // Both faces of the wall and the jambs, sill and head between them.
            let o = cc_geom::Opening { element: ElementId(0), u0, u1, z0, z1, plain: true };
            let (a, b) = (g.hole_face(&o, *v), g.hole_face(&o, -*v));
            for i in 0..4 {
                let j = (i + 1) % 4;
                for (p, q, s) in [
                    (a[i], a[j], stroke),
                    (b[i], b[j], Stroke::new(1.0, stroke.color)),
                    (a[i], b[i], Stroke::new(1.0, stroke.color)),
                ] {
                    if let Some((sp, sq)) = frame.segment(p, q) {
                        painter.line_segment([sp, sq], s);
                    }
                }
            }
        }
    }
}

/// The handles of `hole` as squares (the middle one a circle).
fn paint_handles(painter: &Painter, face: &Face, hole: &Hole) {
    for (part, u, z) in handles(hole, face) {
        let Some(c) = face.screen(&hole.g, u, z) else { continue };
        if part == Part::Body {
            painter.circle(c, 5.0, egui::Color32::WHITE, Stroke::new(1.5, HIGHLIGHT));
            for d in [egui::vec2(1.0, 0.0), egui::vec2(0.0, 1.0)] {
                painter.line_segment([c - d * 3.0, c + d * 3.0], Stroke::new(1.0, HIGHLIGHT));
            }
        } else {
            let r = egui::Rect::from_center_size(c, egui::vec2(9.0, 9.0));
            painter.rect_filled(r, 1.5, egui::Color32::WHITE);
            painter.rect_stroke(r, 1.5, Stroke::new(1.5, HIGHLIGHT), egui::StrokeKind::Middle);
        }
    }
}

/// The cursor over a handle: a resize along the wall or up and down, a move for the middle.
fn cursor(face: &Face, hole: &Hole, part: Part) -> CursorIcon {
    let (um, zm) = hole.mid();
    let along = match (face.screen(&hole.g, hole.u.0, zm), face.screen(&hole.g, hole.u.1, zm)) {
        (Some(a), Some(b)) => b - a,
        _ => egui::vec2(1.0, 0.0),
    };
    let up = match (face.screen(&hole.g, um, hole.z.0), face.screen(&hole.g, um, hole.z.1)) {
        (Some(a), Some(b)) if face.vertical() => b - a,
        _ => egui::vec2(0.0, 1.0),
    };
    let resize = |d: egui::Vec2| {
        let angle = d.y.atan2(d.x).to_degrees().rem_euclid(180.0);
        match angle {
            a if !(22.5..157.5).contains(&a) => CursorIcon::ResizeHorizontal,
            a if a < 67.5 => CursorIcon::ResizeNwSe,
            a if a < 112.5 => CursorIcon::ResizeVertical,
            _ => CursorIcon::ResizeNeSw,
        }
    };
    match part {
        Part::StartJamb | Part::EndJamb => resize(along),
        Part::Sill | Part::Head => resize(up),
        Part::Body => CursorIcon::Move,
    }
}

/// A temporary dimension between screen points `a` and `b`, `out` screen
/// points beside them on the side away from `away`.
fn dimension(painter: &Painter, (a, b): (Pos2, Pos2), away: Pos2, value: f64) {
    if value < 1e-6 || a.distance(b) < 2.0 {
        return;
    }
    let d = (b - a).normalized();
    let mut n = egui::vec2(-d.y, d.x);
    if (away - a).dot(n) > 0.0 {
        n = -n;
    }
    let (da, db) = (a + n * 18.0, b + n * 18.0);
    let thin = Stroke::new(1.0, TEMP_DIM);
    painter.line_segment([a + n * 3.0, da + n * 4.0], thin);
    painter.line_segment([b + n * 3.0, db + n * 4.0], thin);
    painter.line_segment([da, db], thin);
    for q in [da, db] {
        painter.line_segment([q - (d + n) * 4.0, q + (d + n) * 4.0], Stroke::new(1.5, TEMP_DIM));
    }
    let angle = d.y.atan2(d.x);
    dim_text(painter, da + (db - da) * 0.5 + n * 9.0, format::length(value), angle, false);
}

/// The temporary dimensions of a drag of `part` to `(u0, u1, z0, z1)`: the
/// moved jambs to the nearest mark beyond them along the wall (its ends or
/// the other openings) and the width; the sill above the wall's base, the
/// height and the head below the wall's top.
fn dimensions(painter: &Painter, face: &Face, hole: &Hole, part: Part, (u0, u1, z0, z1): (f64, f64, f64, f64)) {
    let g = &hole.g;
    let s = |u: f64, z: f64| face.screen(g, u, z);
    let Some(center) = s((u0 + u1) * 0.5, (z0 + z1) * 0.5) else { return };
    let pair = |a: Option<Pos2>, b: Option<Pos2>| a.zip(b);
    // Neighbours along the wall: the wall's ends and the other openings' edges clear of this one.
    let before = hole.others.iter().map(|o| o.1).filter(|e| *e <= u0 + 1e-9).fold(0.0, f64::max);
    let after = hole.others.iter().map(|o| o.0).filter(|e| *e >= u1 - 1e-9).fold(g.length, f64::min);
    let low = if face.vertical() { z0 } else { (z0 + z1) * 0.5 };
    let along = |a: f64, b: f64| {
        if let Some(seg) = pair(s(a, low), s(b, low)) {
            dimension(painter, seg, center, b - a);
        }
    };
    let up = |a: f64, b: f64, u: f64| {
        if let Some(seg) = pair(s(u, a), s(u, b)) {
            dimension(painter, seg, center, b - a);
        }
    };
    match part {
        Part::StartJamb | Part::EndJamb | Part::Body => {
            along(u0, u1);
            if part != Part::EndJamb {
                along(before, u0);
            }
            if part != Part::StartJamb {
                along(u1, after);
            }
            if part == Part::Body && face.vertical() {
                up(g.base_z, z0, u1);
            }
        }
        Part::Sill | Part::Head => {
            up(z0, z1, u0);
            if part == Part::Sill {
                up(g.base_z, z0, u1);
            } else {
                up(z1, g.top_z, u1);
            }
        }
    }
}

/// The drag of `held` under way in `face`: its preview, and at the end its
/// command. `pointer` is where the pointer is.
fn drag(
    state: &mut AppState,
    painter: &Painter,
    face: &Face,
    hole: &Hole,
    held: Held,
    pointer: Option<Pos2>,
    stopped: bool,
) {
    let (_, zm) = hole.mid();
    let to = pointer.and_then(|p| face.local(&hole.g, p, zm));
    let at = to.unwrap_or(held.grab);
    let ppm = face.ppm(&hole.g, at.0, at.1);
    let r = SNAP_PX / ppm;
    let step = round_step(ppm);
    let shape = dragged(hole, held.part, held.grab, at, r, step);
    outline(painter, face, &hole.g, shape, Stroke::new(2.0, PREVIEW));
    dimensions(painter, face, hole, held.part, shape);
    if let Some(p) = pointer {
        let (w, h) = (shape.1 - shape.0, shape.3 - shape.2);
        let text = if face.vertical() {
            format!("{} \u{d7} {}", format::length(w), format::length(h))
        } else {
            format::length(w)
        };
        label(painter, p, text);
    }
    if stopped {
        state.interaction.drag = None;
        if to.is_some()
            && let Some(c) = command(hole, shape)
        {
            crate::actions::run_command(state, c);
        }
    }
}

/// The handles of the wall opening selected alone in 2D view `view` with
/// the Select tool: drawn, hovered and dragged. Returns `true` when it took
/// the pointer (a drag of one under way or starting).
pub fn canvas(
    ui: &Ui,
    resp: &Response,
    painter: &Painter,
    state: &mut AppState,
    view: ViewId,
    xf: &Xf,
    drawing: &Drawing2D,
) -> bool {
    let held = match state.interaction.drag {
        Some(Drag::Opening(h)) if h.view == view => Some(h),
        Some(_) => return false,
        None => None,
    };
    let hole = Hole::selected(state, view);
    let face = hole.as_ref().and_then(|h| Face::of_view(state, view, *xf, h));
    let (Some(hole), Some(face)) = (hole, face) else {
        if held.is_some() {
            state.interaction.drag = None;
        }
        return false;
    };
    if let Some(held) = held.filter(|h| h.id == hole.id) {
        ui.ctx().set_cursor_icon(cursor(&face, &hole, held.part));
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
        drag(state, painter, &face, &hole, held, pointer, resp.drag_stopped());
        return true;
    }
    outline(painter, &face, &hole.g, (hole.u.0, hole.u.1, hole.z.0, hole.z.1), Stroke::new(1.5, HIGHLIGHT));
    paint_handles(painter, &face, &hole);
    let tol = 5.0 / xf.scale;
    // A handle, else inside the hole: the whole opening.
    let part_at = |p: Pos2| {
        handle_at(&hole, &face, p)
            .or_else(|| (drawing.hit_test(xf.to_world(p), tol) == Some(hole.id)).then_some(Part::Body))
    };
    if let Some(p) = resp.hover_pos()
        && let Some(part) = part_at(p)
    {
        ui.ctx().set_cursor_icon(cursor(&face, &hole, part));
        state.hint.set(t!("hint-opening-handles"));
    }
    if resp.drag_started_by(PointerButton::Primary) {
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
        // With Ctrl, the opening is copied, as any element.
        let copies = ui.input(|i| i.modifiers.command);
        if let Some(part) = part_at(origin).filter(|part| !copies || *part != Part::Body) {
            let (_, zm) = hole.mid();
            let grab = face.local(&hole.g, origin, zm).unwrap_or(hole.mid());
            state.interaction.drag = Some(Drag::Opening(Held { id: hole.id, part, view, grab }));
            return true;
        }
    }
    false
}

/// Before a 3D view's navigation, with the Select tool: whether the
/// handles of the wall opening selected alone hold the pointer (a drag of
/// one under way, or starting now on a handle or inside the hole), so the
/// view neither orbits nor picks.
pub fn grab_3d(ui: &Ui, resp: &Response, state: &mut AppState, view: ViewId, frame: Frame) -> bool {
    if state.tool != Tool::Select {
        return false;
    }
    match state.interaction.drag {
        Some(Drag::Opening(h)) if h.view == view => return true,
        Some(_) => return false,
        None => {}
    }
    if !resp.drag_started_by(PointerButton::Primary) {
        return false;
    }
    let Some(hole) = Hole::selected(state, view) else { return false };
    let face = Face::of_frame(frame, &hole);
    let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
    let inside = || crate::modify3d::pick_element(state, view, frame.ray(origin)).is_some_and(|(id, _)| id == hole.id);
    let Some(part) = handle_at(&hole, &face, origin).or_else(|| inside().then_some(Part::Body)) else {
        return false;
    };
    let (_, zm) = hole.mid();
    let grab = face.local(&hole.g, origin, zm).unwrap_or(hole.mid());
    state.interaction.drag = Some(Drag::Opening(Held { id: hole.id, part, view, grab }));
    true
}

/// Over a 3D view's image, with the Select tool: the outline and handles of
/// the wall opening selected alone, and the drag under way (see [`grab_3d`]).
pub fn paint_3d(ui: &Ui, resp: &Response, painter: &Painter, state: &mut AppState, view: ViewId, frame: Frame) {
    if state.tool != Tool::Select {
        return;
    }
    let held = match state.interaction.drag {
        Some(Drag::Opening(h)) if h.view == view => Some(h),
        _ => None,
    };
    let Some(hole) = Hole::selected(state, view) else {
        if held.is_some() {
            state.interaction.drag = None;
        }
        return;
    };
    let face = Face::of_frame(frame, &hole);
    let painter = painter.with_clip_rect(frame.rect);
    if let Some(held) = held.filter(|h| h.id == hole.id) {
        ui.ctx().set_cursor_icon(cursor(&face, &hole, held.part));
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
        drag(state, &painter, &face, &hole, held, pointer, resp.drag_stopped());
        return;
    }
    outline(&painter, &face, &hole.g, (hole.u.0, hole.u.1, hole.z.0, hole.z.1), Stroke::new(1.5, HIGHLIGHT));
    paint_handles(&painter, &face, &hole);
    if let Some(p) = resp.hover_pos()
        && let Some(part) = handle_at(&hole, &face, p)
    {
        ui.ctx().set_cursor_icon(cursor(&face, &hole, part));
        state.hint.set(t!("hint-opening-handles"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4 m wall along +x, 3 m high, with a 90 x 210 opening centered 1 m
    /// from its start and another 90 wide centered at 3 m.
    fn sample() -> (cc_engine::Session, Hole) {
        let mut s = cc_engine::Session::default();
        let wall = cc_engine::commands::create::WallCreate {
            start: [0.0, 0.0],
            end: [4.0, 0.0],
            height: Some(3.0),
            ..Default::default()
        };
        let w = s.run(wall).unwrap()["id"].as_u64().unwrap();
        let mut make = |offset: f64| {
            let c = cc_engine::commands::wall_opening::WallOpeningCreate {
                wall: Some(w),
                offset: Some(offset),
                ..Default::default()
            };
            ElementId(s.run(c).unwrap()["id"].as_u64().unwrap())
        };
        let a = make(1.0);
        make(3.0);
        let (g, o) = s.geometry().hole_of(a).unwrap();
        let others = g.openings.iter().filter(|x| x.element != a).map(|x| (x.u0, x.u1, x.z0, x.z1)).collect();
        let hole = Hole { id: a, g: g.clone(), u: (o.u0, o.u1), z: (o.z0, o.z1), sill: 0.0, others };
        (s, hole)
    }

    fn close(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9 && (a.2 - b.2).abs() < 1e-9 && (a.3 - b.3).abs() < 1e-9
    }

    #[test]
    fn a_jamb_moves_alone_and_snaps() {
        let (_, hole) = sample();
        let grab = (1.45, 1.0);
        // Rounded to 5 cm from the wall's start; the start jamb stays.
        let got = dragged(&hole, Part::EndJamb, grab, (1.93, 1.0), 0.01, 0.05);
        assert!(close(got, (0.55, 1.95, 0.0, 2.1)), "{got:?}");
        // Onto the other opening's edge (2.55) within reach.
        let got = dragged(&hole, Part::EndJamb, grab, (2.53, 1.0), 0.05, 0.05);
        assert!(close(got, (0.55, 2.55, 0.0, 2.1)), "{got:?}");
        // The start jamb onto the wall's start; never past the other jamb.
        let got = dragged(&hole, Part::StartJamb, grab, (0.02, 1.0), 0.05, 0.05);
        assert!(close(got, (0.0, 1.45, 0.0, 2.1)), "{got:?}");
        let got = dragged(&hole, Part::StartJamb, grab, (3.0, 1.0), 0.05, 0.05);
        assert!((got.1 - got.0 - MIN_SIZE).abs() < 1e-9, "{got:?}");
        // The command keeps the start jamb: a new width and center.
        let c = command(&hole, (0.55, 1.95, 0.0, 2.1)).unwrap();
        assert_eq!((c.width, c.height, c.sill), (Some(1.4), None, None));
        assert!((c.offset.unwrap() - 1.25).abs() < 1e-9);
        assert!(command(&hole, (0.55, 1.45, 0.0, 2.1)).is_none(), "nothing changed");
    }

    #[test]
    fn sill_head_and_body_drags() {
        let (_, hole) = sample();
        // The sill up 50 cm keeps the head: a lower opening.
        let got = dragged(&hole, Part::Sill, (1.0, 0.0), (1.0, 0.5), 0.01, 0.05);
        assert!(close(got, (0.55, 1.45, 0.5, 2.1)), "{got:?}");
        let c = command(&hole, got).unwrap();
        assert_eq!((c.width, c.offset), (None, None));
        assert!((c.sill.unwrap() - 0.5).abs() < 1e-9 && (c.height.unwrap() - 1.6).abs() < 1e-9, "{c:?}");
        // The head stops at the wall's top.
        let got = dragged(&hole, Part::Head, (1.0, 2.1), (1.0, 5.0), 0.01, 0.05);
        assert!(close(got, (0.55, 1.45, 0.0, 3.0)), "{got:?}");
        // Moved 1 m along: the end jamb lines up with the other opening's start (2.55).
        let got = dragged(&hole, Part::Body, (1.0, 1.0), (2.08, 1.0), 0.05, 0.05);
        assert!(close(got, (1.65, 2.55, 0.0, 2.1)), "{got:?}");
        let c = command(&hole, got).unwrap();
        assert_eq!((c.width, c.height, c.sill), (None, None, None));
        assert!((c.offset.unwrap() - 2.1).abs() < 1e-9);
        // Kept inside the wall.
        let got = dragged(&hole, Part::Body, (1.0, 1.0), (-3.0, 1.0), 0.05, 0.05);
        assert!(close(got, (0.0, 0.9, 0.0, 2.1)), "{got:?}");
    }
}
