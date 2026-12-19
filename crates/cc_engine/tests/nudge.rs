//! `elements_nudge`: moves elements as a 2D view shows them.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{ElementId, ElementKind, ViewId};
use cc_engine::Session;
use cc_engine::commands::modify::ElementsNudge;
use glam::DVec2;
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args.clone()).unwrap_or_else(|e| panic!("{name} {args}: {e:?}"))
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
    // A gutter goes up and along.
    let args = json!({"path": [[0, 1], [4, 1]], "base_offset": 2.0});
    let sweep = id(&run(&mut s, "sweep_create", args));
    run(&mut s, "elements_nudge", json!({"view": view, "ids": [sweep], "delta": [-0.5, 0.25]}));
    let ElementKind::Sweep(g) = kind(&s, sweep) else { panic!("a sweep") };
    assert!((g.base_offset - 2.25).abs() < 1e-9 && g.path[0].distance(DVec2::new(0.5, 1.0)) < 1e-9, "{g:?}");
    // A grid has no height: across it moves, up it does not.
    let grid = id(&run(&mut s, "grid_create", json!({"start": [1, -2], "end": [1, 8], "name": "Q"})));
    let out = run(&mut s, "elements_nudge", json!({"view": view, "ids": [grid], "delta": [0, 1]}));
    assert_eq!((&out["changed"], &out["skipped"]), (&json!([]), &json!([grid])));
    run(&mut s, "elements_nudge", json!({"view": view, "ids": [grid], "delta": [-1, 0]}));
    let ElementKind::Grid(g) = kind(&s, grid) else { panic!("a grid") };
    assert!((g.start.x - 2.0).abs() < 1e-9);
}

/// Copies go along the view and up too; the originals stay.
#[test]
fn elevations_copy_along_the_view_and_up() {
    let (mut s, _) = new();
    let wall = id(&run(&mut s, "wall_create", json!({"start": [0, 0], "end": [6, 0], "height": 3})));
    let window = id(&run(&mut s, "window_create", json!({"wall": wall, "point": [2, 0]})));
    let (ElementKind::Wall(w0), ElementKind::Window(h0)) = (kind(&s, wall), kind(&s, window)) else { panic!("kinds") };
    let view = elevation(&s, DVec2::NEG_X).0;
    let copy = |s: &mut Session, ids: Value, delta: Value| {
        let out = run(s, "elements_nudge", json!({"view": view, "ids": ids, "delta": delta, "copy": true}));
        assert!(kind(s, wall) == ElementKind::Wall(w0.clone()) && kind(s, window) == ElementKind::Window(h0.clone()));
        out["created"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect::<Vec<_>>()
    };
    // A window alone: in the same wall.
    let created = copy(&mut s, json!([window]), json!([-1.5, 0.4]));
    let ElementKind::Window(h) = kind(&s, created[0]) else { panic!("a window") };
    assert!(created.len() == 1 && h.host.0 == wall);
    assert!((h.offset - h0.offset - 1.5).abs() < 1e-9 && (h.sill_height - h0.sill_height - 0.4).abs() < 1e-9);
    run(&mut s, "undo", json!({}));
    assert!(s.project().element(ElementId(created[0])).is_none(), "one undo step");
    // A wall takes a copy of its window, which keeps its sill.
    let created = copy(&mut s, json!([wall]), json!([-7, 0.5]));
    assert_eq!(created.len(), 2);
    let (ElementKind::Wall(w), ElementKind::Window(h)) = (kind(&s, created[0]), kind(&s, created[1])) else {
        panic!("a wall and its window")
    };
    assert!(w.start.distance(w0.start + DVec2::new(7.0, 0.0)) < 1e-9, "{w:?}");
    assert!((w.base_offset - w0.base_offset - 0.5).abs() < 1e-9);
    assert!(h.host.0 == created[0] && (h.offset - h0.offset).abs() < 1e-9 && h.sill_height == h0.sill_height);
    // What the view holds goes in it.
    let note = id(&run(&mut s, "text_create", json!({"view": view, "position": [1, 1], "text": "A"})));
    let created = copy(&mut s, json!([note]), json!([0.5, -0.25]));
    let ElementKind::Text(t) = kind(&s, created[0]) else { panic!("a note") };
    assert!(t.position.distance(DVec2::new(1.5, 0.75)) < 1e-9 && t.view.0 == view);
    // What has no height is not copied onto itself.
    let grid = id(&run(&mut s, "grid_create", json!({"start": [1, -2], "end": [1, 8], "name": "Q"})));
    assert!(copy(&mut s, json!([grid]), json!([0, 1])).is_empty());
}

/// A dimension copied alone goes where it is put, free of what the original
/// measures; copied with it, it measures the copies.
#[test]
fn a_copied_dimension_measures_the_copies_or_nothing() {
    let (mut s, plan) = new();
    let columns: Vec<u64> =
        [0.0, 5.0].map(|x| id(&run(&mut s, "column_create", json!({"position": [x, 0.0]})))).to_vec();
    let args = json!({"view": plan, "a": [0.1, 0.0], "b": [4.9, 0.0], "kind": "linear"});
    let dim = id(&run(&mut s, "dimension_create", args));
    let copy = |s: &mut Session, ids: Vec<u64>| {
        let args = json!({"view": plan, "ids": ids, "delta": [0.3, 2.0], "copy": true});
        let out = run(s, "elements_nudge", args);
        let created: Vec<u64> = out["created"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
        let dims: Vec<_> = (created.iter())
            .filter_map(|id| if let ElementKind::Dimension(d) = kind(s, *id) { Some(d) } else { None })
            .collect();
        assert!(dims.len() == 1 && dims[0].a.distance(DVec2::new(0.4, 2.0)) < 1e-6, "{dims:?}");
        (created, dims[0].refs)
    };
    let dimension = |s: &Session| if let ElementKind::Dimension(d) = kind(s, dim) { d } else { panic!("a dimension") };
    let before = dimension(&s);
    let (_, refs) = copy(&mut s, vec![dim]);
    assert!(refs.iter().all(Option::is_none), "{refs:?}");
    let (created, refs) = copy(&mut s, vec![dim, columns[0], columns[1]]);
    assert_eq!(created.len(), 3);
    assert!(refs.iter().all(|r| r.and_then(|r| r.element()).is_some_and(|e| created.contains(&e.0))), "{refs:?}");
    // Moved with the columns, the original still measures them.
    let ids = [dim, columns[0], columns[1]];
    run(&mut s, "elements_nudge", json!({"view": plan, "ids": ids, "delta": [0.3, 2.0]}));
    let after = dimension(&s);
    assert_eq!(after.refs, before.refs);
    assert!(after.a.distance(before.a + DVec2::new(0.3, 2.0)) < 1e-6);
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
        let nudge = ElementsNudge {
            view: cc_engine::Ref::Id(plan),
            ids: vec![wall],
            delta: [0.25, -0.5],
            copy: false,
            count: None,
        };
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

/// The ends of the lines view `view` draws of element `id`; of a pipe,
/// which elevations hide at first, where its own ends are.
fn drawn(s: &mut Session, view: u64, id: u64) -> Vec<DVec2> {
    if let ElementKind::Pipe(run) = kind(s, id) {
        let element = s.project().element(ElementId(id)).unwrap();
        let base = s.project().level_elevation(element.level);
        let frame = s.project().view(ViewId(view)).unwrap().projection().unwrap();
        return vec![frame.project(run.start, base + run.start_offset), frame.project(run.end, base + run.end_offset)];
    }
    let drawing = s.drawing(ViewId(view)).unwrap();
    let ends = drawing.prims.iter().filter_map(|p| match p {
        cc_views::Prim::Line { a, b, element: Some(e), .. } if e.0 == id => Some([*a, *b]),
        _ => None,
    });
    let out: Vec<DVec2> = ends.flatten().collect();
    assert!(!out.is_empty(), "element {id} is not drawn");
    out
}

/// Whether the two hold the same points, each any number of times.
fn same(a: &[DVec2], b: &[DVec2]) -> bool {
    let within = |a: &[DVec2], b: &[DVec2]| a.iter().all(|p| b.iter().any(|q| p.distance(*q) < 1e-5));
    within(a, b) && within(b, a)
}

/// What an elevation draws of a beam, a pipe or a column turned or mirrored
/// there is what it drew of it, turned or mirrored. A beam's ends are cut
/// plumb at any slope, so of one leaning the line it is placed by is
/// compared, end to end, and the depth square to it.
#[test]
fn elevations_turn_and_mirror_what_they_draw() {
    use cc_core::PlanTransform;
    let (mut s, _) = new();
    for right in [DVec2::X, DVec2::NEG_X] {
        let view = elevation(&s, right).0;
        let mut beam = |args: Value| id(&run(&mut s, "beam_create", args));
        // Along the view (one sloped), and end on.
        let level = beam(json!({"start": [1, 0], "end": [4, 0], "top_offset": 2.0}));
        let sloped = beam(json!({"start": [1, 2], "end": [4, 2], "top_offset": 2.0, "end_offset": 3.0}));
        let across = beam(json!({"start": [1, 4], "end": [1, 7], "top_offset": 2.0}));
        let column = id(&run(&mut s, "column_create", json!({"position": [7, 9], "height": 2})));
        let pipe = id(&run(&mut s, "pipe_create", json!({"start": [1, 12], "end": [4, 12], "offset": 1.0})));
        let center = DVec2::new(right.x * 2.0, 1.7);
        let any = [level, sloped, pipe];
        let over = [level, sloped, across, column, pipe];
        let mut check = |ids: &[u64], name: &str, args: Value, t: PlanTransform| {
            for id in ids {
                let before = drawn(&mut s, view, *id);
                let mut args = args.clone();
                (args["ids"], args["view"]) = (json!([id]), json!(view));
                let depth = s.doc.undo_depth();
                let out = run(&mut s, name, args.clone());
                assert_eq!(s.doc.undo_depth(), depth + 1, "{id} {args} {out}");
                let expected: Vec<DVec2> = before.iter().map(|p| t.apply(*p)).collect();
                let now = drawn(&mut s, view, *id);
                let leaning = t.apply_vector(DVec2::Y).x.abs() > 1e-9 && *id != pipe;
                let fits = if leaning {
                    let slope = if *id == sloped { 1.0 / 3.0 } else { 0.0 };
                    let up = DVec2::new(-slope * right.x, 1.0).normalize();
                    let top = before.iter().map(|p| p.dot(up)).fold(f64::NEG_INFINITY, f64::max);
                    let placed = before.iter().filter(|p| p.dot(up) > top - 1e-6);
                    let depths = |pts: &[DVec2]| -> Vec<DVec2> {
                        pts.iter().map(|p| DVec2::new(p.dot(t.apply_vector(up)), 0.0)).collect()
                    };
                    placed.map(|p| t.apply(*p)).all(|p| now.iter().any(|q| p.distance(*q) < 1e-5))
                        && same(&depths(&now), &depths(&expected))
                } else {
                    same(&now, &expected)
                };
                assert!(fits, "{id} {args}\n{before:?}\n{now:?}\n{expected:?}");
                run(&mut s, "undo", json!({}));
            }
        };
        for angle in [30.0_f64, -75.0, 130.0, 180.0] {
            let args = json!({"angle": angle, "center": center.to_array()});
            let ids: &[u64] = if angle == 180.0 { &over } else { &any };
            check(ids, "elements_rotate", args, PlanTransform::rotate_about(center, angle.to_radians()));
        }
        for dir in [DVec2::X, DVec2::Y, DVec2::new(2.0, 1.0)] {
            let args = json!({"axis": [center.to_array(), (center + dir).to_array()], "copy": false});
            let ids: &[u64] = if dir == DVec2::new(2.0, 1.0) { &any } else { &over };
            check(ids, "elements_mirror", args, PlanTransform::mirror_across(center, dir));
        }
        // Made plumb, a beam would be a column.
        let args = json!({"ids": [level], "view": view, "angle": 90, "center": center.to_array()});
        assert!(s.execute("elements_rotate", args).is_err());
    }
}

/// A wall with its window is mirrored across a vertical line of the view,
/// but neither leans nor goes upside down, and then nothing else does.
#[test]
fn walls_do_not_lean_in_an_elevation() {
    let (mut s, _) = new();
    let wall = id(&run(&mut s, "wall_create", json!({"start": [0, 0], "end": [6, 0], "height": 3})));
    let window = id(&run(&mut s, "window_create", json!({"wall": wall, "point": [1.5, 0]})));
    let beam = id(&run(&mut s, "beam_create", json!({"start": [1, 1], "end": [4, 1], "top_offset": 2.0})));
    let view = elevation(&s, DVec2::X).0;
    for (name, args) in [
        ("elements_rotate", json!({"angle": 20, "center": [0, 0]})),
        ("elements_rotate", json!({"angle": 180, "center": [0, 0], "copy": true})),
        ("elements_mirror", json!({"axis": [[0, 4], [1, 4]]})),
    ] {
        let mut args = args;
        (args["ids"], args["view"]) = (json!([beam, wall, window]), json!(view));
        let (count, before) = (s.project().elements.len(), kind(&s, beam));
        assert!(s.execute(name, args).is_err());
        assert!(s.project().elements.len() == count && kind(&s, beam) == before);
    }
    let before = drawn(&mut s, view, window);
    let count = s.project().elements.len();
    let out = run(&mut s, "elements_mirror", json!({"ids": [wall, window], "view": view, "axis": [[8, 0], [8, 1]]}));
    assert_eq!(s.project().elements.len(), count + 2);
    let copy = out["created"].as_array().unwrap().iter().filter_map(Value::as_u64);
    let copy = copy.into_iter().find(|id| matches!(kind(&s, *id), ElementKind::Window(_))).unwrap();
    let expected: Vec<DVec2> = before.iter().map(|p| DVec2::new(16.0 - p.x, p.y)).collect();
    assert!(same(&drawn(&mut s, view, copy), &expected));
}

/// An array goes along the view and up, as one step.
#[test]
fn elevations_make_arrays() {
    let (mut s, _) = new();
    let beam = id(&run(&mut s, "beam_create", json!({"start": [1, 1], "end": [4, 1], "top_offset": 2.0})));
    let view = elevation(&s, DVec2::NEG_X).0;
    let args = json!({"view": view, "ids": [beam], "delta": [0.5, 0.25], "copy": true, "count": 3});
    let out = run(&mut s, "elements_nudge", args);
    let created: Vec<u64> = out["created"].as_array().unwrap().iter().filter_map(Value::as_u64).collect();
    assert_eq!(created.len(), 3);
    for (k, id) in (1..).zip(&created) {
        let ElementKind::Beam(b) = kind(&s, *id) else { panic!("a beam") };
        let k = f64::from(k);
        assert!(
            b.start.distance(DVec2::new(1.0 - 0.5 * k, 1.0)) < 1e-9 && (b.top_offset - 2.0 - 0.25 * k).abs() < 1e-9
        );
    }
    run(&mut s, "undo", json!({}));
    assert!(created.iter().all(|id| s.project().element(ElementId(*id)).is_none()));
}

/// Straight beams and strips mirror in plan: their bulge of 0 stays one.
#[test]
fn straight_beams_and_strips_mirror_in_plan() {
    let (mut s, _) = new();
    let beam = id(&run(&mut s, "beam_create", json!({"start": [1, 1], "end": [4, 1]})));
    let strip = id(&run(&mut s, "strip_footing_create", json!({"start": [1, 3], "end": [4, 3]})));
    run(&mut s, "elements_mirror", json!({"ids": [beam, strip], "axis": [[5, 0], [5, 1]], "copy": false}));
    let ElementKind::Beam(b) = kind(&s, beam) else { panic!("a beam") };
    assert!(b.start.distance(DVec2::new(9.0, 1.0)) < 1e-9 && b.end.distance(DVec2::new(6.0, 1.0)) < 1e-9);
}
