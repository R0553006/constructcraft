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
