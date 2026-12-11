//! *Massing & Site → Site → Property Line by Table*: a property line
//! entered as a table of courses (distance and bearing from true north,
//! optionally a curve), with its misclosure and area shown live; the same
//! dialog edits the table of a line already made (*Edit Table…* in its
//! properties). OK runs `property_line_create` or `property_line_set`.

use crate::dialog::Dialog;
use crate::icons::Icon;
use crate::settings;
use crate::state::AppState;
use crate::t;
use crate::theme::PALETTE;
use cc_core::bearing;
use cc_core::property_line::{Course, CourseArc, PropertyLine, Turn, true_north};
use cc_core::{ElementId, ElementKind};
use cc_engine::Ref;
use cc_engine::commands::property_line::{BearingArg, CourseArg, PropertyLineCreate, PropertyLineSet, TurnArg};
use egui::{Context, RichText, Ui};
use glam::DVec2;

/// A row of the table as typed.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub distance: f64,
    pub bearing: String,
    pub curve: bool,
    pub radius: f64,
    pub turn: Turn,
    /// The longer arc (more than a half circle), as a sketched curve may be:
    /// kept as read, not edited in the table.
    pub long: bool,
}

impl Default for Row {
    fn default() -> Self {
        Row {
            distance: 10.0,
            bearing: "N 0°00'00\" E".into(),
            curve: false,
            radius: 10.0,
            turn: Turn::Right,
            long: false,
        }
    }
}

/// The table being entered.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyLineDialog {
    /// The line whose table is edited; `None` makes a new one.
    pub id: Option<ElementId>,
    pub start: [f64; 2],
    pub rows: Vec<Row>,
    pub error: Option<String>,
    /// The rows as the line had them when the dialog opened on it: OK with
    /// the same rows sends no courses, so the line is not rebuilt from
    /// bearings rounded to the second.
    pub opened: Option<Vec<Row>>,
}

/// Open the dialog for a new line: four courses of a square lot to start from.
pub fn open(state: &mut AppState) {
    let rows = ["N 0°00'00\" E", "N 90°00'00\" E", "S 0°00'00\" E", "S 90°00'00\" W"]
        .iter()
        .map(|b| Row { distance: 20.0, bearing: (*b).into(), ..Row::default() })
        .collect();
    state.dialogs.property_line =
        Some(PropertyLineDialog { id: None, start: [0.0, 0.0], rows, error: None, opened: None });
}

/// Open the dialog on the table of the property line `id`.
pub fn open_edit(state: &mut AppState, id: ElementId) {
    let p = state.project();
    let Some(ElementKind::PropertyLine(line)) = p.element(id).map(|e| &e.kind) else { return };
    let rows = line
        .legs(true_north(p))
        .iter()
        .map(|l| Row {
            distance: l.course.distance,
            bearing: bearing::format_quadrant(l.course.azimuth),
            curve: l.course.arc.is_some(),
            radius: l.course.arc.map_or(l.course.distance, |a| a.radius),
            turn: l.course.arc.map_or(Turn::Right, |a| a.turn),
            long: l.course.arc.is_some_and(|a| a.long),
        })
        .collect::<Vec<_>>();
    let start = line.start().to_array();
    let opened = Some(rows.clone());
    state.dialogs.property_line = Some(PropertyLineDialog { id: Some(id), start, rows, error: None, opened });
}

/// The courses of the rows, or the first row whose bearing does not read.
fn courses(rows: &[Row]) -> Result<Vec<Course>, usize> {
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let azimuth = bearing::parse(&r.bearing).map_err(|_| i)?;
            let arc = r.curve.then_some(CourseArc { radius: r.radius, turn: r.turn, long: r.long });
            Ok(Course { distance: r.distance, azimuth, arc })
        })
        .collect()
}

/// The rows as the engine's arguments.
fn course_args(rows: &[Row]) -> Vec<CourseArg> {
    rows.iter()
        .map(|r| CourseArg {
            distance: r.distance,
            bearing: BearingArg::Text(r.bearing.clone()),
            radius: r.curve.then_some(r.radius),
            turn: r.curve.then_some(if r.turn == Turn::Left { TurnArg::Left } else { TurnArg::Right }),
            long: (r.curve && r.long).then_some(true),
            azimuth: None,
            length: None,
        })
        .collect()
}

/// What the table makes, read live: the misclosure, precision and area, or why it makes nothing.
fn summary(ui: &mut Ui, d: &PropertyLineDialog, north: f64) {
    let line = courses(&d.rows)
        .map_err(|i| t!("pl-bad-bearing", "row" => i + 1))
        .and_then(|c| PropertyLine::from_courses(DVec2::from_array(d.start), &c, north).map_err(|e| e.to_string()));
    match line {
        Err(e) => settings::callout(ui, PALETTE.warning, &e),
        Ok(line) => {
            let closure = line.closure(north);
            let gap = match closure.azimuth {
                Some(a) => format!("{}  {}", cc_views::format::length(closure.distance), bearing::format_quadrant(a)),
                None => cc_views::format::length(closure.distance),
            };
            settings::columns(ui, 16.0, |ui, column| {
                if column == 0 {
                    settings::value_row(ui, &t!("pl-misclosure"), &gap);
                    let precision = closure.precision.map_or_else(|| "—".to_string(), |p| format!("1 : {p:.0}"));
                    settings::value_row(ui, &t!("pl-precision"), &precision);
                } else {
                    let area = line.area().map_or_else(|| t!("pl-open"), cc_views::format::area);
                    settings::value_row(ui, &t!("pl-area"), &area);
                    settings::value_row(ui, &t!("pl-perimeter"), &cc_views::format::length(line.perimeter()));
                }
            });
            if !closure.closed {
                settings::callout(ui, PALETTE.warning, &t!("pl-not-closed"));
            }
        }
    }
}

/// The table: a card with a row per course.
fn table(ui: &mut Ui, d: &mut PropertyLineDialog) {
    let bad = courses(&d.rows).err();
    let w = [22.0, 96.0, 150.0, 52.0, 96.0, 96.0];
    let mut x = 0.0;
    let columns: Vec<(f32, String)> =
        ["#".to_string(), t!("pl-distance"), t!("pl-bearing"), t!("pl-curve"), t!("pl-radius"), t!("pl-turn")]
            .into_iter()
            .zip(w)
            .map(|(name, width)| {
                let at = x;
                x += width + settings::CELL_GAP;
                (at, name)
            })
            .collect();
    let mut remove = None;
    let count = d.rows.len();
    settings::card(ui, |ui| {
        settings::card_header(ui, &columns);
        egui::ScrollArea::vertical().id_salt("pl-rows").max_height(260.0).show(ui, |ui| {
            for (i, row) in d.rows.iter_mut().enumerate() {
                settings::card_row(ui, ("pl-row", i), 40.0, false, i + 1 == count, |ui| {
                    settings::cell(ui, w[0], |ui| {
                        ui.label(RichText::new((i + 1).to_string()).color(PALETTE.text_muted));
                    });
                    settings::cell(ui, w[1], |ui| {
                        let drag = crate::properties::length_drag(&mut row.distance).range(0.001..=100_000.0);
                        settings::drag_wide(ui, drag);
                    });
                    settings::cell(ui, w[2], |ui| {
                        let refused = bad == Some(i) || bearing::parse(&row.bearing).is_err();
                        let mut edit = settings::text_edit(&mut row.bearing, w[2]);
                        if refused {
                            edit = edit.text_color(PALETTE.danger);
                        }
                        ui.add(edit).on_hover_text(t!("pl-bearing-tip"));
                    });
                    settings::cell(ui, w[3], |ui| {
                        crate::table::checkbox(ui, &mut row.curve);
                    });
                    ui.add_enabled_ui(row.curve, |ui| {
                        settings::cell(ui, w[4], |ui| {
                            let drag = crate::properties::length_drag(&mut row.radius).range(0.001..=100_000.0);
                            settings::drag_wide(ui, drag);
                        });
                        settings::cell(ui, w[5], |ui| {
                            let turns = [(Turn::Left, t!("pl-left")), (Turn::Right, t!("pl-right"))];
                            settings::combo_items(ui, ("pl-turn", i), w[5] - 8.0, &mut row.turn, &turns);
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = t!("pl-remove-course", "row" => i + 1);
                        if settings::icon_button(ui, Icon::Delete, &label, count > 1, true).clicked() {
                            remove = Some(i);
                        }
                    });
                });
            }
        });
    });
    if let Some(i) = remove {
        d.rows.remove(i);
    }
    ui.add_space(6.0);
    let full = d.rows.len() >= cc_core::property_line::MAX_SEGMENTS;
    if settings::button(ui, !full, &t!("pl-add-course")).clicked() {
        // A new course goes on from the last one's bearing.
        let next = d.rows.last().map(|r| Row { curve: false, long: false, ..r.clone() }).unwrap_or_default();
        d.rows.push(next);
    }
}

pub fn show(ctx: &Context, state: &mut AppState) {
    let Some(mut d) = state.dialogs.property_line.clone() else { return };
    let north = true_north(state.project());
    let title = if d.id.is_some() { t!("dlg-property-line-edit") } else { t!("dlg-property-line") };
    let mut ok = None;
    let response = Dialog::new("property-line", title).width(720.0).show(
        ctx,
        |ui| {
            settings::note(ui, &t!("pl-north-note"));
            ui.add_space(4.0);
            settings::setting_row(ui, &t!("pl-start"), None, |ui| {
                for (axis, v) in ["X", "Y"].iter().zip(d.start.iter_mut()) {
                    ui.label(*axis);
                    settings::drag(ui, crate::properties::length_drag(v));
                }
            });
            ui.add_space(6.0);
            table(ui, &mut d);
            ui.add_space(8.0);
            summary(ui, &d, north);
            if let Some(e) = &d.error {
                ui.add_space(6.0);
                settings::callout(ui, PALETTE.danger, e);
            }
        },
        |f| {
            ok = Some(f.primary(t!("action-ok")));
            f.secondary(t!("action-cancel"));
        },
    );
    if response.clicked.is_some() && response.clicked == ok {
        // Unchanged rows: only the start moves the line, as it is.
        let courses = (d.opened.as_ref() != Some(&d.rows)).then(|| course_args(&d.rows));
        let start = Some(d.start);
        let out = match d.id {
            Some(id) => {
                let command = PropertyLineSet { id: id.0, start, courses, ..Default::default() };
                state.session.run(command).map(|_| id)
            }
            None => {
                let level = state.active_level().map(|l| Ref::Id(l.0));
                let command = PropertyLineCreate { start, courses, level, ..Default::default() };
                state.session.run(command).map(|out| ElementId(out["id"].as_u64().unwrap_or_default()))
            }
        };
        match out {
            Ok(id) => {
                state.dialogs.property_line = None;
                state.selection = std::collections::BTreeSet::from([id]);
            }
            Err(e) => {
                d.error = Some(e.message);
                state.dialogs.property_line = Some(d);
            }
        }
        return;
    }
    if response.clicked.is_some() || response.dismissed {
        state.dialogs.property_line = None;
    } else {
        state.dialogs.property_line = Some(d);
    }
}
