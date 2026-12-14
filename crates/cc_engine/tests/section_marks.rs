//! Section marks in plans: the NBR 6492 head, a split line, moving and
//! flipping a section through `view_set`.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{ViewId, ViewKind};
use cc_engine::Session;
use cc_views::{Prim, SectionHandle};
use glam::DVec2;
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn first_plan(s: &mut Session) -> ViewId {
    let plans = run(s, "views_list", json!({"category": "floor_plan"}));
    ViewId(plans[0]["id"].as_u64().unwrap())
}

fn mark(s: &mut Session, plan: ViewId, section: ViewId) -> SectionHandle {
    let d = s.drawing(plan).unwrap();
    d.sections.iter().find(|h| h.view == section).cloned().expect("the section's mark")
}

fn texts(s: &mut Session, plan: ViewId) -> Vec<String> {
    let d = s.drawing(plan).unwrap();
    d.prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_section_mark_is_split_moved_and_flipped() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    run(&mut s, "view_set", json!({"view": plan.0, "scale": 100}));
    let out = run(&mut s, "view_create", json!({"kind": "section", "start": [0.0, 0.0], "end": [10.0, 0.0]}));
    let section = ViewId(out["id"].as_u64().unwrap());

    // A 12 mm head at 1:100 is 0.6 m across; the line starts at the
    // triangle's base, twice the circle wide.
    let m = mark(&mut s, plan, section);
    assert!((m.radius - 0.6).abs() < 1e-9, "{}", m.radius);
    assert_eq!(m.pieces.len(), 1);
    assert!((m.pieces[0].0.x - 1.2).abs() < 1e-9 && (m.pieces[0].1.x - 8.8).abs() < 1e-9, "{:?}", m.pieces);
    assert!(m.hits(DVec2::new(5.0, 0.05), 0.1), "on the line");
    assert!(m.hits(DVec2::new(10.3, 0.3), 0.0), "in a head");

    // Split: a piece next to each head, nothing in the middle.
    run(&mut s, "view_set", json!({"view": section.0, "params": {"segments": [2.5, 3.0]}}));
    let m = mark(&mut s, plan, section);
    assert_eq!(m.pieces.len(), 2, "{:?}", m.pieces);
    assert!(!m.hits(DVec2::new(5.0, 0.0), 0.1), "the gap is not the mark");
    assert!(m.hits(DVec2::new(2.0, 0.0), 0.1));
    assert_eq!(m.segment_ends(), Some([DVec2::new(2.5, 0.0), DVec2::new(7.0, 0.0)]));

    // Moved: both ends by the same step, the split kept.
    run(&mut s, "view_set", json!({"view": section.0, "params": {"start": [0.0, 2.0], "end": [10.0, 2.0]}}));
    let m = mark(&mut s, plan, section);
    assert_eq!((m.start, m.end, m.segments), (DVec2::new(0.0, 2.0), DVec2::new(10.0, 2.0), Some([2.5, 3.0])));

    // Flipped: the ends swap and each piece stays by its head.
    let mut kind = s.project().view(section).unwrap().kind.clone();
    assert!(kind.flip_section());
    let ViewKind::Section { start, end, segments, .. } = kind else { panic!("a section") };
    assert_eq!((start, end, segments), (DVec2::new(10.0, 2.0), DVec2::new(0.0, 2.0), Some([3.0, 2.5])));
    let params = json!({"start": start.to_array(), "end": end.to_array(), "segments": segments});
    run(&mut s, "view_set", json!({"view": section.0, "params": params}));
    let m = mark(&mut s, plan, section);
    assert_eq!(m.segment_ends(), Some([DVec2::new(7.0, 2.0), DVec2::new(2.5, 2.0)]));

    // Whole again.
    run(&mut s, "view_set", json!({"view": section.0, "params": {"segments": null}}));
    assert_eq!(mark(&mut s, plan, section).pieces.len(), 1);

    // A split piece cannot be negative.
    assert!(s.execute("view_set", json!({"view": section.0, "params": {"segments": [-1.0, 2.0]}})).is_err());
}

#[test]
fn a_section_head_shows_its_drawing_and_sheet_numbers() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    let out = run(
        &mut s,
        "view_create",
        json!({"kind": "section", "name": "Corte A", "start": [0.0, 0.0], "end": [8.0, 0.0]}),
    );
    let section = ViewId(out["id"].as_u64().unwrap());
    // On no sheet: a dash over a dash, never a word of its name (#574).
    let t = texts(&mut s, plan);
    assert!(!t.iter().any(|x| x == "A"), "{t:?}");
    assert_eq!(t.iter().filter(|x| *x == "-").count(), 4, "{t:?}");
    // On a sheet: the drawing's number over the sheet's.
    let sheet = run(&mut s, "view_create", json!({"kind": "sheet"}));
    run(&mut s, "sheet_place_view", json!({"sheet": sheet["id"], "view": section.0}));
    let number = s.project().view(ViewId(sheet["id"].as_u64().unwrap())).and_then(|v| match &v.kind {
        ViewKind::Sheet { number, .. } => Some(number.clone()),
        _ => None,
    });
    let t = texts(&mut s, plan);
    assert_eq!(t.iter().filter(|x| *x == "1").count(), 2, "{t:?}");
    assert_eq!(t.iter().filter(|x| Some(*x) == number.as_ref()).count(), 2, "{t:?}");
}

/// A plan hides the head at one end of a section's line: the line, the
/// other head and the other plans stay as they were.
#[test]
fn a_plan_hides_one_head_of_a_section() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    let other = run(&mut s, "view_duplicate", json!({"view": plan.0}));
    let other = ViewId(other["id"].as_u64().unwrap());
    let out = run(&mut s, "view_create", json!({"kind": "section", "start": [0.0, 0.0], "end": [10.0, 0.0]}));
    let section = ViewId(out["id"].as_u64().unwrap());
    let dashes = |s: &mut Session, plan| texts(s, plan).iter().filter(|t| *t == "–" || *t == "-" || *t == "—").count();
    let (whole, before) = (mark(&mut s, plan, section), dashes(&mut s, plan));
    let heads =
        |s: &mut Session, plan| mark(s, plan, section).shown_heads().map(|(start, _)| start).collect::<Vec<_>>();
    assert_eq!(heads(&mut s, plan), [true, false]);

    let hide = |ends: &str| json!({"plan": plan.0, "section": section.0, "ends": ends});
    run(&mut s, "section_heads_hide", hide("start"));
    assert_eq!(heads(&mut s, plan), [false], "the end's head stays");
    assert_eq!(heads(&mut s, other), [true, false], "only in this plan");
    let m = mark(&mut s, plan, section);
    assert_eq!(m.pieces, whole.pieces, "the line stays");
    assert_eq!(dashes(&mut s, plan) + 2, before, "the head's texts go");
    assert!(!m.hits(DVec2::ZERO, 0.0) && m.hits(DVec2::new(10.0, 0.0), 0.0));
    assert_eq!((m.head_at(DVec2::ZERO, 0.0), m.head_at(DVec2::new(10.0, 0.0), 0.0)), (None, Some(false)));
    let got = run(&mut s, "view_get", json!({"view": plan.0}));
    assert_eq!(got["hidden_section_heads"], json!([{"section": section.0, "ends": "start"}]));

    // Kept in the file, undone in one step, shown again.
    let file = std::env::temp_dir().join(format!("cc-section-heads-{}.ccad", std::process::id()));
    run(&mut s, "project_save", json!({"path": file}));
    let mut again = Session::default();
    run(&mut again, "project_open", json!({"path": file}));
    let _ = std::fs::remove_file(&file);
    assert_eq!(heads(&mut again, plan), [false]);
    run(&mut s, "undo", json!({}));
    assert_eq!(heads(&mut s, plan), [true, false]);
    run(&mut s, "section_heads_hide", hide("both"));
    assert_eq!(heads(&mut s, plan), [] as [bool; 0]);
    run(&mut s, "section_heads_hide", hide("none"));
    assert_eq!(heads(&mut s, plan), [true, false]);

    // Only sections, in floor plans, by a known end.
    for bad in [
        json!({"plan": section.0, "section": section.0, "ends": "start"}),
        json!({"plan": plan.0, "section": plan.0, "ends": "start"}),
        hide("left"),
    ] {
        assert!(s.execute("section_heads_hide", bad).is_err());
    }
    // The section deleted, the plan forgets it.
    run(&mut s, "section_heads_hide", hide("end"));
    run(&mut s, "view_delete", json!({"view": section.0}));
    assert!(s.project().view(plan).unwrap().hidden_section_heads.is_empty());
}

/// Elevations and sections draw the sections that cut square to them,
/// upright and pointing where those look, and hide their heads on their own.
#[test]
fn elevations_and_sections_show_the_sections_that_cross_them() {
    let mut s = Session::default();
    let level = s.project().levels[0].id;
    for (a, b) in [([0.0, 0.0], [10.0, 0.0]), ([10.0, 0.0], [10.0, 8.0]), ([0.0, 8.0], [0.0, 0.0])] {
        run(&mut s, "wall_create", json!({"level": level.0, "start": a, "end": b}));
    }
    let mut section = |start: [f64; 2], end: [f64; 2], depth: f64| {
        let out = run(&mut s, "view_create", json!({"kind": "section", "start": start, "end": end, "depth": depth}));
        ViewId(out["id"].as_u64().unwrap())
    };
    // Across the building looking east, along it looking north, one slanted, one out of reach.
    let cross = section([4.0, 10.0], [4.0, -2.0], 3.0);
    let long = section([12.0, 4.0], [-2.0, 4.0], 5.0);
    let slanted = section([2.0, -2.0], [6.0, 10.0], 3.0);
    let outside = section([20.0, 10.0], [20.0, -2.0], 3.0);
    let look = |s: &Session, id| s.project().view(id).unwrap().projection().unwrap().right;
    let elevation = |s: &Session, d: cc_core::Direction| {
        let is = |v: &&cc_core::View| matches!(v.kind, ViewKind::Elevation { direction } if direction == d);
        s.project().views.values().find(is).unwrap().id
    };
    let (south, north) = (elevation(&s, cc_core::Direction::South), elevation(&s, cc_core::Direction::North));
    let listed =
        |s: &mut Session, view| -> Vec<ViewId> { s.drawing(view).unwrap().sections.iter().map(|h| h.view).collect() };
    assert_eq!(listed(&mut s, south), [cross, outside], "square to the view only");
    assert_eq!(listed(&mut s, long), [cross], "only what the section sees");
    assert_eq!(listed(&mut s, cross), [long]);
    assert!(listed(&mut s, slanted).is_empty());

    // Upright, its heads clear over and under the walls, looking east from either side.
    let height = s.geometry().bounds().unwrap().1.z;
    for view in [south, north] {
        let m = mark(&mut s, view, cross);
        let right = look(&s, view);
        assert!(m.upright && (m.start.x - 4.0 * right.x).abs() < 1e-9 && m.start.x == m.end.x, "{m:?}");
        assert!(m.start.y + m.head < 0.0 && m.end.y - m.head > height, "{m:?}");
        let toward = -(DVec2::new(4.0, -2.0) - DVec2::new(4.0, 10.0)).perp().normalize();
        assert!((m.look.x - toward.dot(right)).abs() < 1e-9, "{:?} {toward:?}", m.look);
    }

    // Split in plan, its line leaves the middle of the view clear.
    run(&mut s, "view_set", json!({"view": cross.0, "params": {"segments": [20.0, 20.0]}}));
    run(&mut s, "view_set", json!({"view": south.0, "scale": 20}));
    assert_eq!(mark(&mut s, south, cross).pieces.len(), 2);

    // A head hidden there, at the bottom or the top, is hidden there only.
    let heads = |s: &mut Session, v| mark(s, v, cross).shown_heads().map(|(start, _)| start).collect::<Vec<_>>();
    run(&mut s, "section_heads_hide", json!({"plan": south.0, "section": cross.0, "ends": "start"}));
    assert_eq!(heads(&mut s, south), [false]);
    assert_eq!(heads(&mut s, long), [true, false]);
    let got = run(&mut s, "view_get", json!({"view": south.0}));
    assert_eq!(got["hidden_section_heads"], json!([{"section": cross.0, "ends": "start"}]));

    // A crop keeps the heads inside it.
    run(&mut s, "view_set", json!({"view": long.0, "crop": [[-20.0, 0.5], [20.0, 2.8]], "scale": 50}));
    let m = mark(&mut s, long, cross);
    assert!(m.start.y - m.head > 0.5 && m.end.y + m.head < 2.8, "{m:?}");

    // The view ends the line where it is told to (inside its crop), splits it
    // and gives it heads of its own; other views and the section keep theirs.
    let before = (mark(&mut s, north, cross), s.project().view(cross).unwrap().kind.clone());
    let line = |fields: Value| {
        let mut args = json!({"view": south.0, "section": cross.0});
        args.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        args
    };
    let auto = mark(&mut s, south, cross);
    run(&mut s, "section_line_set", line(json!({"start": -1.5, "end": 6.0, "segments": [0.8, 1.2]})));
    let m = mark(&mut s, south, cross);
    assert_eq!((m.start.y, m.end.y, m.segments), (-1.5, 6.0, Some([0.8, 1.2])));
    assert_eq!((mark(&mut s, north, cross), s.project().view(cross).unwrap().kind.clone()), before);
    let got = run(&mut s, "view_get", json!({"view": south.0}));
    assert_eq!(got["section_lines"][0]["end"], json!(6.0));
    run(&mut s, "undo", json!({}));
    assert_eq!(mark(&mut s, south, cross), auto);
    run(&mut s, "redo", json!({}));
    run(&mut s, "section_line_set", line(json!({"start": null, "end": null, "segments": null})));
    assert_eq!(mark(&mut s, south, cross), auto);
    assert!(s.project().view(south).unwrap().section_lines.is_empty());
    for bad in [
        line(json!({"start": 3.0, "end": 1.0})),
        line(json!({"segments": [-1.0, 1.0]})),
        line(json!({"heads": "left"})),
    ] {
        assert!(s.execute("section_line_set", bad).is_err());
    }
    let plan = first_plan(&mut s);
    assert!(s.execute("section_line_set", json!({"view": plan.0, "section": cross.0, "end": 5.0})).is_err());
    run(&mut s, "section_line_set", json!({"view": long.0, "section": cross.0, "end": 50.0}));
    assert_eq!(mark(&mut s, long, cross).end.y, 50.0, "past the crop");
    run(&mut s, "undo", json!({}));

    // Past the crop the mark is drawn whole, and the view keeps its place on
    // sheets; the annotation crop, when on, holds it back.
    let span = |s: &mut Session| {
        let d = s.drawing(south).unwrap();
        (d.bounds().unwrap(), d.extents)
    };
    let settings = |annotation: bool| {
        json!({"active": true, "annotation": annotation,
            "offsets": {"left": 0.0, "right": 0.0, "top": 20.0, "bottom": 20.0}})
    };
    run(&mut s, "view_set", json!({"view": south.0, "crop": [[-1.0, -0.5], [9.0, 4.0]]}));
    run(&mut s, "view_set", json!({"view": south.0, "crop_settings": settings(false)}));
    let (placed, own) = span(&mut s);
    assert!(own.is_none() && placed.1.y <= 4.0 + 1e-9, "by itself inside the crop: {placed:?}");
    run(&mut s, "section_line_set", line(json!({"start": -4.0, "end": 9.0})));
    let m = mark(&mut s, south, cross);
    assert_eq!((m.start.y, m.end.y, m.room), (-4.0, 9.0, None));
    let (drawn, own) = span(&mut s);
    assert!(drawn.0.y < -3.5 && drawn.1.y > 9.0, "whole heads: {drawn:?}");
    let own = own.unwrap();
    assert!(own.0.distance(placed.0) < 1e-6 && own.1.distance(placed.1) < 1e-6, "{own:?} {placed:?}");
    run(&mut s, "view_set", json!({"view": south.0, "crop_settings": settings(true)}));
    let m = mark(&mut s, south, cross);
    let scale = f64::from(s.project().view(south).unwrap().scale);
    assert!(m.end.y > 4.0 && m.end.y < 4.0 + 20.0 * scale / 1000.0, "{m:?}");
    for _ in 0..4 {
        run(&mut s, "undo", json!({}));
    }

    // A type with one head: this view alone draws the other too.
    let style = json!({"heads": "Start"});
    let ty = run(&mut s, "view_mark_type_create", json!({"kind": "section", "name": "One", "style": style}));
    run(&mut s, "view_set", json!({"view": cross.0, "mark_type": ty["id"]}));
    run(&mut s, "section_heads_hide", json!({"plan": south.0, "section": cross.0, "ends": "none"}));
    assert_eq!(heads(&mut s, south), [true]);
    run(&mut s, "section_line_set", line(json!({"heads": "end"})));
    assert_eq!((heads(&mut s, south), heads(&mut s, north)), (vec![true, false], vec![true]));

    // Hidden whole it is no longer drawn, only known of; the category hides them all.
    run(&mut s, "element_hide_in_view", json!({"view": south.0, "ids": [cross.0]}));
    let d = s.drawing(south).unwrap();
    assert!(d.sections.iter().all(|h| h.view != cross) && d.hidden_sections.iter().any(|h| h.view == cross));
    let set = json!({"view": south.0, "category": "sectionmark", "visible": false});
    run(&mut s, "view_graphics_set", set);
    assert!(listed(&mut s, south).is_empty());
}

#[test]
fn a_45_degree_arrow_touches_the_circle() {
    let mut s = Session::default();
    let plan = first_plan(&mut s);
    run(&mut s, "view_set", json!({"view": plan.0, "scale": 100}));
    let out = run(&mut s, "view_create", json!({"kind": "section", "start": [0.0, 0.0], "end": [10.0, 0.0]}));
    let section = ViewId(out["id"].as_u64().unwrap());
    let arrow = |s: &mut Session| -> Vec<DVec2> {
        let d = s.drawing(plan).unwrap();
        let fills = d.prims.iter().filter_map(|p| match p {
            Prim::Fill { pts, .. } if pts.len() == 3 => Some(pts.clone()),
            _ => None,
        });
        fills.min_by(|a, b| a[1].x.total_cmp(&b[1].x)).expect("an arrow")
    };
    // By default the triangle is twice the circle wide and 1.4 radii high.
    let t = arrow(&mut s);
    assert!((t[0].distance(t[2]) - 2.4).abs() < 1e-9 && (t[1].length() - 0.84).abs() < 1e-9, "{t:?}");

    let types = run(&mut s, "types_list", json!({"category": "viewmark"}));
    let id = types.as_array().unwrap()[0]["id"].clone();
    run(&mut s, "type_set", json!({"type": id, "params": {"style": {"arrow_45": true}}}));
    let t = arrow(&mut s);
    for base in [t[0], t[2]] {
        let side = t[1] - base;
        assert!((side.x.abs() - side.y.abs()).abs() < 1e-9, "45 degrees: {t:?}");
        // The circle's center is a radius (0.6 m) away from the side.
        assert!((side.normalize().perp_dot(-base).abs() - 0.6).abs() < 1e-9, "{t:?}");
    }
    // The section line starts at the narrower base.
    let m = mark(&mut s, plan, section);
    assert!((m.pieces[0].0.x - 0.6 * std::f64::consts::SQRT_2).abs() < 1e-9, "{:?}", m.pieces);
}
