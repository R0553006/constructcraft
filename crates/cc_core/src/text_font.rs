//! The font a text style is written in. Every type that writes text (text
//! notes, dimensions, tags, view marks, level heads, level marks, grids,
//! bar tags), a schedule's appearance and each text of a component keep one.
//!
//! The font is stored by its family name, never as a file: a computer that
//! does not have it draws the text in another font and leaves the name as
//! it is. With no name the text is drawn as drawings always were.

use crate::title_block::SheetShape;
use crate::{Project, TypeData, ViewKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Longest family name kept, characters.
pub const MAX_FAMILY: usize = 128;

/// A font by family name and style (see the module documentation).
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "Read")]
pub struct TextFont {
    /// The family's name, as `Arial`; empty for the default font.
    pub family: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
}

/// A font as it is read. The default font has no bold or italic: a style left
/// behind when a patch clears the family alone goes with it.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Read {
    family: String,
    bold: bool,
    italic: bool,
}

impl From<Read> for TextFont {
    fn from(read: Read) -> Self {
        let styled = !read.family.trim().is_empty();
        Self { family: read.family, bold: read.bold && styled, italic: read.italic && styled }
    }
}

impl TextFont {
    /// The regular face of `family`.
    pub fn of(family: &str) -> Self {
        Self { family: family.to_string(), bold: false, italic: false }
    }

    /// Whether the text is drawn as drawings always were (no font chosen;
    /// the default font has no bold or italic).
    pub fn is_default(&self) -> bool {
        self.family.is_empty()
    }

    /// Bring the name within its limits; returns how many values changed.
    pub fn repair(&mut self) -> usize {
        let clean: String = self.family.chars().filter(|c| !c.is_control()).take(MAX_FAMILY).collect();
        let clean = clean.trim().to_string();
        let plain = clean.is_empty() && (self.bold || self.italic);
        if clean == self.family && !plain {
            return 0;
        }
        self.family = clean;
        if plain {
            (self.bold, self.italic) = (false, false);
        }
        1
    }
}

/// The font of a type's own texts (a tag's, a dimension's…), if it writes any.
pub fn type_font(data: &TypeData) -> Option<&TextFont> {
    match data {
        TypeData::Text { font, .. } | TypeData::BarTag { font, .. } | TypeData::LevelMark { font, .. } => Some(font),
        TypeData::Dimension { style, .. } => Some(&style.font),
        TypeData::Tag { style, .. } => Some(&style.font),
        TypeData::ViewMark { style, .. } => Some(&style.font),
        TypeData::LevelHead { style } => Some(&style.font),
        TypeData::Grid { style, .. } => Some(&style.font),
        _ => None,
    }
}

impl Project {
    /// The fonts chosen anywhere in the project (the default one left out).
    pub fn text_fonts(&self) -> BTreeSet<TextFont> {
        let mut out: BTreeSet<&TextFont> = self.types.values().filter_map(|t| type_font(&t.data)).collect();
        for t in self.types.values() {
            if let TypeData::Component { def, .. } = &t.data {
                out.extend(def.sheet.iter().filter_map(|piece| match &piece.shape {
                    SheetShape::Text { font, .. } => Some(font),
                    _ => None,
                }));
            }
        }
        for view in self.views.values() {
            if let ViewKind::Schedule { def, .. } = &view.kind {
                out.insert(&def.appearance.font);
            }
        }
        out.into_iter().filter(|f| !f.is_default()).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_is_left_out_when_default_and_kept_by_name() {
        let data = TypeData::Text { size: 2.5, symbol: Default::default(), color: None, font: TextFont::default() };
        let json = serde_json::to_string(&data).unwrap();
        assert!(!json.contains("font"), "{json}");
        // A file from before fonts opens with the default one.
        let old: TypeData = serde_json::from_str(r#"{"Text":{"size":2.5}}"#).unwrap();
        assert!(type_font(&old).unwrap().is_default());
        let mut font = TextFont::of("Not Installed Here");
        font.bold = true;
        let data = TypeData::Text { size: 2.5, symbol: Default::default(), color: None, font: font.clone() };
        let back: TypeData = serde_json::from_str(&serde_json::to_string(&data).unwrap()).unwrap();
        assert_eq!(type_font(&back), Some(&font));
    }

    #[test]
    fn repair_cleans_the_name() {
        let mut font = TextFont { family: format!(" A\n{}", "b".repeat(500)), bold: true, italic: false };
        assert_eq!(font.repair(), 1);
        assert!(font.family.starts_with("Ab") && font.family.chars().count() <= MAX_FAMILY && font.bold);
        assert_eq!(font.repair(), 0);
        // The default font has no bold.
        let mut font = TextFont { bold: true, ..Default::default() };
        assert_eq!((font.repair(), font), (1, TextFont::default()));
    }
}
