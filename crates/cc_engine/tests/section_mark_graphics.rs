//! The look of section marks (#599): the section line's pattern or line
//! style in the mark type, the Section Marks category's overrides in a
//! view's graphics, the far clip line left to the app, and Align on a
//! section's line.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{LinePattern, ViewId};
use cc_engine::{ErrorCode, Session};
use cc_views::{LineStyle, Pen, Prim};
use glam::DVec2;
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn fails(s: &mut Session, name: &str, args: Value) -> ErrorCode {
    s.execute(name, args).map(|v| panic!("{name} should fail, gave {v}")).unwrap_err().code
}

fn first_plan(s: &mut Session) -> ViewId {
    let plans = run(s, "views_list", json!({"category": "floor_plan"}));
    ViewId(plans[0]["id"].as_u64().unwrap())
}

fn section(s: &mut Session, start: [f64; 2], end: [f64; 2]) -> ViewId {
    let out = run(s, "view_create", json!({"kind": "section", "start": start, "end": end, "depth": 4.0}));
    ViewId(out["id"].as_u64().unwrap())
}

/// The pens of the section lines (dash-dot style) a plan draws.
fn section_line_pens(s: &mut Session, plan: ViewId) -> Vec<Option<Pen>> {
    s.drawing(plan)
        .unwrap()
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Line { style: LineStyle::Center, element: None, pen, .. } => Some(*pen),
            _ => None,
        })
        .collect()
}

#[test]
fn a_mark_type_draws_the_section_line_in_its_pattern_or_line_style() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    section(&mut s, [0.0, 0.0], [10.0, 0.0]);
    // Plans have always drawn it dash-dot.
    let pens = section_line_pens(&mut s, plan);
    assert_eq!(pens.len(), 1);
    assert_eq!(pens[0].and_then(|p| p.pattern), Some(LinePattern::DashDot));

    run(&mut s, "view_mark_type_create", json!({"kind": "section", "style": {"line_pattern": "dash"}}));
    // The project's first section mark type marks the sections without one.
    let types = run(&mut s, "types_list", json!({"category": "viewmark"}));
    let first = types.as_array().unwrap().iter().map(|t| t["id"].as_u64().unwrap()).min().unwrap();
    run(&mut s, "type_set", json!({"type": first, "params": {"style": {"line_pattern": "Dot", "line_weight": 0.35}}}));
    let pen = section_line_pens(&mut s, plan)[0].unwrap();
    assert_eq!((pen.pattern, pen.weight), (Some(LinePattern::Dot), Some(0.35)));

    // A project line style by name: its weight, color and pattern draw the line.
    run(
        &mut s,
        "line_style_create",
        json!({"name": "Corte", "weight": 0.5, "color": [200, 0, 0], "pattern": "short_dash"}),
    );
    run(&mut s, "type_set", json!({"type": first, "params": {"style": {"line_style": "Corte"}}}));
    let pen = section_line_pens(&mut s, plan)[0].unwrap();
    assert_eq!((pen.pattern, pen.weight, pen.color), (Some(LinePattern::ShortDash), Some(0.5), Some([200, 0, 0])));
    let got = run(&mut s, "type_get", json!({"type": first}));
    assert!(got["params"]["style"]["line_style"]["Project"].is_u64(), "{got}");

    // An unknown style is refused; deleting the style moves the mark to the replacement.
    assert_eq!(
        fails(&mut s, "type_set", json!({"type": first, "params": {"style": {"line_style": "nope"}}})),
        ErrorCode::InvalidArguments
    );
    run(&mut s, "line_style_delete", json!({"style": "Corte", "replace_with": "dashed"}));
    let pen = section_line_pens(&mut s, plan)[0].unwrap();
    assert_eq!((pen.pattern, pen.weight), (Some(LinePattern::Dash), Some(0.18)));
    // Null goes back to the type's own pen.
    run(&mut s, "type_set", json!({"type": first, "params": {"style": {"line_style": null}}}));
    let pen = section_line_pens(&mut s, plan)[0].unwrap();
    assert_eq!((pen.pattern, pen.weight), (Some(LinePattern::Dot), Some(0.35)));
}

#[test]
fn a_line_style_counts_and_releases_the_mark_types_drawn_with_it() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    section(&mut s, [0.0, 0.0], [10.0, 0.0]);
    run(&mut s, "view_mark_type_create", json!({"kind": "section", "style": {"line_pattern": "dot"}}));
    let types = run(&mut s, "types_list", json!({"category": "viewmark"}));
    let first = types.as_array().unwrap().iter().map(|t| t["id"].as_u64().unwrap()).min().unwrap();
    run(&mut s, "line_style_create", json!({"name": "Corte", "weight": 0.5, "pattern": "short_dash"}));
    run(&mut s, "type_set", json!({"type": first, "params": {"style": {"line_style": "Corte"}}}));
    let styles = run(&mut s, "line_styles_list", json!({}));
    let corte = styles.as_array().unwrap().iter().find(|x| x["name"] == "Corte").unwrap().clone();
    assert_eq!(corte["used_by"], json!(1), "{corte}");
    // Deleted without a replacement, the mark goes back to its type's own pen
    // (dash-dot, as a file whose style is gone is repaired), not a thin line.
    let out = run(&mut s, "line_style_delete", json!({"style": "Corte"}));
    assert_eq!(out["moved"], json!(1));
    let pen = section_line_pens(&mut s, plan)[0].unwrap();
    assert_eq!(pen.pattern, Some(LinePattern::DashDot));
}

#[test]
fn an_unknown_line_pattern_lists_the_codes() {
    let mut s = Session::default();
    let err =
        s.execute("view_mark_type_create", json!({"kind": "section", "style": {"line_pattern": "wavy"}})).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArguments);
    assert!(err.message.contains("dash_dot"), "{}", err.message);
}

#[test]
fn the_section_mark_category_draws_halftone_and_its_line_overrides() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    section(&mut s, [0.0, 0.0], [10.0, 0.0]);
    let pen = section_line_pens(&mut s, plan)[0].unwrap();
    assert!(!pen.halftone);
    let overrides =
        json!({"halftone": true, "projection_lines": {"color": [0, 128, 0], "weight": 0.5, "pattern": "Dash"}});
    let out =
        run(&mut s, "view_graphics_set", json!({"view": plan.0, "category": "sectionmark", "overrides": overrides}));
    let cat = out["categories"].as_array().unwrap().iter().find(|c| c["category"] == "sectionmark").unwrap();
    assert_eq!(cat["overrides"]["halftone"], json!(true));
    let pen = section_line_pens(&mut s, plan)[0].unwrap();
    assert!(pen.halftone);
    assert_eq!((pen.color, pen.weight, pen.pattern), (Some([0, 128, 0]), Some(0.5), Some(LinePattern::Dash)));
    // The heads go faint too: their texts and outlines take the color, halftone.
    let d = s.drawing(plan).unwrap();
    let faint = cc_views::halftone([0, 128, 0]);
    assert!(
        d.prims.iter().any(|p| matches!(p, Prim::Text { color: Some(c), element: None, .. } if *c == faint)),
        "the head's texts are faint"
    );
    // Reset: the mark is drawn as before.
    run(&mut s, "view_graphics_set", json!({"view": plan.0, "category": "sectionmark", "reset": true}));
    assert!(!section_line_pens(&mut s, plan)[0].unwrap().halftone);
}

#[test]
fn plans_leave_out_the_far_clip_line() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    section(&mut s, [0.0, 0.0], [10.0, 0.0]);
    // Depth 4 m: the far line would run at y = -4 (the section looks along -perp).
    let d = s.drawing(plan).unwrap();
    let far = d.prims.iter().any(|p| {
        matches!(p, Prim::Line { a, b, element: None, .. } if (a.y.abs() - 4.0).abs() < 1e-6 && (b.y.abs() - 4.0).abs() < 1e-6)
    });
    assert!(!far, "no far clip line in the plan");
    assert_eq!(
        cc_views::section_far_line(DVec2::ZERO, DVec2::new(10.0, 0.0), 4.0),
        Some((DVec2::new(0.0, -4.0), DVec2::new(10.0, -4.0)))
    );
}

#[test]
fn a_section_aligns_onto_a_skewed_wall() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    // A wall at 30°, its location line through the origin.
    let dir = DVec2::from_angle(30f64.to_radians());
    let end = dir * 8.0;
    let wall = run(&mut s, "wall_create", json!({"start": [0.0, 0.0], "end": end.to_array()}));
    let wall = wall["id"].as_u64().unwrap();
    let sec = section(&mut s, [2.0, 5.0], [8.0, 5.0]);
    run(&mut s, "view_set", json!({"view": sec.0, "params": {"segments": [1.5, 1.5]}}));
    let before = s.project().view(sec).unwrap().kind.clone();
    let cc_core::ViewKind::Section { depth, .. } = before else { panic!("a section") };
    let undo = s.doc.undo_depth();

    // No reference pick: the wall's location line.
    run(&mut s, "section_align", json!({"section": sec.0, "reference": wall, "pick": [5.0, 5.0]}));
    assert_eq!(s.doc.undo_depth(), undo + 1, "one undo step");
    let cc_core::ViewKind::Section { start, end: e, depth: d, segments } = s.project().view(sec).unwrap().kind else {
        panic!("a section")
    };
    // On the wall's line, parallel to it, as long as before, looking the same way as near as it can.
    for q in [start, e] {
        assert!(q.perp_dot(dir).abs() < 1e-9, "{q} on the line");
    }
    assert!(((e - start).length() - 6.0).abs() < 1e-9);
    assert!((e - start).normalize().dot(dir) > 0.999, "kept its direction");
    assert_eq!((d, segments), (depth, Some([1.5, 1.5])));
    // The plan still marks it, now along the wall.
    let pens = section_line_pens(&mut s, plan);
    assert!(!pens.is_empty());

    // Only sections.
    assert_eq!(
        fails(&mut s, "section_align", json!({"section": plan.0, "reference": wall})),
        ErrorCode::InvalidArguments
    );
    s.doc.undo();
    let cc_core::ViewKind::Section { start, .. } = s.project().view(sec).unwrap().kind else { panic!("a section") };
    assert_eq!(start, DVec2::new(2.0, 5.0));
}
