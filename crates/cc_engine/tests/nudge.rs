//! `elements_nudge`: moves elements as a 2D view shows them.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{ElementId, ElementKind, ViewId};
use cc_engine::Session;
use cc_engine::commands::modify::ElementsNudge;
use glam::DVec2;
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn id(v: &Value) -> u64 {
    v["id"].as_u64().unwrap_or_else(|| panic!("no id in {v}"))
}

fn kind(s: &Session, id: u64) -> ElementKind {
    s.project().element(ElementId(id)).unwrap().kind.clone()
}

fn new() -> (Session, u64) {
    let mut s = Session::default();
    run(&mut s, "project_new", json!({}));
    let plan = run(&mut s, "views_list", json!({"category": "floor_plan"}))[0]["id"].as_u64().unwrap();
    (s, plan)
}

/// The elevation whose right runs along plan `dir`.
fn elevation(s: &Session, dir: DVec2) -> ViewId {
    let mut views = s.project().views.values();
    views.find(|v| v.projection().is_some_and(|p| p.right.distance(dir) < 1e-9)).expect("an elevation").id
}

#[test]
fn plans_move_the_model_and_what_they_hold() {
    let (mut s, plan) = new();
    let wall = id(&run(&mut s, "wall_create", json!({"start": [0, 0], "end": [4, 0]})));
    let note = id(&run(&mut s, "text_create", json!({"view": plan, "position": [1, 1], "text": "A"})));
    run(&mut s, "elements_nudge", json!({"view": plan, "ids": [wall, note], "delta": [0.05, -0.02]}));
    let ElementKind::Wall(w) = kind(&s, wall) else { panic!("a wall") };
    assert!(w.start.distance(DVec2::new(0.05, -0.02)) < 1e-9 && w.base_offset == 0.0);
    let ElementKind::Text(t) = kind(&s, note) else { panic!("a note") };
    assert!(t.position.distance(DVec2::new(1.05, 0.98)) < 1e-9);
    // A pinned element stays, and so does what another view holds.
    run(&mut s, "elements_pin", json!({"ids": [wall], "pinned": true}));
    let other = s.project().views.values().filter(|v| v.is_plan()).map(|v| v.id.0).find(|v| *v != plan).unwrap();
    let out = run(&mut s, "elements_nudge", json!({"view": other, "ids": [wall, note], "delta": [1, 0]}));
    assert_eq!(
        (&out["changed"], &out["pinned_skipped"], &out["skipped"]),
        (&json!([]), &json!([wall]), &json!([note]))
    );
}

#[test]
fn elevations_move_along_the_view_and_up() {
    let (mut s, _) = new();
    let wall = id(&run(&mut s, "wall_create", json!({"start": [0, 0], "end": [6, 0], "height": 3})));
    let window = id(&run(&mut s, "window_create", json!({"wall": wall, "point": [2, 0]})));
    let ElementKind::Window(before) = kind(&s, window) else { panic!("a window") };
    // The view from the north: its right is the plan's left.
    let view = elevation(&s, DVec2::NEG_X).0;
    run(&mut s, "elements_nudge", json!({"view": view, "ids": [window], "delta": [0.1, 0.05]}));
    let ElementKind::Window(h) = kind(&s, window) else { panic!("a window") };
    assert!((h.offset - before.offset + 0.1).abs() < 1e-9, "{} {}", h.offset, before.offset);
    assert!((h.sill_height - before.sill_height - 0.05).abs() < 1e-9);
    // Never under the wall's base.
    run(&mut s, "elements_nudge", json!({"view": view, "ids": [window], "delta": [0, -9]}));
    let ElementKind::Window(h) = kind(&s, window) else { panic!("a window") };
    assert_eq!(h.sill_height, 0.0);
    // The wall goes up whole, its window with it.
    run(&mut s, "elements_nudge", json!({"view": view, "ids": [wall, window], "delta": [0, 0.2]}));
    let (ElementKind::Wall(w), ElementKind::Window(h)) = (kind(&s, wall), kind(&s, window)) else { panic!("kinds") };
    assert!((w.base_offset - 0.2).abs() < 1e-9 && (w.height - 3.0).abs() < 1e-9 && h.sill_height == 0.0);
    // A grid has no height: across it moves, up it does not.
    let grid = id(&run(&mut s, "grid_create", json!({"start": [1, -2], "end": [1, 8], "name": "Q"})));
    let out = run(&mut s, "elements_nudge", json!({"view": view, "ids": [grid], "delta": [0, 1]}));
    assert_eq!((&out["changed"], &out["skipped"]), (&json!([]), &json!([grid])));
    run(&mut s, "elements_nudge", json!({"view": view, "ids": [grid], "delta": [-1, 0]}));
    let ElementKind::Grid(g) = kind(&s, grid) else { panic!("a grid") };
    assert!((g.start.x - 2.0).abs() < 1e-9);
}

/// A dimension tied to columns keeps measuring them: only its line moves.
#[test]
fn a_tied_dimension_moves_its_line() {
    let (mut s, plan) = new();
    // Two 20 cm columns, and the dimension between their faces.
    for x in [0.0, 5.0] {
        run(&mut s, "column_create", json!({"position": [x, 0.0]}));
    }
    let args = json!({"view": plan, "a": [0.1, 0.0], "b": [4.9, 0.0], "kind": "linear"});
    let dim = id(&run(&mut s, "dimension_create", args));
    let get = |s: &Session| match kind(s, dim) {
        ElementKind::Dimension(d) => d,
        other => panic!("{other:?}"),
    };
    let before = get(&s);
    assert!(before.refs.iter().any(Option::is_some), "tied to the columns");
    run(&mut s, "elements_nudge", json!({"view": plan, "ids": [dim], "delta": [0.3, 0.5]}));
    let after = get(&s);
    assert_eq!((after.a, after.b, after.refs), (before.a, before.b, before.refs));
    assert!((after.offset - before.offset - 0.5).abs() < 1e-9);
}

/// Holding the key is one undo step, and one step of a macro, as long as
/// all of it.
#[test]
fn nudges_add_up() {
    let (mut s, plan) = new();
    let wall = id(&run(&mut s, "wall_create", json!({"start": [0, 0], "end": [4, 0]})));
    let depth = s.doc.undo_depth();
    s.start_recording();
    for _ in 0..3 {
        let nudge = ElementsNudge { view: cc_engine::Ref::Id(plan), ids: vec![wall], delta: [0.25, -0.5] };
        s.run_merged(7, nudge).unwrap();
    }
    let steps = s.stop_recording();
    assert_eq!(s.doc.undo_depth(), depth + 1);
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].args["delta"], json!([0.75, -1.5]));
    s.doc.undo();
    let ElementKind::Wall(w) = kind(&s, wall) else { panic!("a wall") };
    assert_eq!(w.start, DVec2::ZERO);
}
