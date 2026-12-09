//! Interactive components (issue #637): pieces shown by a condition, actions
//! that a click runs on a placed component, and the options of a parameter
//! (its group, whether it is hidden, the range of its value).

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::ElementId;
use cc_engine::{ErrorCode, Session};
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn fails(s: &mut Session, name: &str, args: Value) -> ErrorCode {
    s.execute(name, args).map(|v| panic!("{name} should fail, gave {v}")).unwrap_err().code
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

/// A cabinet 0.6 m wide: a body, and a drawer front that slides out by `Out`.
fn cabinet(s: &mut Session) -> Value {
    let def = json!({
        "params": [{"name": "Width", "value": 0.6}, {"name": "Out", "value": 0.0, "instance": true}],
        "items": [
            {"name": "Body", "shape": {"Box": {
                "x": "-Width/2", "y": "0", "z": "0", "width": "Width", "depth": "0.5", "height": "0.8"
            }}},
            {"name": "Drawer", "shape": {"Box": {
                "x": "-Width/2", "y": "-0.02 - Out", "z": "0.5", "width": "Width", "depth": "0.02", "height": "0.2"
            }}}
        ]
    });
    run(s, "component_create", json!({"name": "Cabinet", "def": def}))
}

/// The lowest y of the solids of element `id` (the front of the cabinet faces -y).
fn front(s: &mut Session, id: u64) -> f64 {
    let g = s.geometry();
    g.solids
        .iter()
        .filter(|x| x.element == ElementId(id))
        .flat_map(|x| x.faces.iter().flat_map(|f| f.verts.iter().map(|p| p.y)))
        .fold(f64::INFINITY, f64::min)
}

fn pieces(s: &mut Session, id: u64) -> usize {
    s.geometry().solids.iter().filter(|x| x.element == ElementId(id)).count()
}

fn value(s: &mut Session, element: u64, name: &str) -> Value {
    let got = run(s, "component_params_get", json!({"elements": [element]}));
    let params = got["params"].as_array().unwrap();
    params.iter().find(|p| p["name"] == name).unwrap_or_else(|| panic!("no {name} in {got}"))["value"].clone()
}

#[test]
fn a_click_steps_a_placed_component_through_its_states() {
    let mut s = Session::default();
    let ty = cabinet(&mut s)["id"].clone();
    let a = f(&run(&mut s, "component_place", json!({"type": ty, "position": [0, 0]}))["id"]) as u64;
    let b = f(&run(&mut s, "component_place", json!({"type": ty, "position": [2, 0]}))["id"]) as u64;
    // No action yet: a click has nothing to do.
    assert_eq!(fails(&mut s, "component_interact", json!({"element": a})), ErrorCode::Rejected);
    // The drawer slides out in two steps and back.
    run(
        &mut s,
        "component_action_add",
        json!({"type": ty, "name": "Slide", "label": "Open the drawer", "param": "Out", "values": [0.0, 0.2, 0.4]}),
    );
    let got = run(&mut s, "component_params_get", json!({"elements": [a]}));
    assert_eq!(got["actions"][0]["label"], "Open the drawer");
    assert_eq!(run(&mut s, "component_get", json!({"type": ty}))["def"]["actions"][0]["param"], "Out");
    let closed = front(&mut s, a);
    let depth = s.doc.undo_depth();
    let out = run(&mut s, "component_interact", json!({"element": a}));
    assert_eq!((out["action"].clone(), out["param"].clone(), f(&out["value"])), (json!("Slide"), json!("Out"), 0.2));
    assert_eq!(s.doc.undo_depth(), depth + 1, "one undo step");
    assert!((front(&mut s, a) - (closed - 0.2)).abs() < 1e-9);
    // Only the element clicked changes: the other cabinet and the type stay shut.
    assert!((front(&mut s, b) - closed).abs() < 1e-9);
    assert_eq!(run(&mut s, "component_get", json!({"type": ty}))["types"][0]["values"]["Out"], 0.0);
    // On through the values, and round to the first again.
    assert_eq!(f(&run(&mut s, "component_interact", json!({"element": a, "action": "Slide"}))["value"]), 0.4);
    assert_eq!(f(&run(&mut s, "component_interact", json!({"element": a}))["value"]), 0.0);
    assert!((front(&mut s, a) - closed).abs() < 1e-9);
    // From a value typed in between, the click goes on from the nearest.
    run(&mut s, "component_params_set", json!({"elements": [a], "name": "Out", "value": 0.17}));
    assert_eq!(f(&run(&mut s, "component_interact", json!({"element": a}))["value"]), 0.4);
    s.doc.undo();
    assert_eq!(f(&value(&mut s, a, "Out")), 0.17);

    // What an action needs: a name of its own, an instance parameter, values to step through.
    for bad in [
        json!({"type": ty, "name": "Slide", "param": "Out", "values": [0, 1]}),
        json!({"type": ty, "name": "", "param": "Out", "values": [0, 1]}),
        json!({"type": ty, "name": "Widen", "param": "Width", "values": [0.6, 0.9]}),
        json!({"type": ty, "name": "Other", "param": "Nothing", "values": [0, 1]}),
        json!({"type": ty, "name": "One", "param": "Out", "values": [0.1]}),
    ] {
        assert_eq!(fails(&mut s, "component_action_add", bad.clone()), ErrorCode::InvalidArguments, "{bad}");
    }
    assert_eq!(fails(&mut s, "component_interact", json!({"element": a, "action": "Nope"})), ErrorCode::NotFound);
    // Renaming the parameter keeps the action on it; a parameter an action uses cannot go.
    run(&mut s, "component_param_set", json!({"type": ty, "name": "Out", "rename": "Pulled"}));
    assert_eq!(run(&mut s, "component_get", json!({"type": ty}))["def"]["actions"][0]["param"], "Pulled");
    assert!(s.execute("component_param_delete", json!({"type": ty, "name": "Pulled"})).is_err());
    // An action is changed in one step: its values, its label, its name.
    let depth = s.doc.undo_depth();
    let set = json!({"type": ty, "name": "Slide", "rename": "Pull", "label": "Pull out", "values": [0.0, 0.3]});
    assert_eq!(run(&mut s, "component_action_set", set)["name"], "Pull");
    assert_eq!(s.doc.undo_depth(), depth + 1);
    run(&mut s, "component_params_set", json!({"elements": [a], "name": "Pulled", "value": 0.0}));
    assert_eq!(f(&run(&mut s, "component_interact", json!({"element": a, "action": "Pull"}))["value"]), 0.3);
    assert_eq!(
        fails(&mut s, "component_action_set", json!({"type": ty, "name": "Pull", "values": [1.0]})),
        ErrorCode::InvalidArguments
    );
    assert_eq!(fails(&mut s, "component_action_set", json!({"type": ty, "name": "Slide"})), ErrorCode::NotFound);
    run(&mut s, "component_action_delete", json!({"type": ty, "name": "Pull"}));
    assert_eq!(fails(&mut s, "component_action_delete", json!({"type": ty, "name": "Pull"})), ErrorCode::NotFound);
    assert_eq!(fails(&mut s, "component_interact", json!({"element": a})), ErrorCode::Rejected);
}

#[test]
fn pieces_show_by_a_condition_and_a_boolean_flips() {
    let mut s = Session::default();
    let ty = cabinet(&mut s)["id"].clone();
    let a = f(&run(&mut s, "component_place", json!({"type": ty, "position": [0, 0]}))["id"]) as u64;
    assert_eq!(pieces(&mut s, a), 2);
    // A yes/no parameter made by hand, and a shelf that is there only while it is on.
    run(
        &mut s,
        "component_param_add",
        json!({"type": ty, "name": "Shelf", "kind": "boolean", "value": 0, "instance": true, "label": "With a shelf"}),
    );
    assert_eq!(
        fails(&mut s, "component_param_add", json!({"type": ty, "name": "Odd", "kind": "boolean", "value": 3})),
        ErrorCode::InvalidArguments
    );
    let outline = json!([{"u": -0.3, "v": 0.0}, {"u": 0.3, "v": 0.0}, {"u": 0.3, "v": 0.5}, {"u": -0.3, "v": 0.5}]);
    let shelf = run(
        &mut s,
        "component_piece_add",
        json!({"type": ty, "plane": "plan", "points": outline, "start": 1.0, "end": 1.02, "name": "Shelf", "visible": "Shelf"}),
    );
    assert_eq!(pieces(&mut s, a), 2, "off: the shelf is not part of the component");
    run(&mut s, "component_action_add", json!({"type": ty, "name": "Toggle shelf", "param": "Shelf"}));
    assert_eq!(f(&run(&mut s, "component_interact", json!({"element": a}))["value"]), 1.0);
    assert_eq!(pieces(&mut s, a), 3);
    assert_eq!(value(&mut s, a, "Shelf"), json!(true));
    assert_eq!(f(&run(&mut s, "component_interact", json!({"element": a}))["value"]), 0.0);
    assert_eq!(pieces(&mut s, a), 2);
    // Any condition over the parameters; an empty one shows the piece always.
    let index = shelf["index"].clone();
    run(&mut s, "component_piece_set", json!({"type": ty, "index": index, "visible": "Width >= 0.6"}));
    assert_eq!(pieces(&mut s, a), 3);
    run(&mut s, "component_piece_set", json!({"type": ty, "index": index, "visible": "Width > 2"}));
    assert_eq!(pieces(&mut s, a), 2);
    run(&mut s, "component_piece_set", json!({"type": ty, "index": index, "visible": ""}));
    assert_eq!(pieces(&mut s, a), 3);
    // A condition that reads nothing known is refused, and a rename is followed.
    assert!(s.execute("component_piece_set", json!({"type": ty, "index": index, "visible": "Nope > 1"})).is_err());
    run(&mut s, "component_piece_set", json!({"type": ty, "index": index, "visible": "Shelf"}));
    run(&mut s, "component_param_set", json!({"type": ty, "name": "Shelf", "rename": "HasShelf"}));
    let def = run(&mut s, "component_get", json!({"type": ty}))["def"].clone();
    assert_eq!(def["items"][2]["visible"], "HasShelf");
    assert_eq!(def["actions"][0]["param"], "HasShelf");
}

#[test]
fn a_parameter_says_how_the_options_show_it() {
    let mut s = Session::default();
    let ty = cabinet(&mut s)["id"].clone();
    let a = f(&run(&mut s, "component_place", json!({"type": ty, "position": [0, 0]}))["id"]) as u64;
    run(
        &mut s,
        "component_param_set",
        json!({"type": ty, "name": "Out", "label": "Drawer", "group": "Fittings", "min": 0.0, "max": 0.4}),
    );
    run(&mut s, "component_param_set", json!({"type": ty, "name": "Width", "hidden": true}));
    let got = run(&mut s, "component_params_get", json!({"elements": [a]}));
    let param = |name: &str| got["params"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap().clone();
    let out = param("Out");
    assert_eq!((out["label"].clone(), out["group"].clone()), (json!("Drawer"), json!("Fittings")));
    assert_eq!((f(&out["min"]), f(&out["max"]), out["hidden"].clone()), (0.0, 0.4, json!(false)));
    assert_eq!(param("Width")["hidden"], true);
    assert_eq!(param("Width")["min"], Value::Null);
    // The value stays in its range.
    run(&mut s, "component_params_set", json!({"elements": [a], "name": "Out", "value": 0.3}));
    assert_eq!(
        fails(&mut s, "component_params_set", json!({"elements": [a], "name": "Out", "value": 0.5})),
        ErrorCode::InvalidArguments
    );
    assert_eq!(f(&value(&mut s, a, "Out")), 0.3);
    // An action's value is brought into it too.
    run(&mut s, "component_action_add", json!({"type": ty, "name": "Slide", "param": "Out", "values": [0.0, 0.9]}));
    run(&mut s, "component_params_set", json!({"elements": [a], "name": "Out", "value": 0.0}));
    assert_eq!(f(&run(&mut s, "component_interact", json!({"element": a}))["value"]), 0.4);
    // A range the wrong way round, or on a parameter that is not a number, is refused.
    assert_eq!(
        fails(&mut s, "component_param_set", json!({"type": ty, "name": "Out", "min": 1.0, "max": 0.5})),
        ErrorCode::InvalidArguments
    );
    run(&mut s, "component_param_add", json!({"type": ty, "name": "Lit", "kind": "boolean"}));
    assert_eq!(
        fails(&mut s, "component_param_set", json!({"type": ty, "name": "Lit", "min": 0.0})),
        ErrorCode::InvalidArguments
    );
    run(&mut s, "component_param_set", json!({"type": ty, "name": "Out", "clear_range": true}));
    run(&mut s, "component_params_set", json!({"elements": [a], "name": "Out", "value": 0.9}));
    // Saved and opened again, all of it is still there.
    let text = cc_core::to_ron(s.project()).unwrap();
    let (loaded, repairs) = cc_core::from_ron_with_repairs(&text).unwrap();
    assert_eq!(repairs, 0);
    assert_eq!(&loaded, s.project());
}
