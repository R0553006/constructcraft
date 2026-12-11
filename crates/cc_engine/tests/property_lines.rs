//! Property lines (issue #566): lot boundaries sketched or entered as a
//! table of distances and bearings from true north, with their area,
//! perimeter and misclosure.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{Category, ElementId, ElementKind, LinePattern, ScheduleField};
use cc_engine::{ErrorCode, Session};
use cc_views::Prim;
use serde_json::{Value, json};
use std::f64::consts::PI;

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn fails(s: &mut Session, name: &str, args: Value) -> ErrorCode {
    s.execute(name, args).map(|v| panic!("{name} should fail, gave {v}")).unwrap_err().code
}

fn id(v: &Value) -> u64 {
    v["id"].as_u64().unwrap_or_else(|| panic!("no id in {v}"))
}

fn near(v: &Value, expected: f64) -> bool {
    v.as_f64().is_some_and(|x| (x - expected).abs() < 1e-6)
}

/// A 30 × 20 m lot entered from its south-west corner, clockwise.
fn rectangle() -> Value {
    json!([
        {"distance": 30, "bearing": "N 0°00'00\" E"},
        {"distance": 20, "bearing": "N 90 E"},
        {"distance": 30, "bearing": "S0E"},
        {"distance": 20, "bearing": 270},
    ])
}

#[test]
fn a_table_makes_a_closed_lot_with_its_area() {
    let mut s = Session::default();
    assert!(s.project().default_type(Category::PropertyLine).is_none(), "the template has none");
    let depth = s.doc.undo_depth();
    let line = run(&mut s, "property_line_create", json!({"start": [2, 3], "courses": rectangle()}));
    assert_eq!(s.doc.undo_depth(), depth + 1, "the type comes in the same step");
    assert_eq!(line["category"], "propertyline");
    let report = &line["derived"]["property_line"];
    assert_eq!(report["closed"], true);
    assert!(near(&report["area"], 600.0), "{report}");
    assert!(near(&report["perimeter"], 100.0));
    assert!(near(&report["misclosure"]["distance"], 0.0));
    assert_eq!(report["misclosure"]["bearing"], Value::Null);
    assert_eq!(report["courses"][1]["bearing"], "N 90°00'00\" E");
    assert_eq!(report["courses"][2]["bearing"], "S 0°00'00\" E");
    assert_eq!(report["start"], json!([2.0, 3.0]));
    // property_line_get reads the same.
    let got = run(&mut s, "property_line_get", json!({"id": id(&line)}));
    assert_eq!(got["area"], report["area"]);
    assert_eq!(got["courses"].as_array().unwrap().len(), 4);
    run(&mut s, "undo", json!({}));
    assert!(s.project().elements_of(Category::PropertyLine).next().is_none());
    assert!(s.project().default_type(Category::PropertyLine).is_none());
}

#[test]
fn a_traverse_that_does_not_close_shows_its_misclosure() {
    let mut s = Session::default();
    let mut courses = rectangle();
    courses[3]["distance"] = json!(19.75);
    let line = run(&mut s, "property_line_create", json!({"courses": courses}));
    let report = &line["derived"]["property_line"];
    assert_eq!(report["closed"], false);
    assert_eq!(report["area"], Value::Null);
    assert!(near(&report["misclosure"]["distance"], 0.25));
    // From the end back to the start: due west.
    assert_eq!(report["misclosure"]["bearing"], "S 90°00'00\" W");
    assert!(near(&report["misclosure"]["precision"], 99.75 / 0.25));
    // Kept as entered: the last course is still 19.75 m.
    assert!(near(&report["courses"][3]["distance"], 19.75));
    // Correcting the last course closes it.
    let fixed = run(&mut s, "property_line_set", json!({"id": id(&line), "courses": rectangle()}));
    assert_eq!(fixed["closed"], true);
    assert!(near(&fixed["area"], 600.0));
}

#[test]
fn bearings_are_measured_from_true_north() {
    let mut s = Session::default();
    run(&mut s, "site_set", json!({"latitude": -23.5, "longitude": -46.6, "true_north": 30}));
    // Due north on true north runs 30° to the left of the project's +Y.
    let line = run(&mut s, "property_line_create", json!({"courses": [{"distance": 10, "bearing": "N 0 E"}]}));
    let end = &line["derived"]["property_line"]["end"];
    let t = 30f64.to_radians();
    assert!(near(&end[0], -10.0 * t.sin()) && near(&end[1], 10.0 * t.cos()), "{end}");
    assert_eq!(line["derived"]["property_line"]["courses"][0]["bearing"], "N 0°00'00\" E");
    // The line keeps its place when true north changes; its bearing follows.
    run(&mut s, "site_set", json!({"true_north": 0}));
    let got = run(&mut s, "property_line_get", json!({"id": id(&line)}));
    assert_eq!(got["courses"][0]["bearing"], "N 30°00'00\" W");
    assert!(near(&got["end"][0], -10.0 * t.sin()));
}

#[test]
fn curves_have_their_exact_area() {
    let mut s = Session::default();
    // A 20 × 20 square whose south side is a half circle bulging out of it.
    let courses = json!([
        {"distance": 20, "bearing": "N 0 E"},
        {"distance": 20, "bearing": "N 90 E"},
        {"distance": 20, "bearing": "S 0 E"},
        {"distance": 20, "bearing": "S 90 W", "radius": 10, "turn": "right"},
    ]);
    let line = run(&mut s, "property_line_create", json!({"courses": courses}));
    let report = &line["derived"]["property_line"];
    assert!(near(&report["area"], 400.0 + PI * 50.0), "{report}");
    assert!(near(&report["perimeter"], 60.0 + PI * 10.0));
    assert_eq!(report["courses"][3]["turn"], "right");
    assert!(near(&report["courses"][3]["radius"], 10.0));
    assert!(near(&report["courses"][3]["length"], PI * 10.0));
}

#[test]
fn a_sketched_line_may_be_open_and_edited_again() {
    let mut s = Session::default();
    let curves = json!([
        {"kind": "line", "start": [0, 0], "end": [15, 0]},
        {"kind": "arc", "start": [15, 0], "end": [15, 10], "through": [20, 5]},
    ]);
    let line = run(&mut s, "property_line_create", json!({"curves": curves}));
    let report = &line["derived"]["property_line"];
    assert_eq!(report["closed"], false);
    assert_eq!(report["courses"].as_array().unwrap().len(), 2);
    assert!(near(&report["courses"][1]["radius"], 5.0));
    assert_eq!(report["courses"][1]["turn"], "left");
    // sketch_get gives the segments back; sketch_set closes the line.
    let sketch = run(&mut s, "sketch_get", json!({"id": id(&line)}));
    assert_eq!(sketch["curves"].as_array().unwrap().len(), 2);
    let rect = json!([{"kind": "rectangle", "corner": [0, 0], "opposite": [15, 10]}]);
    run(&mut s, "sketch_set", json!({"id": id(&line), "curves": rect}));
    let got = run(&mut s, "property_line_get", json!({"id": id(&line)}));
    assert_eq!(got["closed"], true);
    assert!(near(&got["area"], 150.0));
    // Moving by its start, and hiding its labels.
    let moved = run(&mut s, "property_line_set", json!({"id": id(&line), "start": [100, 50], "labels": false}));
    assert_eq!(moved["start"], json!([100.0, 50.0]));
    assert_eq!(moved["labels"], false);
    assert!(near(&moved["area"], 150.0));
}

#[test]
fn a_sketched_arc_longer_than_a_half_circle_survives_its_table() {
    let mut s = Session::default();
    // Three quarters of a circle of radius 5 about (0, 5), from (0, 0) to (-5, 5) through (5, 5).
    let curves = json!([
        {"kind": "arc", "start": [0, 0], "end": [-5, 5], "through": [5, 5]},
        {"kind": "line", "start": [-5, 5], "end": [0, 0]},
    ]);
    let line = run(&mut s, "property_line_create", json!({"curves": curves}));
    let report = line["derived"]["property_line"].clone();
    assert_eq!(report["courses"][0]["long"], true, "{report}");
    let area = 0.75 * PI * 25.0 + 12.5;
    assert!(near(&report["area"], area), "{report}");
    // The courses read back go in again as they came (azimuth and length are
    // read-only), and the long arc stays long.
    let courses = report["courses"].clone();
    let set = run(&mut s, "property_line_set", json!({"id": id(&line), "start": report["start"], "courses": courses}));
    assert!(near(&set["area"], area), "{set}");
    assert!(near(&set["misclosure"]["distance"], 0.0), "{set}");
}

#[test]
fn bad_input_is_refused() {
    let mut s = Session::default();
    let bad = |bearing: Value| json!({"courses": [{"distance": 10, "bearing": bearing}]});
    for b in [json!("N 95 E"), json!("north-east"), json!(""), json!("N 45 60 E"), json!("N 45 E 30")] {
        let code = fails(&mut s, "property_line_create", bad(b.clone()));
        assert_eq!(code, ErrorCode::InvalidArguments, "{b}");
    }
    let cases = [
        json!({}),
        json!({"courses": []}),
        json!({"courses": [{"distance": -1, "bearing": 0}]}),
        json!({"courses": [{"distance": 10, "bearing": 0, "radius": 2}]}),
        json!({"courses": [{"distance": 10, "bearing": 0, "turn": "left"}]}),
        json!({"courses": [{"distance": 10, "bearing": 0, "long": true}]}),
        json!({"courses": [{"distance": 10, "bearing": 0}], "curves": [{"kind": "line", "start": [0, 0], "end": [1, 0]}]}),
        json!({"curves": [{"kind": "circle", "center": [0, 0], "radius": 3}]}),
        json!({"curves": [
            {"kind": "line", "start": [0, 0], "end": [1, 0]},
            {"kind": "line", "start": [5, 5], "end": [6, 5]},
        ]}),
    ];
    for c in cases {
        assert_eq!(fails(&mut s, "property_line_create", c.clone()), ErrorCode::InvalidArguments, "{c}");
    }
    assert!(s.project().elements_of(Category::PropertyLine).next().is_none());
    assert_eq!(fails(&mut s, "property_line_get", json!({"id": 999_999})), ErrorCode::NotFound);
}

#[test]
fn plans_draw_the_line_with_its_bearings_and_schedules_list_it() {
    let mut s = Session::default();
    let line = id(&run(&mut s, "property_line_create", json!({"courses": rectangle()})));
    let plan = s
        .project()
        .views
        .values()
        .find(|v| matches!(v.kind, cc_core::ViewKind::FloorPlan { .. }))
        .map(|v| v.id)
        .unwrap();
    let d = s.drawing(plan).unwrap();
    let mine = |p: &&Prim| p.element() == Some(ElementId(line));
    let lines: Vec<&Prim> = d.prims.iter().filter(mine).filter(|p| matches!(p, Prim::Line { .. })).collect();
    assert_eq!(lines.len(), 4);
    assert!(
        lines
            .iter()
            .all(|p| matches!(p, Prim::Line { pen: Some(pen), .. } if pen.pattern == Some(LinePattern::DashDotDot)))
    );
    let texts: Vec<String> = d
        .prims
        .iter()
        .filter(mine)
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t == "N 90°00'00\" E"), "{texts:?}");
    assert_eq!(texts.len(), 8);
    run(&mut s, "property_line_set", json!({"id": line, "labels": false}));
    let d = s.drawing(plan).unwrap();
    assert!(!d.prims.iter().filter(mine).any(|p| matches!(p, Prim::Text { .. })));
    // Schedules: area, perimeter and misclosure.
    let (p, geom) = s.project_and_geometry();
    let e = p.element(ElementId(line)).unwrap();
    let number = |f| cc_views::field_value(p, geom, e, f).and_then(|(_, n)| n);
    assert!((number(ScheduleField::Area).unwrap() - 600.0).abs() < 1e-6);
    assert!((number(ScheduleField::Perimeter).unwrap() - 100.0).abs() < 1e-6);
    assert!(number(ScheduleField::Misclosure).unwrap().abs() < 1e-9);
    let view = run(&mut s, "view_create", json!({"kind": "schedule", "category": "propertyline"}));
    let table = run(&mut s, "schedule_table", json!({"view": view["id"]}));
    assert_eq!(table["rows"].as_array().unwrap().len(), 1);
}

#[test]
fn moving_and_mirroring_keep_the_lot() {
    let mut s = Session::default();
    let line = id(&run(&mut s, "property_line_create", json!({"courses": rectangle()})));
    run(&mut s, "elements_move", json!({"ids": [line], "delta": [5, 5]}));
    let got = run(&mut s, "property_line_get", json!({"id": line}));
    assert_eq!(got["start"], json!([5.0, 5.0]));
    assert!(near(&got["area"], 600.0));
    run(&mut s, "elements_mirror", json!({"ids": [line], "axis": [[0.0, 0.0], [0.0, 1.0]], "copy": false}));
    let got = run(&mut s, "property_line_get", json!({"id": line}));
    assert!(near(&got["area"], 600.0));
    assert!(near(&got["start"][0], -5.0));
    run(&mut s, "elements_copy", json!({"ids": [line], "delta": [50, 0]}));
    assert_eq!(s.project().elements_of(Category::PropertyLine).count(), 2);
}

#[test]
fn repair_drops_a_crafted_bad_line() {
    let mut s = Session::default();
    let good = id(&run(&mut s, "property_line_create", json!({"courses": rectangle()})));
    let bad = id(&run(&mut s, "property_line_create", json!({"courses": rectangle()})));
    let long = id(&run(&mut s, "property_line_create", json!({"courses": rectangle()})));
    let mut p = s.project().clone();
    if let Some(ElementKind::PropertyLine(l)) = p.elements.get_mut(&ElementId(bad)).map(|e| &mut e.kind) {
        l.vertices[1].point.x = f64::NAN;
    }
    if let Some(ElementKind::PropertyLine(l)) = p.elements.get_mut(&ElementId(long)).map(|e| &mut e.kind) {
        let v = l.vertices[1];
        let many = cc_core::property_line::MAX_SEGMENTS + 5;
        l.vertices =
            (0..many).map(|i| cc_core::property_line::Vertex { point: v.point * i as f64, bulge: 0.0 }).collect();
    }
    assert!(p.repair() >= 2);
    assert!(p.element(ElementId(good)).is_some());
    assert!(p.element(ElementId(bad)).is_none());
    assert!(p.element(ElementId(long)).is_none());
    // Saved and reopened, a good line is kept as it was.
    let text = cc_core::to_ron(&p).unwrap();
    let (q, repairs) = cc_core::from_ron_with_repairs(&text).unwrap();
    assert_eq!(repairs, 0);
    assert_eq!(q.element(ElementId(good)).map(|e| &e.kind), p.element(ElementId(good)).map(|e| &e.kind));
}
