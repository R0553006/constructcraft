//! Where the glyphs of a line of text go: one glyph per character, each
//! after the other by its advance, except in the runs that need shaping
//! (text with combining marks, Thai, Lao), which the font's OpenType layout
//! (GSUB and GPOS, applied by `harfrust`) sets: marks are placed on their
//! bases and on each other (a Thai tone mark over an upper vowel, issue
//! #641), and glyphs are replaced where the script asks for it.
//!
//! Text without such characters is laid out as it always was (no kerning,
//! no ligatures), so its width and its output do not change. Text is set
//! left to right: right-to-left scripts are not handled.

use skrifa::{FontRef, GlyphId};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Whether `c` is only right when its run is shaped: a combining mark, or
/// a character of a script whose marks stack (Thai, Lao).
pub fn needs_shaping(c: char) -> bool {
    matches!(
        u32::from(c),
        0x0300..=0x036F | 0x0E00..=0x0EFF | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F
    )
}

/// A character with the face (an index among the caller's faces) and the
/// glyph its character map gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Char {
    pub c: char,
    pub face: usize,
    pub glyph: GlyphId,
}

/// A glyph of a laid out line. Lengths are in the caller's unit (see [`layout`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub face: usize,
    pub glyph: GlyphId,
    /// Where the glyph is drawn from the pen, along the line and above it.
    pub x: f64,
    pub y: f64,
    /// How far the pen moves after it.
    pub advance: f64,
    /// The characters the glyph stands for: its own, or those of its whole
    /// cluster on the cluster's first glyph when glyphs and characters do
    /// not pair up (the others then have none).
    pub text: String,
    /// Set by shaping (its run is written glyph by glyph).
    pub shaped: bool,
}

/// The shaping data of the faces in use, made once per face.
#[derive(Default)]
pub struct Shapers(RefCell<BTreeMap<usize, Rc<harfrust::ShaperData>>>);

impl Shapers {
    fn of(&self, face: usize, font: &FontRef) -> Rc<harfrust::ShaperData> {
        self.0.borrow_mut().entry(face).or_insert_with(|| Rc::new(harfrust::ShaperData::new(font))).clone()
    }
}

/// The glyphs of `chars` in order, with their places. `font` gives a face's
/// font and `advance` a glyph's advance in the caller's unit, of which an
/// em is `em` long (1000 for thousandths of an em, the text height for
/// lengths on paper). Consecutive characters of one face form a run; a run
/// with a character that [`needs_shaping`] is shaped, the others (and a run
/// whose shaping fails) take one glyph per character.
pub fn layout<'a>(
    chars: &[Char],
    font: &dyn Fn(usize) -> Option<FontRef<'a>>,
    advance: &dyn Fn(usize, GlyphId) -> f64,
    em: f64,
    shapers: &Shapers,
) -> Vec<Placed> {
    let mut out = Vec::with_capacity(chars.len());
    let mut start = 0;
    while let Some(first) = chars.get(start) {
        let len = chars.get(start..).map_or(0, |rest| rest.iter().take_while(|c| c.face == first.face).count()).max(1);
        let run = chars.get(start..start + len).unwrap_or_default();
        start += len;
        let shaped = run
            .iter()
            .any(|c| needs_shaping(c.c))
            .then(|| font(first.face))
            .flatten()
            .and_then(|font| shape(first.face, &font, run, em, shapers));
        match shaped {
            Some(glyphs) => out.extend(glyphs),
            None => out.extend(run.iter().map(|c| Placed {
                face: c.face,
                glyph: c.glyph,
                x: 0.0,
                y: 0.0,
                advance: advance(c.face, c.glyph),
                text: c.c.to_string(),
                shaped: false,
            })),
        }
    }
    out
}

/// Features left off, so shaped runs space and draw their letters like the
/// runs that are not shaped: pair kerning, ligatures and contextual forms.
const OFF: [&[u8; 4]; 5] = [b"kern", b"liga", b"clig", b"calt", b"dlig"];

/// `run` (characters of `face`) shaped with `font`; `None` when the font
/// cannot shape it.
fn shape(face: usize, font: &FontRef, run: &[Char], em: f64, shapers: &Shapers) -> Option<Vec<Placed>> {
    let data = shapers.of(face, font);
    // A font is a file from the system: whatever goes wrong in it, the run is set unshaped.
    let shaped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let shaper = data.shaper(font).build();
        let mut buffer = harfrust::UnicodeBuffer::new();
        for (i, c) in run.iter().enumerate() {
            buffer.add(c.c, u32::try_from(i).unwrap_or(u32::MAX));
        }
        buffer.guess_segment_properties();
        buffer.set_direction(harfrust::Direction::LeftToRight);
        let features: Vec<harfrust::Feature> =
            OFF.iter().map(|tag| harfrust::Feature::new(harfrust::Tag::new(tag), 0, ..)).collect();
        let glyphs = shaper.shape(buffer, harfrust::ShapeOptions::new().features(&features));
        let places: Vec<(u32, u32, [i32; 3])> = glyphs
            .glyph_infos()
            .iter()
            .zip(glyphs.glyph_positions())
            .map(|(info, at)| (info.glyph_id, info.cluster, [at.x_offset, at.y_offset, at.x_advance]))
            .collect();
        (shaper.units_per_em(), places)
    }));
    let (units_per_em, places) = shaped.ok()?;
    if units_per_em <= 0 || places.is_empty() {
        return None;
    }
    let scale = em / f64::from(units_per_em);
    // The characters of each cluster: from its first to the next cluster's first.
    let mut starts: Vec<usize> = places.iter().map(|(_, cluster, _)| *cluster as usize).collect();
    starts.sort_unstable();
    starts.dedup();
    let mut out = Vec::with_capacity(places.len());
    for (i, first) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(run.len()).min(run.len());
        let chars = run.get(*first..end)?;
        let glyphs: Vec<&(u32, u32, [i32; 3])> =
            places.iter().filter(|(_, cluster, _)| *cluster as usize == *first).collect();
        let paired = glyphs.len() == chars.len();
        for (k, (glyph, _, [x, y, advance])) in glyphs.into_iter().enumerate() {
            let text = match (paired, k) {
                (true, _) => chars.get(k).map(|c| c.c.to_string()).unwrap_or_default(),
                (false, 0) => chars.iter().map(|c| c.c).collect(),
                (false, _) => String::new(),
            };
            out.push(Placed {
                face,
                glyph: GlyphId::new(*glyph),
                x: f64::from(*x) * scale,
                y: f64::from(*y) * scale,
                advance: f64::from(*advance) * scale,
                text,
                shaped: true,
            });
        }
    }
    out.iter().all(|g| g.x.is_finite() && g.y.is_finite() && g.advance.is_finite()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrifa::MetadataProvider;

    const INTER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");

    fn chars(font: &FontRef, text: &str) -> Vec<Char> {
        let map = font.charmap();
        text.chars().map(|c| Char { c, face: 0, glyph: map.map(c).unwrap_or(GlyphId::NOTDEF) }).collect()
    }

    fn inter(text: &str) -> Vec<Placed> {
        let font = FontRef::new(INTER).unwrap();
        let metrics = font.glyph_metrics(skrifa::instance::Size::new(1000.0), skrifa::instance::LocationRef::default());
        let advance = |_: usize, g: GlyphId| f64::from(metrics.advance_width(g).unwrap_or(0.0));
        layout(&chars(&font, text), &|_| FontRef::new(INTER).ok(), &advance, 1000.0, &Shapers::default())
    }

    /// Plain text takes one glyph per character at its own advance, as before shaping existed.
    #[test]
    fn plain_text_is_not_shaped() {
        let font = FontRef::new(INTER).unwrap();
        let map = font.charmap();
        let placed = inter("AVA fi 12:30");
        assert_eq!(placed.len(), 12);
        for (g, c) in placed.iter().zip("AVA fi 12:30".chars()) {
            assert!(!g.shaped && g.x == 0.0 && g.y == 0.0 && g.advance > 0.0);
            assert_eq!((g.glyph, g.text.as_str()), (map.map(c).unwrap(), c.to_string().as_str()));
        }
    }

    /// A combining mark is put on its base by the font (GPOS), and the letters around keep
    /// the advances they have unshaped: no kerning, no ligature.
    #[test]
    fn a_combining_mark_sits_on_its_base() {
        let plain = inter("AVfi");
        // "x" with a combining acute, then the same letters.
        let placed = inter("x\u{0301}AVfi");
        assert!(placed.iter().all(|g| g.shaped));
        assert_eq!(placed.len(), 6, "{placed:?}");
        let mark = &placed[1];
        assert_eq!(mark.text, "\u{0301}");
        assert_eq!(mark.advance, 0.0);
        assert!(mark.x != 0.0 || mark.y != 0.0, "the mark is moved onto the letter: {mark:?}");
        for (shaped, plain) in placed[2..].iter().zip(&plain) {
            assert_eq!((shaped.glyph, shaped.advance, shaped.x, shaped.y), (plain.glyph, plain.advance, 0.0, 0.0));
        }
        // A taller base lifts the mark higher.
        let tall = inter("b\u{0301}");
        assert!(tall[1].y > mark.y, "{} {}", tall[1].y, mark.y);
    }

    /// Two marks on one letter stack (mark to mark) instead of landing on each other.
    #[test]
    fn stacked_marks_do_not_collide() {
        let placed = inter("x\u{0302}\u{0301}");
        assert_eq!(placed.len(), 3, "{placed:?}");
        assert!(placed[2].y > placed[1].y + 50.0, "the second mark is above the first: {placed:?}");
        // Unshaped, both would be drawn at the same height: the defect of issue #641.
        assert_eq!(placed.iter().map(|g| g.text.as_str()).collect::<String>(), "x\u{0302}\u{0301}");
    }

    /// Runs change with the face, and only the runs that need it are shaped.
    #[test]
    fn only_the_runs_with_marks_are_shaped() {
        let font = FontRef::new(INTER).unwrap();
        let mut list = chars(&font, "ab");
        list.extend(chars(&font, "x\u{0301}").into_iter().map(|c| Char { face: 1, ..c }));
        let placed = layout(&list, &|_| FontRef::new(INTER).ok(), &|_, _| 500.0, 1000.0, &Shapers::default());
        assert_eq!(
            placed.iter().map(|g| (g.face, g.shaped)).collect::<Vec<_>>(),
            [(0, false), (0, false), (1, true), (1, true)]
        );
        // Without a font for the face, its run stays unshaped.
        let placed = layout(&list, &|_| None, &|_, _| 500.0, 1000.0, &Shapers::default());
        assert!(placed.iter().all(|g| !g.shaped) && placed.len() == 4);
        assert!(layout(&[], &|_| None, &|_, _| 0.0, 1000.0, &Shapers::default()).is_empty());
    }

    #[test]
    fn scripts_that_stack_marks_need_shaping() {
        // พื้น: a Thai consonant, an upper vowel, a tone mark, a consonant.
        assert!("\u{0E1E}\u{0E37}\u{0E49}\u{0E19}".chars().all(needs_shaping));
        // Lao, and a combining acute.
        assert!(needs_shaping('\u{0E81}') && needs_shaping('\u{0301}'));
        assert!("Az09 é—中あ".chars().all(|c| !needs_shaping(c)));
    }
}
