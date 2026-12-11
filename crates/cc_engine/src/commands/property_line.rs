//! Property lines: the boundaries of lots on the site, sketched or entered
//! as a table of courses (see `cc_core::property_line`).

use super::sketch::CurveArg;
use super::{add_element, created, edit};
use crate::error::{EngineError, Result};
use crate::refs::{self, Point, Ref, point};
use crate::registry::{Command, CommandKind};
use crate::session::Session;
use crate::t;
use cc_core::bearing;
use cc_core::property_line::{Course, CourseArc, PropertyLine, Turn, true_north};
use cc_core::{Category, ElementId, ElementKind, ElementType, ElementTypeId, Project, TypeData};
use glam::DVec2;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// A bearing: a quadrant bearing or an azimuth.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Clone, PartialEq)]
#[serde(untagged)]
pub enum BearingArg {
    /// Azimuth in degrees, clockwise from north.
    Azimuth(f64),
    /// A quadrant bearing (`N 45°30'00" E`, `S 12 15 30 W`, `N45.5E`) or an
    /// azimuth as text (`225°30'`).
    Text(String),
}

impl BearingArg {
    fn azimuth(&self) -> std::result::Result<f64, bearing::BearingError> {
        match self {
            BearingArg::Azimuth(a) => bearing::normalize(*a).ok_or(bearing::BearingError::Syntax),
            BearingArg::Text(s) => bearing::parse(s),
        }
    }
}

/// Which way a curve turns, seen travelling along the line.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum TurnArg {
    /// Counter-clockwise.
    Left,
    /// Clockwise.
    #[default]
    Right,
}

/// A course of a traverse: a distance on a bearing, straight or curved.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CourseArg {
    /// Length of the course, meters; of its chord, for a curve.
    pub distance: f64,
    /// Bearing from true north (Site Location; the project's north without
    /// a site): a quadrant bearing such as `"N 45°30'00\" E"`, `"S 12 15 30 W"`
    /// or `"N45.5E"`, or an azimuth in degrees clockwise from north (`45.5`,
    /// `"225°30'"`). For a curve, the bearing of its chord.
    pub bearing: BearingArg,
    /// Radius of a curve, meters (the shorter arc between the course's
    /// ends, at least half the distance); none for a straight course.
    #[serde(default)]
    pub radius: Option<f64>,
    /// The way a curve turns, seen along the line: `left` or `right` (default).
    #[serde(default)]
    pub turn: Option<TurnArg>,
    /// A curve longer than a half circle: the longer of the two arcs of
    /// `radius` between the course's ends (default false, the shorter).
    #[serde(default)]
    pub long: Option<bool>,
    /// Given back by `property_line_get` (azimuth in degrees); ignored here,
    /// `bearing` gives the direction, so a course read can be sent back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub azimuth: Option<f64>,
    /// Given back by `property_line_get` (length along a curve, meters);
    /// ignored here, `distance` is the chord.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
}

/// The courses of `args`, numbered from 1 in errors.
fn courses(args: &[CourseArg]) -> Result<Vec<Course>> {
    args.iter()
        .enumerate()
        .map(|(i, c)| {
            let azimuth = c.bearing.azimuth().map_err(|e| EngineError::invalid(format!("course {}: {e}", i + 1)))?;
            if c.radius.is_none() && (c.turn.is_some() || c.long.is_some()) {
                return Err(EngineError::invalid(format!("course {}: turn and long go with a radius", i + 1)));
            }
            let turn = match c.turn.unwrap_or_default() {
                TurnArg::Left => Turn::Left,
                TurnArg::Right => Turn::Right,
            };
            let long = c.long.unwrap_or(false);
            Ok(Course { distance: c.distance, azimuth, arc: c.radius.map(|radius| CourseArc { radius, turn, long }) })
        })
        .collect()
}

/// The line drawn with `curves`, or entered as `courses` from `start`.
fn made(
    p: &Project,
    curves: Option<&[CurveArg]>,
    start: Option<Point>,
    table: Option<&[CourseArg]>,
    current: Option<&PropertyLine>,
) -> Result<Option<PropertyLine>> {
    let invalid = |e: cc_core::property_line::TraverseError| EngineError::invalid(e.to_string());
    match (curves, table) {
        (Some(_), Some(_)) => Err(EngineError::invalid("give curves or courses, not both")),
        (Some(_), None) if start.is_some() => Err(EngineError::invalid("start goes with courses, not curves")),
        (Some(curves), None) => {
            let sketch = super::sketch::sketch_of(curves)?;
            PropertyLine::from_curves(&sketch.curves).map(Some).map_err(invalid)
        }
        (None, Some(table)) => {
            let start = match start {
                Some(s) => point(s)?,
                None => current.map_or(DVec2::ZERO, |l| l.start()),
            };
            PropertyLine::from_courses(start, &courses(table)?, true_north(p)).map(Some).map_err(invalid)
        }
        (None, None) => match (start, current) {
            // Only a new start: the line moves there.
            (Some(s), Some(line)) => {
                let mut moved = line.clone();
                moved.translate(point(s)? - line.start());
                Ok(Some(moved))
            }
            (Some(_), None) => Err(EngineError::invalid("give courses with the start")),
            (None, _) => Ok(None),
        },
    }
}

/// Create a property line, the boundary of a lot on the site: either drawn
/// with `curves` (lines and arcs chained end to end, open or closed), or
/// entered as a table of `courses` from `start`, each a distance on a
/// bearing measured from true north (as Site Location sets it; the
/// project's north without a site), a curve by its chord's bearing and
/// distance, its radius and turn. The line keeps its place in plan. A
/// traverse is kept as entered: when its end does not come back to its
/// start the answer's `property_line.misclosure` gives the gap (distance,
/// bearing from the end back to the start, precision 1:N) and plans draw
/// it open; it is closed, with an area, when the gap is at most 0.01 m.
/// Plans of its level draw it in a dash-dot-dot line with each segment's
/// bearing and distance. A project without a property line type gets one.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct PropertyLineCreate {
    /// The line drawn with curves (lines and arcs; rectangles and polygons as lines); or `courses`.
    #[serde(default)]
    pub curves: Option<Vec<CurveArg>>,
    /// Where the first course starts `[x, y]` (default `[0, 0]`).
    #[serde(default)]
    pub start: Option<Point>,
    /// The table of courses, in order; or `curves`.
    #[serde(default)]
    pub courses: Option<Vec<CourseArg>>,
    /// Level id or name (default: the lowest level).
    #[serde(default)]
    pub level: Option<Ref>,
    /// Write each segment's bearing and distance along it in plans (default true).
    #[serde(default)]
    pub labels: Option<bool>,
}

impl Command for PropertyLineCreate {
    const NAME: &'static str = "property_line_create";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let p = s.project();
        if self.curves.is_none() && self.courses.is_none() {
            return Err(EngineError::invalid("give curves or courses"));
        }
        let Some(mut line) = made(p, self.curves.as_deref(), self.start, self.courses.as_deref(), None)? else {
            return Err(EngineError::invalid("give curves or courses"));
        };
        if let Some(labels) = self.labels {
            line.labels = labels;
        }
        let level = refs::level_or_first(p, self.level.as_ref())?;
        let existing = p.default_type(Category::PropertyLine);
        let id = edit(s, t!("tx-create-property-line"), |e| {
            let type_id = match existing {
                Some(t) => t,
                None => add_type(e, t!("tpl-type-property-line")),
            };
            Ok(add_element(e, level, type_id, ElementKind::PropertyLine(line)))
        })?;
        Ok(created(s, id))
    }
}

fn add_type(e: &mut cc_core::EditCtx, name: String) -> ElementTypeId {
    let id = ElementTypeId(e.alloc_id());
    e.add_type(ElementType {
        id,
        name,
        data: TypeData::PropertyLine {},
        info: Default::default(),
        uid: Default::default(),
    })
}

/// Create a property line type (they have no parameters; the type groups
/// lines in schedules). `property_line_create` makes one when the project
/// has none.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct PropertyLineTypeCreate {
    /// Type name (default: the template's property line name).
    #[serde(default)]
    pub name: Option<String>,
}

impl Command for PropertyLineTypeCreate {
    const NAME: &'static str = "property_line_type_create";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let name = self.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| t!("tpl-type-property-line"));
        let id = edit(s, t!("tx-create-property-line-type"), |e| Ok(add_type(e, name)))?;
        Ok(json!({ "id": id.0 }))
    }
}

/// Change a property line: redraw it with `curves`, or enter its table of
/// `courses` again (from `start`, else from its current start); `start`
/// alone moves it; `labels` shows or hides its bearings and distances in
/// plans. One undo step. The answer is the line as `property_line_get` reads it.
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct PropertyLineSet {
    /// Property line element id.
    pub id: u64,
    /// The line drawn with curves (lines and arcs); or `courses`.
    #[serde(default)]
    pub curves: Option<Vec<CurveArg>>,
    /// New start `[x, y]`: of the courses given, or where the line moves.
    #[serde(default)]
    pub start: Option<Point>,
    /// The table of courses, replacing the line's segments.
    #[serde(default)]
    pub courses: Option<Vec<CourseArg>>,
    /// Write each segment's bearing and distance along it in plans.
    #[serde(default)]
    pub labels: Option<bool>,
}

fn line_of(p: &Project, id: ElementId) -> Result<&PropertyLine> {
    match p.element(id).map(|e| &e.kind) {
        Some(ElementKind::PropertyLine(l)) => Ok(l),
        _ => Err(EngineError::not_found("property line")),
    }
}

impl Command for PropertyLineSet {
    const NAME: &'static str = "property_line_set";
    const KIND: CommandKind = CommandKind::Edit;
    fn run(self, s: &mut Session) -> Result<Value> {
        let id = ElementId(self.id);
        let p = s.project();
        let current = line_of(p, id)?;
        let mut line = made(p, self.curves.as_deref(), self.start, self.courses.as_deref(), Some(current))?
            .unwrap_or_else(|| current.clone());
        line.labels = self.labels.unwrap_or(current.labels);
        if line != *current {
            edit(s, t!("tx-edit-property-line"), |e| {
                if let Some(ElementKind::PropertyLine(l)) = e.element_mut(id).map(|el| &mut el.kind) {
                    *l = line;
                }
                Ok(())
            })?;
        }
        get(s.project(), id)
    }
}

/// Read a property line as a surveyor's table: its `start`, each course
/// (`distance` and `bearing` of the chord, `azimuth` in degrees, `length`
/// along it, a curve's `radius` and `turn`), the bearings from `true_north`
/// (degrees counter-clockwise from the project's north); whether it is
/// `closed`, its `area` (closed only), `perimeter`, and `misclosure`: the
/// gap from its end back to its start (`distance`, `bearing`, `azimuth`,
/// `precision` as perimeter over the gap, 1:N).
#[derive(Debug, Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct PropertyLineGet {
    /// Property line element id.
    pub id: u64,
}

impl Command for PropertyLineGet {
    const NAME: &'static str = "property_line_get";
    const KIND: CommandKind = CommandKind::Query;
    fn run(self, s: &mut Session) -> Result<Value> {
        get(s.project(), ElementId(self.id))
    }
}

fn get(p: &Project, id: ElementId) -> Result<Value> {
    let mut out = report(p, line_of(p, id)?);
    if let Some(map) = out.as_object_mut() {
        map.insert("id".into(), json!(id.0));
    }
    Ok(out)
}

/// The figures of a property line, as `property_line_get` and `element_get`
/// (`derived.property_line`) give them.
pub(crate) fn report(p: &Project, line: &PropertyLine) -> Value {
    let north = true_north(p);
    let courses: Vec<Value> = line
        .legs(north)
        .iter()
        .map(|l| {
            let mut c = json!({
                "distance": l.course.distance,
                "bearing": bearing::format_quadrant(l.course.azimuth),
                "azimuth": l.course.azimuth,
                "length": l.length,
            });
            if let (Some(arc), Some(map)) = (l.course.arc, c.as_object_mut()) {
                map.insert("radius".into(), json!(arc.radius));
                map.insert("turn".into(), json!(if arc.turn == Turn::Left { "left" } else { "right" }));
                if arc.long {
                    map.insert("long".into(), json!(true));
                }
            }
            c
        })
        .collect();
    let closure = line.closure(north);
    json!({
        "start": line.start().to_array(),
        "end": line.end().to_array(),
        "true_north": north,
        "courses": courses,
        "closed": closure.closed,
        "area": line.area(),
        "perimeter": line.perimeter(),
        "misclosure": {
            "distance": closure.distance,
            "bearing": closure.azimuth.map(bearing::format_quadrant),
            "azimuth": closure.azimuth,
            "precision": closure.precision,
        },
        "labels": line.labels,
    })
}
