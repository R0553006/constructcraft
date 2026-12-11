//! Wall openings (issue #567): plain rectangular holes through a wall, with
//! no door leaf or frame, hosted like doors and windows.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{Category, ElementId, ViewId};
use cc_engine::{ErrorCode, Session};
use cc_views::{LineStyle, Prim};
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn fails(s: &mut Session, name: &str, args: Value) -> ErrorCode {
    s.execute(name, args).map(|v| panic!("{name} should fail, gave {v}")).unwrap_err().code
}

fn id(v: &Value) -> u64 {
    v["id"].as_u64().unwrap()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// A wall 4 m long and 3 m high of the 25 cm type, along +x from the origin.
fn wall(s: &mut Session) -> u64 {
    id(&run(s, "wall_create", json!({"start": [0, 0], "end": [4, 0], "type": 4, "height": 3.0})))
}

fn volume(s: &mut Session, element: u64) -> f64 {
    run(s, "element_get", json!({"id": element}))["derived"]["volume"].as_f64().unwrap()
}

fn plan(s: &mut Session) -> u64 {
    run(s, "views_list", json!({"category": "floor_plan"}))[0]["id"].as_u64().unwrap()
}

/// The wall opening types of a project, as `(name, width, height, sill)`.
fn opening_types(s: &Session) -> Vec<(String, f64, f64, f64)> {
    s.project()
        .types_of(Category::WallOpening)
        .map(|t| {
            let (w, h) = t.opening_size().unwrap();
            (t.name.clone(), w, h, t.default_sill())
        })
        .collect()
}

#[test]
fn a_wall_opening_cuts_a_hole_through_its_wall() {
    let mut s = Session::default();
    let w = wall(&mut s);
    let whole = volume(&mut s, w);
    let steps = s.doc.undo_depth();
    assert!(opening_types(&s).is_empty());

    // The first one makes the default type, 90 x 210 from the floor, in the same undo step.
    let hole = id(&run(&mut s, "wall_opening_create", json!({"wall": w, "offset": 1.0})));
    assert_eq!(s.doc.undo_depth(), steps + 1, "one undo step");
    let types = opening_types(&s);
    assert_eq!(types.len(), 1, "{types:?}");
    assert!(close(types[0].1, 0.9) && close(types[0].2, 2.1) && close(types[0].3, 0.0), "{types:?}");

    let got = run(&mut s, "element_get", json!({"id": hole}));
    assert_eq!(got["category"], "wallopening");
    let d = &got["derived"];
    for (key, value) in [("width", 0.9), ("height", 2.1), ("sill", 0.0), ("area", 0.9 * 2.1)] {
        assert!(close(d[key].as_f64().unwrap(), value), "{key}: {d}");
    }
    // The wall loses the hole through its whole thickness and is split around it.
    assert!(close(whole - volume(&mut s, w), 0.9 * 2.1 * 0.25), "{whole} {}", volume(&mut s, w));
    let g = s.geometry().walls[&ElementId(w)].clone();
    assert_eq!(g.openings.len(), 1);
    let o = &g.openings[0];
    assert!(close(o.u0, 0.55) && close(o.u1, 1.45) && close(o.z0, 0.0) && close(o.z1, 2.1), "{o:?}");
    assert!(g.recesses.is_empty());

    // Given a size and a sill, it takes (makes) the type of that size; the same size again reuses it.
    let high = id(&run(
        &mut s,
        "wall_opening_create",
        json!({"wall": w, "offset": 3.0, "width": 0.6, "height": 0.4, "sill": 1.5}),
    ));
    assert_eq!(opening_types(&s).len(), 2);
    let d = run(&mut s, "element_get", json!({"id": high}))["derived"].clone();
    assert!(close(d["width"].as_f64().unwrap(), 0.6) && close(d["sill"].as_f64().unwrap(), 1.5), "{d}");
    run(&mut s, "undo", json!({}));
    run(&mut s, "wall_opening_create", json!({"wall": w, "offset": 3.0, "width": 0.9}));
    assert_eq!(opening_types(&s).len(), 1, "the 90 x 210 type is reused");
    run(&mut s, "undo", json!({}));

    // It moves with its wall and goes with it.
    run(&mut s, "elements_move", json!({"ids": [w], "delta": [0.0, 2.0]}));
    let g = s.geometry().walls[&ElementId(w)].clone();
    assert_eq!(g.openings.len(), 1);
    assert!(close(g.origin.y, 2.0), "{:?}", g.origin);
    run(&mut s, "elements_delete", json!({"ids": [w]}));
    assert!(s.doc.project.element(ElementId(hole)).is_none(), "it goes with its wall");
}

#[test]
fn wall_opening_set_resizes_one_opening_and_keeps_the_others() {
    let mut s = Session::default();
    let w = wall(&mut s);
    let a = id(&run(&mut s, "wall_opening_create", json!({"wall": w, "offset": 1.0})));
    let b = id(&run(&mut s, "wall_opening_create", json!({"wall": w, "offset": 3.0})));
    let ty = |s: &Session, e: u64| s.project().element(ElementId(e)).unwrap().type_id;
    assert_eq!(ty(&s, a), ty(&s, b));
    let steps = s.doc.undo_depth();
    run(&mut s, "wall_opening_set", json!({"ids": [a], "width": 1.2, "height": 2.4, "sill": 0.1}));
    assert_eq!(s.doc.undo_depth(), steps + 1, "one undo step");
    assert_ne!(ty(&s, a), ty(&s, b), "the other opening keeps its type");
    let d = run(&mut s, "element_get", json!({"id": a}))["derived"].clone();
    for (key, value) in [("width", 1.2), ("height", 2.4), ("sill", 0.1)] {
        assert!(close(d[key].as_f64().unwrap(), value), "{key}: {d}");
    }
    let d = run(&mut s, "element_get", json!({"id": b}))["derived"].clone();
    assert!(close(d["width"].as_f64().unwrap(), 0.9), "{d}");
    // Back to 90 x 210: the type it had, no new one.
    run(&mut s, "wall_opening_set", json!({"ids": [a], "width": 0.9, "height": 2.1}));
    assert_eq!(ty(&s, a), ty(&s, b));
    assert_eq!(opening_types(&s).len(), 2);

    // Bad sizes and elements that are not wall openings are refused.
    assert_eq!(fails(&mut s, "wall_opening_set", json!({"ids": [a], "width": 0.0})), ErrorCode::InvalidArguments);
    assert_eq!(fails(&mut s, "wall_opening_set", json!({"ids": [w], "width": 1.0})), ErrorCode::InvalidArguments);
    assert_eq!(fails(&mut s, "wall_opening_type_create", json!({"height": -1.0})), ErrorCode::InvalidArguments);
    // A door type is not a wall opening type.
    let door = s.project().default_type(Category::Door).unwrap().0;
    assert!(s.execute("wall_opening_create", json!({"wall": w, "type": door})).is_err());
    // The sill moves through element_set too, as for doors and windows.
    run(&mut s, "element_set", json!({"id": b, "params": {"sill_height": 0.5}}));
    let d = run(&mut s, "element_get", json!({"id": b}))["derived"].clone();
    assert!(close(d["sill"].as_f64().unwrap(), 0.5), "{d}");
}

#[test]
fn plans_schedules_and_ifc_show_the_wall_opening() {
    let mut s = Session::default();
    let w = wall(&mut s);
    let hole = id(&run(&mut s, "wall_opening_create", json!({"wall": w, "offset": 2.0})));
    let view = plan(&mut s);
    let lines = |s: &mut Session, of: u64| -> Vec<(LineStyle, Option<cc_core::LinePattern>)> {
        let d = s.drawing(ViewId(view)).unwrap();
        d.prims
            .iter()
            .filter_map(|p| match p {
                Prim::Line { element: Some(e), style, pen, .. } if e.0 == of => {
                    Some((*style, pen.and_then(|p| p.pattern)))
                }
                _ => None,
            })
            .collect()
    };
    // The plan cuts at 1.2 m through the opening: no wall line crosses the gap on either face.
    let d = s.drawing(ViewId(view)).unwrap();
    for v in [-0.125, 0.125] {
        let mid = glam::DVec2::new(2.0, v);
        let closed = d.prims.iter().any(|p| match p {
            Prim::Line { a, b, element: Some(e), .. } if e.0 == w => {
                cc_geom::polygon::closest_on_segment(*a, *b, mid).0.distance(mid) < 1e-6
            }
            _ => false,
        });
        assert!(!closed, "the wall is open at {v}");
    }
    // Its head, above the cut, dashed along both faces.
    let overhead = (LineStyle::Hidden, Some(cc_core::LinePattern::Dash));
    assert_eq!(lines(&mut s, hole), vec![overhead; 2]);
    // Wholly above the cut: the wall is whole, the jambs dashed across it.
    run(&mut s, "wall_opening_set", json!({"ids": [hole], "sill": 1.5, "height": 1.0}));
    assert_eq!(lines(&mut s, hole), vec![overhead; 2]);
    // Up to the top of the wall: no head to see.
    run(&mut s, "wall_opening_set", json!({"ids": [hole], "sill": 0.0, "height": 3.0}));
    assert!(lines(&mut s, hole).is_empty(), "{:?}", lines(&mut s, hole));
    run(&mut s, "wall_opening_set", json!({"ids": [hole], "height": 2.1}));

    // A schedule of wall openings lists it; the wall's area loses the hole.
    let schedule = id(&run(&mut s, "view_create", json!({"kind": "schedule", "category": "wallopening"})));
    let table = run(&mut s, "schedule_table", json!({"view": schedule}));
    assert_eq!(table["rows"].as_array().unwrap().len(), 1, "{table}");
    let walls = id(&run(&mut s, "view_create", json!({"kind": "schedule", "category": "wall"})));
    let table = run(&mut s, "schedule_table", json!({"view": walls})).to_string();
    // 4 m x 3 m less 0.9 x 2.1.
    assert!(table.contains("10.11") || table.contains("10,11"), "{table}");

    // IFC: an opening element voiding the wall, with no door or window filling it.
    let dir = std::env::temp_dir().join(format!("ccad-wall-opening-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("opening.ifc");
    run(&mut s, "ifc_export", json!({"path": path}));
    let ifc = std::fs::read_to_string(&path).unwrap();
    let opening = ifc.lines().find(|l| l.contains("IFCOPENINGELEMENT")).expect("an opening");
    assert!(opening.contains(".OPENING.") && opening.contains("90x210"), "{opening}");
    assert_eq!(ifc.matches("IFCRELVOIDSELEMENT").count(), 1);
    assert!(!ifc.contains("IFCRELFILLSELEMENT"), "nothing fills it");
    assert!(!ifc.contains("IFCDOOR(") && !ifc.contains("IFCWINDOW("));
    assert!(ifc.contains("ConstructCAD_WallOpening"));

    // It saves and loads back.
    let ron = cc_core::to_ron(&s.doc.project).unwrap();
    let back = cc_core::from_ron(&ron).unwrap();
    assert_eq!(back.element(ElementId(hole)), s.doc.project.element(ElementId(hole)));
    let geom = cc_geom::ModelGeometry::build(&back);
    assert_eq!(geom.walls[&ElementId(w)].openings.len(), 1);
}

/// A jamb dragged in a view (issue #627): `offset` with `width` moves one
/// jamb and keeps the other, in one undo step; an opening is never put past
/// an end of its wall.
#[test]
fn wall_opening_set_moves_one_jamb_with_the_offset() {
    let mut s = Session::default();
    let w = wall(&mut s);
    let a = id(&run(&mut s, "wall_opening_create", json!({"wall": w, "offset": 1.0})));
    let hole = |s: &mut Session| {
        let g = s.geometry().walls[&ElementId(w)].clone();
        let o = g.openings.iter().find(|o| o.element == ElementId(a)).unwrap().clone();
        (o.u0, o.u1)
    };
    assert!(close(hole(&mut s).0, 0.55) && close(hole(&mut s).1, 1.45));
    let steps = s.doc.undo_depth();
    // The end jamb out to 2.0 m: 1.45 wide, centered at 1.275; the start jamb stays.
    run(&mut s, "wall_opening_set", json!({"ids": [a], "width": 1.45, "offset": 1.275}));
    assert_eq!(s.doc.undo_depth(), steps + 1, "one undo step");
    let (u0, u1) = hole(&mut s);
    assert!(close(u0, 0.55) && close(u1, 2.0), "{u0} {u1}");
    // Only moved: the size and the type stay.
    let ty = s.project().element(ElementId(a)).unwrap().type_id;
    run(&mut s, "wall_opening_set", json!({"ids": [a], "offset": 3.0}));
    assert_eq!(s.project().element(ElementId(a)).unwrap().type_id, ty);
    let (u0, u1) = hole(&mut s);
    assert!(close(u0, 2.275) && close(u1, 3.725), "{u0} {u1}");

    // Past either end of the 4 m wall: refused, and nothing changes.
    for args in [json!({"ids": [a], "offset": 3.5}), json!({"ids": [a], "width": 2.0, "offset": 0.5})] {
        assert_eq!(fails(&mut s, "wall_opening_set", args), ErrorCode::Rejected);
    }
    let (u0, u1) = hole(&mut s);
    assert!(close(u0, 2.275) && close(u1, 3.725), "{u0} {u1}");
    // Right up to the end is inside.
    run(&mut s, "wall_opening_set", json!({"ids": [a], "offset": 3.275}));
    let offset = s.project().element(ElementId(a)).and_then(|e| e.as_hosted()).unwrap().offset;
    assert!(close(offset, 3.275), "{offset}");

    // Undo puts the jamb back.
    run(&mut s, "undo", json!({}));
    run(&mut s, "undo", json!({}));
    run(&mut s, "undo", json!({}));
    let (u0, u1) = hole(&mut s);
    assert!(close(u0, 0.55) && close(u1, 1.45), "{u0} {u1}");
}

/// A ray through a wall opening's hole picks the opening, which has no
/// solid of its own (issue #627); beside it the wall is picked, and a
/// hidden category is not.
#[test]
fn a_ray_through_the_hole_picks_the_wall_opening() {
    use glam::DVec3;
    let mut s = Session::default();
    let w = wall(&mut s);
    let hole = id(&run(&mut s, "wall_opening_create", json!({"wall": w, "offset": 1.0, "sill": 0.5})));
    let geom = s.geometry();
    let ray = |x: f64, z: f64, dir: f64| cc_geom::Ray { origin: DVec3::new(x, -5.0 * dir, z), dir: DVec3::Y * dir };
    // Through the middle of the hole, from either face.
    for dir in [1.0, -1.0] {
        let (picked, t) = geom.pick(ray(1.0, 1.5, dir), &[]).unwrap();
        assert_eq!(picked, ElementId(hole));
        assert!(close(t, 5.0 - 0.125), "{t}");
    }
    // Beside it, below its sill and above its head: the wall.
    for (x, z) in [(2.5, 1.5), (1.0, 0.25), (1.0, 2.8)] {
        assert_eq!(geom.pick(ray(x, z, 1.0), &[]).map(|h| h.0), Some(ElementId(w)), "{x} {z}");
    }
    // Hidden wall openings let the ray through.
    assert_eq!(geom.pick(ray(1.0, 1.5, 1.0), &[Category::WallOpening]), None);
    let (g, o) = geom.hole_of(ElementId(hole)).unwrap();
    assert_eq!(g.element, ElementId(w));
    assert!(close(o.z0, 0.5) && close(o.z1, 2.6), "{o:?}");
}

/// Clicked inside its hole, a wall opening is picked in a plan whose cut
/// passes through it and in elevations, where nothing of it is drawn
/// (issue #627); the wall beside it is still the wall.
#[test]
fn plans_and_elevations_pick_the_wall_opening_inside_its_hole() {
    use glam::DVec2;
    let mut s = Session::default();
    let w = wall(&mut s);
    let hole = id(&run(&mut s, "wall_opening_create", json!({"wall": w, "offset": 1.0, "height": 3.0})));
    let view = plan(&mut s);
    let d = s.drawing(ViewId(view)).unwrap();
    assert_eq!(d.hit_test(DVec2::new(1.0, 0.05), 0.01), Some(ElementId(hole)));
    assert_eq!(d.hit_test(DVec2::new(2.5, 0.05), 0.01), Some(ElementId(w)));
    // A box around the gap takes it.
    assert!(d.elements_in(DVec2::new(0.5, -0.2), DVec2::new(1.5, 0.2), true).contains(&ElementId(hole)));

    // Every elevation facing the wall picks it in the middle of the hole.
    let elevations = run(&mut s, "views_list", json!({"category": "elevation"}));
    let mut seen = 0;
    for v in elevations.as_array().unwrap() {
        let view = ViewId(v["id"].as_u64().unwrap());
        let Some(projection) = s.project().view(view).unwrap().projection() else { continue };
        if projection.right.x.abs() < 0.5 {
            continue;
        }
        let at = projection.project(DVec2::new(1.0, 0.0), 1.5);
        let d = s.drawing(view).unwrap();
        assert_eq!(d.hit_test(at, 0.01), Some(ElementId(hole)), "{}", v["name"]);
        seen += 1;
    }
    assert!(seen >= 2, "{elevations}");
}
