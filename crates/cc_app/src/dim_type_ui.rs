//! The Type Properties rows of a dimension type (the marks, witness and
//! dimension lines and pens, and the text) and of a text type (its size,
//! leader symbol and color).

use crate::drawing_fonts::font_rows;
use crate::properties::{paper_drag, weight_drag};
use crate::state::AppState;
use crate::t;
use crate::table::{row, section};
use cc_core::detail::{MAX_WEIGHT_MM, MIN_WEIGHT_MM};
use cc_core::dim_style::{DimensionStyle, MAX_AFFIX, MAX_LENGTH_MM, MIN_MARK_MM};
use cc_core::{ElementType, TypeData};
use egui::{Response, Ui};

/// What one frame's rows did: a value changed, and an edit ended (merged
/// edits stop merging).
#[derive(Default)]
pub(crate) struct Edits {
    pub(crate) changed: bool,
    pub(crate) done: bool,
}

impl Edits {
    pub(crate) fn add(&mut self, r: &Response) {
        self.changed |= r.changed();
        self.done |= r.drag_stopped() || r.lost_focus();
    }
}

/// A paper-millimeter length row.
fn mm_row(ui: &mut Ui, edits: &mut Edits, label: &str, value: &mut f64, min: f64) {
    let r = row(ui, label, |ui| ui.add(paper_drag(value).speed(0.05).range(min..=MAX_LENGTH_MM)));
    edits.add(&r);
}

/// An optional value: a checkbox, and the value's editor when checked.
pub(crate) fn optional_row<T: Copy>(
    ui: &mut Ui,
    edits: &mut Edits,
    label: &str,
    value: &mut Option<T>,
    default: T,
    editor: impl FnOnce(&mut Ui, &mut T) -> Response,
) {
    let r = row(ui, label, |ui| {
        ui.horizontal(|ui| {
            let mut on = value.is_some();
            let mut r = crate::table::checkbox(ui, &mut on);
            if on != value.is_some() {
                *value = on.then_some(default);
                // A click is one whole edit.
                r.mark_changed();
                edits.done = true;
            }
            match value {
                Some(v) => r | editor(ui, v),
                None => r,
            }
        })
        .inner
    });
    edits.add(&r);
}

pub(crate) fn weight_row(ui: &mut Ui, edits: &mut Edits, label: &str, value: &mut Option<f64>) {
    optional_row(ui, edits, label, value, 0.25, |ui, w| {
        ui.add(weight_drag(w).speed(0.01).range(MIN_WEIGHT_MM..=MAX_WEIGHT_MM))
    });
}

fn text_row(ui: &mut Ui, edits: &mut Edits, label: &str, text: &mut String) {
    let r = row(ui, label, |ui| ui.add(egui::TextEdit::singleline(text).char_limit(MAX_AFFIX)));
    edits.add(&r);
}

/// The dimension type's sections; nothing for other types.
pub fn type_sections(ui: &mut Ui, state: &mut AppState, ty: &ElementType) {
    let TypeData::Dimension { text_size, style } = &ty.data else { return };
    let (mut size, mut s): (f64, DimensionStyle) = (*text_size, style.clone());
    let mut edits = Edits::default();
    section(ui, "type-dimension-graphics", t!("section-graphics"), |ui| {
        let r = row(ui, &t!("prop-dim-mark"), |ui| {
            let before = s.mark;
            let mut r = ui.push_id("dim-mark", |ui| {
                crate::text_tool::symbol_combo(ui, "dim-mark", &mut s.mark);
            });
            if s.mark != before {
                r.response.mark_changed();
                edits.done = true;
            }
            r.response
        });
        edits.add(&r);
        mm_row(ui, &mut edits, &t!("prop-dim-mark-size"), &mut s.mark_size, MIN_MARK_MM);
        weight_row(ui, &mut edits, &t!("prop-dim-mark-weight"), &mut s.mark_weight);
        weight_row(ui, &mut edits, &t!("prop-dim-line-weight"), &mut s.line_weight);
        optional_row(ui, &mut edits, &t!("mat-color"), &mut s.color, [0, 0, 0], |ui, c| ui.color_edit_button_srgb(c));
        mm_row(ui, &mut edits, &t!("prop-dim-witness-gap"), &mut s.witness_gap, 0.0);
        mm_row(ui, &mut edits, &t!("prop-dim-witness-extension"), &mut s.witness_extension, 0.0);
        mm_row(ui, &mut edits, &t!("prop-dim-line-extension"), &mut s.line_extension, 0.0);
    });
    section(ui, "type-dimension-text", t!("section-text"), |ui| {
        let r =
            row(ui, &t!("prop-text-size"), |ui| ui.add(paper_drag(&mut size).speed(0.1).range(0.5..=MAX_LENGTH_MM)));
        edits.add(&r);
        font_rows(ui, &mut edits, ("dim-font", ty.id.0), &mut s.font);
        mm_row(ui, &mut edits, &t!("prop-dim-text-offset"), &mut s.text_offset, 0.0);
        text_row(ui, &mut edits, &t!("prop-dim-prefix"), &mut s.prefix);
        text_row(ui, &mut edits, &t!("prop-dim-suffix"), &mut s.suffix);
        optional_row(ui, &mut edits, &t!("prop-text-color"), &mut s.text_color, [0, 0, 0], |ui, c| {
            ui.color_edit_button_srgb(c)
        });
        let r = row(ui, &t!("prop-dim-opaque-text"), |ui| crate::table::checkbox(ui, &mut s.opaque_text));
        edits.done |= r.changed();
        edits.add(&r);
    });
    if edits.changed {
        let key = crate::properties::key((ty.id, "dimension-type"));
        crate::engine_edit::element_type(state, ty.id, Some(key), |t| {
            if let TypeData::Dimension { text_size, style } = &mut t.data {
                (*text_size, *style) = (size, s);
            }
        });
    }
    if edits.done {
        state.session.doc.break_merge();
    }
}

/// The text type's section (#450): the size of its text on paper, its font, the
/// symbol new leaders get and the color of its text (unticked: the annotation
/// ink); nothing for other types. A larger text (a title of 5, 7 or 10 mm) is
/// a duplicated type with another size.
pub fn text_type_sections(ui: &mut Ui, state: &mut AppState, ty: &ElementType) {
    let TypeData::Text { size, symbol, color, font } = &ty.data else { return };
    let (mut size, mut symbol, mut color, mut font) = (*size, *symbol, *color, font.clone());
    let mut edits = Edits::default();
    section(ui, "type-text", t!("section-text"), |ui| {
        let r =
            row(ui, &t!("prop-text-size"), |ui| ui.add(paper_drag(&mut size).speed(0.1).range(0.5..=MAX_LENGTH_MM)));
        edits.add(&r);
        font_rows(ui, &mut edits, ("text-font", ty.id.0), &mut font);
        let r = row(ui, &t!("label-leader"), |ui| {
            let before = symbol;
            let mut r = ui.push_id("text-type-leader", |ui| {
                crate::text_tool::symbol_combo(ui, "text-type-leader", &mut symbol);
            });
            if symbol != before {
                r.response.mark_changed();
                edits.done = true;
            }
            r.response
        });
        edits.add(&r);
        optional_row(ui, &mut edits, &t!("prop-text-color"), &mut color, [0, 0, 0], |ui, c| {
            ui.color_edit_button_srgb(c)
        });
    });
    if edits.changed {
        let key = crate::properties::key((ty.id, "text-type"));
        crate::engine_edit::element_type(state, ty.id, Some(key), |t| {
            if let TypeData::Text { size: s, symbol: y, color: c, font: f } = &mut t.data {
                (*s, *y, *c, *f) = (size, symbol, color, font);
            }
        });
    }
    if edits.done {
        state.session.doc.break_merge();
    }
}

/// The bar tag type's section: the size and font of its text; nothing for
/// other types.
pub fn bar_tag_type_sections(ui: &mut Ui, state: &mut AppState, ty: &ElementType) {
    let TypeData::BarTag { text_size, font } = &ty.data else { return };
    let (mut size, mut font) = (*text_size, font.clone());
    let mut edits = Edits::default();
    section(ui, "type-bar-tag", t!("section-text"), |ui| {
        let r =
            row(ui, &t!("prop-text-size"), |ui| ui.add(paper_drag(&mut size).speed(0.1).range(0.5..=MAX_LENGTH_MM)));
        edits.add(&r);
        font_rows(ui, &mut edits, ("bar-tag-font", ty.id.0), &mut font);
    });
    if edits.changed {
        let key = crate::properties::key((ty.id, "bar-tag-type"));
        crate::engine_edit::element_type(state, ty.id, Some(key), |t| {
            if let TypeData::BarTag { text_size, font: f } = &mut t.data {
                (*text_size, *f) = (size, font);
            }
        });
    }
    if edits.done {
        state.session.doc.break_merge();
    }
}
