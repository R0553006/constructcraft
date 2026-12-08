//! Slanted walls (see `cc_core::wall_slant`): the leaning body is written as
//! a closed shell of facets (the upright body sheared, its openings already
//! through it), each opening as a box extruded along the lean, and the
//! doors and windows as face sets leaning with the wall. Such a wall comes
//! back from a file by the import's fallback, as a component of the same
//! shape.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::wall_slant::CrossSection;
use cc_core::{Category, Document, EditCtx, Element, ElementId, ElementKind, Hosted, Project, Wall};
use cc_ifc::{ExportOptions, export, import};
use glam::DVec2;

fn add(e: &mut EditCtx, category: Category, kind: ElementKind) -> ElementId {
    let level = e.project().levels[0].id;
    let type_id = e.project().default_type(category).unwrap();
    let id = ElementId(e.alloc_id());
    e.add_element(Element {
        id,
        level,
        type_id,
        mark: String::new(),
        comments: String::new(),
        kind,
        uid: Default::default(),
        phase_created: Default::default(),
        phase_demolished: None,
        design_option: None,
        paints: Vec::new(),
        plugin_data: Default::default(),
    })
}

fn slanted(start: DVec2, end: DVec2, angle: f64) -> ElementKind {
    ElementKind::Wall(Wall {
        start,
        end,
        cross_section: CrossSection::Slanted,
        slant_angle: angle,
        ..Default::default()
    })
}

/// A wall leaning 15° toward its exterior with a window, one leaning 10°
/// the other way meeting it at a corner, and an upright wall.
pub(crate) fn slanted_walls_project() -> (Project, Vec<ElementId>) {
    let mut doc = Document::new(Project::from_template());
    let ids = doc.edit("slanted", |e| {
        let a = add(e, Category::Wall, slanted(DVec2::new(0.0, 0.0), DVec2::new(6.0, 0.0), 15.0));
        let b = add(e, Category::Wall, slanted(DVec2::new(6.0, 0.0), DVec2::new(6.0, 4.0), -10.0));
        add(
            e,
            Category::Wall,
            ElementKind::Wall(Wall { start: DVec2::new(0.0, 4.0), end: DVec2::new(0.0, 0.0), ..Default::default() }),
        );
        let window = Hosted { host: a, offset: 3.0, sill_height: 1.0, flip_facing: false, flip_hand: false };
        add(e, Category::Window, ElementKind::Window(window));
        vec![a, b]
    });
    (doc.project, ids)
}

fn options() -> ExportOptions {
    ExportOptions { time_stamp: Some("2026-01-01T00:00:00".into()), file_name: "t.ifc".into() }
}

#[test]
fn slanted_walls_are_written_as_leaning_shells_and_come_back() {
    let (original, slanted) = slanted_walls_project();
    assert_eq!(original.repairs_needed(), 0);
    let text = export(&original, &options());
    assert_eq!(text.matches("IFCWALL(").count(), 3);
    assert_eq!(text.matches("IFCFACETEDBREP(").count(), 2, "the two slanted walls");
    // The window's opening leans: extruded along (0, tan 15°, 1).
    let k = 15f64.to_radians().tan();
    let lean = format!("IFCDIRECTION((0.,{k}");
    let prefix = &lean[..lean.len().min(24)];
    assert!(text.contains(prefix), "no direction {prefix} in the file");
    assert_eq!(text.matches("IFCOPENINGELEMENT(").count(), 1);
    // The bodies written are the leaning ones, of the volumes the quantities give.
    let geom = cc_geom::ModelGeometry::build(&original);
    for id in &slanted {
        let mut closed = geom.walls[id].clone();
        closed.start_joined = false;
        closed.end_joined = false;
        closed.face_gaps.clear();
        let (mesh, volume) = (closed.to_solid([0; 3]).volume(), geom.volume(*id));
        assert!(volume > 0.5 && (mesh - volume).abs() < 1e-9 * volume, "{id:?}: {mesh} vs {volume}");
    }
    // The upright wall ends on a slanted one, which pulls its end; written as a standard
    // swept body, its quantity is that body's volume, not the pulled solid's.
    let upright = original.walls().map(|(e, _)| e.id).find(|id| !slanted.contains(id)).unwrap();
    let g = &geom.walls[&upright];
    assert!(g.is_pulled() && g.pulled_volume().abs() > 0.05);
    let swept = 2.0 * g.half * g.length * (g.top_z - g.base_z);
    assert!((geom.volume(upright) - g.pulled_volume() - swept).abs() < 1e-9);
    let volumes: Vec<f64> = text
        .lines()
        .filter(|l| l.contains("IFCQUANTITYVOLUME('NetVolume'"))
        .filter_map(|l| l.split(',').nth(3)?.trim_end_matches('.').parse().ok())
        .collect();
    assert!(volumes.iter().any(|v| (v - swept).abs() < 1e-6), "no {swept} among {volumes:?}");
    assert!(volumes.iter().all(|v| (v - geom.volume(upright)).abs() > 0.05),);
    // It reads back: the slanted walls as components of the same volume.
    let (imported, report) = import(&text, Project::from_template()).unwrap();
    assert_eq!(report.skipped_total(), 0, "{:?}", report.skipped);
    assert_eq!(imported.repairs_needed(), 0);
    let back = cc_geom::ModelGeometry::build(&imported);
    for id in &slanted {
        let uid = original.element(*id).unwrap().uid;
        let found = imported.elements.values().find(|e| e.uid == uid).expect("the wall comes back");
        let (a, b) = (geom.volume(*id), back.volume(found.id));
        assert!((a - b).abs() < 1e-6 * a, "{id:?}: {a} vs {b}");
    }
}

/// Writes `fixtures/slanted_walls.ccad` from [`slanted_walls_project`]
/// (`cargo nextest run -p cc_ifc --test main write_slanted_walls_fixture --run-ignored only`).
#[test]
#[ignore]
fn write_slanted_walls_fixture() {
    let text = cc_core::to_ron(&slanted_walls_project().0).unwrap();
    std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/slanted_walls.ccad"), text).unwrap();
}

#[test]
fn slanted_wall_fixture_exports() {
    let (fixture, repairs) = cc_core::from_ron_with_repairs(include_str!("fixtures/slanted_walls.ccad")).unwrap();
    assert_eq!(repairs, 0);
    assert_eq!(fixture.walls().filter(|(_, w)| w.is_slanted()).count(), 2);
    let text = export(&fixture, &options());
    assert_eq!(text.matches("IFCFACETEDBREP(").count(), 2);
    assert!(import(&text, Project::from_template()).is_ok());
}
