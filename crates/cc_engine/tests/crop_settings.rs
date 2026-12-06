//! Crop settings (Revit's Crop View, Crop Region Visible and Annotation
//! Crop): Crop View switches the clipping on and off without losing the
//! crop, the boundary never reaches the drawing unless it is printed, and
//! none of it moves the marks of the view in other views.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::ViewId;
use cc_engine::Session;
use cc_views::{LineStyle, Prim};
use glam::DVec2;
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn first_plan(s: &mut Session) -> ViewId {
    let plans = run(s, "views_list", json!({"category": "floor_plan"}));
    ViewId(plans[0]["id"].as_u64().unwrap())
}

/// The rightmost point of the lines of elements in a view's drawing.
fn rightmost(s: &mut Session, view: ViewId) -> f64 {
    let d = s.drawing(view).unwrap();
    d.own_prims()
        .iter()
        .filter_map(|p| match p {
            Prim::Line { a, b, element: Some(_), .. } => Some(a.x.max(b.x)),
            _ => None,
        })
        .fold(f64::NEG_INFINITY, f64::max)
}

/// A plan with a 10 m wall, cropped to its first 4 m.
fn cropped_plan() -> (Session, ViewId) {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    run(&mut s, "wall_create", json!({"start": [0.0, 0.0], "end": [10.0, 0.0]}));
    run(&mut s, "view_set", json!({"view": plan.0, "crop": [[-1.0, -2.0], [4.0, 2.0]]}));
    (s, plan)
}

#[test]
fn crop_view_switches_the_clipping_and_keeps_the_crop() {
    let (mut s, plan) = cropped_plan();
    let out = run(&mut s, "view_get", json!({"view": plan.0}));
    assert_eq!(out["crop_settings"]["active"], true, "a crop clips by default");
    assert_eq!(out["crop_settings"]["visible"], false);
    assert!(rightmost(&mut s, plan) <= 4.0 + 1e-9);

    let out = run(&mut s, "view_set", json!({"view": plan.0, "crop_settings": {"active": false}}));
    assert_eq!(out["crop_settings"]["active"], false);
    assert_eq!(out["crop"], json!([[-1.0, -2.0], [4.0, 2.0]]), "the crop is kept");
    assert!(rightmost(&mut s, plan) > 9.0, "nothing is clipped");

    // One undo step brings the clipping back.
    run(&mut s, "undo", json!({}));
    assert!(rightmost(&mut s, plan) <= 4.0 + 1e-9);
}

#[test]
fn the_boundary_shows_on_screen_only_unless_printed() {
    let (mut s, plan) = cropped_plan();
    let boundary_lines = |s: &mut Session| {
        let d = s.drawing(plan).unwrap();
        d.prims
            .iter()
            .filter(|p| matches!(p, Prim::Line { style: LineStyle::Annotation, element: None, pen: Some(_), .. }))
            .count()
    };
    let before = boundary_lines(&mut s);
    run(&mut s, "view_set", json!({"view": plan.0, "crop_settings": {"visible": true}}));
    assert_eq!(boundary_lines(&mut s), before, "visible alone draws nothing on paper");
    run(&mut s, "view_set", json!({"view": plan.0, "crop_settings": {"printed": true, "annotation": true}}));
    assert_eq!(boundary_lines(&mut s), before + 8, "the crop and the annotation crop");
}

#[test]
fn settings_are_checked() {
    let (mut s, plan) = cropped_plan();
    let bad = |s: &mut Session, patch: Value| s.execute("view_set", json!({"view": plan.0, "crop_settings": patch}));
    assert!(bad(&mut s, json!({"offsets": {"left": -1.0}})).is_err());
    assert!(bad(&mut s, json!({"offsets": {"top": 500.0}})).is_err());
    assert!(bad(&mut s, json!({"zoom": true})).is_err(), "unknown field");
    let out = run(&mut s, "view_set", json!({"view": plan.0, "crop_settings": {"offsets": {"left": 25.0}}}));
    assert_eq!(out["crop_settings"]["offsets"]["left"], 25.0);
    assert_eq!(out["crop_settings"]["offsets"]["top"], 10.0, "other sides keep theirs");
    // Views that cannot be cropped take none.
    let views = run(&mut s, "views_list", json!({"category": "three_d"}));
    let three_d = views[0]["id"].as_u64().unwrap();
    assert!(s.execute("view_set", json!({"view": three_d, "crop_settings": {"visible": true}})).is_err());
    assert!(run(&mut s, "view_get", json!({"view": three_d}))["crop_settings"].is_null());
}

#[test]
fn a_section_crop_does_not_move_its_line_in_the_plan() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    run(&mut s, "wall_create", json!({"start": [0.0, 0.0], "end": [10.0, 0.0]}));
    let section = run(&mut s, "view_create", json!({"kind": "section", "start": [2.0, -3.0], "end": [2.0, 3.0]}));
    let section = ViewId(section["id"].as_u64().unwrap());
    let mark = |s: &mut Session| {
        let d = s.drawing(plan).unwrap();
        let m = d.sections.iter().find(|m| m.view == section).expect("the section's line");
        (m.start, m.end)
    };
    let before = mark(&mut s);
    // Crop the section to a sliver, then show, hide and switch off its crop.
    run(&mut s, "view_set", json!({"view": section.0, "crop": [[0.0, 0.0], [0.5, 0.5]]}));
    for patch in [json!({"visible": true}), json!({"visible": false}), json!({"active": false})] {
        run(&mut s, "view_set", json!({"view": section.0, "crop_settings": patch}));
        assert_eq!(mark(&mut s), before, "the plan's section line stays");
    }
    assert!(before.0.distance(DVec2::new(2.0, -3.0)) < 1e-9 || before.1.distance(DVec2::new(2.0, -3.0)) < 1e-9);
}

#[test]
fn a_viewport_title_moves_and_stretches_and_its_crop_shows_on_request() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    let sheet = run(&mut s, "view_create", json!({"kind": "sheet"}));
    let sheet = sheet["id"].as_u64().unwrap();
    run(
        &mut s,
        "sheet_place_view",
        json!({"sheet": sheet, "view": plan.0, "center": [200.0, 150.0], "move_from_sheet": true}),
    );
    let viewport = |s: &mut Session| run(s, "view_get", json!({"view": sheet}))["params"]["viewports"][0].clone();
    let mut vp = viewport(&mut s);
    assert!(vp.get("title_offset").is_none() && vp.get("show_crop").is_none(), "defaults are not written: {vp}");
    vp["title_offset"] = json!([12.0, -8.0]);
    vp["title_line"] = json!(45.0);
    vp["show_crop"] = json!(true);
    run(&mut s, "view_set", json!({"view": sheet, "params": {"viewports": [vp]}}));
    let got = viewport(&mut s);
    assert_eq!(got["title_offset"], json!([12.0, -8.0]));
    assert_eq!(got["title_line"], 45.0);
    assert_eq!(got["show_crop"], true);
    assert_eq!(got["center"], json!([200.0, 150.0]), "the viewport stays put");
    // Out of limits.
    for (field, bad) in [("title_line", json!(1.0)), ("title_line", json!(1e6)), ("title_offset", json!([1e7, 0.0]))] {
        let mut wrong = got.clone();
        wrong[field] = bad;
        assert!(s.execute("view_set", json!({"view": sheet, "params": {"viewports": [wrong]}})).is_err(), "{field}");
    }
    run(&mut s, "undo", json!({}));
    assert!(viewport(&mut s).get("title_offset").is_none());
}
