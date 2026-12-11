//! A mass's own material (#626): `material` in `mass_create` and `element_set` colors one mass
//! instead of its type's material; renaming the material follows it, deleting it is refused while a
//! mass uses it, and repair drops a material that is gone.

use cc_engine::{ErrorCode, Session};
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn id(v: &Value) -> u64 {
    v["id"].as_u64().unwrap()
}

/// The color and transparency of mass `m`'s body in 3D.
fn look(s: &mut Session, m: u64) -> ([u8; 3], f64) {
    let geom = s.geometry();
    let solid = geom.solids_of(cc_core::ElementId(m)).next().expect("the mass has a body");
    (solid.color, solid.transparency)
}

#[test]
fn a_mass_takes_a_material_of_its_own() {
    let mut s = Session::default();
    run(&mut s, "material_create", json!({"name": "Study Red", "color": [200, 30, 30]}));
    let outline = json!([[0, 0], [4, 0], [4, 3], [0, 3]]);
    let plain = id(&run(&mut s, "mass_create", json!({"outline": outline, "height": 6.0})));
    let type_color = look(&mut s, plain).0;
    assert_ne!(type_color, [200, 30, 30]);

    // Created with a material of its own (named loosely): red, still see-through; the other mass keeps its type's.
    let red = id(&run(
        &mut s,
        "mass_create",
        json!({"outline": [[6, 0], [9, 0], [9, 3], [6, 3]], "height": 6.0, "material": "study red"}),
    ));
    let (color, transparency) = look(&mut s, red);
    assert_eq!(color, [200, 30, 30]);
    assert!(transparency >= 0.4 - 1e-9, "{transparency}");
    assert_eq!(look(&mut s, plain).0, type_color);
    let e = run(&mut s, "element_get", json!({"id": red}));
    assert_eq!(e["params"]["material"], "Study Red", "{e}");
    // An unknown material is refused.
    let args = json!({"outline": outline, "material": "Nothing"});
    assert_eq!(s.execute("mass_create", args).unwrap_err().code, ErrorCode::NotFound);

    // Set and cleared with element_set.
    run(&mut s, "element_set", json!({"id": plain, "params": {"material": "Study Red"}}));
    assert_eq!(look(&mut s, plain).0, [200, 30, 30]);
    run(&mut s, "element_set", json!({"id": plain, "params": {"material": null}}));
    assert_eq!(look(&mut s, plain).0, type_color);
    let e = run(&mut s, "element_get", json!({"id": plain}));
    assert!(e["params"].get("material").is_none(), "{e}");
    let args = json!({"id": plain, "params": {"material": "Nothing"}});
    assert!(s.execute("element_set", args).is_err());

    // Renaming the material follows; deleting it is refused while a mass uses it.
    run(&mut s, "material_rename", json!({"material": "Study Red", "name": "Massing Red"}));
    let e = run(&mut s, "element_get", json!({"id": red}));
    assert_eq!(e["params"]["material"], "Massing Red", "{e}");
    let refused = s.execute("material_delete", json!({"material": "Massing Red"})).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Rejected);

    // A file naming a material that is gone: the mass takes its type's again.
    let mut project = s.project().clone();
    if let Some(cc_core::ElementKind::Mass(m)) = project.elements.get_mut(&cc_core::ElementId(red)).map(|e| &mut e.kind)
    {
        m.material = Some("Gone".into());
    }
    assert!(project.repair() >= 1);
    let Some(cc_core::ElementKind::Mass(m)) = project.element(cc_core::ElementId(red)).map(|e| &e.kind) else {
        panic!("the mass is kept")
    };
    assert_eq!(m.material, None);
}
