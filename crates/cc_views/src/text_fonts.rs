//! The fonts a text style can choose ([`cc_core::TextFont`]): the bundled
//! families, then those installed on this computer, found by family name.
//!
//! Text with no chosen font does not come here: it is drawn as it always
//! was. Text with one is drawn, measured and exported with the same face
//! everywhere. Characters the face lacks come from Inter, then from the
//! system's fonts for other scripts ([`crate::fonts::fallbacks`]).
//!
//! Font files are data from outside: an unreadable one is left out of the
//! list, or stood in for by Inter, and never stops anything.

use crate::fonts::FontFile;
use crate::shaping::{Char, Shapers};
use cc_core::TextFont;
use skrifa::{FontRef, MetadataProvider};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Average character width, as a fraction of the text size, of text with no
/// chosen font (whose width is estimated).
pub const CHAR_WIDTH: f64 = 0.6;

macro_rules! font {
    ($name:literal) => {
        include_bytes!(concat!("../../../assets/fonts/", $name, ".ttf"))
    };
}

/// A family and its faces: regular, bold, italic and bold italic.
type Bundled = (&'static str, [Option<&'static [u8]>; 4]);

/// The bundled families, all under the SIL Open Font License (their
/// licenses are in `assets/fonts`).
static BUNDLED: [Bundled; 7] = [
    (
        INTER,
        [
            Some(font!("Inter-Regular")),
            Some(font!("Inter-Bold")),
            Some(font!("Inter-Italic")),
            Some(font!("Inter-BoldItalic")),
        ],
    ),
    (
        "IBM Plex Sans",
        [
            Some(font!("IBMPlexSans-Regular")),
            Some(font!("IBMPlexSans-Bold")),
            Some(font!("IBMPlexSans-Italic")),
            Some(font!("IBMPlexSans-BoldItalic")),
        ],
    ),
    (
        "IBM Plex Sans Condensed",
        [
            Some(font!("IBMPlexSansCondensed-Regular")),
            Some(font!("IBMPlexSansCondensed-Bold")),
            Some(font!("IBMPlexSansCondensed-Italic")),
            Some(font!("IBMPlexSansCondensed-BoldItalic")),
        ],
    ),
    (
        "Liberation Sans",
        [
            Some(font!("LiberationSans-Regular")),
            Some(font!("LiberationSans-Bold")),
            Some(font!("LiberationSans-Italic")),
            Some(font!("LiberationSans-BoldItalic")),
        ],
    ),
    ("Architects Daughter", [Some(font!("ArchitectsDaughter-Regular")), None, None, None]),
    (
        "Source Serif 4",
        [
            Some(font!("SourceSerif4-Regular")),
            Some(font!("SourceSerif4-Bold")),
            Some(font!("SourceSerif4-Italic")),
            Some(font!("SourceSerif4-BoldItalic")),
        ],
    ),
    (
        "IBM Plex Mono",
        [
            Some(font!("IBMPlexMono-Regular")),
            Some(font!("IBMPlexMono-Bold")),
            Some(font!("IBMPlexMono-Italic")),
            Some(font!("IBMPlexMono-BoldItalic")),
        ],
    ),
];

/// The family that stands in for one that is missing.
pub const INTER: &str = "Inter";

/// An installed family: where each of its faces is.
#[derive(Debug, Clone, PartialEq)]
pub struct Family {
    pub name: String,
    /// Regular, bold, italic and bold italic: file and index in it.
    faces: [Option<(PathBuf, u32)>; 4],
}

/// The slot of a style among a family's four faces.
fn slot(bold: bool, italic: bool) -> usize {
    usize::from(bold) + 2 * usize::from(italic)
}

/// The face of `faces` for a style: itself, else without the italic, else
/// without the bold, else the regular one, else any.
fn pick<T>(faces: &[Option<T>; 4], bold: bool, italic: bool) -> Option<&T> {
    [slot(bold, italic), slot(bold, false), slot(false, italic), 0, 1, 2, 3]
        .into_iter()
        .find_map(|i| faces.get(i).and_then(Option::as_ref))
}

/// Which styles a family has besides its regular one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Styles {
    pub bold: bool,
    pub italic: bool,
}

fn styles_of<T>(faces: &[Option<T>; 4]) -> Styles {
    let has = |i: usize| faces.get(i).is_some_and(Option::is_some);
    Styles { bold: has(1) || has(3), italic: has(2) || has(3) }
}

/// The names of the bundled families, in the order they are offered.
pub fn bundled() -> impl Iterator<Item = &'static str> {
    BUNDLED.iter().map(|(name, _)| *name)
}

/// The families installed on this computer, by name, without those that
/// are bundled. Read from the font folders the first time.
pub fn installed() -> &'static [Family] {
    static INSTALLED: OnceLock<Vec<Family>> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let mut found = scan(&folders());
        found.retain(|f| bundled_faces(&f.name).is_none());
        found
    })
}

fn bundled_faces(name: &str) -> Option<&'static [Option<&'static [u8]>; 4]> {
    BUNDLED.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, f)| f)
}

fn installed_family(name: &str) -> Option<&'static Family> {
    let name = name.to_lowercase();
    installed().iter().find(|f| f.name.to_lowercase() == name)
}

/// The styles of the family `name`; `None` when this computer lacks it.
pub fn styles(name: &str) -> Option<Styles> {
    bundled_faces(name).map(styles_of).or_else(|| installed_family(name).map(|f| styles_of(&f.faces)))
}

/// A face ready to use.
pub struct Face {
    pub font: FontRef<'static>,
    /// Its file and its index in it.
    pub data: &'static [u8],
    pub index: u32,
    /// The name of its file.
    file: String,
    /// The family is not on this computer, or its file cannot be read: the
    /// face is Inter's.
    pub missing: bool,
}

/// The face of `font` (the default font reads as Inter's). Each one is read
/// once and kept: a project uses a handful.
pub fn face(font: &TextFont) -> Option<&'static Face> {
    static FACES: Mutex<BTreeMap<TextFont, Option<&'static Face>>> = Mutex::new(BTreeMap::new());
    let mut faces = FACES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(face) = faces.get(font) {
        return *face;
    }
    let found = open(font).map(|face| &*Box::leak(Box::new(face)));
    faces.insert(font.clone(), found);
    found
}

/// Inter in the style of `font`, for the characters its own face lacks.
pub fn stand_in(font: &TextFont) -> Option<&'static Face> {
    face(&TextFont { family: INTER.into(), bold: font.bold, italic: font.italic })
}

fn open(font: &TextFont) -> Option<Face> {
    let bundled = |name: &str, missing: bool| {
        let data: &'static [u8] = pick(bundled_faces(name)?, font.bold, font.italic)?;
        let style = match slot(font.bold, font.italic) {
            1 => "Bold",
            2 => "Italic",
            3 => "BoldItalic",
            _ => "Regular",
        };
        let file = format!("{}-{style}.ttf", name.replace(' ', ""));
        Some(Face { font: FontRef::new(data).ok()?, data, index: 0, file, missing })
    };
    if font.is_default() {
        return bundled(INTER, false);
    }
    if bundled_faces(&font.family).is_some() {
        return bundled(&font.family, false);
    }
    let family = installed_family(&font.family);
    let file = family.and_then(|family| file_of(family, font.bold, font.italic));
    let Some(file) = file else { return bundled(INTER, true) };
    let path = family.and_then(|family| pick(&family.faces, font.bold, font.italic)).map(|(path, _)| path);
    let name = path.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let index = file.index;
    let data: &'static [u8] = Box::leak(file.data.into_boxed_slice());
    match FontRef::from_index(data, index) {
        Ok(font) => Some(Face { font, data, index, file: name, missing: false }),
        Err(_) => bundled(INTER, true),
    }
}

/// The name of the file of `font`, for programs that look for it by that
/// (one this computer lacks is guessed from its family).
pub fn file_name(font: &TextFont) -> String {
    match face(font) {
        Some(face) if !face.missing => face.file.clone(),
        _ => format!("{}.ttf", font.family),
    }
}

/// The file of a family's face, read when it holds a usable font.
fn file_of(family: &Family, bold: bool, italic: bool) -> Option<FontFile> {
    let (path, index) = pick(&family.faces, bold, italic)?;
    crate::fonts::load(path, *index).filter(usable)
}

/// Whether a font can set text: it has characters, outlines and a size.
fn usable(file: &FontFile) -> bool {
    // A font is a file from the system: whatever goes wrong in it, it is not used.
    std::panic::catch_unwind(|| sets_text(file)).unwrap_or(false)
}

fn sets_text(file: &FontFile) -> bool {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::{DrawSettings, pen::NullPen};
    let Some(font) = file.font_ref() else { return false };
    let em = Size::new(1000.0);
    let metrics = font.metrics(em, LocationRef::default());
    let charmap = font.charmap();
    let outlines = font.outline_glyphs();
    let drawn = charmap.mappings().take(64).any(|(_, glyph)| {
        outlines
            .get(glyph)
            .is_some_and(|g| g.draw(DrawSettings::unhinted(em, LocationRef::default()), &mut NullPen).is_ok())
    });
    // The screen's text shaper reads it too.
    let _ = harfrust::ShaperData::new(&font);
    metrics.units_per_em > 0 && metrics.ascent.is_finite() && metrics.descent.is_finite() && drawn
}

/// The families of `fonts` this computer lacks, by name.
pub fn missing<'a>(fonts: impl IntoIterator<Item = &'a TextFont>) -> Vec<String> {
    let mut out: Vec<String> = fonts
        .into_iter()
        .filter(|f| !f.is_default() && face(f).is_none_or(|face| face.missing))
        .map(|f| f.family.clone())
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The faces the characters of `text` come from: `font`'s, Inter's and,
/// when neither has them all, the system's fonts for other scripts.
pub fn faces_for(text: &str, font: &TextFont) -> Vec<FontRef<'static>> {
    let mut faces: Vec<FontRef<'static>> =
        [face(font), stand_in(font)].into_iter().flatten().map(|f| f.font.clone()).collect();
    let charmaps: Vec<_> = faces.iter().map(|f| f.charmap()).collect();
    if text.chars().any(|c| charmaps.iter().all(|m| m.map(c).is_none())) {
        faces.extend(crate::fonts::fallbacks().filter_map(FontFile::font_ref));
    }
    faces
}

/// How far above a text's point its baseline is, in text heights: with
/// the bottom at the point, the letters' tails reach down to it.
pub fn baseline(anchor: crate::Anchor) -> f64 {
    match anchor {
        crate::Anchor::LeftBottom | crate::Anchor::CenterBottom | crate::Anchor::RightBottom => 0.28,
        crate::Anchor::Center => -0.35,
    }
}

/// Width of one line of `text`, `size` high, in the unit of `size`: as
/// `font` sets it or, with the default font, estimated from its characters.
pub fn width(text: &str, size: f64, font: &TextFont) -> f64 {
    use skrifa::instance::{LocationRef, Size};
    if font.is_default() {
        return text.chars().count() as f64 * size * CHAR_WIDTH;
    }
    let faces = faces_for(text, font);
    let charmaps: Vec<_> = faces.iter().map(|f| f.charmap()).collect();
    let metrics: Vec<_> = faces.iter().map(|f| f.glyph_metrics(Size::new(1000.0), LocationRef::default())).collect();
    let chars: Vec<Char> = text
        .chars()
        .map(|c| {
            let (face, glyph) = crate::export::pick_glyph(&charmaps, c);
            Char { c, face, glyph }
        })
        .collect();
    let advance = |f: usize, g: skrifa::GlyphId| metrics.get(f).and_then(|m| m.advance_width(g)).unwrap_or(0.0) as f64;
    let placed = crate::shaping::layout(&chars, &|f| faces.get(f).cloned(), &advance, 1000.0, &Shapers::default());
    placed.iter().map(|g| g.advance).sum::<f64>() / 1000.0 * size
}

/// The widest of `lines`, as [`width`].
pub fn widest<'a>(lines: impl IntoIterator<Item = &'a str>, size: f64, font: &TextFont) -> f64 {
    lines.into_iter().fold(0.0, |a: f64, line| a.max(width(line, size, font)))
}

/// The name of `family` written in itself, as an image `height` pixels
/// high (white, with the letters in its alpha). `None` when the font cannot
/// write its name (symbol fonts) or cannot be read. The file is not kept.
pub fn name_image(family: &str, height: u32) -> Option<crate::raster::Rgba> {
    let file;
    let font = match bundled_faces(family) {
        Some(faces) => FontRef::new(pick(faces, false, false)?).ok()?,
        None => {
            file = file_of(installed_family(family)?, false, false)?;
            file.font_ref()?
        }
    };
    let charmap = font.charmap();
    if charmap.is_symbol() || family.chars().any(|c| charmap.map(c).is_none()) {
        return None;
    }
    crate::export::line_image(family, &[font], height)
}

/// The folders fonts are installed in.
fn folders() -> Vec<PathBuf> {
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        let shared = env("WINDIR").unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
        let user = env("LOCALAPPDATA").map(|d| d.join("Microsoft").join("Windows").join("Fonts"));
        [shared].into_iter().chain(user).collect()
    } else if cfg!(target_os = "macos") {
        let user = env("HOME").map(|d| d.join("Library").join("Fonts"));
        ["/System/Library/Fonts", "/Library/Fonts"].iter().map(PathBuf::from).chain(user).collect()
    } else {
        let home = env("HOME");
        let user = [".local/share/fonts", ".fonts"].iter().filter_map(|d| Some(home.as_ref()?.join(d)));
        ["/usr/share/fonts", "/usr/local/share/fonts"].iter().map(PathBuf::from).chain(user).collect()
    }
}

/// Most font files looked at, and how deep in the folders.
const MAX_FILES: usize = 10_000;
const MAX_DEPTH: usize = 8;

/// The families of the font files under `folders`, by name. A file that
/// is not a readable font is skipped; of two faces of one style the first
/// counts.
fn scan(folders: &[PathBuf]) -> Vec<Family> {
    let mut files = Vec::new();
    let mut pending: Vec<(PathBuf, usize)> = folders.iter().map(|d| (d.clone(), 0)).collect();
    while let Some((dir, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for path in entries.flatten().map(|e| e.path()) {
            if path.is_dir() {
                if depth < MAX_DEPTH {
                    pending.push((path, depth + 1));
                }
            } else if files.len() < MAX_FILES
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| ["ttf", "otf", "ttc", "otc"].iter().any(|known| e.eq_ignore_ascii_case(known)))
            {
                files.push(path);
            }
        }
    }
    files.sort_unstable();
    let mut families: BTreeMap<String, Family> = BTreeMap::new();
    for path in files {
        for (index, (name, bold, italic)) in describe(&path).unwrap_or_default() {
            let family =
                families.entry(name.to_lowercase()).or_insert_with(|| Family { name, faces: [None, None, None, None] });
            if let Some(face) = family.faces.get_mut(slot(bold, italic)) {
                face.get_or_insert_with(|| (path.clone(), index));
            }
        }
    }
    families.into_values().collect()
}

/// Most faces looked at in a collection, and the most read of a table.
const MAX_FACES: u32 = 64;
const MAX_TABLE: u32 = 1 << 20;

/// A face's family name and whether it is bold and italic.
type Described = (String, bool, bool);

/// The faces in the font file at `path` with their index, reading only the
/// tables that name them.
fn describe(path: &Path) -> Option<Vec<(u32, Described)>> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut read = |at: u64, len: u32| -> Option<Vec<u8>> {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut out = Vec::new();
        (&mut file).take(u64::from(len.min(MAX_TABLE))).read_to_end(&mut out).ok()?;
        Some(out)
    };
    let head = read(0, 12)?;
    let starts: Vec<u32> = if head.get(..4)? == b"ttcf" {
        let count = be32(&head, 8)?.min(MAX_FACES);
        let offsets = read(12, 4 * count)?;
        (0..count as usize).filter_map(|i| be32(&offsets, 4 * i)).collect()
    } else {
        vec![0]
    };
    let faces = (0u32..).zip(starts);
    Some(faces.filter_map(|(i, start)| Some((i, describe_face(&mut read, u64::from(start))?))).collect())
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn describe_face(read: &mut dyn FnMut(u64, u32) -> Option<Vec<u8>>, start: u64) -> Option<Described> {
    let count = u32::from(be16(&read(start + 4, 2)?, 0)?);
    let records = read(start + 12, 16 * count)?;
    let find = |tag: &[u8; 4]| {
        let record = records.as_chunks::<16>().0.iter().find(|r| r.starts_with(tag))?;
        Some((u64::from(be32(record, 8)?), be32(record, 12)?))
    };
    // Only faces with outlines can be drawn (no bitmap fonts).
    if find(b"glyf").is_none() && find(b"CFF ").is_none() && find(b"CFF2").is_none() {
        return None;
    }
    let (at, len) = find(b"name")?;
    let name = family_name(&read(at, len)?)?;
    let selection = find(b"OS/2").and_then(|(at, _)| be16(&read(at + 62, 2)?, 0));
    let (bold, italic) = match selection {
        Some(flags) => (flags & 0x20 != 0, flags & 0x01 != 0),
        None => {
            let flags = find(b"head").and_then(|(at, _)| be16(&read(at + 44, 2)?, 0)).unwrap_or(0);
            (flags & 1 != 0, flags & 2 != 0)
        }
    };
    Some((name, bold, italic))
}

/// The family name (name ID 1) in a `name` table: the one programs list a
/// font by, with at most four styles. In English when there is one.
fn family_name(table: &[u8]) -> Option<String> {
    let (count, strings) = (be16(table, 2)? as usize, be16(table, 4)? as usize);
    let mut best: Option<(u8, String)> = None;
    for i in 0..count {
        let at = 6 + 12 * i;
        let Some(id) = be16(table, at + 6) else { break };
        if id != 1 {
            continue;
        }
        let (platform, language) = (be16(table, at)?, be16(table, at + 4)?);
        let (len, offset) = (be16(table, at + 8)? as usize, be16(table, at + 10)? as usize);
        let Some(raw) = table.get(strings + offset..strings + offset + len) else { continue };
        let (rank, name) = match platform {
            0 | 3 => {
                let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|b| u16::from_be_bytes(*b)).collect();
                let rank = if platform == 3 && language == 0x0409 { 3 } else { 1 };
                (rank, String::from_utf16(&units).ok())
            }
            1 if raw.is_ascii() => (2, String::from_utf8(raw.to_vec()).ok()),
            _ => continue,
        };
        let name = name.map(|n| n.trim_matches(['\0', ' ']).to_string());
        // Names starting with a dot are the system's own, not offered.
        let Some(name) = name.filter(|n| !n.is_empty() && !n.starts_with(['.', '@'])) else { continue };
        if name.chars().count() <= cc_core::text_font::MAX_FAMILY && best.as_ref().is_none_or(|(r, _)| rank > *r) {
            best = Some((rank, name));
        }
    }
    best.map(|(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")
    }

    /// Every bundled face opens, and lets a PDF embed it.
    #[test]
    fn bundled_faces_are_usable() {
        for (name, faces) in &BUNDLED {
            for data in faces.iter().flatten() {
                assert!(usable(&FontFile { data: data.to_vec(), index: 0 }), "{name}");
                assert!(crate::export::embeddable(&FontRef::new(data).unwrap()), "{name}");
            }
        }
        assert_eq!(styles("architects daughter"), Some(Styles { bold: false, italic: false }));
        assert_eq!(styles("Inter"), Some(Styles { bold: true, italic: true }));
        assert_eq!(styles("No Such Font"), None);
    }

    /// The folder of the bundled fonts read as installed ones are, with a
    /// damaged font and a text file among them.
    #[test]
    fn scanning_groups_faces_and_skips_damaged_files() {
        let dir = std::env::temp_dir().join(format!("cc-fonts-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("deep")).unwrap();
        for name in ["Inter-Regular", "Inter-Bold", "LiberationSans-Italic"] {
            let to = dir.join("deep").join(format!("{name}.ttf"));
            std::fs::copy(assets().join(format!("{name}.ttf")), to).unwrap();
        }
        let whole = std::fs::read(assets().join("SourceSerif4-Regular.ttf")).unwrap();
        std::fs::write(dir.join("cut.ttf"), &whole[..9]).unwrap();
        // Its tables name it, but its outlines are gone.
        std::fs::write(dir.join("short.ttf"), &whole[..whole.len() / 40]).unwrap();
        std::fs::write(dir.join("text.ttf"), "not a font").unwrap();
        std::fs::write(dir.join("empty.otf"), "").unwrap();
        let found = scan(&[dir.clone(), dir.join("missing")]);
        let inter = found.iter().find(|f| f.name == "Inter").unwrap();
        assert_eq!(styles_of(&inter.faces), Styles { bold: true, italic: false });
        assert!(file_of(inter, true, true).is_some(), "bold stands in for bold italic");
        let liberation = found.iter().find(|f| f.name == "Liberation Sans").unwrap();
        // An italic alone is the family's regular too.
        assert!(file_of(liberation, false, false).is_some());
        for family in found.iter().filter(|f| f.name.starts_with("Source")) {
            assert!(file_of(family, false, false).is_none(), "a damaged font is not used");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_family_is_inter() {
        let gone = TextFont { family: "No Such Font".into(), bold: true, italic: false };
        let face = face(&gone).unwrap();
        assert!(face.missing && !stand_in(&gone).unwrap().missing);
        assert_eq!(face.data.as_ptr(), stand_in(&gone).unwrap().data.as_ptr());
        assert_eq!(missing([&gone, &TextFont::of("Inter"), &TextFont::default()]), ["No Such Font"]);
    }

    /// Widths are the estimate without a font, and the font's own with one.
    #[test]
    fn widths_come_from_the_font() {
        assert_eq!(width("iiii", 2.5, &TextFont::default()), 4.0 * 2.5 * 0.6);
        let inter = TextFont::of("Inter");
        assert!(width("iiii", 2.5, &inter) < width("WWWW", 2.5, &inter) / 3.0);
        let mono = TextFont::of("IBM Plex Mono");
        assert!((width("iiii", 10.0, &mono) - width("WWWW", 10.0, &mono)).abs() < 1e-9);
        assert!((width("iiii", 10.0, &mono) - 24.0).abs() < 0.01);
        let bold = TextFont { bold: true, ..inter.clone() };
        assert!(width("Plan", 2.5, &bold) > width("Plan", 2.5, &inter));
        assert_eq!(width("", 2.5, &inter), 0.0);
    }

    #[test]
    fn a_family_writes_its_own_name() {
        let image = name_image("Source Serif 4", 32).unwrap();
        assert!(image.height == 32 && image.width > 64);
        assert!(image.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 200));
        assert!(name_image("No Such Font", 32).is_none());
    }
}
