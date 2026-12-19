//! Trim, split and offset as an elevation shows the elements.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{ElementId, ElementKind};
use cc_engine::Session;
use glam::DVec2;
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args.clone()).unwrap_or_else(|e| panic!("{name} {args}: {e:?}"))
}

fn id(v: &Value) -> u64 {
    v["id"].as_u64().unwrap_or_else(|| panic!("no id in {v}"))
}

/// The first element a command created.
fn first(v: &Value) -> u64 {
    v["created"][0].as_u64().unwrap_or_else(|| panic!("nothing made in {v}"))
}

fn kind(s: &Session, id: u64) -> ElementKind {
    s.project().element(ElementId(id)).unwrap().kind.clone()
}

fn new() -> Session {
    let mut s = Session::default();
    run(&mut s, "project_new", json!({}));
    s
}

/// The elevation whose right runs along plan `dir`.
fn elevation(s: &Session, dir: DVec2) -> u64 {
    let mut views = s.project().views.values();
    views.find(|v| v.projection().is_some_and(|p| p.right.distance(dir) < 1e-9)).expect("an elevation").id.0
}

/// A beam's ends: x in plan and height.
fn beam(s: &Session, id: u64) -> [f64; 4] {
    let ElementKind::Beam(b) = kind(s, id) else { panic!("a beam") };
    [b.start.x, b.top_offset, b.end.x, b.end_offset.unwrap_or(b.top_offset)]
}

/// Bottom and top of a column or a wall.
fn span(s: &Session, id: u64) -> [f64; 2] {
    let e = s.project().element(ElementId(id)).unwrap();
    match &e.kind {
        ElementKind::Column(c) => s.project().column_span(e, c).into(),
        ElementKind::Wall(w) => [s.project().wall_base_z(e, w), s.project().wall_top_z(e, w)],
        other => panic!("{other:?}"),
    }
}

fn wall(s: &Session, id: u64) -> [f64; 2] {
    let ElementKind::Wall(w) = kind(s, id) else { panic!("a wall") };
    [w.start.x, w.end.x]
}

#[track_caller]
fn near<const N: usize>(a: [f64; N], b: [f64; N]) {
    assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-6), "{a:?} is not {b:?}");
}

/// From either side of the model, beams trim along their slope, columns to
/// the sloped line over them, walls by a plumb line and by a level one.
#[test]
fn elevations_trim_to_the_lines_they_draw() {
    for right in [1.0, -1.0] {
        let mut s = new();
        let v = elevation(&s, DVec2::X * right);
        let at = |x: f64, z: f64| json!([x * right, z]);
        let b = |y: f64| json!({"start": [1, y], "end": [4, y], "top_offset": 2.0, "end_offset": 3.5});
        let sloped = id(&run(&mut s, "beam_create", b(2.0)));
        let guide = first(&run(
            &mut s,
            "detail_line_create",
            json!({"view": v, "curves": [{"kind": "line", "start": at(6.0, 0.0), "end": at(6.0, 5.0)}]}),
        ));
        let trim = |s: &mut Session, id: u64, pick: Value, reference: u64, reference_pick: Value| {
            let args =
                json!({"id": id, "pick": pick, "reference": reference, "reference_pick": reference_pick, "view": v});
            let depth = s.doc.undo_depth();
            run(s, "trim_extend", args);
            assert_eq!(s.doc.undo_depth(), depth + 1);
        };
        // Extended up its slope, and then cut back.
        trim(&mut s, sloped, at(2.0, 2.5), guide, at(6.0, 1.0));
        near(beam(&s, sloped), [1.0, 2.0, 6.0, 4.5]);
        // A column up to the top of the beam leaning over it.
        let column = id(&run(&mut s, "column_create", json!({"position": [2, 5]})));
        trim(&mut s, column, at(2.0, 0.5), sloped, at(4.5, 3.75));
        near(span(&s, column), [0.0, 2.5]);
        // A wall longer, its window staying, and lower to a level line.
        let w = id(&run(&mut s, "wall_create", json!({"start": [0, 8], "end": [5, 8], "height": 3})));
        let window = id(&run(&mut s, "window_create", json!({"wall": w, "point": [3, 8]})));
        trim(&mut s, w, at(1.0, 1.0), guide, at(6.0, 1.0));
        near(wall(&s, w), [0.0, 6.0]);
        let ElementKind::Window(h) = kind(&s, window) else { panic!("a window") };
        near([h.offset], [3.0]);
        let low = first(&run(
            &mut s,
            "detail_line_create",
            json!({"view": v, "curves": [{"kind": "line", "start": at(0.0, 2.6), "end": at(1.0, 2.6)}]}),
        ));
        trim(&mut s, w, at(1.0, 1.0), low, at(0.5, 2.6));
        near(span(&s, w), [0.0, 2.6]);
        near(wall(&s, w), [0.0, 6.0]);
        // A level beam never meets a level line.
        let flat = id(&run(&mut s, "beam_create", json!({"start": [1, 9], "end": [4, 9], "top_offset": 2.0})));
        let args =
            json!({"id": flat, "pick": at(2.0, 2.0), "reference": low, "reference_pick": at(0.5, 2.6), "view": v});
        assert!(s.execute("trim_extend", args).is_err());
    }
}

/// A beam and a column, and a beam and a wall seen end on, make a corner.
#[test]
fn elevations_make_corners() {
    let mut s = new();
    let v = elevation(&s, DVec2::X);
    let b = id(&run(&mut s, "beam_create", json!({"start": [1, 2], "end": [4, 2], "top_offset": 2.5})));
    let c = id(&run(&mut s, "column_create", json!({"position": [5, 2]})));
    let w = id(&run(&mut s, "wall_create", json!({"start": [0, 0], "end": [0, 4], "height": 2})));
    let args = |a: u64, pa: Value, b: u64, pb: Value| json!({"a": a, "pick_a": pa, "b": b, "pick_b": pb, "view": v});
    run(&mut s, "trim_corner", args(b, json!([2, 2.5]), c, json!([5, 1])));
    near(beam(&s, b), [1.0, 2.5, 5.0, 2.5]);
    near(span(&s, c), [0.0, 2.5]);
    run(&mut s, "trim_corner", args(b, json!([2, 2.5]), w, json!([0, 1])));
    near(beam(&s, b), [0.0, 2.5, 5.0, 2.5]);
    near(span(&s, w), [0.0, 2.5]);
    // A wall seen from its side has no one line to meet, and nothing changes.
    let side = id(&run(&mut s, "wall_create", json!({"start": [7, 6], "end": [9, 6], "height": 2})));
    let before = beam(&s, b);
    assert!(s.execute("trim_corner", args(b, json!([2, 2.5]), side, json!([8, 1]))).is_err());
    near(beam(&s, b), before);
}

/// What is split keeps its whole: the parts end to end.
#[test]
fn elevations_split_at_a_point() {
    let mut s = new();
    let v = elevation(&s, DVec2::NEG_X);
    let split = |s: &mut Session, id: u64, x: f64, z: f64| {
        let out = run(s, "element_split", json!({"id": id, "point": [-x, z], "view": v}));
        out["created"].as_u64().unwrap()
    };
    let args = json!({"start": [1, 2], "end": [4, 2], "top_offset": 2.0, "end_offset": 3.5});
    let b = id(&run(&mut s, "beam_create", args));
    let other = split(&mut s, b, 3.0, 3.0);
    near(beam(&s, b), [1.0, 2.0, 3.0, 3.0]);
    near(beam(&s, other), [3.0, 3.0, 4.0, 3.5]);
    let c = id(&run(&mut s, "column_create", json!({"position": [5, 2]})));
    let other = split(&mut s, c, 5.1, 1.5);
    near(span(&s, c), [0.0, 1.5]);
    near(span(&s, other), [1.5, 3.0]);
    let p = id(&run(&mut s, "pipe_create", json!({"start": [1, 12], "end": [4, 12], "offset": 1.0})));
    let other = split(&mut s, p, 2.0, 1.0);
    let (ElementKind::Pipe(a), ElementKind::Pipe(b)) = (kind(&s, p), kind(&s, other)) else { panic!("pipes") };
    near([a.start.x, a.end.x, b.start.x, b.end.x], [1.0, 2.0, 2.0, 4.0]);
    // A wall from its side is split along it, its window going with its part.
    let w = id(&run(&mut s, "wall_create", json!({"start": [0, 8], "end": [6, 8], "height": 3})));
    let window = id(&run(&mut s, "window_create", json!({"wall": w, "point": [5, 8]})));
    let other = split(&mut s, w, 3.5, 1.0);
    near(wall(&s, w), [0.0, 3.5]);
    near(wall(&s, other), [3.5, 6.0]);
    let ElementKind::Window(h) = kind(&s, window) else { panic!("a window") };
    assert_eq!(h.host.0, other);
    near([h.offset], [1.5]);
    // Seen end on, it is split by its height unless it has a window.
    let w = id(&run(&mut s, "wall_create", json!({"start": [8, 0], "end": [8, 5], "height": 3})));
    let upper = split(&mut s, w, 8.0, 1.2);
    near(span(&s, w), [0.0, 1.2]);
    near(span(&s, upper), [1.2, 3.0]);
    run(&mut s, "window_create", json!({"wall": w, "point": [8, 2]}));
    assert!(s.execute("element_split", json!({"id": w, "point": [-8, 0.5], "view": v})).is_err());
    // Not at an end.
    assert!(s.execute("element_split", json!({"id": c, "point": [-5, 9], "view": v})).is_err());
}

/// Copies go square to the line seen, or away from the middle end on.
#[test]
fn elevations_offset_to_a_side() {
    let mut s = new();
    let v = elevation(&s, DVec2::X);
    let offset = |s: &mut Session, id: u64, toward: [f64; 2]| {
        let out = run(s, "element_offset", json!({"id": id, "distance": 0.5, "view": v, "toward": toward}));
        out["id"].as_u64().unwrap()
    };
    let b = id(&run(&mut s, "beam_create", json!({"start": [1, 2], "end": [4, 2], "top_offset": 2.0})));
    let up = offset(&mut s, b, [2.0, 2.1]);
    near(beam(&s, up), [1.0, 2.5, 4.0, 2.5]);
    let down = offset(&mut s, b, [2.0, 1.9]);
    near(beam(&s, down), [1.0, 1.5, 4.0, 1.5]);
    near(beam(&s, b), [1.0, 2.0, 4.0, 2.0]);
    // Square to a slope of 3 in 4.
    let args = json!({"start": [0, 3], "end": [4, 3], "top_offset": 0.0, "end_offset": 3.0});
    let sloped = id(&run(&mut s, "beam_create", args));
    let up = offset(&mut s, sloped, [2.0, 2.0]);
    near(beam(&s, up), [-0.3, 0.4, 3.7, 3.4]);
    let c = id(&run(&mut s, "column_create", json!({"position": [6, 2]})));
    let left = offset(&mut s, c, [5.9, 1.0]);
    let ElementKind::Column(c) = kind(&s, left) else { panic!("a column") };
    near([c.position.x, c.position.y], [5.5, 2.0]);
    // A beam end on: beside it, and over it.
    let across = id(&run(&mut s, "beam_create", json!({"start": [9, 0], "end": [9, 4], "top_offset": 2.0})));
    let (lo, hi) = {
        let drawing = s.drawing(cc_core::ViewId(v)).unwrap();
        let ends = drawing.prims.iter().filter_map(|p| match p {
            cc_views::Prim::Line { a, b, element: Some(e), .. } if e.0 == across => Some([*a, *b]),
            _ => None,
        });
        ends.flatten().map(|q| (q, q)).reduce(|(a, b), (c, d)| (a.min(c), b.max(d))).unwrap()
    };
    let middle = (lo + hi) * 0.5;
    let beside = offset(&mut s, across, [hi.x, middle.y]);
    near(beam(&s, beside), [9.5, 2.0, 9.5, 2.0]);
    let over = offset(&mut s, across, [middle.x, hi.y]);
    near(beam(&s, over), [9.0, 2.5, 9.0, 2.5]);
    // A floor has no line.
    let floor = json!({"boundary": [[0, 0], [4, 0], [4, 4], [0, 4]]});
    let floor = id(&run(&mut s, "floor_create", floor));
    assert!(s.execute("element_offset", json!({"id": floor, "distance": 0.5, "view": v, "toward": [0, 0]})).is_err());
}

/// A straight gutter or another sweep is taken by its line too.
#[test]
fn elevations_take_straight_sweeps() {
    let mut s = new();
    let v = elevation(&s, DVec2::X);
    let args = json!({"path": [[0, 0], [4, 0]], "base_offset": 2.0});
    let sweep = id(&run(&mut s, "sweep_create", args));
    let path = |s: &Session, id: u64| {
        let ElementKind::Sweep(x) = kind(s, id) else { panic!("a sweep") };
        [x.path[0].x, x.path[1].x, x.base_offset]
    };
    let out = run(&mut s, "element_split", json!({"id": sweep, "point": [1, 2], "view": v}));
    near(path(&s, sweep), [0.0, 1.0, 2.0]);
    let rest = out["created"].as_u64().unwrap();
    near(path(&s, rest), [1.0, 4.0, 2.0]);
    let c = id(&run(&mut s, "column_create", json!({"position": [6, 2]})));
    run(&mut s, "trim_corner", json!({"a": rest, "pick_a": [3, 2], "b": c, "pick_b": [6, 1], "view": v}));
    near(path(&s, rest), [1.0, 6.0, 2.0]);
    let copy = id(&run(&mut s, "element_offset", json!({"id": rest, "distance": 1, "view": v, "toward": [3, 1]})));
    near(path(&s, copy), [1.0, 6.0, 1.0]);
}

/// The end of a wall or beam that is clicked: the nearest, or end on the one
/// that faces the view, unless a section cuts it off.
#[test]
fn elevations_tell_the_ends_that_join() {
    use cc_core::ViewId;
    use cc_engine::commands::view_lines::join_end;
    let mut s = new();
    let along = id(&run(&mut s, "wall_create", json!({"start": [1, 0], "end": [5, 0], "height": 3})));
    let args = json!({"start": [1, 2], "end": [5, 2], "top_offset": 2.0, "end_offset": 3.0});
    let sloped = id(&run(&mut s, "beam_create", args));
    let across = id(&run(&mut s, "beam_create", json!({"start": [8, 1], "end": [8, 4], "top_offset": 2.0})));
    let column = id(&run(&mut s, "column_create", json!({"position": [9, 2]})));
    let end = |s: &Session, view: u64, id: u64, at: DVec2| join_end(s.project(), ViewId(view), ElementId(id), at);
    let is = |got: Option<(bool, DVec2)>, start: bool, x: f64, z: f64| {
        let (s, at) = got.expect("an end");
        assert!(s == start && at.distance(DVec2::new(x, z)) < 1e-9, "{s} {at}");
    };
    for right in [1.0, -1.0] {
        let v = elevation(&s, DVec2::X * right);
        is(end(&s, v, along, DVec2::new(1.5 * right, 1.2)), true, right, 1.2);
        is(end(&s, v, along, DVec2::new(4.0 * right, 9.0)), false, 5.0 * right, 3.0);
        is(end(&s, v, sloped, DVec2::new(2.0 * right, 2.2)), true, right, 2.0);
        is(end(&s, v, sloped, DVec2::new(4.0 * right, 2.8)), false, 5.0 * right, 3.0);
        // Looking north from the south the start is in front; from the north, the end.
        is(end(&s, v, across, DVec2::new(8.0 * right, 2.0)), right > 0.0, 8.0 * right, 2.0);
        assert!(end(&s, v, column, DVec2::new(9.0 * right, 1.0)).is_none());
    }
    // A section through the beam shows neither end; one in front of it, the near one.
    let mut section = |y: f64| {
        let args = json!({"kind": "section", "start": [0, y], "end": [10, y], "depth": 6});
        id(&run(&mut s, "view_create", args))
    };
    let cuts = [section(2.5), section(0.5), section(4.5)];
    let ends = cuts.map(|v| end(&s, v, across, DVec2::ZERO).map(|(start, _)| start));
    let north = s.project().view(ViewId(cuts[0])).unwrap().projection().unwrap().right.x > 0.0;
    // The section on the side it looks from sees the near end.
    assert_eq!(ends, if north { [None, Some(true), None] } else { [None, None, Some(false)] });
}
