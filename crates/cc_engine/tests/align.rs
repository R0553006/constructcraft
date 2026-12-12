//! `element_align` by centers and lines (its sides are tested in `commands`).

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{ElementId, ElementKind};
use cc_engine::Session;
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

fn column(s: &Session, id: u64) -> DVec2 {
    match kind(s, id) {
        ElementKind::Column(c) => c.position,
        other => panic!("{other:?}"),
    }
}

fn plan(s: &mut Session) -> u64 {
    run(s, "views_list", json!({"category": "floor_plan"}))[0]["id"].as_u64().unwrap()
}

/// A column's center onto a wall's middle, also where the wall is drawn by
/// one of its faces.
#[test]
fn centers_of_columns_and_walls() {
    let mut s = Session::default();
    let wall = id(&run(&mut s, "wall_create", json!({"start": [0, 0], "end": [0, 6]})));
    let col = id(&run(&mut s, "column_create", json!({"position": [2, 3]})));
    let args = json!({"id": col, "reference": wall, "pick": [2.0, 3.02], "reference_pick": [0.01, 2]});
    // Nearer to the axis along y than to the one along x: 0 against 2 cm.
    run(&mut s, "element_align", args.clone());
    let at = column(&s, col);
    assert!(at.distance(DVec2::new(0.0, 3.0)) < 1e-9, "{at}");

    run(&mut s, "element_set", json!({"id": wall, "params": {"location_line": "FinishExterior"}}));
    s.geometry();
    let faces = s.geom().plan_edges(ElementId(wall));
    let upright: Vec<f64> = faces.iter().filter(|(a, b)| (a.x - b.x).abs() < 1e-9).map(|(a, _)| a.x).collect();
    let (lo, hi) = (upright.iter().copied().fold(9.0, f64::min), upright.iter().copied().fold(-9.0, f64::max));
    let middle = (lo + hi) * 0.5;
    run(&mut s, "element_set", json!({"id": col, "params": {"position": [2, 3]}}));
    let args = json!({"id": col, "reference": wall, "pick": [2.0, 3.02], "reference_pick": [middle, 2]});
    run(&mut s, "element_align", args);
    assert!((column(&s, col).x - middle).abs() < 1e-9, "{} {middle}", column(&s, col));
    // The middle of a side is still the side's.
    let side = cc_engine::align::in_plan(s.project(), s.geom(), None, ElementId(wall), DVec2::new(hi, 3.0)).unwrap();
    assert!(!side.center);
}

/// Detail lines are aligned to and aligned; another view's scale and model
/// do not matter.
#[test]
fn detail_lines() {
    let mut s = Session::default();
    let view = plan(&mut s);
    let curves = json!([{"kind": "line", "start": [5, 0], "end": [5, 4]}]);
    let made = run(&mut s, "detail_line_create", json!({"view": view, "curves": curves}));
    let line = made["created"][0].as_u64().unwrap_or_else(|| panic!("{made}"));
    let wall = id(&run(&mut s, "wall_create", json!({"start": [1, 0], "end": [1, 6]})));
    let args = json!({"id": wall, "reference": line, "view": view, "pick": [1, 2], "reference_pick": [5, 1]});
    run(&mut s, "element_align", args);
    let ElementKind::Wall(w) = kind(&s, wall) else { panic!("a wall") };
    assert!((w.start.x - 5.0).abs() < 1e-9 && (w.end.x - 5.0).abs() < 1e-9, "its middle on the line: {w:?}");
    // And the line onto a grid, turning to it.
    let grid = id(&run(&mut s, "grid_create", json!({"start": [-5, 8], "end": [9, 8]})));
    let args = json!({"id": line, "reference": grid, "view": view, "pick": [5, 2], "reference_pick": [0, 8]});
    run(&mut s, "element_align", args);
    let ElementKind::DetailLine(l) = kind(&s, line) else { panic!("a line") };
    let points = l.curve.points();
    assert!(points.iter().all(|p| (p.y - 8.0).abs() < 1e-9), "{points:?}");
}

/// A window's middle comes onto a line across its wall by sliding; a line
/// along the wall is refused.
#[test]
fn windows_slide_along_their_wall() {
    let mut s = Session::default();
    let wall = id(&run(&mut s, "wall_create", json!({"start": [0, 0], "end": [8, 0]})));
    let window = id(&run(&mut s, "window_create", json!({"wall": wall, "point": [2, 0]})));
    let grid = id(&run(&mut s, "grid_create", json!({"start": [5, -3], "end": [5, 3]})));
    let args = json!({"id": window, "reference": grid, "pick": [2, 0], "reference_pick": [5, 1]});
    run(&mut s, "element_align", args);
    let ElementKind::Window(h) = kind(&s, window) else { panic!("a window") };
    assert!((h.offset - 5.0).abs() < 1e-9, "{}", h.offset);
    let along = id(&run(&mut s, "grid_create", json!({"start": [0, 2], "end": [8, 2]})));
    let args = json!({"id": window, "reference": along, "pick": [5, 0], "reference_pick": [1, 2]});
    assert!(s.execute("element_align", args).is_err());
}

/// In an elevation: a window's middle height onto another's, and by their
/// upright middles; a door's sill is not pushed under its wall.
#[test]
fn middles_in_an_elevation() {
    let mut s = Session::default();
    let wall = id(&run(&mut s, "wall_create", json!({"start": [0, 0], "end": [8, 0]})));
    let a = id(&run(&mut s, "window_create", json!({"wall": wall, "point": [2, 0], "sill_height": 1.0})));
    let b = id(&run(&mut s, "window_create", json!({"wall": wall, "point": [6, 0], "sill_height": 0.5})));
    let mut views = s.project().views.values();
    let south = views.find(|v| v.projection().is_some_and(|p| p.right.distance(DVec2::X) < 1e-9)).unwrap().id;
    let middle = |s: &mut Session, e: u64| {
        let d = s.drawing(south).unwrap();
        let ids = std::collections::BTreeSet::from([ElementId(e)]);
        let lines = d.prims_of(&ids).into_iter().filter_map(|i| match &d.prims[i] {
            cc_views::Prim::Line { a, b, .. } => Some((a.min(*b), a.max(*b))),
            _ => None,
        });
        let (lo, hi) = lines.reduce(|(a, b), (c, d)| (a.min(c), b.max(d))).unwrap();
        (lo + hi) * 0.5
    };
    let (ma, mb) = (middle(&mut s, a), middle(&mut s, b));
    // Off the middle along the line picked, so that the one across is farther.
    let pick = |m: DVec2| [m.x + 0.1, m.y];
    let d = s.drawing(south).unwrap();
    let line = cc_engine::align::in_view(s.project(), &d, ElementId(b), DVec2::from(pick(mb))).unwrap();
    assert!(line.center, "{line:?}");
    let args = json!({"id": b, "reference": a, "view": south.0, "pick": pick(mb), "reference_pick": pick(ma)});
    run(&mut s, "element_align", args);
    assert!((middle(&mut s, b).y - ma.y).abs() < 1e-6, "{} {ma}", middle(&mut s, b));
    let ElementKind::Window(h) = kind(&s, b) else { panic!("a window") };
    assert!((h.sill_height - 1.0).abs() < 1e-6 && (h.offset - 6.0).abs() < 1e-9);
}

/// A picture and a circle go by their centers, in the view that holds them.
#[test]
fn what_a_view_holds_by_its_center() {
    let mut s = Session::default();
    let view = plan(&mut s);
    let curves =
        json!([{"kind": "circle", "center": [4, 4], "radius": 1}, {"kind": "line", "start": [9, 0], "end": [9, 9]}]);
    let made = run(&mut s, "detail_line_create", json!({"view": view, "curves": curves}));
    let ids: Vec<u64> = s
        .project()
        .elements
        .values()
        .filter(|e| matches!(e.kind, ElementKind::DetailLine(_)))
        .map(|e| e.id.0)
        .collect();
    let [circle, line] = ids[..] else { panic!("{made}") };
    let args = json!({"id": circle, "reference": line, "view": view, "pick": [4, 4.1], "reference_pick": [9, 1]});
    run(&mut s, "element_align", args);
    let ElementKind::DetailLine(l) = kind(&s, circle) else { panic!("a circle") };
    let cc_core::sketch::SketchCurve::Circle { center, .. } = l.curve else { panic!("{l:?}") };
    assert!(center.distance(DVec2::new(9.0, 4.0)) < 1e-6, "{center}");
}

/// An imported drawing is aligned to and aligned by a line of it.
#[test]
fn imported_drawings_by_their_lines() {
    let mut s = Session::default();
    let view = plan(&mut s);
    let file = std::env::temp_dir().join(format!("ccad-align-{}.svg", std::process::id()));
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20mm" height="10mm"><rect width="20" height="10" fill="none" stroke="#000"/></svg>"##;
    std::fs::write(&file, svg).unwrap();
    let args = json!({"path": file, "view": view, "position": [10, 10], "width": 4});
    let drawing = id(&run(&mut s, "image_import", args));
    let _ = std::fs::remove_file(&file);
    let right = |s: &mut Session, at: DVec2| {
        let d = s.drawing(cc_core::ViewId(view)).unwrap();
        let line = cc_engine::align::in_plan(s.project(), s.geom(), Some(&d), ElementId(drawing), at).unwrap();
        match line.path {
            cc_core::wall_ops::Path::Line(a, b) => (a, b, line.center),
            other => panic!("{other:?}"),
        }
    };
    let (a, b, center) = right(&mut s, DVec2::new(12.1, 10.0));
    assert!(!center && (a.x - b.x).abs() < 1e-6 && (a.x - 12.0).abs() < 0.2, "{a} {b}");
    let col = id(&run(&mut s, "column_create", json!({"position": [3, 10]})));
    let args = json!({"id": col, "reference": drawing, "view": view, "pick": [3, 10.05], "reference_pick": [12.1, 10]});
    run(&mut s, "element_align", args);
    assert!((column(&s, col).x - a.x).abs() < 1e-6, "{} {a}", column(&s, col));
    let grid = id(&run(&mut s, "grid_create", json!({"start": [20, 0], "end": [20, 20]})));
    let args = json!({"id": drawing, "reference": grid, "view": view, "pick": [12.1, 10], "reference_pick": [20, 1]});
    run(&mut s, "element_align", args);
    let (a, _, _) = right(&mut s, DVec2::new(20.1, 10.0));
    assert!((a.x - 20.0).abs() < 1e-6, "{a}");
}

fn quarter() -> f64 {
    (std::f64::consts::FRAC_PI_2 / 4.0).tan()
}

/// The point at `radius` from the origin, halfway along a quarter arc.
fn on_circle(radius: f64) -> DVec2 {
    DVec2::from_angle(std::f64::consts::FRAC_PI_4) * radius
}

fn arc_radius(line: &cc_engine::align::AlignLine) -> f64 {
    match line.path {
        cc_core::wall_ops::Path::Arc(a) => a.radius,
        other => panic!("{other:?}"),
    }
}

/// An arc wall drawn by a face gives its middle as its center, not its
/// location line; the arc picked of a wall (a face) goes onto the middle
/// of a concentric one.
#[test]
fn arc_walls_by_their_middle_and_faces() {
    let mut s = Session::default();
    let args = json!({"start": [4, 0], "end": [0, 4], "bulge": quarter(), "location_line": "FinishExterior"});
    let inner = id(&run(&mut s, "wall_create", args));
    let outer = id(&run(&mut s, "wall_create", json!({"start": [6, 0], "end": [0, 6], "bulge": quarter()})));
    let ElementKind::Wall(w) = kind(&s, inner) else { panic!("a wall") };
    assert_eq!(w.location_line, cc_core::LocationLine::FinishExterior);
    let half = |s: &Session, id: u64| s.project().thickness_of(s.project().element(ElementId(id)).unwrap()) * 0.5;
    let (hi, ho) = (half(&s, inner), half(&s, outer));
    assert!(hi > 0.01 && ho > 0.01);
    s.geometry();
    let at = |s: &Session, id: u64, r: f64| {
        cc_engine::align::in_plan(s.project(), s.geom(), None, ElementId(id), on_circle(r)).unwrap()
    };
    // The location line is the exterior face (the left of a counter-clockwise arc, inside).
    let face = at(&s, inner, 4.0);
    assert!(!face.center && (arc_radius(&face) - 4.0).abs() < 1e-9, "{face:?}");
    let middle = at(&s, inner, 4.0 + hi);
    assert!(middle.center && (arc_radius(&middle) - (4.0 + hi)).abs() < 1e-9, "{middle:?}");
    // The inner face of the outer wall onto the middle of the inner one.
    let pick = on_circle(6.0 - ho + 0.001).to_array();
    let args = json!({"id": outer, "reference": inner, "pick": pick, "reference_pick": on_circle(4.0 + hi).to_array()});
    run(&mut s, "element_align", args);
    let ElementKind::Wall(w) = kind(&s, outer) else { panic!("a wall") };
    let radius = w.arc().unwrap().radius;
    assert!((radius - (4.0 + hi + ho)).abs() < 1e-6, "{radius} {hi} {ho}");
}

/// Only what can go onto the reference is taken of the element that moves:
/// no arc onto a straight line, nor a straight line onto an arc.
#[test]
fn arcs_go_only_onto_concentric_arcs() {
    let mut s = Session::default();
    let view = plan(&mut s);
    let arc = id(&run(&mut s, "wall_create", json!({"start": [4, 0], "end": [0, 4], "bulge": quarter()})));
    let other = id(&run(&mut s, "wall_create", json!({"start": [6, 0], "end": [0, 6], "bulge": quarter()})));
    let straight = id(&run(&mut s, "wall_create", json!({"start": [10, 0], "end": [10, 6]})));
    let curves = json!([{"kind": "arc", "start": [8, 0], "end": [0, 8], "bulge": quarter()}]);
    let made = run(&mut s, "detail_line_create", json!({"view": view, "curves": curves}));
    let drawn = made["created"][0].as_u64().unwrap_or_else(|| panic!("{made}"));
    s.geometry();
    let grid = cc_core::wall_ops::Path::Line(DVec2::new(20.0, 0.0), DVec2::new(20.0, 9.0));
    let circle = |r: f64| {
        let a = cc_core::arc::Arc::from_bulge(DVec2::new(r, 0.0), DVec2::new(0.0, r), quarter()).unwrap();
        cc_core::wall_ops::Path::Arc(a)
    };
    let moved = |s: &Session, id: u64, at: DVec2, onto: &cc_core::wall_ops::Path| {
        cc_engine::align::moved_in_plan(s.project(), s.geom(), None, ElementId(id), at, onto)
    };
    assert!(moved(&s, arc, on_circle(4.0), &grid).is_none(), "an arc wall onto a line");
    assert!(moved(&s, drawn, on_circle(8.0), &grid).is_none(), "an arc line onto a line");
    assert!(moved(&s, straight, DVec2::new(10.0, 3.0), &circle(6.0)).is_none(), "a line onto an arc");
    assert!(moved(&s, arc, on_circle(4.0), &circle(6.0)).is_some(), "an arc wall onto a concentric arc");
    assert!(moved(&s, drawn, on_circle(8.0), &circle(6.0)).is_none(), "detail lines are not bent");
    assert!(moved(&s, straight, DVec2::new(10.0, 3.0), &grid).is_some());
    // As reference, any of them.
    for (e, at) in [(arc, on_circle(4.0)), (other, on_circle(6.0)), (drawn, on_circle(8.0))] {
        assert!(cc_engine::align::in_plan(s.project(), s.geom(), None, ElementId(e), at).is_some());
    }
}

/// A window moves only along its wall, so it is taken by a line across the
/// wall (its jamb or its middle), not by a side along it; on an arc wall
/// it is not aligned at all.
#[test]
fn windows_are_taken_by_lines_across_their_wall() {
    let mut s = Session::default();
    let wall = id(&run(&mut s, "wall_create", json!({"start": [0, 0], "end": [8, 0]})));
    let window = id(&run(&mut s, "window_create", json!({"wall": wall, "point": [2, 0]})));
    let grid = id(&run(&mut s, "grid_create", json!({"start": [5, -3], "end": [5, 3]})));
    s.geometry();
    let sides = s.geom().plan_edges(ElementId(window));
    let face = sides.iter().flat_map(|(a, b)| [a.y, b.y]).fold(0.0, f64::max);
    let (lo, hi) =
        sides.iter().flat_map(|(a, b)| [a.x, b.x]).fold((9.0, -9.0), |(l, h), x| (f64::min(l, x), f64::max(h, x)));
    assert!(face > 0.01 && hi - lo > 0.2, "{sides:?}");
    // Next to the jamb on the side along the wall.
    let at = DVec2::new(hi - 0.05, face);
    let across = cc_core::wall_ops::Path::Line(DVec2::new(5.0, -3.0), DVec2::new(5.0, 3.0));
    let line = cc_engine::align::moved_in_plan(s.project(), s.geom(), None, ElementId(window), at, &across).unwrap();
    let cc_core::wall_ops::Path::Line(a, b) = line.path else { panic!("{line:?}") };
    assert!((a.x - b.x).abs() < 1e-9 && a.x > 2.0, "a jamb, across the wall: {a} {b}");
    let unpicked = cc_engine::align::in_plan(s.project(), s.geom(), None, ElementId(window), at).unwrap();
    assert!(matches!(unpicked.path, cc_core::wall_ops::Path::Line(a, b) if (a.y - b.y).abs() < 1e-9), "{unpicked:?}");
    let along = cc_core::wall_ops::Path::Line(DVec2::new(0.0, 2.0), DVec2::new(8.0, 2.0));
    assert!(cc_engine::align::moved_in_plan(s.project(), s.geom(), None, ElementId(window), at, &along).is_none());
    // The jamb picked lands on the grid.
    let args = json!({"id": window, "reference": grid, "pick": at.to_array(), "reference_pick": [5, 1]});
    run(&mut s, "element_align", args);
    let ElementKind::Window(h) = kind(&s, window) else { panic!("a window") };
    assert!((h.offset - (2.0 + 5.0 - a.x)).abs() < 1e-6, "{} {a}", h.offset);

    let arc = id(&run(&mut s, "wall_create", json!({"start": [14, 0], "end": [10, 4], "bulge": quarter()})));
    let on_arc = id(&run(&mut s, "window_create", json!({"wall": arc})));
    let ElementKind::Window(before) = kind(&s, on_arc) else { panic!("a window") };
    s.geometry();
    let sides = s.geom().plan_edges(ElementId(on_arc));
    let near = sides.first().map(|(a, b)| (*a + *b) * 0.5).unwrap();
    let found = cc_engine::align::moved_in_plan(s.project(), s.geom(), None, ElementId(on_arc), near, &across);
    assert!(found.is_none(), "{found:?}");
    let args = json!({"id": on_arc, "reference": grid, "pick": near.to_array(), "reference_pick": [5, 1]});
    assert!(s.execute("element_align", args).is_err());
    let ElementKind::Window(after) = kind(&s, on_arc) else { panic!("a window") };
    assert_eq!(before.offset, after.offset);
}

/// In an elevation the chords an arc detail line is drawn with are not
/// taken as lines of it.
#[test]
fn arc_lines_in_an_elevation_have_no_chords() {
    let mut s = Session::default();
    let mut views = s.project().views.values();
    let south = views.find(|v| v.projection().is_some_and(|p| p.right.distance(DVec2::X) < 1e-9)).unwrap().id;
    let curves = json!([{"kind": "arc", "start": [2, 0], "end": [0, 2], "bulge": quarter()}]);
    let made = run(&mut s, "detail_line_create", json!({"view": south.0, "curves": curves}));
    let arc = made["created"][0].as_u64().unwrap_or_else(|| panic!("{made}"));
    let d = s.drawing(south).unwrap();
    let ids = std::collections::BTreeSet::from([ElementId(arc)]);
    let chord = d.prims_of(&ids).into_iter().find_map(|i| match &d.prims[i] {
        cc_views::Prim::Line { a, b, .. } => Some((*a + *b) * 0.5),
        _ => None,
    });
    let chord = chord.unwrap_or_else(|| panic!("the arc is drawn"));
    assert!(cc_engine::align::in_view(s.project(), &d, ElementId(arc), chord).is_none());
}
