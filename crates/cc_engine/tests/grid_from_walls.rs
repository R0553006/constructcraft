//! Grids on the location lines of walls (`grid_from_walls`, issue #551).

use cc_core::{ElementId, ElementKind, Grid};
use cc_engine::Session;
use glam::DVec2;
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn wall(s: &mut Session, args: Value) -> u64 {
    run(s, "wall_create", args)["id"].as_u64().unwrap()
}

fn grid(s: &Session, id: &Value) -> Grid {
    let id = ElementId(id.as_u64().unwrap());
    match &s.project().element(id).unwrap().kind {
        ElementKind::Grid(g) => g.clone(),
        other => panic!("not a grid: {other:?}"),
    }
}

fn near(a: DVec2, b: DVec2) -> bool {
    a.distance(b) < 1e-9
}

#[test]
fn a_wall_gets_a_grid_on_its_line_past_its_ends() {
    let mut s = Session::default();
    let w = wall(&mut s, json!({"start": [0, 0], "end": [6, 0]}));
    let out = run(&mut s, "grid_from_walls", json!({"walls": [w]}));
    let ids = out["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1, "{out}");
    let g = grid(&s, &ids[0]);
    assert!(near(g.start, DVec2::new(-1.0, 0.0)) && near(g.end, DVec2::new(7.0, 0.0)), "{g:?}");
    assert_eq!(g.name, "1");
    // The extension is the margin past each end; a wall drawn downward still
    // makes a grid drawn upward.
    let w = wall(&mut s, json!({"start": [10, 5], "end": [10, 1]}));
    let out = run(&mut s, "grid_from_walls", json!({"walls": [w], "extension": 2.5}));
    let g = grid(&s, &out["ids"][0]);
    assert!(near(g.start, DVec2::new(10.0, -1.5)) && near(g.end, DVec2::new(10.0, 7.5)), "{g:?}");
    // Across the first grid a new series starts.
    assert_eq!(g.name, "A");
    // A negative extension is refused.
    let w = wall(&mut s, json!({"start": [0, 9], "end": [5, 9]}));
    assert!(s.execute("grid_from_walls", json!({"walls": [w], "extension": -1})).is_err());
}

#[test]
fn walls_on_one_line_share_a_grid_and_names_follow_the_series() {
    let mut s = Session::default();
    let a = wall(&mut s, json!({"start": [0, 0], "end": [4, 0]}));
    let b = wall(&mut s, json!({"start": [10, 0], "end": [6, 0]}));
    let c = wall(&mut s, json!({"start": [0, 5], "end": [10, 5]}));
    let out = run(&mut s, "grid_from_walls", json!({"walls": [a, b, c], "extension": 0}));
    let ids = out["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2, "{out}");
    let (first, second) = (grid(&s, &ids[0]), grid(&s, &ids[1]));
    assert!(near(first.start, DVec2::ZERO) && near(first.end, DVec2::new(10.0, 0.0)), "{first:?}");
    assert!(near(second.start, DVec2::new(0.0, 5.0)) && near(second.end, DVec2::new(10.0, 5.0)), "{second:?}");
    assert_eq!((first.name.as_str(), second.name.as_str()), ("1", "2"));
    // One undo step takes both away.
    s.doc.undo();
    assert_eq!(run(&mut s, "elements_list", json!({"category": "grid"})).as_array().unwrap().len(), 0);
}

#[test]
fn a_line_with_a_grid_gets_no_other() {
    let mut s = Session::default();
    run(&mut s, "grid_create", json!({"start": [-2, 0], "end": [3, 0]}));
    let on = wall(&mut s, json!({"start": [5, 0], "end": [9, 0]}));
    let off = wall(&mut s, json!({"start": [0, 4], "end": [9, 4]}));
    let out = run(&mut s, "grid_from_walls", json!({"walls": [on, off]}));
    assert_eq!(out["ids"].as_array().unwrap().len(), 1, "{out}");
    assert_eq!(out["skipped"], json!([{"id": on, "reason": "has_grid"}]));
    // Picking the same wall again makes nothing and is no error.
    let again = run(&mut s, "grid_from_walls", json!({"walls": [off]}));
    assert_eq!(again["ids"], json!([]));
    assert_eq!(run(&mut s, "elements_list", json!({"category": "grid"})).as_array().unwrap().len(), 2);
}

#[test]
fn curved_walls_get_no_grid() {
    let mut s = Session::default();
    let arc = wall(&mut s, json!({"start": [4, 0], "end": [0, 4], "bulge": 0.4}));
    let err = s.execute("grid_from_walls", json!({"walls": [arc]}));
    assert!(err.is_err(), "only a curved wall: nothing to do");
    let straight = wall(&mut s, json!({"start": [0, -3], "end": [5, -3]}));
    let out = run(&mut s, "grid_from_walls", json!({"walls": [arc, straight]}));
    assert_eq!(out["ids"].as_array().unwrap().len(), 1, "{out}");
    assert_eq!(out["skipped"], json!([{"id": arc, "reason": "curved"}]));
    // An element that is not a wall is refused.
    let grid_id = out["ids"][0].as_u64().unwrap();
    assert!(s.execute("grid_from_walls", json!({"walls": [grid_id]})).is_err());
}
