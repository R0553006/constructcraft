//! STEP import: synthetic AP214 parts become one component type of the
//! size, units and color they give, closed and facing out, with a pipe
//! connector at each end of a bore; assemblies place their parts; broken
//! and hostile files are refused or yield what can be read, never a panic.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{ComponentShape, ElementTypeId, TypeData};
use cc_engine::Session;
use glam::DVec3;
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn scratch(name: &str, text: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ccad-step-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

const MILLIMETERS: &str = "#1=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#8=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));";

const INCHES: &str = "#1=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#6=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);
#7=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#1);
#8=(CONVERSION_BASED_UNIT('INCH',#7)LENGTH_UNIT()NAMED_UNIT(#6));";

/// A STEP file holding `data` after the units (`#8` the length unit) and a context (`#5`).
fn file(units: &str, data: &str) -> String {
    format!(
        "ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('a test part'),'2;1');
FILE_NAME('part.step','2026-01-01T00:00:00',(''),(''),'','','');
FILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));
ENDSEC;
DATA;
{units}
#2=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#3=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#4=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-07),#8,'distance_accuracy_value','');
#5=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#4))GLOBAL_UNIT_ASSIGNED_CONTEXT((#8,#2,#3))REPRESENTATION_CONTEXT('',''));
{data}
ENDSEC;
END-ISO-10303-21;
"
    )
}

/// A tube along Z from 0 to `len`, of outer radius `outer` and bore
/// `inner`, as a solid of four faces (two cylinders with seams, two flat
/// rings), red, in representation `#92` (also holding the placement `#13`).
fn tube(outer: f64, inner: f64, len: f64) -> String {
    format!(
        "#10=CARTESIAN_POINT('',(0.,0.,0.));
#11=DIRECTION('',(0.,0.,1.));
#12=DIRECTION('',(1.,0.,0.));
#13=AXIS2_PLACEMENT_3D('',#10,#11,#12);
#14=CARTESIAN_POINT('',(0.,0.,{len:?}));
#15=AXIS2_PLACEMENT_3D('',#14,#11,#12);
#20=CIRCLE('',#13,{outer:?});
#21=CIRCLE('',#15,{outer:?});
#22=CIRCLE('',#13,{inner:?});
#23=CIRCLE('',#15,{inner:?});
#30=CARTESIAN_POINT('',({outer:?},0.,0.));
#31=VERTEX_POINT('',#30);
#32=CARTESIAN_POINT('',({outer:?},0.,{len:?}));
#33=VERTEX_POINT('',#32);
#34=CARTESIAN_POINT('',({inner:?},0.,0.));
#35=VERTEX_POINT('',#34);
#36=CARTESIAN_POINT('',({inner:?},0.,{len:?}));
#37=VERTEX_POINT('',#36);
#40=EDGE_CURVE('',#31,#31,#20,.T.);
#41=EDGE_CURVE('',#33,#33,#21,.T.);
#42=EDGE_CURVE('',#35,#35,#22,.T.);
#43=EDGE_CURVE('',#37,#37,#23,.T.);
#44=VECTOR('',#11,1.);
#45=LINE('',#30,#44);
#46=EDGE_CURVE('',#31,#33,#45,.T.);
#47=LINE('',#34,#44);
#48=EDGE_CURVE('',#35,#37,#47,.T.);
#50=ORIENTED_EDGE('',*,*,#40,.T.);
#51=ORIENTED_EDGE('',*,*,#46,.T.);
#52=ORIENTED_EDGE('',*,*,#41,.F.);
#53=ORIENTED_EDGE('',*,*,#46,.F.);
#54=EDGE_LOOP('',(#50,#51,#52,#53));
#55=FACE_OUTER_BOUND('',#54,.T.);
#56=CYLINDRICAL_SURFACE('',#13,{outer:?});
#57=ADVANCED_FACE('',(#55),#56,.T.);
#60=ORIENTED_EDGE('',*,*,#42,.F.);
#61=ORIENTED_EDGE('',*,*,#48,.T.);
#62=ORIENTED_EDGE('',*,*,#43,.T.);
#63=ORIENTED_EDGE('',*,*,#48,.F.);
#64=EDGE_LOOP('',(#60,#61,#62,#63));
#65=FACE_OUTER_BOUND('',#64,.T.);
#66=CYLINDRICAL_SURFACE('',#13,{inner:?});
#67=ADVANCED_FACE('',(#65),#66,.F.);
#70=ORIENTED_EDGE('',*,*,#40,.F.);
#71=EDGE_LOOP('',(#70));
#72=FACE_OUTER_BOUND('',#71,.T.);
#73=ORIENTED_EDGE('',*,*,#42,.T.);
#74=EDGE_LOOP('',(#73));
#75=FACE_BOUND('',#74,.T.);
#76=PLANE('',#13);
#77=ADVANCED_FACE('',(#72,#75),#76,.F.);
#80=ORIENTED_EDGE('',*,*,#41,.T.);
#81=EDGE_LOOP('',(#80));
#82=FACE_OUTER_BOUND('',#81,.T.);
#83=ORIENTED_EDGE('',*,*,#43,.F.);
#84=EDGE_LOOP('',(#83));
#85=FACE_BOUND('',#84,.T.);
#86=PLANE('',#15);
#87=ADVANCED_FACE('',(#82,#85),#86,.T.);
#90=CLOSED_SHELL('',(#57,#67,#77,#87));
#91=MANIFOLD_SOLID_BREP('tube',#90);
#92=ADVANCED_BREP_SHAPE_REPRESENTATION('',(#91,#13),#5);
#100=COLOUR_RGB('',0.8,0.2,0.2);
#101=FILL_AREA_STYLE_COLOUR('',#100);
#102=FILL_AREA_STYLE('',(#101));
#103=SURFACE_STYLE_FILL_AREA(#102);
#104=SURFACE_SIDE_STYLE('',(#103));
#105=SURFACE_STYLE_USAGE(.BOTH.,#104);
#106=PRESENTATION_STYLE_ASSIGNMENT((#105));
#107=STYLED_ITEM('color',(#106),#91);"
    )
}

/// The mesh pieces of a component type: corners and faces, in meters.
fn mesh(s: &Session, id: u64) -> Vec<Vec<DVec3>> {
    let ty = s.project().element_type(ElementTypeId(id)).unwrap();
    let TypeData::Component { def, .. } = &ty.data else { panic!("not a component") };
    let mut out = Vec::new();
    for item in &def.items {
        let ComponentShape::Mesh { vertices, faces } = &item.shape else { continue };
        for f in faces.iter() {
            out.push(f.iter().map(|i| DVec3::from_array(vertices[*i as usize])).collect());
        }
    }
    out
}

/// The volume a closed mesh holds (positive when its faces face out).
fn volume(faces: &[Vec<DVec3>]) -> f64 {
    let mut v = 0.0;
    for f in faces {
        for k in 1..f.len().saturating_sub(1) {
            v += f[0].dot(f[k].cross(f[k + 1])) / 6.0;
        }
    }
    v
}

fn bounds(faces: &[Vec<DVec3>]) -> (DVec3, DVec3) {
    let all = faces.iter().flatten();
    (
        all.clone().fold(DVec3::splat(f64::INFINITY), |a, p| a.min(*p)),
        all.fold(DVec3::splat(f64::NEG_INFINITY), |a, p| a.max(*p)),
    )
}

fn near(a: DVec3, b: DVec3) -> bool {
    a.distance(b) < 1e-6
}

#[test]
fn a_tube_becomes_a_closed_component_with_a_port_at_each_end() {
    let path = scratch("tube.step", &file(MILLIMETERS, &tube(30.0, 20.0, 100.0)));
    let mut s = Session::default();
    let out = run(&mut s, "step_component_load", json!({ "path": path, "system": "hot_water" }));
    assert_eq!(out["component"], "tube");
    assert_eq!(out["solids"], 1);
    assert_eq!(out["skipped_faces"], 0);
    assert!((out["unit"].as_f64().unwrap() - 0.001).abs() < 1e-12);
    let id = out["types"][0].as_u64().unwrap();
    let faces = mesh(&s, id);
    let (lo, hi) = bounds(&faces);
    // Within the chord tolerance (0.2 mm) of the round sides; the ends exact.
    assert!((lo - DVec3::new(-0.03, -0.03, 0.0)).abs().max_element() < 2e-4, "{lo}");
    assert!((hi - DVec3::new(0.03, 0.03, 0.1)).abs().max_element() < 2e-4, "{hi}");
    assert!(lo.z.abs() < 1e-9 && (hi.z - 0.1).abs() < 1e-9 && (hi.x - 0.03).abs() < 1e-9);
    // Closed and facing out: the volume of the ring, less what the chords cut off (within 0.2 mm).
    let exact = std::f64::consts::PI * (0.03f64.powi(2) - 0.02f64.powi(2)) * 0.1;
    let v = volume(&faces);
    assert!(v > exact * 0.97 && v < exact * 1.01, "{v} {exact}");
    // Red.
    let material = s.project().materials.iter().find(|m| m.name == "tube #CC3333").expect("the part's color");
    assert_eq!(material.color, [204, 51, 51]);

    // A connector at each end of the bore, facing out of the end, the bore's diameter.
    let ty = s.project().element_type(ElementTypeId(id)).unwrap();
    let TypeData::Component { def, .. } = &ty.data else { panic!() };
    assert_eq!(def.connectors.len(), 2);
    let mut ends: Vec<_> =
        def.connectors.iter().map(|c| (c.z.clone(), c.direction, c.diameter.clone(), c.system)).collect();
    ends.sort_by(|a, b| a.0.cmp(&b.0));
    use cc_core::component::ConnectorDirection::{Down, Up};
    assert_eq!(ends[0], ("0".into(), Down, "0.04".into(), cc_core::SystemKind::HotWater));
    assert_eq!(ends[1], ("0.1".into(), Up, "0.04".into(), cc_core::SystemKind::HotWater));
    assert!(def.connectors.iter().all(|c| c.x == "0" && c.y == "0"));

    // The connectors resolve in the component's frame like any other.
    let listed = run(&mut s, "component_get", json!({ "type": id }));
    assert_eq!(listed["connectors"].as_array().map(Vec::len), Some(2), "{listed}");
}

#[test]
fn ports_can_be_left_out_and_the_tolerance_sets_the_detail() {
    let path = scratch("plain.stp", &file(MILLIMETERS, &tube(30.0, 20.0, 100.0)));
    let mut s = Session::default();
    let coarse = run(
        &mut s,
        "step_component_load",
        json!({ "path": path, "connectors": false, "tolerance": 0.002, "name": "Coarse" }),
    );
    let fine = run(&mut s, "step_component_load", json!({ "path": path, "tolerance": 0.00002, "name": "Fine" }));
    assert_eq!(coarse["component"], "Coarse");
    assert_eq!(coarse["connectors"].as_array().map(Vec::len), Some(0));
    assert!(fine["faces"].as_u64() > coarse["faces"].as_u64(), "{coarse} {fine}");
    assert!(s.execute("step_component_load", json!({ "path": path, "tolerance": 0.0 })).is_err());
    assert!(s.execute("step_component_load", json!({ "path": path, "system": "steam" })).is_err());
}

#[test]
fn an_assembly_in_inches_places_its_parts() {
    // The tube (radius 1.5 in, bore 1 in, 4 in long) twice: turned to run along X from x = 10 in by a
    // representation relationship, and moved up 20 in by a mapped item.
    let assembly = "#200=SHAPE_REPRESENTATION('asm',(#201,#210),#5);
#201=AXIS2_PLACEMENT_3D('',#10,#11,#12);
#202=CARTESIAN_POINT('',(10.,0.,0.));
#203=DIRECTION('',(1.,0.,0.));
#204=DIRECTION('',(0.,0.,-1.));
#205=AXIS2_PLACEMENT_3D('',#202,#203,#204);
#206=ITEM_DEFINED_TRANSFORMATION('','',#13,#205);
#207=(REPRESENTATION_RELATIONSHIP('','',#92,#200)REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#206)SHAPE_REPRESENTATION_RELATIONSHIP());
#208=REPRESENTATION_MAP(#13,#92);
#209=CARTESIAN_POINT('',(0.,0.,20.));
#211=AXIS2_PLACEMENT_3D('',#209,#11,#12);
#210=MAPPED_ITEM('',#208,#211);";
    let text = file(INCHES, &format!("{}\n{assembly}", tube(1.5, 1.0, 4.0)));
    let path = scratch("assembly.step", &text);
    let mut s = Session::default();
    let out = run(&mut s, "step_component_load", json!({ "path": path }));
    assert_eq!(out["solids"], 2, "{out}");
    assert!((out["unit"].as_f64().unwrap() - 0.0254).abs() < 1e-12);
    let faces = mesh(&s, out["types"][0].as_u64().unwrap());
    let (lo, hi) = bounds(&faces);
    let inch = 0.0254;
    // Within the chord tolerance (0.2 mm) of the round sides.
    assert!((lo - DVec3::new(-1.5, -1.5, -1.5) * inch).abs().max_element() < 2e-4, "{lo}");
    assert!((hi - DVec3::new(14.0, 1.5, 24.0) * inch).abs().max_element() < 2e-4, "{hi}");
    assert!((lo.z - -1.5 * inch).abs() < 1e-9 || (hi.x - 14.0 * inch).abs() < 1e-9);
    let exact = 2.0 * std::f64::consts::PI * (1.5f64.powi(2) - 1.0) * 4.0 * inch.powi(3);
    let v = volume(&faces);
    assert!(v > exact * 0.97 && v < exact * 1.01, "{v} {exact}");

    let mut ports: Vec<(Vec<f64>, String)> = out["connectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let p: Vec<f64> = c["position"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| (x.as_f64().unwrap() / inch * 1e6).round() / 1e6)
                .collect();
            (p, c["direction"].as_str().unwrap().to_string())
        })
        .collect();
    ports.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let expected = [
        (vec![0.0, 0.0, 20.0], "down"),
        (vec![0.0, 0.0, 24.0], "up"),
        (vec![10.0, 0.0, 0.0], "left"),
        (vec![14.0, 0.0, 0.0], "right"),
    ];
    assert_eq!(ports.len(), 4, "{out}");
    for ((p, d), (ep, ed)) in ports.iter().zip(expected) {
        assert_eq!((p.as_slice(), d.as_str()), (ep.as_slice(), ed));
    }
    assert!(
        out["connectors"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| (c["diameter"].as_f64().unwrap() - 2.0 * inch).abs() < 1e-9)
    );
}

#[test]
fn a_spline_surface_face_is_tessellated() {
    // One square face 10 x 10 mm of a surface model, on a rational biquadratic B-spline surface
    // (a complex instance) bulged by its middle control point.
    let data = "#10=CARTESIAN_POINT('',(0.,0.,0.));
#11=CARTESIAN_POINT('',(10.,0.,0.));
#12=CARTESIAN_POINT('',(10.,10.,0.));
#13=CARTESIAN_POINT('',(0.,10.,0.));
#14=CARTESIAN_POINT('',(5.,0.,0.));
#15=CARTESIAN_POINT('',(0.,5.,0.));
#16=CARTESIAN_POINT('',(5.,5.,4.));
#17=CARTESIAN_POINT('',(10.,5.,0.));
#18=CARTESIAN_POINT('',(5.,10.,0.));
#20=(BOUNDED_SURFACE()B_SPLINE_SURFACE(2,2,((#10,#15,#13),(#14,#16,#18),(#11,#17,#12)),.UNSPECIFIED.,.F.,.F.,.F.)B_SPLINE_SURFACE_WITH_KNOTS((3,3),(3,3),(0.,1.),(0.,1.),.UNSPECIFIED.)GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_SURFACE(((1.,1.,1.),(1.,1.,1.),(1.,1.,1.)))REPRESENTATION_ITEM('')SURFACE());
#30=VERTEX_POINT('',#10);
#31=VERTEX_POINT('',#11);
#32=VERTEX_POINT('',#12);
#33=VERTEX_POINT('',#13);
#40=DIRECTION('',(1.,0.,0.));
#41=DIRECTION('',(0.,1.,0.));
#42=VECTOR('',#40,1.);
#43=VECTOR('',#41,1.);
#44=LINE('',#10,#42);
#45=LINE('',#11,#43);
#46=LINE('',#13,#42);
#47=LINE('',#10,#43);
#50=EDGE_CURVE('',#30,#31,#44,.T.);
#51=EDGE_CURVE('',#31,#32,#45,.T.);
#52=EDGE_CURVE('',#33,#32,#46,.T.);
#53=EDGE_CURVE('',#30,#33,#47,.T.);
#60=ORIENTED_EDGE('',*,*,#50,.T.);
#61=ORIENTED_EDGE('',*,*,#51,.T.);
#62=ORIENTED_EDGE('',*,*,#52,.F.);
#63=ORIENTED_EDGE('',*,*,#53,.F.);
#64=EDGE_LOOP('',(#60,#61,#62,#63));
#65=FACE_OUTER_BOUND('',#64,.T.);
#66=ADVANCED_FACE('',(#65),#20,.T.);
#67=OPEN_SHELL('',(#66));
#68=SHELL_BASED_SURFACE_MODEL('',(#67));
#69=MANIFOLD_SURFACE_SHAPE_REPRESENTATION('',(#68),#5);";
    let path = scratch("patch.step", &file(MILLIMETERS, data));
    let mut s = Session::default();
    let out = run(&mut s, "step_component_load", json!({ "path": path }));
    assert_eq!(out["skipped_faces"], 0);
    let faces = mesh(&s, out["types"][0].as_u64().unwrap());
    let (lo, hi) = bounds(&faces);
    // The middle of a biquadratic patch with its middle control point 4 mm up stands 1 mm up.
    assert!(near(lo, DVec3::ZERO) && (hi - DVec3::new(0.01, 0.01, 0.001)).length() < 2e-5, "{lo} {hi}");
    // Facing up (+Z, the surface's normal), and more than flat.
    let area: f64 =
        faces.iter().map(|f| (1..f.len() - 1).map(|k| (f[k] - f[0]).cross(f[k + 1] - f[0]).z / 2.0).sum::<f64>()).sum();
    assert!((area - 1e-4).abs() < 1e-7, "{area}");
}

#[test]
fn broken_and_hostile_files_are_refused() {
    let mut s = Session::default();
    let not_step = scratch("bad.step", "this is not STEP");
    assert!(s.execute("step_component_load", json!({ "path": not_step })).is_err());
    let ifc = scratch("model.step", "ISO-10303-21;HEADER;FILE_SCHEMA(('IFC4'));ENDSEC;DATA;ENDSEC;END-ISO-10303-21;");
    assert!(s.execute("step_component_load", json!({ "path": ifc })).is_err());
    let empty = scratch("empty.step", &file(MILLIMETERS, "#10=CARTESIAN_POINT('',(0.,0.,0.));"));
    assert!(s.execute("step_component_load", json!({ "path": empty })).is_err());
    // Representations that place each other in a loop, and a mapped item placing its own
    // representation: nothing to draw, and no endless walk.
    let cyclic = "#300=SHAPE_REPRESENTATION('a',(#302),#5);
#301=SHAPE_REPRESENTATION('b',(#303),#5);
#302=MAPPED_ITEM('',#304,#13);
#303=MAPPED_ITEM('',#305,#13);
#304=REPRESENTATION_MAP(#13,#301);
#305=REPRESENTATION_MAP(#13,#300);
#306=SHAPE_REPRESENTATION('c',(#307),#5);
#307=MAPPED_ITEM('',#308,#13);
#308=REPRESENTATION_MAP(#13,#306);";
    let path = scratch("cyclic.step", &file(MILLIMETERS, &format!("{}\n{cyclic}", tube(30.0, 20.0, 100.0))));
    // The tube's own representation is still a root, so it alone is drawn.
    let out = run(&mut s, "step_component_load", json!({ "path": path }));
    assert_eq!(out["solids"], 1);
    // Faces on surfaces it cannot read, or with broken references, are skipped.
    let broken = tube(30.0, 20.0, 100.0)
        .replace("#56=CYLINDRICAL_SURFACE('',#13,30.0);", "#56=OFFSET_SURFACE('',#13,1.,.F.);")
        .replace("#86=PLANE('',#15);", "#86=PLANE('',#999);");
    let path = scratch("broken.step", &file(MILLIMETERS, &broken));
    let out = run(&mut s, "step_component_load", json!({ "path": path }));
    assert_eq!(out["skipped_faces"], 2, "{out}");
    let missing = std::env::temp_dir().join("ccad-step-missing.step");
    assert!(s.execute("step_component_load", json!({ "path": missing })).is_err());
}
