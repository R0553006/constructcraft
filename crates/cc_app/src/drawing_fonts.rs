//! The fonts the types of the project choose for drawing text: loaded into
//! egui the first time one is painted, and the rows that choose them.

use crate::dim_type_ui::Edits;
use crate::t;
use crate::table::{checkbox, row, row_tip};
use crate::theme::PALETTE;
use cc_core::TextFont;
use cc_views::text_fonts;
use egui::{FontFamily, FontId, Response, Sense, Ui};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The chosen fonts given to egui, each with the family it goes by.
#[derive(Clone, Default)]
struct Loaded(Arc<BTreeMap<TextFont, FontFamily>>);

/// The name `font` goes by in egui.
fn family(font: &TextFont) -> FontFamily {
    let style = u8::from(font.bold) + 2 * u8::from(font.italic);
    FontFamily::Name(format!("drawing:{style}:{}", font.family).into())
}

/// The font that draws `font` at `px` points. One not loaded yet is loaded
/// for the next frame, and this one draws with the interface's.
pub fn font_id(ctx: &egui::Context, font: &TextFont, px: f32) -> FontId {
    let id = egui::Id::new("drawing-fonts");
    let loaded: Loaded = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    let name = match loaded.0.get(font) {
        Some(name) => name.clone(),
        None => {
            let mut all = (*loaded.0).clone();
            all.insert(font.clone(), family(font));
            ctx.set_fonts(crate::theme::fonts_with(all.iter()));
            ctx.data_mut(|d| d.insert_temp(id, Loaded(Arc::new(all))));
            ctx.request_repaint();
            return FontId::proportional(px);
        }
    };
    // Painting in a family egui does not know panics: ask it.
    if ctx.fonts(|f| f.definitions().families.contains_key(&name)) {
        FontId::new(px, name)
    } else {
        ctx.request_repaint();
        FontId::proportional(px)
    }
}

/// The pictures of the families' names, each in its own font (`None`: the
/// font cannot write it).
#[derive(Clone, Default)]
struct Names(BTreeMap<String, Option<egui::TextureHandle>>);

/// Height of a name in the list, points.
const NAME_HEIGHT: f32 = 24.0;

/// Pictures made per frame: the others follow in the next ones.
const NAMES_PER_FRAME: usize = 3;

/// The picture of `name`; `None` while it waits its turn (`left` counts
/// those this frame may still make), or when the font cannot write it.
fn name_texture(ctx: &egui::Context, name: &str, left: &mut usize) -> Option<egui::TextureHandle> {
    let id = egui::Id::new("font-names");
    if let Some(found) = ctx.data_mut(|d| d.get_temp_mut_or_default::<Names>(id).0.get(name).cloned()) {
        return found;
    }
    if *left == 0 {
        ctx.request_repaint();
        return None;
    }
    *left -= 1;
    let height = (NAME_HEIGHT * ctx.pixels_per_point()).round().clamp(8.0, 256.0) as u32;
    let texture = text_fonts::name_image(name, height).map(|image| {
        let size = [image.width as usize, image.height as usize];
        let color = egui::ColorImage::from_rgba_unmultiplied(size, &image.pixels);
        ctx.load_texture(format!("font-name:{name}"), color, egui::TextureOptions::LINEAR)
    });
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Names>(id).0.insert(name.to_string(), texture.clone()));
    texture
}

/// One family in the list, its name in its own font.
fn family_row(ui: &mut Ui, name: &str, selected: bool, left: &mut usize) -> Response {
    let size = egui::vec2(ui.available_width().max(220.0), NAME_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, name));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let visuals = ui.style().interact_selectable(&response, selected);
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
    }
    let color = visuals.text_color();
    match name_texture(ui.ctx(), name, left) {
        Some(texture) => {
            let [w, h] = texture.size();
            let width = NAME_HEIGHT * w as f32 / (h as f32).max(1.0);
            let at = egui::Rect::from_min_size(rect.min, egui::vec2(width, NAME_HEIGHT));
            let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).image(texture.id(), at, whole, color);
        }
        None => {
            let at = egui::pos2(rect.left() + 4.0, rect.center().y);
            ui.painter().text(at, egui::Align2::LEFT_CENTER, name, FontId::proportional(13.0), color);
        }
    }
    response
}

/// The list of fonts, showing `font`'s; whether another was chosen.
pub fn font_combo(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, font: &mut TextFont) -> Response {
    let missing = !font.is_default() && text_fonts::styles(&font.family).is_none();
    let shown = if font.is_default() { t!("prop-font-default") } else { font.family.clone() };
    let mut text = egui::RichText::new(shown);
    if missing {
        text = text.color(PALETTE.danger);
    }
    let mut chosen: Option<String> = None;
    let mut response = egui::ComboBox::from_id_salt(id)
        .selected_text(text)
        .truncate()
        .show_ui(ui, |ui| {
            let mut left = NAMES_PER_FRAME;
            let default = ui.selectable_label(font.is_default(), t!("prop-font-default"));
            if default.on_hover_text(t!("prop-font-default-tip")).clicked() {
                chosen = Some(String::new());
            }
            let mut group = |ui: &mut Ui, title: String, names: &mut dyn Iterator<Item = &str>| {
                ui.label(crate::theme::caption(title));
                for name in names {
                    let selected = name.eq_ignore_ascii_case(&font.family);
                    if family_row(ui, name, selected, &mut left).clicked() {
                        chosen = Some(name.to_string());
                    }
                }
            };
            group(ui, t!("prop-font-bundled"), &mut text_fonts::bundled());
            group(ui, t!("prop-font-installed"), &mut text_fonts::installed().iter().map(|f| f.name.as_str()));
        })
        .response;
    if missing {
        response = response.on_hover_text(t!("prop-font-missing-tip"));
    }
    if let Some(name) = chosen.filter(|name| *name != font.family) {
        // A style the new font lacks is dropped.
        let styles = text_fonts::styles(&name).unwrap_or(text_fonts::Styles { bold: false, italic: false });
        let has = |on: bool, styled: bool| on && styled && !name.is_empty();
        *font = TextFont { bold: has(font.bold, styles.bold), italic: has(font.italic, styles.italic), family: name };
        response.mark_changed();
    }
    response
}

/// A checkbox of a style, greyed out when the font does not have it.
fn style_box(ui: &mut Ui, on: &mut bool, available: bool) -> Response {
    let r = ui.add_enabled_ui(available, |ui| checkbox(ui, on)).inner;
    r.on_disabled_hover_text(t!("prop-font-no-style-tip"))
}

/// The bold and italic `font` can have.
fn available(font: &TextFont) -> text_fonts::Styles {
    let none = text_fonts::Styles { bold: false, italic: false };
    if font.is_default() { none } else { text_fonts::styles(&font.family).unwrap_or(none) }
}

/// The rows of a font in a table of properties: its family, bold and italic.
pub fn font_rows(ui: &mut Ui, edits: &mut Edits, id: impl std::hash::Hash + std::fmt::Debug, font: &mut TextFont) {
    let before = font.clone();
    row_tip(ui, &t!("prop-font"), None, |ui| font_combo(ui, id, font));
    let styles = available(font);
    row(ui, &t!("prop-font-bold"), |ui| style_box(ui, &mut font.bold, styles.bold));
    row(ui, &t!("prop-font-italic"), |ui| style_box(ui, &mut font.italic, styles.italic));
    if *font != before {
        // A choice is one whole edit.
        edits.changed = true;
        edits.done = true;
    }
}

/// The same, as rows of a two column grid (the schedule's dialog); whether
/// it changed.
pub fn font_grid_rows(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, font: &mut TextFont) -> bool {
    let before = font.clone();
    ui.label(crate::theme::muted(t!("prop-font")));
    font_combo(ui, id, font);
    ui.end_row();
    let styles = available(font);
    ui.label("");
    ui.horizontal(|ui| {
        for (label, on, available) in [
            (t!("prop-font-bold"), &mut font.bold, styles.bold),
            (t!("prop-font-italic"), &mut font.italic, styles.italic),
        ] {
            ui.add_enabled(available, egui::Checkbox::new(on, label))
                .on_disabled_hover_text(t!("prop-font-no-style-tip"));
        }
    });
    ui.end_row();
    *font != before
}

/// The message about the fonts of the project this computer lacks, if any.
pub fn missing_message(project: &cc_core::Project) -> Option<String> {
    let names = text_fonts::missing(&project.text_fonts());
    (!names.is_empty()).then(|| t!("msg-fonts-missing", "fonts" => names.join(", ")))
}
