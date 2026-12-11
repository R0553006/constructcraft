//! Schedules on sheets (#576): a bending schedule's rows are as tall as
//! their sketch (a straight bar's compact) or as `row_height` says, and a
//! schedule's viewport splits it into columns side by side.

use cc_core::{ViewId, ViewKind};
use cc_engine::{ErrorCode, Session};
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

/// Two reinforced beams: straight bars and stirrups.
fn beams(s: &mut Session) {
    for y in [0.0, 3.0] {
        run(s, "beam_create", json!({"start": [0.0, y], "end": [5.0, y], "top_offset": 3.0}));
    }
    run(s, "rebar_typical", json!({}));
}

fn row_height(s: &Session, view: u64) -> Option<f64> {
    match s.project().view(ViewId(view)).map(|v| &v.kind) {
        Some(ViewKind::Schedule { def, .. }) => def.bending.as_ref().and_then(|b| b.row_height),
        _ => panic!("not a schedule"),
    }
}

/// The height of a schedule's drawing on paper, millimeters (it is drawn at 1:1).
fn drawn_height(s: &mut Session, view: u64) -> f64 {
    let (lo, hi) = s.drawing(ViewId(view)).unwrap().bounds().unwrap();
    (hi.y - lo.y) * 1000.0
}

#[test]
fn bending_rows_take_the_height_of_their_sketch_or_the_one_given() {
    let mut s = Session::default();
    beams(&mut s);
    let auto = id(&run(&mut s, "bending_schedule_create", json!({})));
    let fixed = id(&run(&mut s, "bending_schedule_create", json!({"row_height": 16})));
    assert_eq!(row_height(&s, auto), None);
    assert_eq!(row_height(&s, fixed), Some(16.0));
    // Straight bars' rows are compact: the automatic table is shorter than
    // one with every sketched row as tall as a stirrup's used to be.
    let (a, f) = (drawn_height(&mut s, auto), drawn_height(&mut s, fixed));
    assert!(a < f - 10.0, "{a} {f}");

    // Changed by `schedule_set`, undone, cleared with null.
    let out = run(&mut s, "schedule_set", json!({"view": auto, "bending": {"row_height": 10}}));
    assert_eq!(out["bending"]["row_height"], json!(10.0));
    assert_eq!(row_height(&s, auto), Some(10.0));
    run(&mut s, "undo", json!({}));
    assert_eq!(row_height(&s, auto), None);
    run(&mut s, "schedule_set", json!({"view": fixed, "bending": {"row_height": null}}));
    assert_eq!(row_height(&s, fixed), None);
    assert!((drawn_height(&mut s, fixed) - a).abs() < 1e-6);

    // Out of range, unknown or not a bending schedule: refused.
    for bad in [json!({"row_height": 1}), json!({"row_height": 100}), json!({"rows": 1}), json!(3)] {
        assert_eq!(fails(&mut s, "schedule_set", json!({"view": auto, "bending": bad})), ErrorCode::InvalidArguments);
    }
    assert_eq!(fails(&mut s, "bending_schedule_create", json!({"row_height": 0})), ErrorCode::InvalidArguments);
    let plain = id(&run(&mut s, "view_create", json!({"kind": "schedule", "category": "rebar"})));
    let args = json!({"view": plain, "bending": {"row_height": 10}});
    assert_eq!(fails(&mut s, "schedule_set", args), ErrorCode::InvalidArguments);
    let args = json!({"view": auto, "params": {"def": {"bending": {"row_height": -4}}}});
    assert_eq!(fails(&mut s, "view_set", args), ErrorCode::InvalidArguments);
}

#[test]
fn crafted_row_heights_are_repaired() {
    let mut s = Session::default();
    let view = id(&run(&mut s, "bending_schedule_create", json!({"row_height": 12})));
    let text = cc_core::to_ron(s.project()).unwrap();
    for bad in ["-3.0", "1000.0", "inf", "NaN"] {
        let crafted = text.replace("row_height: Some(12.0)", &format!("row_height: Some({bad})"));
        assert_ne!(crafted, text);
        let (q, repairs) = cc_core::from_ron_with_repairs(&crafted).unwrap();
        assert!(repairs >= 1, "{bad}");
        let Some(ViewKind::Schedule { def, .. }) = q.view(ViewId(view)).map(|v| &v.kind) else { panic!() };
        assert_eq!(def.bending.as_ref().unwrap().row_height, None, "{bad}");
    }
    // A schedule without a height writes none (older files read the same).
    run(&mut s, "bending_schedule_create", json!({}));
    assert_eq!(cc_core::to_ron(s.project()).unwrap().matches("row_height").count(), 1);
}

/// The viewport of `view` on `sheet`.
fn viewport(s: &Session, sheet: u64, view: u64) -> cc_core::Viewport {
    match s.project().view(ViewId(sheet)).map(|v| &v.kind) {
        Some(ViewKind::Sheet { viewports, .. }) => viewports.iter().find(|vp| vp.view.0 == view).unwrap().clone(),
        _ => panic!("not a sheet"),
    }
}

/// How many times `text` is written on the composed sheet, and where.
fn on_sheet(s: &mut Session, sheet: u64, text: &str) -> Vec<glam::DVec2> {
    s.sheet(ViewId(sheet))
        .unwrap()
        .drawing
        .prims
        .iter()
        .filter_map(|p| match p {
            cc_views::Prim::Text { text: t, pos, .. } if t == text => Some(*pos),
            _ => None,
        })
        .collect()
}

#[test]
fn a_schedule_splits_into_columns_on_its_sheet() {
    let mut s = Session::default();
    // A wall schedule with many rows.
    for i in 0..40 {
        let y = i as f64 * 2.0;
        run(&mut s, "wall_create", json!({"start": [0.0, y], "end": [4.0, y], "height": 3.0}));
    }
    let schedule = id(&run(&mut s, "view_create", json!({"kind": "schedule", "category": "wall", "name": "Walls"})));
    let sheet = id(&run(&mut s, "view_create", json!({"kind": "sheet"})));
    run(&mut s, "sheet_place_view", json!({"sheet": sheet, "view": schedule, "center": [200, 150]}));
    let whole = s.sheet(ViewId(sheet)).unwrap().viewports[0].half;
    assert_eq!(on_sheet(&mut s, sheet, "Walls").len(), 1);

    // At most 100 mm a column: several columns, each titled, wider and lower.
    run(&mut s, "sheet_viewport_set", json!({"sheet": sheet, "view": schedule, "max_height": 100}));
    assert_eq!(viewport(&s, sheet, schedule).max_height, Some(100.0));
    let titles = on_sheet(&mut s, sheet, "Walls");
    assert!(titles.len() >= 3, "{titles:?}");
    let half = s.sheet(ViewId(sheet)).unwrap().viewports[0].half;
    assert!(half.x > 2.5 * whole.x && 2.0 * half.y <= 100.0 + 1e-6 && half.y < whole.y, "{half} {whole}");
    // The viewport stays centered where it was: its extent is every column.
    let placed = s.sheet(ViewId(sheet)).unwrap().viewports[0].clone();
    assert_eq!(placed.center, glam::DVec2::new(200.0, 150.0));
    assert!(titles.iter().all(|t| (t.x - placed.center.x).abs() <= placed.half.x + 1e-6));

    // Two columns instead; moved; undone step by step.
    let args = json!({"sheet": sheet, "view": schedule, "max_height": null, "columns": 2, "center": [210, 140]});
    run(&mut s, "sheet_viewport_set", args);
    let vp = viewport(&s, sheet, schedule);
    assert_eq!((vp.max_height, vp.columns, vp.center), (None, Some(2), glam::DVec2::new(210.0, 140.0)));
    assert_eq!(on_sheet(&mut s, sheet, "Walls").len(), 2);
    run(&mut s, "undo", json!({}));
    assert_eq!(viewport(&s, sheet, schedule).max_height, Some(100.0));
    run(&mut s, "undo", json!({}));
    assert_eq!(viewport(&s, sheet, schedule), cc_core::Viewport::new(ViewId(schedule), glam::DVec2::new(200.0, 150.0)));
    assert_eq!(on_sheet(&mut s, sheet, "Walls").len(), 1);

    // The schedule view's own drawing is never split.
    run(&mut s, "sheet_viewport_set", json!({"sheet": sheet, "view": schedule, "columns": 3}));
    let d = s.drawing(ViewId(schedule)).unwrap();
    let titles = d.prims.iter().filter(|p| matches!(p, cc_views::Prim::Text { text, .. } if text == "Walls")).count();
    assert_eq!(titles, 1);

    // Out of range, not a schedule, not on the sheet: refused.
    for bad in [json!({"max_height": 1}), json!({"max_height": 1e9}), json!({"columns": 0}), json!({"columns": 51})] {
        let mut args = bad.clone();
        args["sheet"] = json!(sheet);
        args["view"] = json!(schedule);
        assert_eq!(fails(&mut s, "sheet_viewport_set", args), ErrorCode::InvalidArguments, "{bad}");
    }
    let plan = s.project().views.values().find(|v| v.is_plan()).map(|v| v.id.0).unwrap();
    run(&mut s, "sheet_place_view", json!({"sheet": sheet, "view": plan, "move_from_sheet": true}));
    let args = json!({"sheet": sheet, "view": plan, "columns": 2});
    assert_eq!(fails(&mut s, "sheet_viewport_set", args), ErrorCode::InvalidArguments);
    run(&mut s, "sheet_viewport_set", json!({"sheet": sheet, "view": plan, "center": [100, 100]}));
    let other = id(&run(&mut s, "view_create", json!({"kind": "schedule", "category": "door"})));
    let args = json!({"sheet": sheet, "view": other, "columns": 2});
    assert_eq!(fails(&mut s, "sheet_viewport_set", args), ErrorCode::NotFound);
    // `view_set` on the sheet checks the split too.
    let mut viewports = serde_json::to_value(match &s.project().view(ViewId(sheet)).unwrap().kind {
        ViewKind::Sheet { viewports, .. } => viewports.clone(),
        _ => panic!("not a sheet"),
    })
    .unwrap();
    viewports[0]["columns"] = json!(0);
    let args = json!({"view": sheet, "params": {"viewports": viewports}});
    assert_eq!(fails(&mut s, "view_set", args), ErrorCode::InvalidArguments);
}

#[test]
fn a_bending_schedule_ends_with_its_totals_and_summary_in_the_last_column() {
    let mut s = Session::default();
    beams(&mut s);
    let view = id(&run(&mut s, "bending_schedule_create", json!({"name": "Bending"})));
    let sheet = id(&run(&mut s, "view_create", json!({"kind": "sheet"})));
    run(&mut s, "sheet_place_view", json!({"sheet": sheet, "view": view}));
    run(&mut s, "sheet_viewport_set", json!({"sheet": sheet, "view": view, "columns": 2}));
    let titles = on_sheet(&mut s, sheet, "Bending");
    assert_eq!(titles.len(), 2);
    let caption = on_sheet(&mut s, sheet, &cc_engine::i18n::tr("bending-summary"));
    assert_eq!(caption.len(), 1);
    let right = titles.iter().map(|t| t.x).fold(f64::MIN, f64::max);
    let left = titles.iter().map(|t| t.x).fold(f64::MAX, f64::min);
    assert!(caption[0].x > (left + right) / 2.0, "the summary under the last column: {caption:?} {titles:?}");
}

#[test]
fn crafted_splits_are_repaired() {
    let mut s = Session::default();
    let schedule = id(&run(&mut s, "view_create", json!({"kind": "schedule", "category": "wall"})));
    let sheet = id(&run(&mut s, "view_create", json!({"kind": "sheet"})));
    run(&mut s, "sheet_place_view", json!({"sheet": sheet, "view": schedule}));
    run(&mut s, "sheet_viewport_set", json!({"sheet": sheet, "view": schedule, "max_height": 120, "columns": 3}));
    let text = cc_core::to_ron(s.project()).unwrap();
    assert!(text.contains("max_height: Some(120.0)") && text.contains("columns: Some(3)"), "{text}");
    for (h, c) in [("-1.0", "0"), ("NaN", "4000000000"), ("inf", "51")] {
        let crafted = text
            .replace("max_height: Some(120.0)", &format!("max_height: Some({h})"))
            .replace("columns: Some(3)", &format!("columns: Some({c})"));
        let (q, repairs) = cc_core::from_ron_with_repairs(&crafted).unwrap();
        assert!(repairs >= 2, "{h} {c}: {repairs}");
        let Some(ViewKind::Sheet { viewports, .. }) = q.view(ViewId(sheet)).map(|v| &v.kind) else { panic!() };
        assert_eq!((viewports[0].max_height, viewports[0].columns), (None, None));
    }
    // A viewport that is not split writes neither (older files read the same).
    let plain = cc_core::to_ron(&cc_core::Project::from_template()).unwrap();
    assert!(!plain.contains("max_height") && !plain.contains("columns: Some"));
}
