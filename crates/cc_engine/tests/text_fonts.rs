//! The font a type writes its text in: set with `type_set`, `schedule_set`
//! and a title block's pieces, kept in the file and used by the exports.

// Test helpers outside #[test] functions may fail loudly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cc_core::{Category, TextFont};
use cc_engine::Session;
use cc_views::Prim;
use serde_json::{Value, json};

fn run(s: &mut Session, name: &str, args: Value) -> Value {
    s.execute(name, args).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

/// The fonts of the texts a view shows, by text.
fn fonts(s: &mut Session, view: u64) -> Vec<(String, Option<TextFont>)> {
    let drawing = s.printed_drawing(cc_core::ViewId(view)).unwrap();
    let texts = drawing.prims.iter().filter_map(|p| match p {
        Prim::Text { text, font, .. } => Some((text.clone(), font.as_deref().cloned())),
        _ => None,
    });
    texts.collect()
}

fn font_of(s: &mut Session, view: u64, text: &str) -> Option<TextFont> {
    let all = fonts(s, view);
    all.iter().find(|(t, _)| t == text).unwrap_or_else(|| panic!("{text} in {all:?}")).1.clone()
}

fn plan(s: &mut Session) -> u64 {
    s.project().views.values().find(|v| v.is_plan()).unwrap().id.0
}

#[test]
fn types_write_in_their_font_and_files_keep_it() {
    let mut s = Session::default();
    run(&mut s, "project_new", json!({}));
    let view = plan(&mut s);
    run(&mut s, "text_create", json!({"view": view, "position": [1, 1], "text": "A note"}));
    run(&mut s, "grid_create", json!({"start": [0, 0], "end": [0, 8], "name": "Q"}));
    run(&mut s, "dimension_create", json!({"view": view, "a": [0, 0], "b": [4, 0], "offset": 1}));
    assert!(fonts(&mut s, view).iter().all(|(_, font)| font.is_none()), "no font unless one is chosen");

    let serif = json!({"family": "Source Serif 4", "bold": true});
    let ty = |s: &Session, c: Category| s.project().default_type(c).unwrap().0;
    let (text, grid, dim) = (ty(&s, Category::Text), ty(&s, Category::Grid), ty(&s, Category::Dimension));
    run(&mut s, "type_set", json!({"type": text, "params": {"font": serif}}));
    run(&mut s, "type_set", json!({"type": grid, "params": {"style": {"font": {"family": "Nowhere Sans"}}}}));
    run(&mut s, "type_set", json!({"type": dim, "params": {"style": {"font": {"family": "Inter", "italic": true}}}}));
    let expected = TextFont { family: "Source Serif 4".into(), bold: true, italic: false };
    assert_eq!(font_of(&mut s, view, "A note"), Some(expected.clone()));
    assert_eq!(font_of(&mut s, view, "Q"), Some(TextFont::of("Nowhere Sans")));
    assert!(fonts(&mut s, view).iter().any(|(_, f)| f.as_ref().is_some_and(|f| f.italic)), "the dimension");
    // A misspelled field is refused, not lost.
    assert!(s.execute("type_set", json!({"type": text, "params": {"font": {"famly": "Inter"}}})).is_err());

    let dir = std::env::temp_dir().join(format!("cc-text-fonts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("fonts.ccad");
    run(&mut s, "project_save", json!({"path": path}));
    let mut s = Session::default();
    let out = run(&mut s, "project_open", json!({"path": path}));
    assert_eq!(out["missing_fonts"], json!(["Nowhere Sans"]), "{out}");
    assert_eq!(font_of(&mut s, view, "A note"), Some(expected));
    // The missing font's name stays, and goes into the DXF.
    assert_eq!(font_of(&mut s, view, "Q"), Some(TextFont::of("Nowhere Sans")));
    for ext in ["pdf", "svg", "png", "dxf"] {
        let file = dir.join(format!("plan.{ext}"));
        let out = run(&mut s, "view_export", json!({"view": view, "path": file}));
        assert!(out.get("fonts_not_embedded").is_none(), "{out}");
        let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
        match ext {
            "pdf" => assert!(text.contains("+SourceSerif4-Bold") && text.contains("+Inter-Italic")),
            "dxf" => assert!(text.contains("Nowhere Sans") && text.contains("SourceSerif4-Bold.ttf")),
            _ => {}
        }
    }
    // Back to the default font.
    run(&mut s, "type_set", json!({"type": text, "params": {"font": {"family": ""}}}));
    assert_eq!(font_of(&mut s, view, "A note"), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A schedule's texts and its columns follow its font.
#[test]
fn schedules_have_a_font() {
    let mut s = Session::default();
    run(&mut s, "project_new", json!({}));
    run(&mut s, "wall_create", json!({"start": [0, 0], "end": [4, 0]}));
    let schedule = s.project().views.values().find(|v| matches!(v.kind, cc_core::ViewKind::Schedule { .. })).unwrap();
    let id = schedule.id.0;
    let look = json!({"view": id, "appearance": {"font": {"family": "IBM Plex Sans Condensed"}}});
    run(&mut s, "schedule_set", look);
    let all = fonts(&mut s, id);
    assert!(!all.is_empty());
    assert!(all.iter().all(|(_, f)| f.as_ref().is_some_and(|f| f.family == "IBM Plex Sans Condensed")), "{all:?}");
    let (size, bold) = (json!(2.2), run(&mut s, "schedule_get", json!({"view": id})));
    assert_eq!(bold["appearance"]["text_size"], size, "the rest of the look stays");
}
