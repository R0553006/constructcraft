//! Levels in elevations and sections (issue #453): the view's graphics hide
//! them by category, `level_head_set` hides one level in one view, moves
//! its heads to either end and lifts a head off its line with an elbow, so
//! levels close together stay readable; deleting a level drops its settings.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::level_head::LevelHeads;
use cc_core::{LevelId, ViewId};
use cc_engine::Session;
use cc_views::Prim;
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn elevation(s: &mut Session) -> ViewId {
    let views = run(s, "views_list", json!({"category": "elevation"}));
    ViewId(views[0]["id"].as_u64().unwrap())
}

fn texts(s: &mut Session, view: ViewId) -> Vec<String> {
    let d = s.drawing(view).unwrap();
    d.prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_levels_category_hides_the_levels_of_a_view() {
    let mut s = Session::default();
    let view = elevation(&mut s);
    let name = s.project().levels[0].name.clone();
    assert!(texts(&mut s, view).contains(&name));
    run(&mut s, "view_graphics_set", json!({"view": view.0, "category": "level", "visible": false}));
    assert!(!texts(&mut s, view).contains(&name));
    assert!(s.drawing(view).unwrap().levels.is_empty());
    run(&mut s, "undo", json!({}));
    assert!(texts(&mut s, view).contains(&name));
}

#[test]
fn a_level_hides_in_one_view_and_its_heads_move() {
    let mut s = Session::default();
    let view = elevation(&mut s);
    let (first, second) = (s.project().levels[0].clone(), s.project().levels[1].clone());
    let out = run(&mut s, "level_head_set", json!({"view": view.0, "levels": [first.name], "hidden": true}));
    assert_eq!(out["levels"][0]["hidden"], true);
    let shown = texts(&mut s, view);
    assert!(!shown.contains(&first.name) && shown.contains(&second.name));
    // Back again, with heads at both ends and the end head lifted 0.6 m.
    let out = run(
        &mut s,
        "level_head_set",
        json!({"view": view.0, "levels": [first.id.0], "hidden": false, "heads": "both", "elbow": 0.6}),
    );
    assert_eq!(out["levels"][0]["heads"], "both");
    let d = s.drawing(view).unwrap();
    let handle = d.levels.iter().find(|l| l.level == first.id).unwrap();
    assert_eq!(handle.heads.len(), 2);
    let end = handle.heads.iter().find(|h| !h.start).unwrap();
    assert!((end.point.y - end.tip.y - 0.6).abs() < 1e-9);
    let head = &s.project().view(view).unwrap().level_heads[&first.id];
    assert_eq!(head.heads, LevelHeads::Both);
    // view_get lists every level as the view shows it.
    let got = run(&mut s, "view_get", json!({"view": view.0}));
    let levels = got["level_heads"].as_array().unwrap();
    assert_eq!(levels.len(), s.project().levels.len());
    // reset puts it back as by default, and the view keeps nothing for it.
    run(&mut s, "level_head_set", json!({"view": view.0, "levels": [first.id.0], "reset": true}));
    assert!(s.project().view(view).unwrap().level_heads.is_empty());
}

#[test]
fn level_head_set_refuses_what_it_cannot_do() {
    let mut s = Session::default();
    let view = elevation(&mut s);
    let level = s.project().levels[0].id.0;
    let plans = run(&mut s, "views_list", json!({"category": "floor_plan"}));
    let plan = plans[0]["id"].as_u64().unwrap();
    for args in [
        json!({"view": plan, "levels": [level], "hidden": true}),
        json!({"view": view.0, "levels": [], "hidden": true}),
        json!({"view": view.0, "levels": [level], "heads": "left"}),
        json!({"view": view.0, "levels": [level], "elbow": 1e9}),
        json!({"view": view.0, "levels": [987654], "hidden": true}),
        json!({"view": view.0, "levels": [level], "end": 1e9}),
        json!({"view": view.0, "levels": [level], "elbow_at": -1.0}),
    ] {
        assert!(s.execute("level_head_set", args.clone()).is_err(), "{args}");
    }
    assert!(s.project().view(view).unwrap().level_heads.is_empty());
}

#[test]
fn deleting_a_level_drops_its_heads() {
    let mut s = Session::default();
    let view = elevation(&mut s);
    let made = run(&mut s, "level_create", json!({"name": "Roof", "plans": false}));
    let level = LevelId(made["id"].as_u64().unwrap());
    run(&mut s, "level_head_set", json!({"view": view.0, "levels": [level.0], "heads": "start"}));
    assert!(s.project().view(view).unwrap().level_heads.contains_key(&level));
    run(&mut s, "level_delete", json!({"level": level.0}));
    assert!(s.project().view(view).unwrap().level_heads.is_empty());
}

/// Revit's level ends: aligned levels stretch together to one x, the kink
/// of an elbow slides along the line, and `null` puts them back.
#[test]
fn level_ends_stretch_and_kinks_slide() {
    let mut s = Session::default();
    let view = elevation(&mut s);
    let ids: Vec<u64> = s.project().levels.iter().map(|l| l.id.0).collect();
    let out = run(&mut s, "level_head_set", json!({"view": view.0, "levels": ids, "end": 30.0}));
    assert!(out["levels"].as_array().unwrap().iter().all(|l| l["end"] == 30.0));
    let d = s.drawing(view).unwrap();
    assert!(d.levels.iter().all(|l| l.b.x == 30.0));
    run(&mut s, "level_head_set", json!({"view": view.0, "levels": [ids[0]], "elbow": 0.5, "elbow_at": 1.5}));
    let d = s.drawing(view).unwrap();
    let head = d.levels.iter().find(|l| l.level.0 == ids[0]).unwrap().heads[0];
    assert!((head.tip.x - head.kink.unwrap().x - 1.5).abs() < 1e-9);
    run(&mut s, "level_head_set", json!({"view": view.0, "levels": ids, "end": null, "elbow_at": null}));
    let d = s.drawing(view).unwrap();
    assert!(d.levels.iter().all(|l| l.b.x != 30.0));
}

/// Level head types: created and changed like other types, chosen per
/// level with `level_set`, drawn with their texts' templates; a wrong type
/// or style is refused.
#[test]
fn level_head_types_are_chosen_per_level() {
    let mut s = Session::default();
    let view = elevation(&mut s);
    let style = json!({"symbol": "Circle", "name": {"text": "LEVEL {Name}", "size": 3.0}});
    let made = run(&mut s, "level_head_type_create", json!({"name": "Target", "style": style}));
    let target = made["id"].as_u64().unwrap();
    let first = s.project().levels[0].clone();
    // The project's first level head type draws every level.
    assert!(texts(&mut s, view).contains(&format!("LEVEL {}", first.name)));
    let plain = run(&mut s, "level_head_type_create", json!({"name": "Plain"}))["id"].as_u64().unwrap();
    let out = run(&mut s, "level_set", json!({"level": first.id.0, "head_type": "Plain"}));
    assert_eq!(out["head_type"]["id"], plain);
    assert!(texts(&mut s, view).contains(&first.name));
    run(&mut s, "type_set", json!({"type": plain, "params": {"style": {"elevation": {"text": "FFL {Elevation}"}}}}));
    assert!(texts(&mut s, view).iter().any(|t| t.starts_with("FFL ")));
    run(&mut s, "level_set", json!({"level": first.id.0, "head_type": null}));
    assert_eq!(s.project().levels[0].head_type, None);
    for (name, args) in [
        ("level_set", json!({"level": first.id.0, "head_type": "Nothing"})),
        ("level_head_type_create", json!({"name": "Target"})),
        ("level_head_type_create", json!({"style": {"size": 1e6}})),
        ("level_head_type_create", json!({"style": {"symbol": {"Component": target}}})),
    ] {
        assert!(s.execute(name, args.clone()).is_err(), "{name} {args}");
    }
}
