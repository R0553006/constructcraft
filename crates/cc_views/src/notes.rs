//! Text notes and their leaders. Sizes are paper millimeters converted with
//! the view scale, like the other annotations. Text widths are the chosen
//! font's or, with the default one, estimated from the character count (the
//! same widths wrap multiline text, place leaders and make it clickable).

use crate::drawing::Anchor;
use crate::text_fonts::{self, CHAR_WIDTH};
use crate::{Drawing2D, LineStyle};
use cc_core::{ElementId, ElementKind, Leader, LeaderSymbol, Project, TextFont, TextNote, TypeData, ViewId};
use glam::DVec2;

/// Line height, as a fraction of the text size.
const LINE_HEIGHT: f64 = 1.6;
/// Fill of leader symbols.
const SYMBOL_FILL: [u8; 4] = [40, 40, 40, 255];
/// The ink of texts whose type has no color, on screen and in exports.
const TEXT_INK: [u8; 3] = [20, 20, 20];
/// Nearly invisible fill that makes the text clickable.
const PICK_AREA: [u8; 4] = [255, 255, 255, 1];

/// Lines of `text`: explicit line breaks, and words wrapped to `width`
/// paper millimeters when given (a word longer than the width is split).
pub fn wrap(text: &str, size: f64, width: Option<f64>, font: &TextFont) -> Vec<String> {
    if let Some(width) = width.filter(|_| !font.is_default()) {
        return text.split('\n').flat_map(|paragraph| wrap_measured(paragraph, size, width, font)).collect();
    }
    let per_line = width.map(|w| ((w / (size * CHAR_WIDTH)).floor() as usize).max(1));
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        let Some(max) = per_line else {
            out.push(paragraph.trim_end().to_string());
            continue;
        };
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let mut word: Vec<char> = word.chars().collect();
            // Split words that do not fit on a line of their own.
            while word.len() > max {
                if !line.is_empty() {
                    out.push(std::mem::take(&mut line));
                }
                out.push(word.drain(..max).collect());
            }
            let word: String = word.into_iter().collect();
            let len = line.chars().count();
            if len > 0 && len + 1 + word.chars().count() > max {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&word);
        }
        out.push(line);
    }
    out
}

/// One paragraph's words wrapped to `width` as `font` sets them.
fn wrap_measured(paragraph: &str, size: f64, width: f64, font: &TextFont) -> Vec<String> {
    // A hair over, so that a text as wide as its box stays on one line.
    let fits = |text: &str| text_fonts::width(text, size, font) <= width + 1e-6;
    let mut out = Vec::new();
    let mut line = String::new();
    for word in paragraph.split_whitespace() {
        let joined = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if fits(&joined) {
            line = joined;
            continue;
        }
        if !line.is_empty() {
            out.push(std::mem::take(&mut line));
        }
        // Split a word that does not fit on a line of its own.
        for c in word.chars() {
            line.push(c);
            if line.chars().nth(1).is_some() && !fits(&line) {
                line.pop();
                out.push(std::mem::replace(&mut line, c.to_string()));
            }
        }
    }
    out.push(line);
    out
}

/// Where a note's text goes, in its view's drawing coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLayout {
    /// Baseline start of each line.
    pub lines: Vec<(DVec2, String)>,
    /// Text angle, radians.
    pub angle: f64,
    /// Text size, paper millimeters.
    pub size: f64,
    /// Corners of the text box (top left, top right, bottom right, bottom left).
    pub outline: [DVec2; 4],
    /// Leader attachment points beside the first line, on the left and right.
    pub sides: [DVec2; 2],
}

impl TextLayout {
    /// The attachment point on the side facing `toward`.
    pub fn attach(&self, toward: DVec2) -> DVec2 {
        let [l, r] = self.sides;
        if toward.distance(l) <= toward.distance(r) { l } else { r }
    }
}

/// Layout of `note` with text of `size` paper millimeters in `font` at `scale`.
pub fn text_layout(note: &TextNote, (size, font): (f64, &TextFont), scale: u32) -> TextLayout {
    let k = scale as f64 / 1000.0;
    let lines = wrap(&note.text, size, note.width, font);
    let longest = || text_fonts::widest(lines.iter().map(String::as_str), size, font);
    let width = note.width.unwrap_or_else(longest).max(size * CHAR_WIDTH);
    let height = lines.len().max(1) as f64 * size * LINE_HEIGHT;
    let angle = note.rotation_deg.to_radians();
    let rot = DVec2::from_angle(angle);
    // Local paper millimeters (x right, y up from the top left) to the view.
    let at = |x: f64, y: f64| note.position + rot.rotate(DVec2::new(x, y) * k);
    let first_middle = -size * 0.8;
    TextLayout {
        lines: lines
            .into_iter()
            .enumerate()
            .map(|(i, text)| (at(0.0, -(i as f64 * LINE_HEIGHT + 1.25) * size), text))
            .collect(),
        angle,
        size,
        outline: [at(0.0, 0.0), at(width, 0.0), at(width, -height), at(0.0, -height)],
        sides: [at(-0.5 * size, first_middle), at(width + 0.5 * size, first_middle)],
    }
}

/// The polyline of a leader: from the text to its elbow (if any) and end.
pub fn leader_points(layout: &TextLayout, leader: &Leader) -> Vec<DVec2> {
    let toward = leader.elbow.unwrap_or(leader.end);
    let mut pts = vec![layout.attach(toward)];
    pts.extend(leader.elbow);
    pts.push(leader.end);
    pts
}

/// The pen of leaders of texts in `color` (`None`: the ink of texts without one).
pub fn text_pen(color: Option<[u8; 3]>) -> crate::Pen {
    crate::Pen { color: Some(color.unwrap_or(TEXT_INK)), ..Default::default() }
}

/// The symbol at `end` of a leader coming from `from`, sized for text of
/// `size` paper millimeters at `scale`, drawn and filled in the text's
/// `color` (`None`: the ink of texts without one).
pub fn leader_symbol(
    d: &mut Drawing2D,
    symbol: LeaderSymbol,
    from: DVec2,
    end: DVec2,
    (size, color): (f64, Option<[u8; 3]>),
    scale: u32,
    id: Option<ElementId>,
) {
    let len = size.max(2.0) * 0.9 * scale as f64 / 1000.0;
    let u = (end - from).try_normalize().unwrap_or(DVec2::X);
    let line = (LineStyle::Annotation, Some(text_pen(color)));
    let pens = SymbolPens { stroke: line, tick: line, fill: symbol_fill(Some(color.unwrap_or(TEXT_INK))) };
    symbol_at(d, symbol, u, end, len, pens, id);
}

/// Pens of a symbol's strokes and of a tick, and the color of its fills.
#[derive(Debug, Clone, Copy)]
pub struct SymbolPens {
    pub stroke: (LineStyle, Option<crate::Pen>),
    pub tick: (LineStyle, Option<crate::Pen>),
    pub fill: [u8; 4],
}

impl Default for SymbolPens {
    fn default() -> Self {
        SymbolPens { stroke: (LineStyle::Annotation, None), tick: (LineStyle::Annotation, None), fill: SYMBOL_FILL }
    }
}

/// The fill of filled symbols drawn in `color` (the default symbol fill for none).
pub fn symbol_fill(color: Option<[u8; 3]>) -> [u8; 4] {
    color.map_or(SYMBOL_FILL, |[r, g, b]| [r, g, b, 255])
}

/// Strokes from point to point (back to the first when `closed`).
fn strokes(
    d: &mut Drawing2D,
    pts: &[DVec2],
    closed: bool,
    pen: (LineStyle, Option<crate::Pen>),
    id: Option<ElementId>,
) {
    for w in pts.windows(2) {
        d.line_pen(w[0], w[1], pen.0, pen.1, id);
    }
    if let (true, [first, .., last]) = (closed, pts) {
        d.line_pen(*last, *first, pen.0, pen.1, id);
    }
}

/// `symbol` at `end` of a line arriving along `u` (a unit vector), `len`
/// drawing units long.
pub fn symbol_at(
    d: &mut Drawing2D,
    symbol: LeaderSymbol,
    u: DVec2,
    end: DVec2,
    len: f64,
    pens: SymbolPens,
    id: Option<ElementId>,
) {
    let v = u.perp();
    let circle = |r: f64| -> Vec<DVec2> {
        (0..24).map(|i| end + DVec2::from_angle(i as f64 / 24.0 * std::f64::consts::TAU) * r).collect()
    };
    let head = [end, end - u * len + v * len * 0.35, end - u * len - v * len * 0.35];
    let square = {
        let h = len * 0.3;
        vec![end + (u + v) * h, end + (-u + v) * h, end + (-u - v) * h, end + (u - v) * h]
    };
    match symbol {
        LeaderSymbol::Arrow => d.fill(head.to_vec(), pens.fill, id),
        LeaderSymbol::OpenArrow => strokes(d, &[head[1], end, head[2]], false, pens.stroke, id),
        LeaderSymbol::Triangle => strokes(d, &head, true, pens.stroke, id),
        LeaderSymbol::Dot => d.fill(circle(len * 0.25), pens.fill, id),
        LeaderSymbol::Circle => strokes(d, &circle(len * 0.35), true, pens.stroke, id),
        LeaderSymbol::Square => strokes(d, &square, true, pens.stroke, id),
        LeaderSymbol::FilledSquare => d.fill(square, pens.fill, id),
        LeaderSymbol::Tick => {
            let t = (u + v).normalize() * len * 0.5;
            strokes(d, &[end - t, end + t], false, pens.tick, id);
        }
        LeaderSymbol::None => {}
    }
}

/// How a note's text is written: its size (paper millimeters), its color
/// (`None`: the annotation ink) and its font.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteStyle {
    pub size: f64,
    pub color: Option<[u8; 3]>,
    pub font: TextFont,
}

impl NoteStyle {
    /// What the type `type_id` says.
    pub fn of(project: &Project, type_id: cc_core::ElementTypeId) -> Self {
        match project.element_type(type_id).map(|t| &t.data) {
            Some(TypeData::Text { size, color, font, .. }) => Self { size: *size, color: *color, font: font.clone() },
            _ => Self { size: 2.5, color: None, font: TextFont::default() },
        }
    }
}

/// Draw a note: its text, a clickable area and its leaders.
pub fn draw_note(d: &mut Drawing2D, note: &TextNote, style: &NoteStyle, scale: u32, id: Option<ElementId>) {
    let size = style.size;
    let layout = text_layout(note, (size, &style.font), scale);
    if let Some(id) = id {
        d.fill(layout.outline.to_vec(), PICK_AREA, Some(id));
    }
    for (pos, line) in &layout.lines {
        if !line.is_empty() {
            let look = (style.color, &style.font);
            d.styled_text(*pos, line.clone(), size, (Anchor::LeftBottom, layout.angle), id, look);
        }
    }
    for leader in &note.leaders {
        let pts = leader_points(&layout, leader);
        d.polyline_pen(&pts, false, LineStyle::Annotation, Some(text_pen(style.color)), id);
        if let [.., from, end] = pts.as_slice() {
            leader_symbol(d, leader.symbol, *from, *end, (size, style.color), scale, id);
        }
    }
}

/// The text notes placed in `view`.
pub fn notes(d: &mut Drawing2D, project: &Project, view: ViewId, scale: u32) {
    for e in project.elements.values() {
        let ElementKind::Text(note) = &e.kind else { continue };
        if note.view == view {
            draw_note(d, note, &NoteStyle::of(project, e.type_id), scale, Some(e.id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str, width: Option<f64>) -> TextNote {
        TextNote {
            view: ViewId(1),
            position: DVec2::new(10.0, 5.0),
            text: text.into(),
            width,
            rotation_deg: 0.0,
            leaders: Vec::new(),
        }
    }

    #[test]
    fn single_line_text_breaks_only_at_line_breaks() {
        assert_eq!(
            wrap("Concrete wall, see detail 3", 2.5, None, &TextFont::default()),
            ["Concrete wall, see detail 3"]
        );
        assert_eq!(wrap("one\ntwo", 2.5, None, &TextFont::default()), ["one", "two"]);
    }

    #[test]
    fn multiline_text_wraps_words_to_its_width() {
        // 15 mm at 2.5 mm text: 10 characters per line.
        assert_eq!(
            wrap("finish with mortar and paint", 2.5, Some(15.0), &TextFont::default()),
            ["finish", "with", "mortar and", "paint"]
        );
        assert_eq!(
            wrap("abcdefghijklmnopqrstu", 2.5, Some(15.0), &TextFont::default()),
            ["abcdefghij", "klmnopqrst", "u"]
        );
        assert_eq!(wrap("a\n\nb", 2.5, Some(15.0), &TextFont::default()), ["a", "", "b"]);
    }

    /// With a chosen font lines break where its own letters fill the width.
    #[test]
    fn a_chosen_font_wraps_by_its_own_widths() {
        let inter = TextFont::of("Inter");
        let text = "illicit little lilies fill it WWWWWWWWWWWWWWWWWWWW";
        let lines = wrap(text, 2.5, Some(15.0), &inter);
        for line in &lines {
            assert!(text_fonts::width(line, 2.5, &inter) <= 15.0 + 1e-6, "{line}");
        }
        assert_eq!(lines.concat().replace(' ', ""), text.replace(' ', ""));
        // Narrow letters: more than the 10 characters of the estimate on a line.
        assert!(lines[0].chars().count() > 10, "{lines:?}");
        assert_eq!(wrap("a\n\nb", 2.5, Some(15.0), &inter), ["a", "", "b"]);
        // The box of a note is as wide as its text.
        let l = text_layout(&note("WWW", None), (2.5, &inter), 100);
        assert!((l.outline[1].x - 10.0 - text_fonts::width("WWW", 2.5, &inter) * 0.1).abs() < 1e-9);
    }

    #[test]
    fn layout_scales_rotates_and_attaches_leaders() {
        // At 1:100, 1 paper mm is 0.1 m.
        let n = note("abc", None);
        let l = text_layout(&n, (2.5, &TextFont::default()), 100);
        assert_eq!(l.outline[0], n.position);
        assert!((l.outline[1].x - (10.0 + 3.0 * 2.5 * 0.6 * 0.1)).abs() < 1e-12);
        assert!(l.lines[0].0.y < 5.0, "the first baseline is below the insertion point");
        // A leader to the left attaches on the left.
        assert!(l.attach(DVec2::new(0.0, 5.0)).x < 10.0);
        assert!(l.attach(DVec2::new(20.0, 5.0)).x > 10.0);
        let turned = text_layout(&TextNote { rotation_deg: 90.0, ..n }, (2.5, &TextFont::default()), 100);
        assert!((turned.outline[1].x - 10.0).abs() < 1e-12 && turned.outline[1].y > 5.0, "{:?}", turned.outline);
    }

    #[test]
    fn leaders_have_one_or_two_segments_and_a_symbol() {
        let mut n = note("Note", None);
        n.leaders = vec![
            Leader { end: DVec2::new(0.0, 0.0), elbow: None, symbol: LeaderSymbol::Arrow },
            Leader { end: DVec2::new(20.0, 0.0), elbow: Some(DVec2::new(18.0, 5.0)), symbol: LeaderSymbol::Circle },
        ];
        let mut d = Drawing2D::default();
        let style = NoteStyle { size: 2.5, color: None, font: TextFont::default() };
        draw_note(&mut d, &n, &style, 50, Some(ElementId(7)));
        let lines = d.prims.iter().filter(|p| matches!(p, crate::Prim::Line { .. })).count();
        // 1 segment + 2 segments + 24 for the circle.
        assert_eq!(lines, 1 + 2 + 24);
        assert_eq!(d.hit_test(DVec2::new(10.1, 4.95), 0.0), Some(ElementId(7)), "the text is clickable");
        for s in LeaderSymbol::ALL {
            let mut d = Drawing2D::default();
            leader_symbol(&mut d, s, DVec2::ZERO, DVec2::X, (2.5, None), 50, None);
            assert_eq!(d.prims.is_empty(), s == LeaderSymbol::None, "{s:?}");
            // A filled head takes the color of the text, or its default ink.
            for (color, want) in [(Some([200, 0, 10]), [200, 0, 10, 255]), (None, [20, 20, 20, 255])] {
                let mut d = Drawing2D::default();
                let mut n = note("abc", None);
                let end = DVec2::new(0.0, 5.0);
                n.leaders.push(cc_core::Leader { end, elbow: None, symbol: s });
                draw_note(&mut d, &n, &NoteStyle { color, ..style.clone() }, 50, None);
                let fills: Vec<[u8; 4]> = d
                    .prims
                    .iter()
                    .filter_map(|p| if let crate::Prim::Fill { color, .. } = p { Some(*color) } else { None })
                    .collect();
                let filled = matches!(s, LeaderSymbol::Arrow | LeaderSymbol::Dot | LeaderSymbol::FilledSquare);
                assert_eq!(fills, if filled { vec![want] } else { vec![] }, "{s:?}");
                // So do the leader's line and an outlined head.
                let lines = d.prims.iter().filter_map(|p| match p {
                    crate::Prim::Line { style, pen, .. } => Some(style.resolve(pen.as_ref())),
                    _ => None,
                });
                let lines: Vec<_> = lines.collect();
                assert!(
                    !lines.is_empty() && lines.iter().all(|l| l.color == want[..3] && l.width == 0.18),
                    "{lines:?}"
                );
            }
        }
    }
}
