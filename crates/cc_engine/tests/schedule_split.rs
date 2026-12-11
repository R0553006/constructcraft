//! Schedules on sheets (#576): a bending schedule's rows are as tall as
//! their sketch (a straight bar's compact) or as `row_height` says, and a
//! schedule's viewport splits it into columns side by side.

use cc_core::{ViewId, ViewKind};
use cc_engine::{ErrorCode, Session};
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn fails(s: &mut Session, name: &str, args: Value) -> ErrorCode {
    s.execute(name, args).map(|v| panic!("{name} should fail, gave {v}")).unwrap_err().code
}

fn id(v: &Value) -> u64 {
    v["id"].as_u64().unwrap_or_else(|| panic!("no id in {v}"))
}

/// Two reinforced beams: straight bars and stirrups.
fn beams(s: &mut Session) {
    for y in [0.0, 3.0] {
        run(s, "beam_create", json!({"start": [0.0, y], "end": [5.0, y], "top_offset": 3.0}));
    }
    run(s, "rebar_typical", json!({}));
}

fn row_height(s: &Session, view: u64) -> Option<f64> {
    match s.project().view(ViewId(view)).map(|v| &v.kind) {
        Some(ViewKind::Schedule { def, .. }) => def.bending.as_ref().and_then(|b| b.row_height),
        _ => panic!("not a schedule"),
    }
}

/// The height of a schedule's drawing on paper, millimeters (it is drawn at 1:1).
fn drawn_height(s: &mut Session, view: u64) -> f64 {
    let (lo, hi) = s.drawing(ViewId(view)).unwrap().bounds().unwrap();
    (hi.y - lo.y) * 1000.0
}

#[test]
fn bending_rows_take_the_height_of_their_sketch_or_the_one_given() {
    let mut s = Session::default();
    beams(&mut s);
    let auto = id(&run(&mut s, "bending_schedule_create", json!({})));
    let fixed = id(&run(&mut s, "bending_schedule_create", json!({"row_height": 16})));
    assert_eq!(row_height(&s, auto), None);
    assert_eq!(row_height(&s, fixed), Some(16.0));
    // Straight bars' rows are compact: the automatic table is shorter than
    // one with every sketched row as tall as a stirrup's used to be.
    let (a, f) = (drawn_height(&mut s, auto), drawn_height(&mut s, fixed));
    assert!(a < f - 10.0, "{a} {f}");

    // Changed by `schedule_set`, undone, cleared with null.
    let out = run(&mut s, "schedule_set", json!({"view": auto, "bending": {"row_height": 10}}));
    assert_eq!(out["bending"]["row_height"], json!(10.0));
    assert_eq!(row_height(&s, auto), Some(10.0));
    run(&mut s, "undo", json!({}));
    assert_eq!(row_height(&s, auto), None);
    run(&mut s, "schedule_set", json!({"view": fixed, "bending": {"row_height": null}}));
    assert_eq!(row_height(&s, fixed), None);
    assert!((drawn_height(&mut s, fixed) - a).abs() < 1e-6);

    // Out of range, unknown or not a bending schedule: refused.
    for bad in [json!({"row_height": 1}), json!({"row_height": 100}), json!({"rows": 1}), json!(3)] {
        assert_eq!(fails(&mut s, "schedule_set", json!({"view": auto, "bending": bad})), ErrorCode::InvalidArguments);
    }
    assert_eq!(fails(&mut s, "bending_schedule_create", json!({"row_height": 0})), ErrorCode::InvalidArguments);
    let plain = id(&run(&mut s, "view_create", json!({"kind": "schedule", "category": "rebar"})));
    let args = json!({"view": plain, "bending": {"row_height": 10}});
    assert_eq!(fails(&mut s, "schedule_set", args), ErrorCode::InvalidArguments);
    let args = json!({"view": auto, "params": {"def": {"bending": {"row_height": -4}}}});
    assert_eq!(fails(&mut s, "view_set", args), ErrorCode::InvalidArguments);
}

#[test]
fn crafted_row_heights_are_repaired() {
    let mut s = Session::default();
    let view = id(&run(&mut s, "bending_schedule_create", json!({"row_height": 12})));
    let text = cc_core::to_ron(s.project()).unwrap();
    for bad in ["-3.0", "1000.0", "inf", "NaN"] {
        let crafted = text.replace("row_height: Some(12.0)", &format!("row_height: Some({bad})"));
        assert_ne!(crafted, text);
        let (q, repairs) = cc_core::from_ron_with_repairs(&crafted).unwrap();
        assert!(repairs >= 1, "{bad}");
        let Some(ViewKind::Schedule { def, .. }) = q.view(ViewId(view)).map(|v| &v.kind) else { panic!() };
        assert_eq!(def.bending.as_ref().unwrap().row_height, None, "{bad}");
    }
    // A schedule without a height writes none (older files read the same).
    run(&mut s, "bending_schedule_create", json!({}));
    assert_eq!(cc_core::to_ron(s.project()).unwrap().matches("row_height").count(), 1);
}
