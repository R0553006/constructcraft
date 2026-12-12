//! STEP files (ISO 10303-21, the AP203, AP214 and AP242 shapes of
//! mechanical CAD) as one component type: the solids and surface models of
//! the file's shape representations, placed as its assembly structure says,
//! are tessellated within a chord tolerance and scaled from the file's
//! length unit to meters, one mesh piece per surface color. Pipe ports are
//! found on the way: the circular holes in flat faces that open into a
//! cylindrical bore (see [`Port`]).

mod geom;
mod tess;

use crate::import_material::ImportedMaterial;
use crate::skp::{Converted, MeshBuild, SkpPlacement, SkpType, mesh_definition};
use cc_ifc::parse::{Entity, Param, StepFile};
use geom::{Curve, Frame, Spline, SplineSurface, Surface};
use glam::{DMat4, DVec2, DVec3};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

/// Largest file read.
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// Deepest nesting of assemblies and mapped items followed.
const MAX_DEPTH: usize = 32;
/// Most placements of representations over the whole file.
const MAX_VISITS: usize = 100_000;
/// Deepest chain of entities followed to a curve, a surface or a color.
const MAX_CHAIN: usize = 12;

/// A pipe port of the part: the center of a circular hole in a flat face
/// that opens into a cylindrical bore of the same diameter, the face's
/// outward normal, and the bore's diameter, in meters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Port {
    pub center: DVec3,
    pub normal: DVec3,
    pub diameter: f64,
}

/// What a STEP file becomes: one component type (in `converted`) and the
/// ports found on it.
#[derive(Debug)]
pub struct StepModel {
    pub converted: Converted,
    pub ports: Vec<Port>,
    /// Solids and surface models tessellated (each placement counts).
    pub solids: usize,
    /// Faces left out: surfaces not read (offsets) or loops that could not be laid out.
    pub skipped: usize,
    /// Meters per unit of length of the file.
    pub unit: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StepError {
    /// Not a STEP file, or one that does not parse: the reason.
    Invalid(String),
    /// More triangles or placements than an import makes.
    TooLarge,
}

/// Convert STEP text to one component type named `name`, its triangles
/// within `tolerance` meters of the surfaces, its origin the file's.
pub fn convert(text: &str, name: &str, tolerance: f64) -> Result<StepModel, StepError> {
    let file = cc_ifc::parse::parse(text).map_err(|e| StepError::Invalid(e.to_string()))?;
    if file.schema.starts_with("IFC") {
        return Err(StepError::Invalid(format!("an IFC file ({}), not a part", file.schema)));
    }
    let structure = Structure::of(&file);
    let context = structure.roots.iter().flatten().find_map(|rep| file.get(*rep).and_then(|e| rep_context(e)));
    let unit = context.and_then(|c| unit_of(&file, c, "LENGTH_UNIT")).or_else(|| any_unit(&file, "LENGTH_UNIT"));
    let unit = unit.filter(|u| u.is_finite() && *u > 0.0).unwrap_or(0.001);
    let angle =
        context.and_then(|c| unit_of(&file, c, "PLANE_ANGLE_UNIT")).or_else(|| any_unit(&file, "PLANE_ANGLE_UNIT"));
    let angle = angle.filter(|a| a.is_finite() && *a > 0.0).unwrap_or(1.0);
    let tol = (tolerance / unit).max(1e-9);
    let mut reader = Reader {
        f: &file,
        angle,
        tol,
        colors: colors(&file),
        curves: HashMap::new(),
        surfaces: HashMap::new(),
        edges: HashMap::new(),
        solids: HashMap::new(),
        triangles: 0,
        skipped: 0,
    };
    let mut out = Gathered::default();
    let mut visits = 0;
    for group in &structure.roots {
        reader.group(&structure, group, DMat4::IDENTITY, 0, &mut visits, &mut Vec::new(), &mut out)?;
    }
    if out.placed == 0 {
        // No shape representation reached them: every solid where it stands.
        for (id, e) in &file.entities {
            if matches!(e.name.as_str(), "MANIFOLD_SOLID_BREP" | "BREP_WITH_VOIDS" | "SHELL_BASED_SURFACE_MODEL") {
                reader.item(*id, DMat4::IDENTITY, &mut out)?;
            }
        }
    }
    let skipped = reader.skipped;
    Ok(finish(out, name, unit, skipped))
}

/// Triangles and ports gathered, in file units.
#[derive(Default)]
struct Gathered {
    /// Triangles by color.
    triangles: Vec<(Option<Color>, [DVec3; 3])>,
    ports: Vec<Port>,
    placed: usize,
}

/// sRGB color and opacity (0 to 255).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Color([u8; 4]);

fn finish(out: Gathered, name: &str, unit: f64, skipped: usize) -> StepModel {
    let mut converted = Converted::default();
    let mut index: HashMap<Color, usize> = HashMap::new();
    let mut pieces: BTreeMap<Option<usize>, MeshBuild> = BTreeMap::new();
    for (color, t) in &out.triangles {
        let material = color.map(|c| {
            *index.entry(c).or_insert_with(|| {
                let [r, g, b, a] = c.0;
                let label = format!("{name} #{r:02X}{g:02X}{b:02X}");
                converted.materials.push(ImportedMaterial {
                    name: label,
                    color: [r, g, b],
                    opacity: f64::from(a) / 255.0,
                    texture: None,
                });
                converted.materials.len() - 1
            })
        });
        pieces.entry(material).or_default().add(&t.map(|p| p * unit));
        converted.faces += 1;
    }
    if let Some(def) = mesh_definition(name, pieces, &converted.materials) {
        converted.types.push(SkpType { name: name.to_string(), def });
        converted.placements.push(SkpPlacement { ty: 0, position: DVec2::ZERO, z: 0.0, rotation_deg: 0.0 });
    }
    let mut ports: Vec<Port> = Vec::new();
    for p in out.ports {
        let p = Port { center: p.center * unit, normal: p.normal, diameter: p.diameter * unit };
        if !ports.iter().any(|q| q.center.distance(p.center) < 1e-6 && q.normal.dot(p.normal) > 0.999) {
            ports.push(p);
        }
    }
    StepModel { converted, ports, solids: out.placed, skipped, unit }
}

/// The attributes of an entity's representation (name, items, context).
fn rep_args(e: &Entity) -> Option<&[Param]> {
    if e.name.ends_with("REPRESENTATION") && !e.name.ends_with("RELATIONSHIP") {
        return Some(&e.args);
    }
    if e.is("SHAPE_REPRESENTATION") { e.record("REPRESENTATION") } else { None }
}

fn rep_context(e: &Entity) -> Option<&Param> {
    rep_args(e)?.get(2)
}

/// The shape representations and how they are placed in one another.
struct Structure {
    /// Groups of representations in one frame (linked without a transform), each one root.
    roots: Vec<Vec<u32>>,
    /// The group of each representation.
    group_of: HashMap<u32, usize>,
    groups: Vec<Vec<u32>>,
    /// Children of each group: the child's group and its placement in the parent's frame.
    children: HashMap<usize, Vec<(usize, Link)>>,
}

/// How a child representation is placed in its parent's frame.
#[derive(Debug, Clone, Copy)]
enum Link {
    /// A transform operator.
    Operator(u32),
    /// From a placement in the child's frame to one in the parent's.
    Items(u32, u32),
}

impl Structure {
    fn of(f: &StepFile) -> Structure {
        let reps: Vec<u32> = f.entities.iter().filter(|(_, e)| rep_args(e).is_some()).map(|(id, _)| *id).collect();
        let mut parent: HashMap<u32, u32> = reps.iter().map(|r| (*r, *r)).collect();
        fn find(parent: &mut HashMap<u32, u32>, mut x: u32) -> u32 {
            let mut steps = 0;
            while let Some(&p) = parent.get(&x) {
                if p == x || steps > 1_000_000 {
                    break;
                }
                // Halve the path on the way.
                let grand = parent.get(&p).copied().unwrap_or(p);
                parent.insert(x, grand);
                x = grand;
                steps += 1;
            }
            x
        }
        // (child, parent, placement)
        let mut placed: Vec<(u32, u32, Link)> = Vec::new();
        let mut mapped: HashSet<u32> = HashSet::new();
        for e in f.entities.values() {
            if let Some(map) = e.record("REPRESENTATION_MAP") {
                if let Some(rep) = map.get(1).and_then(Param::as_ref) {
                    mapped.insert(rep);
                }
                continue;
            }
            let Some(rel) =
                e.record("REPRESENTATION_RELATIONSHIP").or_else(|| e.record("SHAPE_REPRESENTATION_RELATIONSHIP"))
            else {
                continue;
            };
            let (Some(a), Some(b)) = (rel.get(2).and_then(Param::as_ref), rel.get(3).and_then(Param::as_ref)) else {
                continue;
            };
            if !(parent.contains_key(&a) && parent.contains_key(&b)) {
                continue;
            }
            let transform = e
                .record("REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION")
                .and_then(|t| t.first())
                .and_then(Param::as_ref);
            match transform.and_then(|t| f.get(t)) {
                Some(t) if t.is("ITEM_DEFINED_TRANSFORMATION") => {
                    let items = t.record("ITEM_DEFINED_TRANSFORMATION").unwrap_or_default();
                    let at = |i: usize| items.get(i).and_then(Param::as_ref);
                    if let (Some(from), Some(to)) = (at(2), at(3)) {
                        placed.push((a, b, Link::Items(from, to)));
                    }
                }
                Some(_) => {
                    if let Some(op) = transform {
                        placed.push((a, b, Link::Operator(op)));
                    }
                }
                None => {
                    let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                    parent.insert(ra, rb);
                }
            }
        }
        let mut groups: Vec<Vec<u32>> = Vec::new();
        let mut group_of: HashMap<u32, usize> = HashMap::new();
        let mut index: HashMap<u32, usize> = HashMap::new();
        for r in &reps {
            let root = find(&mut parent, *r);
            let g = *index.entry(root).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            if let Some(list) = groups.get_mut(g) {
                list.push(*r);
            }
            group_of.insert(*r, g);
        }
        let mut is_child = vec![false; groups.len()];
        let mut children: HashMap<usize, Vec<(usize, Link)>> = HashMap::new();
        for (child, par, link) in placed {
            let (Some(&c), Some(&p)) = (group_of.get(&child), group_of.get(&par)) else { continue };
            if c == p {
                continue;
            }
            if let Some(slot) = is_child.get_mut(c) {
                *slot = true;
            }
            children.entry(p).or_default().push((c, link));
        }
        for m in &mapped {
            if let Some(slot) = group_of.get(m).and_then(|g| is_child.get_mut(*g)) {
                *slot = true;
            }
        }
        let roots = groups
            .iter()
            .enumerate()
            .filter(|(g, _)| is_child.get(*g) == Some(&false))
            .map(|(_, l)| l.clone())
            .collect();
        Structure { roots, group_of, groups, children }
    }
}

/// The length (or angle) unit of a representation context, in meters (radians).
fn unit_of(f: &StepFile, context: &Param, kind: &str) -> Option<f64> {
    let units = f.deref(context)?.record("GLOBAL_UNIT_ASSIGNED_CONTEXT")?.first()?.as_list();
    units.iter().filter_map(|u| f.deref(u)).find(|u| u.is(kind)).and_then(|u| unit_factor(f, u, 0))
}

/// The first unit of `kind` in the file.
fn any_unit(f: &StepFile, kind: &str) -> Option<f64> {
    f.entities.values().find(|e| e.is(kind)).and_then(|u| unit_factor(f, u, 0))
}

/// Meters (radians) per unit.
fn unit_factor(f: &StepFile, u: &Entity, depth: usize) -> Option<f64> {
    if depth > MAX_CHAIN {
        return None;
    }
    if let Some(si) = u.record("SI_UNIT") {
        let prefix = match si.first().and_then(Param::as_enum) {
            None => 1.0,
            Some("EXA") => 1e18,
            Some("PETA") => 1e15,
            Some("TERA") => 1e12,
            Some("GIGA") => 1e9,
            Some("MEGA") => 1e6,
            Some("KILO") => 1e3,
            Some("HECTO") => 1e2,
            Some("DECA") => 1e1,
            Some("DECI") => 1e-1,
            Some("CENTI") => 1e-2,
            Some("MILLI") => 1e-3,
            Some("MICRO") => 1e-6,
            Some("NANO") => 1e-9,
            Some(_) => return None,
        };
        return match si.get(1).and_then(Param::as_enum) {
            Some("METRE" | "RADIAN") => Some(prefix),
            _ => None,
        };
    }
    let conversion = u.record("CONVERSION_BASED_UNIT")?;
    let by_name = match conversion.first().and_then(Param::as_str).map(str::to_ascii_uppercase).as_deref() {
        Some("INCH") => Some(0.0254),
        Some("FOOT") => Some(0.3048),
        Some("DEGREE") => Some(std::f64::consts::PI / 180.0),
        _ => None,
    };
    let measure = f.deref(conversion.get(1)?);
    let from_measure = measure.and_then(|m| {
        let args = m.record("MEASURE_WITH_UNIT").unwrap_or(&m.args);
        let value = args.first()?.as_f64()?;
        let base = unit_factor(f, f.deref(args.get(1)?)?, depth + 1)?;
        Some(value * base)
    });
    from_measure.or(by_name)
}

/// Colors given to items (solids, shells, faces) by their styles.
fn colors(f: &StepFile) -> HashMap<u32, Color> {
    let mut out = HashMap::new();
    // Overriding styles win: they are read last.
    for name in ["STYLED_ITEM", "OVER_RIDING_STYLED_ITEM"] {
        for e in f.entities.values() {
            let Some(args) = e.record(name) else { continue };
            if name == "STYLED_ITEM" && e.is("OVER_RIDING_STYLED_ITEM") {
                continue;
            }
            let Some(item) = args.get(2).and_then(Param::as_ref) else { continue };
            if let Some(c) = style_color(f, args.get(1).unwrap_or(&Param::Null)) {
                out.insert(item, c);
            }
        }
    }
    out
}

/// The surface color of a list of presentation styles.
fn style_color(f: &StepFile, styles: &Param) -> Option<Color> {
    let mut rgb = None;
    let mut transparency = 0.0;
    let mut stack: Vec<(&Param, usize, bool)> = vec![(styles, 0, false)];
    let mut seen = HashSet::new();
    while let Some((p, depth, surface)) = stack.pop() {
        if depth > MAX_CHAIN {
            continue;
        }
        match p {
            Param::List(items) => stack.extend(items.iter().rev().map(|i| (i, depth + 1, surface))),
            Param::Ref(id) => {
                let Some(e) = f.get(*id).filter(|_| seen.insert(*id)) else { continue };
                // Only the styles of surfaces: curve styles color edges.
                if e.is("CURVE_STYLE") || e.is("POINT_STYLE") {
                    continue;
                }
                let surface = surface || e.is("SURFACE_STYLE_USAGE") || e.is("SURFACE_SIDE_STYLE");
                if surface && rgb.is_none() {
                    if let Some(c) = e.record("COLOUR_RGB") {
                        let v: Vec<f64> = c.iter().skip(1).filter_map(Param::as_f64).collect();
                        if let [r, g, b] = v[..] {
                            rgb = Some([r, g, b].map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8));
                        }
                    } else if let Some(c) = e.record("DRAUGHTING_PRE_DEFINED_COLOUR") {
                        rgb = named_color(c.first().and_then(Param::as_str).unwrap_or_default());
                    }
                }
                if let Some(t) = e.record("SURFACE_STYLE_TRANSPARENT").and_then(|t| t.first()?.as_f64()) {
                    transparency = t.clamp(0.0, 1.0);
                }
                for a in &e.args {
                    stack.push((a, depth + 1, surface));
                }
            }
            Param::Typed(_, inner) => stack.push((inner, depth + 1, surface)),
            _ => {}
        }
    }
    let [r, g, b] = rgb?;
    Some(Color([r, g, b, ((1.0 - transparency) * 255.0).round() as u8]))
}

fn named_color(name: &str) -> Option<[u8; 3]> {
    Some(match name.to_ascii_lowercase().as_str() {
        "red" => [255, 0, 0],
        "green" => [0, 255, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "magenta" => [255, 0, 255],
        "cyan" => [0, 255, 255],
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        _ => return None,
    })
}

/// A tessellated solid in its own frame: triangles by color and ports.
struct Solid {
    triangles: Vec<(Option<Color>, [DVec3; 3])>,
    ports: Vec<Port>,
}

/// What a face holds for finding ports.
struct FaceInfo {
    surface: Option<Rc<Surface>>,
    sense: bool,
    /// The edges of each loop, and whether it is the outer one.
    loops: Vec<(Vec<u32>, bool)>,
    /// The middle of the outer loop's box, and its diagonal.
    middle: Option<(DVec3, f64)>,
}

struct Reader<'a> {
    f: &'a StepFile,
    /// Radians per angle unit.
    angle: f64,
    /// Chord tolerance, in the file's unit.
    tol: f64,
    colors: HashMap<u32, Color>,
    curves: HashMap<u32, Option<Rc<Curve>>>,
    surfaces: HashMap<u32, Option<Rc<Surface>>>,
    /// Points of each edge, from its start to its end.
    edges: HashMap<u32, Rc<Vec<DVec3>>>,
    solids: HashMap<u32, Rc<Solid>>,
    triangles: usize,
    skipped: usize,
}

fn floats(p: &Param) -> Vec<f64> {
    p.as_list().iter().filter_map(Param::as_f64).collect()
}

fn counts(p: &Param) -> Vec<usize> {
    p.as_list().iter().filter_map(Param::as_f64).map(|x| if x >= 0.0 { x as usize } else { 0 }).collect()
}

fn matrix(f: &Frame) -> DMat4 {
    DMat4::from_cols(f.x.extend(0.0), f.y.extend(0.0), f.z.extend(0.0), f.o.extend(1.0))
}

impl Reader<'_> {
    fn point(&self, p: &Param) -> Option<DVec3> {
        let c = self.f.deref(p)?.record("CARTESIAN_POINT")?;
        let v = floats(c.get(1)?);
        let p = match v[..] {
            [x] => DVec3::new(x, 0.0, 0.0),
            [x, y] => DVec3::new(x, y, 0.0),
            [x, y, z, ..] => DVec3::new(x, y, z),
            _ => return None,
        };
        p.is_finite().then_some(p)
    }

    fn direction(&self, p: &Param) -> Option<DVec3> {
        let d = self.f.deref(p)?.record("DIRECTION")?;
        let v = floats(d.get(1)?);
        let d = match v[..] {
            [x, y] => DVec3::new(x, y, 0.0),
            [x, y, z, ..] => DVec3::new(x, y, z),
            _ => return None,
        };
        d.try_normalize()
    }

    /// AXIS2_PLACEMENT_3D (or _2D) as a frame.
    fn placement(&self, p: &Param) -> Option<Frame> {
        let e = self.f.deref(p)?;
        if let Some(a) = e.record("AXIS2_PLACEMENT_3D") {
            let o = self.point(a.get(1)?)?;
            let z = a.get(2).and_then(|d| self.direction(d)).unwrap_or(DVec3::Z);
            let x = a
                .get(3)
                .and_then(|d| self.direction(d))
                .unwrap_or_else(|| if z.x.abs() < 0.9 { DVec3::X } else { DVec3::Y });
            return Some(Frame::new(o, z, x));
        }
        let a = e.record("AXIS2_PLACEMENT_2D")?;
        let o = self.point(a.get(1)?)?;
        let x = a.get(2).and_then(|d| self.direction(d)).unwrap_or(DVec3::X);
        Some(Frame::new(o, DVec3::Z, x))
    }

    /// A transform operator as a matrix (CARTESIAN_TRANSFORMATION_OPERATOR_3D).
    fn operator(&self, id: u32) -> Option<DMat4> {
        let e = self.f.get(id)?;
        let a = e
            .record("CARTESIAN_TRANSFORMATION_OPERATOR_3D")
            .or_else(|| e.record("CARTESIAN_TRANSFORMATION_OPERATOR"))?;
        let o = a.get(3).and_then(|p| self.point(p)).unwrap_or(DVec3::ZERO);
        let x = a.get(1).and_then(|d| self.direction(d)).unwrap_or(DVec3::X);
        let y = a.get(2).and_then(|d| self.direction(d)).unwrap_or(DVec3::Y);
        let z = e
            .record("CARTESIAN_TRANSFORMATION_OPERATOR_3D")
            .and_then(|a| a.get(5))
            .and_then(|d| self.direction(d))
            .unwrap_or_else(|| x.cross(y));
        let s = a.get(4).and_then(Param::as_f64).filter(|s| s.is_finite() && *s > 0.0).unwrap_or(1.0);
        let f = Frame::new(o, z, x);
        Some(matrix(&f) * DMat4::from_scale(DVec3::splat(s)))
    }

    fn curve(&mut self, p: &Param, depth: usize) -> Option<Rc<Curve>> {
        let id = p.as_ref()?;
        if let Some(c) = self.curves.get(&id) {
            return c.clone();
        }
        let c = if depth > MAX_CHAIN { None } else { self.read_curve(id, depth).map(Rc::new) };
        self.curves.insert(id, c.clone());
        c
    }

    fn read_curve(&mut self, id: u32, depth: usize) -> Option<Curve> {
        let e = self.f.get(id)?;
        if let Some(a) = e.record("LINE") {
            let o = self.point(a.get(1)?)?;
            let v = self.f.deref(a.get(2)?)?.record("VECTOR")?;
            let d = self.direction(v.get(1)?)?;
            return Some(Curve::Line { o, d });
        }
        if let Some(a) = e.record("CIRCLE") {
            let f = self.placement(a.get(1)?)?;
            let r = a.get(2)?.as_f64().filter(|r| r.is_finite() && *r > 0.0)?;
            return Some(Curve::Circle { f, r });
        }
        if let Some(a) = e.record("ELLIPSE") {
            let f = self.placement(a.get(1)?)?;
            let (x, y) = (a.get(2)?.as_f64()?, a.get(3)?.as_f64()?);
            return (x.is_finite() && y.is_finite() && x > 0.0 && y > 0.0).then_some(Curve::Ellipse { f, a: x, b: y });
        }
        if let Some(a) = e.record("POLYLINE") {
            let points: Vec<DVec3> = a.get(1)?.as_list().iter().filter_map(|p| self.point(p)).collect();
            return (points.len() >= 2 && points.len() <= geom::MAX_CONTROL).then_some(Curve::Polyline(points));
        }
        if let Some(a) = e.record("TRIMMED_CURVE") {
            return self.curve(a.get(1)?, depth + 1).map(|c| (*c).clone());
        }
        for name in ["SURFACE_CURVE", "SEAM_CURVE", "INTERSECTION_CURVE", "BOUNDED_SURFACE_CURVE"] {
            if let Some(a) = e.record(name) {
                return self.curve(a.get(1)?, depth + 1).map(|c| (*c).clone());
            }
        }
        self.spline_curve(e).map(Curve::Spline)
    }

    fn spline_curve(&self, e: &Entity) -> Option<Spline> {
        // Simple: (name, degree, points, form, closed, self, mults, knots, spec); complex: by records.
        let (base, knots): (&[Param], &[Param]) = match e.record("B_SPLINE_CURVE") {
            Some(base) => (base, e.record("B_SPLINE_CURVE_WITH_KNOTS")?),
            None => {
                let a = e.record("B_SPLINE_CURVE_WITH_KNOTS")?;
                (a.get(1..6)?, a.get(6..)?)
            }
        };
        let degree = usize::try_from(base.first()?.as_f64()? as i64).ok()?;
        let points: Vec<DVec3> = base.get(1)?.as_list().iter().map(|p| self.point(p)).collect::<Option<_>>()?;
        let closed = base.get(3).and_then(Param::as_bool).unwrap_or(false);
        let weights = e.record("RATIONAL_B_SPLINE_CURVE").and_then(|w| w.first()).map(floats);
        Spline::new(degree, points, weights, &counts(knots.first()?), &floats(knots.get(1)?), closed)
    }

    fn surface(&mut self, p: &Param, depth: usize) -> Option<Rc<Surface>> {
        let id = p.as_ref()?;
        if let Some(s) = self.surfaces.get(&id) {
            return s.clone();
        }
        let s = if depth > MAX_CHAIN { None } else { self.read_surface(id, depth).map(Rc::new) };
        self.surfaces.insert(id, s.clone());
        s
    }

    fn read_surface(&mut self, id: u32, depth: usize) -> Option<Surface> {
        let e = self.f.get(id)?;
        let positive = |x: Option<f64>| x.filter(|x| x.is_finite() && *x > 0.0);
        if let Some(a) = e.record("PLANE") {
            return Some(Surface::Plane(self.placement(a.get(1)?)?));
        }
        if let Some(a) = e.record("CYLINDRICAL_SURFACE") {
            return Some(Surface::Cylinder(self.placement(a.get(1)?)?, positive(a.get(2)?.as_f64())?));
        }
        if let Some(a) = e.record("CONICAL_SURFACE") {
            let f = self.placement(a.get(1)?)?;
            let r = a.get(2)?.as_f64().filter(|r| r.is_finite() && *r >= 0.0)?;
            let t = (a.get(3)?.as_f64()? * self.angle).tan();
            return t.is_finite().then_some(Surface::Cone(f, r, t));
        }
        if let Some(a) = e.record("SPHERICAL_SURFACE") {
            return Some(Surface::Sphere(self.placement(a.get(1)?)?, positive(a.get(2)?.as_f64())?));
        }
        if let Some(a) = e.record("TOROIDAL_SURFACE").or_else(|| e.record("DEGENERATE_TOROIDAL_SURFACE")) {
            let f = self.placement(a.get(1)?)?;
            let big = a.get(2)?.as_f64().filter(|r| r.is_finite())?;
            return Some(Surface::Torus(f, big, positive(a.get(3)?.as_f64())?));
        }
        if let Some(a) = e.record("SURFACE_OF_REVOLUTION") {
            let curve = self.curve(a.get(1)?, depth + 1)?;
            let axis = self.f.deref(a.get(2)?)?.record("AXIS1_PLACEMENT")?;
            let o = self.point(axis.get(1)?)?;
            let z = axis.get(2).and_then(|d| self.direction(d)).unwrap_or(DVec3::Z);
            let start = curve.eval(curve.domain().map_or(0.0, |d| d.0));
            let f = Frame::new(o, z, start - o);
            return Some(Surface::Revolution(f, (*curve).clone()));
        }
        if let Some(a) = e.record("SURFACE_OF_LINEAR_EXTRUSION") {
            let curve = self.curve(a.get(1)?, depth + 1)?;
            let v = self.f.deref(a.get(2)?)?.record("VECTOR")?;
            let d = self.direction(v.get(1)?)?;
            return Some(Surface::Extrusion((*curve).clone(), d));
        }
        if let Some(a) = e.record("RECTANGULAR_TRIMMED_SURFACE").or_else(|| e.record("CURVE_BOUNDED_SURFACE")) {
            return self.surface(a.get(1)?, depth + 1).map(|s| (*s).clone());
        }
        self.spline_surface(e).map(|s| Surface::Spline(Box::new(s)))
    }

    fn spline_surface(&self, e: &Entity) -> Option<SplineSurface> {
        // Simple: (name, du, dv, points, form, uc, vc, self, um, vm, uk, vk, spec); complex: by records.
        let (base, knots): (&[Param], &[Param]) = match e.record("B_SPLINE_SURFACE") {
            Some(base) => (base, e.record("B_SPLINE_SURFACE_WITH_KNOTS")?),
            None => {
                let a = e.record("B_SPLINE_SURFACE_WITH_KNOTS")?;
                (a.get(1..8)?, a.get(8..)?)
            }
        };
        let degree = |p: &Param| usize::try_from(p.as_f64()? as i64).ok();
        let (du, dv) = (degree(base.first()?)?, degree(base.get(1)?)?);
        let points: Vec<Vec<DVec3>> = base
            .get(2)?
            .as_list()
            .iter()
            .map(|row| row.as_list().iter().map(|p| self.point(p)).collect::<Option<Vec<_>>>())
            .collect::<Option<_>>()?;
        let closed = |i: usize| base.get(i).and_then(Param::as_bool).unwrap_or(false);
        let weights = e
            .record("RATIONAL_B_SPLINE_SURFACE")
            .and_then(|w| w.first())
            .map(|w| w.as_list().iter().map(floats).collect());
        SplineSurface::new(
            (du, dv),
            points,
            weights,
            (&counts(knots.first()?), &counts(knots.get(1)?)),
            (&floats(knots.get(2)?), &floats(knots.get(3)?)),
            (closed(4), closed(5)),
        )
    }

    fn vertex(&self, p: &Param) -> Option<DVec3> {
        self.point(self.f.deref(p)?.record("VERTEX_POINT")?.get(1)?)
    }

    /// The points of EDGE_CURVE `id`, from its start vertex to its end.
    fn edge(&mut self, id: u32) -> Option<Rc<Vec<DVec3>>> {
        if let Some(e) = self.edges.get(&id) {
            return Some(e.clone());
        }
        let e = self.f.get(id)?.record("EDGE_CURVE")?;
        let (v1, v2) = (e.get(1)?, e.get(2)?);
        let (p1, p2) = (self.vertex(v1)?, self.vertex(v2)?);
        let sense = e.get(4).and_then(Param::as_bool).unwrap_or(true);
        let closed = v1.as_ref() == v2.as_ref() || p1.distance(p2) <= self.tol * 1e-3;
        let curve = e.get(3).and_then(|c| self.curve(c, 0));
        let points = match curve.as_deref() {
            None | Some(Curve::Line { .. }) => vec![p1, p2],
            Some(c) => {
                let (mut t1, mut t2) = (c.param(p1), c.param(p2));
                let domain = c.domain();
                if let (true, None, Some((lo, hi))) = (closed, c.period(), domain) {
                    // A closed curve that is not periodic: all of it.
                    (t1, t2) = if sense { (lo, hi) } else { (hi, lo) };
                } else if let Some(period) = c.period() {
                    if closed {
                        t2 = t1 + if sense { period } else { -period };
                    } else if sense {
                        t2 = t1 + (t2 - t1).rem_euclid(period);
                    } else {
                        t2 = t1 - (t1 - t2).rem_euclid(period);
                    }
                }
                let params = c.sample_params(t1, t2, self.tol);
                let mut points: Vec<DVec3> = params.iter().map(|t| c.eval(*t)).collect();
                if let Some(first) = points.first_mut() {
                    *first = p1;
                }
                if let Some(last) = points.last_mut() {
                    *last = p2;
                }
                points
            }
        };
        let points = Rc::new(points);
        self.edges.insert(id, points.clone());
        Some(points)
    }

    /// The circle an edge lies on, if it does.
    fn edge_circle(&mut self, id: u32) -> Option<(Frame, f64)> {
        let curve = self.f.get(id)?.record("EDGE_CURVE")?.get(3)?.clone();
        match self.curve(&curve, 0).as_deref() {
            Some(Curve::Circle { f, r }) => Some((*f, *r)),
            _ => None,
        }
    }

    /// A loop's points and the edges they come from.
    fn bound_loop(&mut self, p: &Param) -> Option<(Vec<DVec3>, Vec<u32>)> {
        let e = self.f.deref(p)?;
        if let Some(a) = e.record("POLY_LOOP") {
            let points = a.get(1)?.as_list().iter().filter_map(|p| self.point(p)).collect();
            return Some((points, Vec::new()));
        }
        let list = e.record("EDGE_LOOP")?.get(1)?.as_list().to_vec();
        let (mut points, mut edges) = (Vec::new(), Vec::new());
        for oe in &list {
            let Some(o) = self.f.deref(oe).and_then(|o| o.record("ORIENTED_EDGE")) else { continue };
            let Some(edge_id) = o.get(3).and_then(Param::as_ref) else { continue };
            let forward = o.get(4).and_then(Param::as_bool).unwrap_or(true);
            let Some(run) = self.edge(edge_id) else { continue };
            edges.push(edge_id);
            let run: Vec<DVec3> = if forward { run.to_vec() } else { run.iter().rev().copied().collect() };
            // Each edge starts where the last one ended.
            points.extend(run.iter().take(run.len().saturating_sub(1)));
        }
        Some((points, edges))
    }

    /// The triangles of a face, and what ports are found from.
    fn face(&mut self, id: u32) -> Option<(Vec<[DVec3; 3]>, FaceInfo)> {
        let e = self.f.get(id)?;
        let (bounds, surface, sense) = match e.record("ADVANCED_FACE").or_else(|| e.record("FACE_SURFACE")) {
            Some(a) => {
                (a.get(1)?.as_list().to_vec(), a.get(2).cloned(), a.get(3).and_then(Param::as_bool).unwrap_or(true))
            }
            None => (e.record("FACE")?.get(1)?.as_list().to_vec(), None, true),
        };
        let mut loops = Vec::new();
        let mut info_loops = Vec::new();
        for b in &bounds {
            let Some(be) = self.f.deref(b) else { continue };
            let Some(a) = be.record("FACE_OUTER_BOUND").or_else(|| be.record("FACE_BOUND")) else { continue };
            let outer = be.is("FACE_OUTER_BOUND");
            let forward = a.get(2).and_then(Param::as_bool).unwrap_or(true);
            let Some((points, edges)) = a.get(1).and_then(|l| self.bound_loop(l)) else { continue };
            info_loops.push((edges, outer));
            loops.push(tess::Loop { points, forward });
        }
        // Without a marked outer loop, the widest one is.
        if !info_loops.iter().any(|l| l.1) {
            let widest = loops.iter().enumerate().max_by(|a, b| spread(&a.1.points).total_cmp(&spread(&b.1.points)));
            if let Some(l) = widest.and_then(|(i, _)| info_loops.get_mut(i)) {
                l.1 = true;
            }
        }
        let surface = match surface {
            Some(s) => {
                let read = self.surface(&s, 0);
                if read.is_none() {
                    self.skipped += 1;
                    return None;
                }
                read
            }
            None => loops
                .iter()
                .max_by(|a, b| spread(&a.points).total_cmp(&spread(&b.points)))
                .and_then(|l| tess::fitted_plane(&l.points))
                .map(Rc::new),
        };
        let triangles = surface.as_deref().and_then(|s| tess::face(s, &loops, sense, self.tol));
        if triangles.is_none() {
            self.skipped += 1;
        }
        let middle = info_loops.iter().position(|l| l.1).and_then(|i| loops.get(i)).map(|l| middle(&l.points));
        Some((triangles.unwrap_or_default(), FaceInfo { surface, sense, loops: info_loops, middle }))
    }

    /// The faces of a shell (CLOSED_SHELL, OPEN_SHELL, ORIENTED_CLOSED_SHELL, CONNECTED_FACE_SET).
    fn shell_faces(&self, p: &Param) -> Vec<u32> {
        let Some(e) = self.f.deref(p) else { return Vec::new() };
        if let Some(a) = e.record("ORIENTED_CLOSED_SHELL").or_else(|| e.record("ORIENTED_OPEN_SHELL")) {
            return a.get(2).and_then(|s| self.f.deref(s)).map_or(Vec::new(), |s| {
                s.args.get(1).map_or(Vec::new(), |l| l.as_list().iter().filter_map(Param::as_ref).collect())
            });
        }
        let list = ["CLOSED_SHELL", "OPEN_SHELL", "CONNECTED_FACE_SET"]
            .iter()
            .find_map(|n| e.record(n))
            .and_then(|a| a.get(1));
        list.map_or(Vec::new(), |l| l.as_list().iter().filter_map(Param::as_ref).collect())
    }

    /// The shells of solid or surface model `id` (a shell is its own).
    fn shells(&self, id: u32, e: &Entity) -> Option<Vec<Param>> {
        if let Some(a) = e.record("BREP_WITH_VOIDS") {
            let mut out = vec![a.get(1)?.clone()];
            out.extend(a.get(2).map(|v| v.as_list().to_vec()).unwrap_or_default());
            return Some(out);
        }
        if let Some(a) = e.record("MANIFOLD_SOLID_BREP").or_else(|| e.record("FACETED_BREP")) {
            return Some(vec![a.get(1)?.clone()]);
        }
        if let Some(a) = e.record("SHELL_BASED_SURFACE_MODEL").or_else(|| e.record("FACE_BASED_SURFACE_MODEL")) {
            return Some(a.get(1)?.as_list().to_vec());
        }
        (e.is("CLOSED_SHELL") || e.is("OPEN_SHELL")).then(|| vec![Param::Ref(id)])
    }

    /// The solid `id` tessellated in its own frame, once.
    fn solid(&mut self, id: u32) -> Result<Option<Rc<Solid>>, StepError> {
        if let Some(s) = self.solids.get(&id) {
            return Ok(Some(s.clone()));
        }
        let Some(e) = self.f.get(id) else { return Ok(None) };
        let Some(shells) = self.shells(id, e) else { return Ok(None) };
        let own = self.colors.get(&id).copied();
        let mut solid = Solid { triangles: Vec::new(), ports: Vec::new() };
        for shell in &shells {
            let shell_color = shell.as_ref().and_then(|s| self.colors.get(&s).copied()).or(own);
            let mut faces = Vec::new();
            for face in self.shell_faces(shell) {
                let color = self.colors.get(&face).copied().or(shell_color);
                let Some((triangles, info)) = self.face(face) else { continue };
                self.triangles += triangles.len();
                if self.triangles > crate::skp::MAX_FACES {
                    return Err(StepError::TooLarge);
                }
                solid.triangles.extend(triangles.into_iter().map(|t| (color, t)));
                faces.push(info);
            }
            solid.ports.extend(self.ports(&faces));
        }
        let solid = Rc::new(solid);
        self.solids.insert(id, solid.clone());
        Ok(Some(solid))
    }

    /// Ports of a shell: holes of flat faces bounded by one circle (around
    /// the face's normal) that open into a cylindrical bore of that circle,
    /// the material outside it. Bolt holes are told apart on each face (see [`pick_ports`]).
    fn ports(&mut self, faces: &[FaceInfo]) -> Vec<Port> {
        let mut by_edge: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, f) in faces.iter().enumerate() {
            for e in f.loops.iter().flat_map(|l| &l.0) {
                by_edge.entry(*e).or_default().push(i);
            }
        }
        let mut out = Vec::new();
        for (i, f) in faces.iter().enumerate() {
            let Some(Surface::Plane(plane)) = f.surface.as_deref() else { continue };
            let normal = plane.z * if f.sense { 1.0 } else { -1.0 };
            let mut found: Vec<Port> = Vec::new();
            for (edges, outer) in &f.loops {
                if *outer || edges.is_empty() {
                    continue;
                }
                let circles: Option<Vec<(Frame, f64)>> = edges.iter().map(|e| self.edge_circle(*e)).collect();
                let Some(circles) = circles else { continue };
                let Some(&(c, r)) = circles.first() else { continue };
                let near = |a: f64, b: f64| (a - b).abs() <= 1e-6 * (1.0 + a.abs().max(b.abs()));
                let same = circles.iter().all(|(f, rr)| near(*rr, r) && f.o.distance(c.o) <= 1e-6 * (1.0 + r));
                if !same || c.z.dot(plane.z).abs() < 0.999 {
                    continue;
                }
                // The face on the other side of the hole's edges: a bore around the same axis.
                let bore = edges.iter().all(|e| {
                    by_edge.get(e).into_iter().flatten().filter(|j| **j != i).any(|j| {
                        let Some(other) = faces.get(*j) else { return false };
                        match other.surface.as_deref() {
                            Some(Surface::Cylinder(cf, cr)) => {
                                let off = cf.local(c.o);
                                !other.sense
                                    && near(*cr, r)
                                    && cf.z.dot(c.z).abs() > 0.999
                                    && off.x.hypot(off.y) <= 1e-6 * (1.0 + r)
                            }
                            _ => false,
                        }
                    })
                });
                if bore {
                    found.push(Port { center: c.o, normal, diameter: 2.0 * r });
                }
            }
            out.extend(pick_ports(found, f.middle));
        }
        out
    }

    /// Place geometry item `id` through `at`.
    fn item(&mut self, id: u32, at: DMat4, out: &mut Gathered) -> Result<(), StepError> {
        let Some(solid) = self.solid(id)? else { return Ok(()) };
        out.placed += 1;
        let flip = at.determinant() < 0.0;
        for (c, t) in &solid.triangles {
            let [a, b, c3] = t.map(|p| at.transform_point3(p));
            out.triangles.push((*c, if flip { [a, c3, b] } else { [a, b, c3] }));
        }
        let scale = at.transform_vector3(DVec3::X).length();
        for p in &solid.ports {
            let normal = at.transform_vector3(p.normal).try_normalize().unwrap_or(p.normal);
            out.ports.push(Port { center: at.transform_point3(p.center), normal, diameter: p.diameter * scale });
        }
        Ok(())
    }

    /// Place a group of representations (and what they place) through `at`.
    #[allow(clippy::too_many_arguments)]
    fn group(
        &mut self,
        s: &Structure,
        group: &[u32],
        at: DMat4,
        depth: usize,
        visits: &mut usize,
        path: &mut Vec<usize>,
        out: &mut Gathered,
    ) -> Result<(), StepError> {
        *visits += 1;
        if *visits > MAX_VISITS {
            return Err(StepError::TooLarge);
        }
        let Some(&g) = group.first().and_then(|r| s.group_of.get(r)) else { return Ok(()) };
        if depth > MAX_DEPTH || path.contains(&g) {
            return Ok(());
        }
        path.push(g);
        for rep in group {
            let items: Vec<u32> = self
                .f
                .get(*rep)
                .and_then(rep_args)
                .and_then(|a| a.get(1))
                .map(|l| l.as_list().iter().filter_map(Param::as_ref).collect())
                .unwrap_or_default();
            for item in items {
                self.placed_item(s, item, at, depth, visits, path, out)?;
            }
        }
        let children = s.children.get(&g).cloned().unwrap_or_default();
        for (child, link) in children {
            let local = match link {
                Link::Operator(op) => self.operator(op),
                Link::Items(from, to) => {
                    let from = self.placement(&Param::Ref(from)).map(|f| matrix(&f));
                    let to = self.placement(&Param::Ref(to)).map(|f| matrix(&f));
                    match (from, to) {
                        (Some(from), Some(to)) => Some(to * from.inverse()),
                        _ => None,
                    }
                }
            };
            let Some(local) = local.filter(|m| m.is_finite()) else { continue };
            let members = s.groups.get(child).cloned().unwrap_or_default();
            self.group(s, &members, at * local, depth + 1, visits, path, out)?;
        }
        path.pop();
        Ok(())
    }

    /// A representation item: a solid, or a mapped item placing another representation.
    #[allow(clippy::too_many_arguments)]
    fn placed_item(
        &mut self,
        s: &Structure,
        item: u32,
        at: DMat4,
        depth: usize,
        visits: &mut usize,
        path: &mut Vec<usize>,
        out: &mut Gathered,
    ) -> Result<(), StepError> {
        let Some(e) = self.f.get(item) else { return Ok(()) };
        if let Some(a) = e.record("MAPPED_ITEM") {
            let Some(map) = a.get(1).and_then(|m| self.f.deref(m)).and_then(|m| m.record("REPRESENTATION_MAP")) else {
                return Ok(());
            };
            let origin = map.first().and_then(|o| self.placement(o)).map_or(DMat4::IDENTITY, |f| matrix(&f));
            let target = a.get(2).and_then(|t| {
                let id = t.as_ref()?;
                self.placement(t).map(|f| matrix(&f)).or_else(|| self.operator(id))
            });
            let target = target.unwrap_or(DMat4::IDENTITY);
            let Some(rep) = map.get(1).and_then(Param::as_ref) else { return Ok(()) };
            let Some(&g) = s.group_of.get(&rep) else { return Ok(()) };
            let members = s.groups.get(g).cloned().unwrap_or_default();
            let local = target * origin.inverse();
            if local.is_finite() {
                self.group(s, &members, at * local, depth + 1, visits, path, out)?;
            }
            return Ok(());
        }
        self.item(item, at, out)
    }
}

/// The holes of one face that are ports: a hole in the middle of the face
/// (a pipe end, a flange) leaves out the others; else three or more holes
/// alike on one circle about the middle are bolt holes; of what is left,
/// those at least half as wide as the widest.
fn pick_ports(found: Vec<Port>, middle: Option<(DVec3, f64)>) -> Vec<Port> {
    let mut found = found;
    if let Some((m, size)) = middle {
        let near = |p: &Port| p.center.distance(m) <= 0.02 * size;
        if found.iter().any(near) {
            found.retain(near);
        } else {
            let alike = |a: &Port, b: &Port| {
                (a.diameter - b.diameter).abs() <= 0.01 * a.diameter
                    && (a.center.distance(m) - b.center.distance(m)).abs() <= 0.01 * size
            };
            let bolts: Vec<bool> = found.iter().map(|p| found.iter().filter(|q| alike(p, q)).count() >= 3).collect();
            let mut i = 0;
            found.retain(|_| {
                i += 1;
                bolts.get(i - 1) != Some(&true)
            });
        }
    }
    let widest = found.iter().map(|p| p.diameter).fold(0.0, f64::max);
    found.retain(|p| p.diameter >= widest * 0.5);
    found
}

/// The middle of the box of some points, and its diagonal.
fn middle(points: &[DVec3]) -> (DVec3, f64) {
    let (lo, hi) = points
        .iter()
        .fold((DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    ((lo + hi) / 2.0, (hi - lo).length())
}

/// The diagonal of the box of some points.
fn spread(points: &[DVec3]) -> f64 {
    let (lo, hi) = points
        .iter()
        .fold((DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    if lo.is_finite() && hi.is_finite() { (hi - lo).length() } else { 0.0 }
}
