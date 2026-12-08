//! Room separation lines (issue #642): lines with no body that bound rooms
//! like room-bounding walls, so spaces open to each other are separate rooms.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{Category, ElementId, ElementKind};
use cc_engine::{ErrorCode, Session};
use cc_views::Prim;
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

fn area(s: &mut Session, room: u64) -> Option<f64> {
    run(s, "element_get", json!({"id": room}))["derived"]["area"].as_f64()
}

/// Four walls around 8 x 6 m between their center lines (7.85 x 5.85 inside).
fn walls(s: &mut Session) -> Vec<u64> {
    let corners = [[0.0, 0.0], [8.0, 0.0], [8.0, 6.0], [0.0, 6.0]];
    (0..4)
        .map(|i| id(&run(s, "wall_create", json!({"start": corners[i], "end": corners[(i + 1) % 4], "height": 3.0}))))
        .collect()
}

fn plan(s: &Session) -> u64 {
    let p = s.project();
    p.views.values().find(|v| matches!(v.kind, cc_core::ViewKind::FloorPlan { .. })).map(|v| v.id.0).unwrap()
}

/// The lines a view draws for an element.
fn lines_of(s: &mut Session, view: u64, element: u64) -> usize {
    let d = s.drawing(cc_core::ViewId(view)).unwrap();
    d.prims.iter().filter(|p| matches!(p, Prim::Line { .. }) && p.element() == Some(ElementId(element))).count()
}

#[test]
fn a_separation_line_splits_an_open_space_into_rooms() {
    let mut s = Session::default();
    walls(&mut s);
    assert!(s.project().default_type(Category::RoomSeparator).is_none(), "the template has no separator type");
    let hall = id(&run(&mut s, "room_create", json!({"point": [1.0, 3.0], "name": "Hall"})));
    let whole = 7.85 * 5.85;
    assert!((area(&mut s, hall).unwrap() - whole).abs() < 1e-6);
    // The first line brings its type, in one undo step; drawn between the walls' center lines.
    let depth = s.doc.undo_depth();
    let line = run(&mut s, "room_separator_create", json!({"start": [3.0, 0.0], "end": [3.0, 6.0]}));
    assert_eq!(s.doc.undo_depth(), depth + 1);
    assert_eq!(line["category"], "roomseparator");
    let line = id(&line);
    // The hall stops at it, and the space on the other side takes a room of its own.
    let left = 2.925 * 5.85;
    assert!((area(&mut s, hall).unwrap() - left).abs() < 1e-6);
    let living = id(&run(&mut s, "room_create", json!({"point": [6.0, 3.0], "name": "Living"})));
    assert!((area(&mut s, living).unwrap() - (whole - left)).abs() < 1e-6);
    // Both are rows of the room schedule, with their own areas.
    let rooms = run(&mut s, "elements_list", json!({"category": "room"}));
    assert_eq!(rooms.as_array().unwrap().len(), 2);
    // A second line reuses the type.
    let types = s.project().types_of(Category::RoomSeparator).count();
    let other = id(&run(&mut s, "room_separator_create", json!({"start": [3.0, 3.0], "end": [8.0, 3.0]})));
    assert_eq!(s.project().types_of(Category::RoomSeparator).count(), types);
    assert!((area(&mut s, living).unwrap() - 4.925 * 2.925).abs() < 1e-6);
    run(&mut s, "elements_delete", json!({"ids": [other]}));
    // Moved, the rooms follow it.
    run(&mut s, "elements_move", json!({"ids": [line], "delta": [1.0, 0.0]}));
    assert!((area(&mut s, hall).unwrap() - 3.925 * 5.85).abs() < 1e-6);
    // Stopping short of the far wall it bounds nothing: the rooms are one space again.
    run(&mut s, "element_set", json!({"id": line, "params": {"end": [4.0, 4.0]}}));
    assert!((area(&mut s, hall).unwrap() - whole).abs() < 1e-6);
    assert!((area(&mut s, living).unwrap() - whole).abs() < 1e-6);
    run(&mut s, "undo", json!({}));
    assert!((area(&mut s, hall).unwrap() - 3.925 * 5.85).abs() < 1e-6);
    // Plans of its level draw it as a line, which the view's graphics hide by category.
    let view = plan(&s);
    assert_eq!(lines_of(&mut s, view, line), 1);
    run(&mut s, "view_graphics_set", json!({"view": view, "category": "roomseparator", "visible": false}));
    assert_eq!(lines_of(&mut s, view, line), 0);
    // It has no body: no solid in the model, nothing to measure.
    assert!(s.geometry().solids.iter().all(|x| x.element.0 != line));
    // Deleted, the hall takes the whole space back.
    run(&mut s, "elements_delete", json!({"ids": [line]}));
    assert!((area(&mut s, hall).unwrap() - whole).abs() < 1e-6);
}

#[test]
fn separation_lines_are_checked_saved_and_edited_as_lines() {
    let mut s = Session::default();
    let walls = walls(&mut s);
    assert_eq!(
        fails(&mut s, "room_separator_create", json!({"start": [3.0, 0.0], "end": [3.0, 0.0]})),
        ErrorCode::InvalidArguments
    );
    assert_eq!(
        fails(&mut s, "room_separator_create", json!({"start": [3.0, 0.0], "end": [3.0, 6.0], "level": "nowhere"})),
        ErrorCode::NotFound
    );
    let line = id(&run(&mut s, "room_separator_create", json!({"start": [3.0, 0.0], "end": [3.0, 6.0]})));
    let room = id(&run(&mut s, "room_create", json!({"point": [1.0, 3.0]})));
    // A line cannot be edited into nothing.
    assert!(s.execute("element_set", json!({"id": line, "params": {"end": [3.0, 0.0]}})).is_err());
    // Saved and reopened, it still bounds the room.
    let text = cc_core::to_ron(s.project()).unwrap();
    let (loaded, repairs) = cc_core::from_ron_with_repairs(&text).unwrap();
    assert_eq!(repairs, 0);
    assert!(matches!(loaded.element(ElementId(line)).map(|e| &e.kind), Some(ElementKind::RoomSeparator(_))));
    // A crafted file with a line that is not finite loses the line, not the project.
    let mut bad = s.project().clone();
    if let Some(ElementKind::RoomSeparator(l)) = bad.elements.get_mut(&ElementId(line)).map(|e| &mut e.kind) {
        l.end.x = f64::NAN;
    }
    assert!(bad.repair() >= 1);
    assert!(bad.element(ElementId(line)).is_none());
    // A mirrored copy bounds the other side.
    run(&mut s, "elements_mirror", json!({"ids": [line], "axis": [[4.0, 0.0], [4.0, 1.0]]}));
    assert!((area(&mut s, room).unwrap() - 2.925 * 5.85).abs() < 1e-6);
    let middle = id(&run(&mut s, "room_create", json!({"point": [4.0, 3.0]})));
    assert!((area(&mut s, middle).unwrap() - 2.0 * 5.85).abs() < 1e-6);
    // A line short of the far wall is extended to it like any line, and then bounds.
    let short = id(&run(&mut s, "room_separator_create", json!({"start": [4.0, 0.0], "end": [4.0, 3.0]})));
    assert!((area(&mut s, middle).unwrap() - 2.0 * 5.85).abs() < 1e-6);
    run(&mut s, "trim_extend", json!({"id": short, "pick": [4.0, 2.9], "reference": walls[2]}));
    let extended = run(&mut s, "element_get", json!({"id": short}));
    assert!((extended["derived"]["length"].as_f64().unwrap() - 6.0).abs() < 1e-9, "{extended}");
    assert!((area(&mut s, middle).unwrap() - 1.0 * 5.85).abs() < 1e-6);
    // Split in two, both parts keep bounding.
    let lines = |s: &Session| s.project().elements_of(Category::RoomSeparator).count();
    let before = lines(&s);
    run(&mut s, "element_split", json!({"id": short, "point": [4.0, 3.0]}));
    assert_eq!(lines(&s), before + 1);
    assert!((area(&mut s, middle).unwrap() - 1.0 * 5.85).abs() < 1e-6);
}
