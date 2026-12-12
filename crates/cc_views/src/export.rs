//! Vector export of drawings in paper millimeters (composed sheets) to SVG
//! and PDF. Both writers are self-contained. The PDF uses standard
//! Helvetica and, for lines with a character that has no byte in the
//! writer's WinAnsi table, embeds subsets of Inter and of the system's
//! fallback fonts (CJK, Lao) as composite fonts.

use crate::{Anchor, Drawing2D, Prim};
use glam::DVec2;
use std::collections::BTreeMap;
use std::fmt::Write as _;

const TEXT_GRAY: u8 = 20;

/// How far under the baseline the anchor point is (in text heights; negative:
/// over it), as the views show the text, and the horizontal fraction of the
/// text's width left of the point.
fn anchor_offsets(anchor: Anchor) -> (f64, f64) {
    match anchor {
        Anchor::LeftBottom => (-0.28, 0.0),
        Anchor::CenterBottom => (-0.28, 0.5),
        Anchor::RightBottom => (-0.28, 1.0),
        Anchor::Center => (0.35, 0.5),
    }
}

/// [`anchor_offsets`] for text in a chosen font: where the views show it.
fn chosen_offsets(anchor: Anchor) -> (f64, f64) {
    (-crate::text_fonts::baseline(anchor), anchor_offsets(anchor).1)
}

fn num(v: f64) -> String {
    let v = if v.is_finite() { v } else { 0.0 };
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() { "0".to_string() } else { s.to_string() }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if (c as u32) < 0x20 && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// SVG document of `drawing` on a sheet of `paper` millimeters.
pub fn to_svg(drawing: &Drawing2D, paper: DVec2) -> String {
    svg(drawing, paper, &[])
}

/// The SVG; with `fonts`, texts become filled outlines of their glyphs.
fn svg(drawing: &Drawing2D, paper: DVec2, fonts: &[skrifa::FontRef]) -> String {
    let shapers = crate::shaping::Shapers::default();
    let (w, h) = (paper.x, paper.y);
    let page = |p: DVec2| DVec2::new(p.x, h - p.y);
    let y = |v: f64| num(h - v);
    let mut s = String::new();
    let _ = writeln!(s, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{0}mm" height="{1}mm" viewBox="0 0 {0} {1}">"#,
        num(w),
        num(h)
    );
    let _ = writeln!(s, r#"<rect width="{}" height="{}" fill="white"/>"#, num(w), num(h));
    let _ = writeln!(s, r#"<g stroke-linecap="round" fill="none">"#);
    for prim in &drawing.prims {
        match prim {
            Prim::Line { a, b, style, pen, .. } => {
                let resolved = style.resolve(pen.as_ref());
                let (width, [r, g, bl]) = (resolved.width, resolved.color);
                let dash = resolved.dashes;
                let dash = if dash.is_empty() {
                    String::new()
                } else {
                    let d: Vec<String> = dash.iter().map(|v| num(*v)).collect();
                    format!(r#" stroke-dasharray="{}""#, d.join(" "))
                };
                let _ = writeln!(
                    s,
                    r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="rgb({r},{g},{bl})" stroke-width="{}"{dash}/>"#,
                    num(a.x),
                    y(a.y),
                    num(b.x),
                    y(b.y),
                    num(width)
                );
            }
            Prim::Fill { pts, color, .. } => {
                let [r, g, b, a] = *color;
                if a == 0 || pts.len() < 3 {
                    continue;
                }
                let points: Vec<String> = pts.iter().map(|p| format!("{},{}", num(p.x), y(p.y))).collect();
                let opacity =
                    if a == 255 { String::new() } else { format!(r#" fill-opacity="{}""#, num(a as f64 / 255.0)) };
                let _ = writeln!(
                    s,
                    r#"<polygon points="{}" fill="rgb({r},{g},{b})"{opacity} stroke="none"/>"#,
                    points.join(" ")
                );
            }
            Prim::Text { pos, text, size, anchor, angle, color, font, .. } => {
                if text.trim().is_empty() {
                    continue;
                }
                let [cr, cg, cb] = color.unwrap_or([TEXT_GRAY; 3]);
                let fill = format!("rgb({cr},{cg},{cb})");
                // A chosen font may not be where the file is read: its text is outlines too.
                let own = font.as_ref().map(|font| crate::text_fonts::faces_for(text, font));
                if own.is_some() || !fonts.is_empty() {
                    let place = |offsets| (*pos, *size, offsets, *angle);
                    let d = match &own {
                        Some(own) => {
                            let place = place(chosen_offsets(*anchor));
                            glyph_path(own, &Default::default(), text, place, &page, PathFormat::Svg)
                        }
                        None => {
                            glyph_path(fonts, &shapers, text, place(anchor_offsets(*anchor)), &page, PathFormat::Svg)
                        }
                    };
                    if !d.is_empty() {
                        let _ = writeln!(s, r#"<path d="{d}" fill="{fill}" stroke="none"/>"#);
                    }
                    continue;
                }
                let (base, _) = anchor_offsets(*anchor);
                let text_anchor = match anchor {
                    Anchor::LeftBottom => "start",
                    Anchor::CenterBottom | Anchor::Center => "middle",
                    Anchor::RightBottom => "end",
                };
                // Offset the baseline in the text's own (rotated) frame.
                let up = DVec2::new(-angle.sin(), angle.cos());
                let p = *pos - up * (base * size);
                let rotate = if angle.abs() > 1e-9 {
                    format!(r#" transform="rotate({} {} {})""#, num(-angle.to_degrees()), num(p.x), y(p.y))
                } else {
                    String::new()
                };
                let _ = writeln!(
                    s,
                    r#"<text x="{}" y="{}" font-family="Helvetica, Arial, sans-serif" font-size="{}" text-anchor="{text_anchor}" fill="{fill}" stroke="none"{rotate}>{}</text>"#,
                    num(p.x),
                    y(p.y),
                    num(*size),
                    xml_escape(text),
                );
            }
            Prim::Image { origin, u, v, image, faded, .. } => {
                // The picture's unit square, top-left corner first, onto the flipped page.
                let top_left = *origin + *v;
                let opacity = if *faded { r#" opacity="0.34""# } else { "" };
                let _ = writeln!(
                    s,
                    r#"<image width="1" height="1" preserveAspectRatio="none" transform="matrix({} {} {} {} {} {})"{opacity} href="data:{};base64,{}"/>"#,
                    num(u.x),
                    num(-u.y),
                    num(-v.x),
                    num(v.y),
                    num(top_left.x),
                    y(top_left.y),
                    image.format.mime(),
                    cc_core::raster::base64_encode(&image.data)
                );
            }
        }
    }
    s.push_str("</g>\n</svg>\n");
    s
}

/// Advance widths of Helvetica for ASCII 32..=126, in 1/1000 em.
const HELVETICA: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556,
    556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833,
    722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556,
    556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334,
    260, 334, 584,
];

/// Helvetica byte of `c` in the writer's WinAnsi table, or `None` when it has none.
fn win_ansi(c: char) -> Option<u8> {
    let code = c as u32;
    Some(match c {
        '€' => 0x80,
        '‚' => 0x82,
        '„' => 0x84,
        '…' => 0x85,
        '‘' => 0x91,
        '’' => 0x92,
        '“' => 0x93,
        '”' => 0x94,
        '•' => 0x95,
        '–' => 0x96,
        '—' => 0x97,
        _ if (0x20..0x7f).contains(&code) || (0xa0..=0xff).contains(&code) => code as u8,
        _ => return None,
    })
}

/// Width of `bytes` (WinAnsi) set in Helvetica, in ems.
fn helvetica_width(bytes: &[u8]) -> f64 {
    bytes
        .iter()
        .map(|b| match b {
            0x20..=0x7e => HELVETICA[(b - 0x20) as usize] as f64,
            0x96 => 556.0,
            0x97 => 1000.0,
            0x85 => 1000.0,
            _ => 556.0,
        })
        .sum::<f64>()
        / 1000.0
}

fn pdf_string(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![b'('];
    for &b in bytes {
        if matches!(b, b'(' | b')' | b'\\') {
            out.push(b'\\');
        }
        out.push(b);
    }
    out.push(b')');
    out
}

fn rgb(c: [u8; 3]) -> String {
    format!("{} {} {}", num(c[0] as f64 / 255.0), num(c[1] as f64 / 255.0), num(c[2] as f64 / 255.0))
}

/// PDF document (one page) of `drawing` on a sheet of `paper` millimeters.
pub fn to_pdf(drawing: &Drawing2D, paper: DVec2) -> Vec<u8> {
    const PT_PER_MM: f64 = 72.0 / 25.4;
    let mut alphas: Vec<u8> = Vec::new();
    // Pictures as image objects: size, compressed RGB and, when not opaque, compressed alpha.
    let mut pictures: Vec<PdfPicture> = Vec::new();
    let mut content: Vec<u8> = Vec::new();
    // Faces are embedded only if a line uses them.
    let mut unicode = PdfUnicodeFont::new();
    // The chosen fonts, each with its own faces, in the order they come.
    let mut chosen: Vec<(&cc_core::TextFont, Option<PdfUnicodeFont>)> = Vec::new();
    // Work in millimeters with the origin at the bottom-left corner.
    let _ = writeln!(Utf8(&mut content), "{} 0 0 {} 0 0 cm 1 J 1 j", num(PT_PER_MM), num(PT_PER_MM));
    for prim in &drawing.prims {
        match prim {
            Prim::Line { a, b, style, pen, .. } => {
                let resolved = style.resolve(pen.as_ref());
                let (width, color) = (resolved.width, resolved.color);
                let dash: Vec<String> = resolved.dashes.iter().map(|v| num(*v)).collect();
                let _ = writeln!(
                    Utf8(&mut content),
                    "{} RG {} w [{}] 0 d {} {} m {} {} l S",
                    rgb(color),
                    num(width),
                    dash.join(" "),
                    num(a.x),
                    num(a.y),
                    num(b.x),
                    num(b.y)
                );
            }
            Prim::Fill { pts, color, .. } => {
                let [r, g, b, a] = *color;
                if a == 0 || pts.len() < 3 {
                    continue;
                }
                let gs = if a == 255 {
                    String::new()
                } else {
                    let i = alphas.iter().position(|v| *v == a).unwrap_or_else(|| {
                        alphas.push(a);
                        alphas.len() - 1
                    });
                    format!("/GS{i} gs ")
                };
                let mut path = String::new();
                for (i, p) in pts.iter().enumerate() {
                    let _ = write!(path, "{} {} {} ", num(p.x), num(p.y), if i == 0 { "m" } else { "l" });
                }
                let _ = writeln!(Utf8(&mut content), "q {gs}{} rg {path}h f Q", rgb([r, g, b]));
            }
            Prim::Text { pos, text, size, anchor, angle, color, font, .. } => {
                if text.trim().is_empty() {
                    continue;
                }
                let ink = match color {
                    Some(c) => format!("{} rg", rgb(*c)),
                    None => format!("{} g", num(TEXT_GRAY as f64 / 255.0)),
                };
                let font = font.as_deref();
                if let Some(font) = font
                    && pdf_use(font) == PdfUse::Outlines
                {
                    let faces = crate::text_fonts::faces_for(text, font);
                    let place = (*pos, *size, chosen_offsets(*anchor), *angle);
                    let path = glyph_path(&faces, &Default::default(), text, place, &|p| p, PathFormat::Pdf);
                    if !path.is_empty() {
                        let _ = writeln!(Utf8(&mut content), "q {ink} {path}f Q");
                    }
                    continue;
                }
                // Runs of strings, each in its font (`F1` Helvetica, `F2` on the embedded faces;
                // `C0F2` on those of the first chosen font, and so on).
                let embedded = match font {
                    Some(font) => {
                        let i = chosen.iter().position(|(f, _)| *f == font).unwrap_or_else(|| {
                            chosen.push((font, PdfUnicodeFont::of(font)));
                            chosen.len() - 1
                        });
                        let set = chosen.get_mut(i).and_then(|(_, set)| set.as_mut());
                        set.map(|set| (format!("C{i}"), set.encode(text, *size)))
                    }
                    None => unicode
                        .as_mut()
                        .and_then(|font| font.needs_embedding(text).then(|| (String::new(), font.encode(text, *size)))),
                };
                let (runs, ems): (Vec<(String, Vec<u8>)>, f64) = match embedded {
                    Some((set, (runs, ems))) => {
                        (runs.into_iter().map(|(face, codes)| (format!("{set}F{}", face + 2), codes)).collect(), ems)
                    }
                    None => {
                        let bytes: Vec<u8> = text.chars().map(|c| win_ansi(c).unwrap_or(b'?')).collect();
                        let mut show = pdf_string(&bytes);
                        show.extend(b" Tj ");
                        (vec![("F1".to_string(), show)], helvetica_width(&bytes))
                    }
                };
                let (base, frac) = if font.is_some() { chosen_offsets(*anchor) } else { anchor_offsets(*anchor) };
                let width = ems * size;
                let (sin, cos) = angle.sin_cos();
                let along = DVec2::new(cos, sin);
                let up = DVec2::new(-sin, cos);
                let p = *pos - along * (width * frac) - up * (base * size);
                let _ = write!(Utf8(&mut content), "BT {ink} ");
                for (i, (font, bytes)) in runs.into_iter().enumerate() {
                    let _ = write!(Utf8(&mut content), "/{font} {} Tf ", num(*size));
                    // Each later run starts where the previous one's advance ends.
                    if i == 0 {
                        let _ = write!(
                            Utf8(&mut content),
                            "{} {} {} {} {} {} Tm ",
                            num(cos),
                            num(sin),
                            num(-sin),
                            num(cos),
                            num(p.x),
                            num(p.y)
                        );
                    }
                    // The run's show operators (see `PdfUnicodeFont::encode`).
                    content.extend(bytes);
                }
                content.extend(b"ET\n");
            }
            Prim::Image { origin, u, v, image, faded, .. } => {
                let Some(mut rgba) = crate::raster::decode(image, PDF_IMAGE_SIDE) else { continue };
                if *faded {
                    crate::raster::fade(&mut rgba.pixels);
                }
                let rgb: Vec<u8> =
                    rgba.pixels.as_chunks::<4>().0.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]).collect();
                let alpha: Vec<u8> = rgba.pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
                let alpha =
                    alpha.iter().any(|a| *a < 255).then(|| miniz_oxide::deflate::compress_to_vec_zlib(&alpha, 6));
                // The image's unit square (bottom-left at 0, 0) onto the parallelogram.
                let _ = writeln!(
                    Utf8(&mut content),
                    "q {} {} {} {} {} {} cm /Im{} Do Q",
                    num(u.x),
                    num(u.y),
                    num(v.x),
                    num(v.y),
                    num(origin.x),
                    num(origin.y),
                    pictures.len()
                );
                pictures.push((rgba.width, rgba.height, miniz_oxide::deflate::compress_to_vec_zlib(&rgb, 6), alpha));
            }
        }
    }

    let (w, h) = (paper.x * PT_PER_MM, paper.y * PT_PER_MM);
    let mut ext = String::new();
    for (i, a) in alphas.iter().enumerate() {
        let _ = write!(ext, "/GS{i} << /Type /ExtGState /ca {} >> ", num(*a as f64 / 255.0));
    }
    // Objects 1 to 5 are fixed; each picture takes two numbers from 6 (the image, then its alpha mask).
    // The embedded faces follow, six objects each.
    let picture_object = |i: usize| 6 + 2 * i;
    let xobjects: String = (0..pictures.len()).map(|i| format!("/Im{i} {} 0 R ", picture_object(i))).collect();
    let (mut font_resource, mut font_objects) = (String::new(), Vec::new());
    let sets = chosen.into_iter().enumerate().map(|(i, (_, set))| (format!("C{i}"), set));
    for (prefix, set) in std::iter::once((String::new(), unicode)).chain(sets) {
        let Some(set) = set else { continue };
        let (resource, objects) = set.objects(picture_object(pictures.len()) + font_objects.len(), &prefix);
        font_resource.push_str(&resource);
        font_objects.extend(objects);
    }
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font << /F1 5 0 R{font_resource} >> /ExtGState << {ext}>> /XObject << {xobjects}>> >> /Contents 4 0 R >>",
            num(w),
            num(h)
        )
        .into_bytes(),
    ];
    let mut stream = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
    stream.extend(&content);
    stream.extend(b"\nendstream");
    objects.push(stream);
    objects.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec());
    for (i, (pw, ph, rgb, alpha)) in pictures.iter().enumerate() {
        let image_stream = |extra: &str, color: &str, data: &[u8]| {
            let mut o = format!(
                "<< /Type /XObject /Subtype /Image /Width {pw} /Height {ph} /ColorSpace {color} /BitsPerComponent 8 /Filter /FlateDecode {extra}/Length {} >>\nstream\n",
                data.len()
            )
            .into_bytes();
            o.extend(data);
            o.extend(b"\nendstream");
            o
        };
        let mask = format!("/SMask {} 0 R ", picture_object(i) + 1);
        objects.push(image_stream(if alpha.is_some() { &mask } else { "" }, "/DeviceRGB", rgb));
        // Every picture keeps two numbers; an opaque one's second is an unused empty dictionary.
        objects.push(match alpha {
            Some(a) => image_stream("", "/DeviceGray", a),
            None => b"<< >>".to_vec(),
        });
    }
    objects.extend(font_objects);
    objects.push(b"<< /Producer (ConstructCraft) >>".to_vec());

    let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).into_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    let mut tail = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for o in offsets {
        let _ = writeln!(tail, "{o:010} 00000 n ");
    }
    let _ = write!(
        tail,
        "trailer\n<< /Size {} /Root 1 0 R /Info {} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1,
        objects.len()
    );
    out.extend(tail.into_bytes());
    out
}

/// `fmt::Write` adapter for building ASCII content into a byte buffer.
struct Utf8<'a>(&'a mut Vec<u8>);

impl std::fmt::Write for Utf8<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

/// `text` in `fonts` as an image `height` pixels high: white, with the
/// letters in its alpha. `None` when it would be empty.
pub(crate) fn line_image(text: &str, fonts: &[skrifa::FontRef], height: u32) -> Option<crate::raster::Rgba> {
    use resvg::{tiny_skia, usvg};
    const MAX_SIDE: f64 = 4096.0;
    let h = f64::from(height);
    let size = h * 0.7;
    // Room on the left for letters that lean out of their box.
    let place = (DVec2::new(h * 0.15, h * 0.5 - size * 0.35), size, (0.0, 0.0), 0.0);
    let d = glyph_path(fonts, &Default::default(), text, place, &|p| DVec2::new(p.x, h - p.y), PathFormat::Svg);
    let mut xs = d
        .split(|c: char| c.is_ascii_alphabetic())
        .flat_map(|part| part.split_whitespace().step_by(2).filter_map(|v| v.parse::<f64>().ok()));
    let first = xs.next()?;
    let width = (xs.fold(first, f64::max) + h * 0.15).ceil().clamp(1.0, MAX_SIDE);
    let source = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{h}"><path d="{d}" fill="white"/></svg>"#
    );
    let tree = usvg::Tree::from_str(&source, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(width as u32, height)?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut pixmap.as_mut());
    let pixels = pixmap.data().as_chunks::<4>().0.iter().flat_map(|p| [255, 255, 255, p[3]]).collect();
    Some(crate::raster::Rgba { width: width as u32, height, pixels })
}

/// The largest raster export, in pixels (about 20000 x 5000, or an A0
/// sheet at 300 dpi).
pub const MAX_PIXELS: u64 = 160_000_000;

/// A picture of a PDF: width, height, compressed RGB and, when not opaque, compressed alpha.
type PdfPicture = (u32, u32, Vec<u8>, Option<Vec<u8>>);

/// Longest side of a picture in an exported PDF, pixels (larger ones are reduced).
const PDF_IMAGE_SIDE: u32 = 6000;

const INTER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");

/// A face of the PDF's composite fonts and what is set in it: each
/// character gets its own code (CID) with its glyph and advance (1/1000 em).
/// Characters sharing a glyph still need distinct ToUnicode entries (for
/// example, the two Ukrainian apostrophes), and in shaped runs a character
/// may take several glyphs (a mark's form depends on its base), so a code
/// stands for a text (a character, a cluster's characters, or none: see
/// [`crate::shaping::Placed::text`]) set with a glyph.
struct PdfFace {
    font: skrifa::FontRef<'static>,
    charmap: skrifa::charmap::Charmap<'static>,
    advances: skrifa::metrics::GlyphMetrics<'static>,
    glyphs: BTreeMap<(String, u16), (usize, f64)>,
}

impl PdfFace {
    fn new(font: skrifa::FontRef<'static>) -> Self {
        use skrifa::MetadataProvider;
        use skrifa::instance::{LocationRef, Size};
        Self {
            charmap: font.charmap(),
            advances: font.glyph_metrics(Size::new(1000.0), LocationRef::default()),
            font,
            glyphs: BTreeMap::new(),
        }
    }

    /// The code of `text`, set with `glyph`, and the glyph's own advance.
    fn code(&mut self, text: &str, glyph: skrifa::GlyphId) -> (usize, f64) {
        // CID 0 maps to .notdef, and so does a text past the two-byte
        // codes. TrueType glyph indices fit in two bytes.
        let next_cid = self.glyphs.len() + 1;
        let key = (text.to_string(), u16::try_from(glyph.to_u32()).unwrap_or(0));
        if next_cid > 0xFFFF && !self.glyphs.contains_key(&key) {
            return (0, 0.0);
        }
        let advances = &self.advances;
        *self.glyphs.entry(key).or_insert_with(|| (next_cid, advances.advance_width(glyph).unwrap_or(0.0) as f64))
    }

    /// The PostScript name of the face, for `/BaseFont` (letters, digits and dashes).
    fn name(&self, fallback: usize) -> String {
        use skrifa::MetadataProvider;
        let name: String = self
            .font
            .localized_strings(skrifa::string::StringId::POSTSCRIPT_NAME)
            .english_or_first()
            .map(|s| s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(56).collect())
            .unwrap_or_default();
        if name.is_empty() { format!("Font{fallback}") } else { name }
    }

    /// The objects of the face, numbered from `first`: the Type0 font, its
    /// CIDFontType2, the descriptor, the font file (a subset of the face),
    /// the ToUnicode map and the CID to glyph map.
    fn objects(self, first: usize, index: usize) -> [Vec<u8>; 6] {
        use skrifa::MetadataProvider;
        use skrifa::instance::{LocationRef, Size};
        let (cid_font, descriptor, font_file, to_unicode, cid_to_gid) =
            (first + 1, first + 2, first + 3, first + 4, first + 5);
        let metrics = self.font.metrics(Size::new(1000.0), LocationRef::default());
        let bounds = metrics.bounds.unwrap_or_default();
        // (text, (code, glyph, advance)), by code.
        let mut glyphs: Vec<(&str, (usize, u16, f64))> =
            self.glyphs.iter().map(|((text, glyph), (cid, width))| (text.as_str(), (*cid, *glyph, *width))).collect();
        glyphs.sort_unstable_by_key(|(_, (cid, _, _))| *cid);
        let widths = glyphs.iter().map(|(_, (_, _, width))| num(*width)).collect::<Vec<_>>().join(" ");
        let mut glyph_map = vec![0, 0];
        glyph_map.extend(glyphs.iter().flat_map(|(_, (_, glyph, _))| glyph.to_be_bytes()));
        let mut cmap = String::from(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
        );
        // A CMap operator takes at most 100 mappings per block. A glyph that stands for no
        // text of its own (its cluster's first glyph has it) has no mapping.
        let mapped: Vec<_> = glyphs.iter().filter(|(text, _)| !text.is_empty()).collect();
        for chunk in mapped.chunks(100) {
            let _ = writeln!(cmap, "{} beginbfchar", chunk.len());
            for (text, (cid, _, _)) in chunk {
                let _ = write!(cmap, "<{cid:04X}> <");
                for code in text.encode_utf16() {
                    let _ = write!(cmap, "{code:04X}");
                }
                cmap.push_str(">\n");
            }
            cmap.push_str("endbfchar\n");
        }
        cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
        let stream = |extra: &str, data: &[u8]| {
            let mut object = format!("<< /Length {}{extra} >>\nstream\n", data.len()).into_bytes();
            object.extend(data);
            object.extend(b"\nendstream");
            object
        };
        let used: Vec<u16> = glyphs.iter().map(|(_, (_, glyph, _))| *glyph).collect();
        // A subset is named with a tag of six capitals before its font's name.
        let mut hash: u32 = 0x811c_9dc5;
        for byte in used.iter().flat_map(|g| g.to_be_bytes()).chain([index as u8]) {
            hash = (hash ^ byte as u32).wrapping_mul(0x0100_0193);
        }
        let tag: String = (0..6).map(|i| char::from(b'A' + ((hash >> (5 * i)) % 26) as u8)).collect();
        let name = format!("{tag}+{}", self.name(index));
        // A face whose outlines cannot be read is named without being embedded.
        let (file, file_key) = match subset(&self.font, used) {
            Some(data) => (
                stream(
                    &format!(" /Filter /FlateDecode /Length1 {}", data.len()),
                    &miniz_oxide::deflate::compress_to_vec_zlib(&data, 9),
                ),
                format!(" /FontFile2 {font_file} 0 R"),
            ),
            None => (b"<< >>".to_vec(), String::new()),
        };
        [
            format!("<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{cid_font} 0 R] /ToUnicode {to_unicode} 0 R >>").into_bytes(),
            format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {descriptor} 0 R /CIDToGIDMap {cid_to_gid} 0 R /W [1 [{widths}]] >>").into_bytes(),
            format!(
                "<< /Type /FontDescriptor /FontName /{name} /Flags 4 /FontBBox [{} {} {} {}] /ItalicAngle 0 /Ascent {} /Descent {} /CapHeight {} /StemV 80{file_key} >>",
                num(bounds.x_min as f64), num(bounds.y_min as f64), num(bounds.x_max as f64), num(bounds.y_max as f64),
                num(metrics.ascent as f64), num(metrics.descent as f64), num(metrics.cap_height.unwrap_or(metrics.ascent) as f64)
            ).into_bytes(),
            file,
            stream("", cmap.as_bytes()),
            stream("", &glyph_map),
        ]
    }
}

/// The composite fonts of a PDF: Inter, then, read the first time a character
/// needs them, the system's fallback fonts (`fonts::fallbacks`: CJK, Lao, Thai) that
/// have TrueType outlines and allow embedding. Each used face is embedded as a
/// subset of the glyphs it sets.
struct PdfUnicodeFont {
    faces: Vec<PdfFace>,
    fallbacks: bool,
    shapers: crate::shaping::Shapers,
}

impl PdfUnicodeFont {
    fn new() -> Option<Self> {
        Some(Self {
            faces: vec![PdfFace::new(skrifa::FontRef::new(INTER).ok()?)],
            fallbacks: false,
            shapers: Default::default(),
        })
    }

    /// The faces of a chosen font: its own (when its license lets a PDF
    /// embed it), then Inter in the same style.
    fn of(font: &cc_core::TextFont) -> Option<Self> {
        let own = crate::text_fonts::face(font).filter(|face| embeddable(&face.font));
        let faces: Vec<PdfFace> = own
            .into_iter()
            .chain(crate::text_fonts::stand_in(font))
            .map(|face| PdfFace::new(face.font.clone()))
            .collect();
        (!faces.is_empty()).then(|| Self { faces, fallbacks: false, shapers: Default::default() })
    }

    /// The face (index) and glyph of `c`, from the first face that has it.
    fn glyph(&mut self, c: char) -> Option<(usize, skrifa::GlyphId)> {
        let find = |faces: &[PdfFace]| faces.iter().enumerate().find_map(|(i, f)| f.charmap.map(c).map(|g| (i, g)));
        let found = find(&self.faces);
        if found.is_some() || self.fallbacks {
            return found;
        }
        self.fallbacks = true;
        let fallbacks = crate::fonts::fallbacks().filter_map(|f| f.font_ref()).filter(embeddable);
        self.faces.extend(fallbacks.map(PdfFace::new));
        find(&self.faces)
    }

    /// Whether `text` is drawn (not blank) and has a character a face has but `win_ansi` lacks.
    fn needs_embedding(&mut self, text: &str) -> bool {
        !text.trim().is_empty() && text.chars().any(|c| win_ansi(c).is_none() && self.glyph(c).is_some())
    }

    /// `text`, `size` high, as runs of show operators, each with the index of its face, and
    /// its width in ems. A character no face has becomes Inter's `?`. A run is a string of
    /// hex codes shown at once (`<…> Tj`); a shaped run (see [`crate::shaping`]) is shown
    /// glyph by glyph instead, each moved to where the font's layout puts it (`TJ`
    /// adjustments along the line, the text rise `Ts` above it), inside a span whose
    /// `ActualText` is the run's text, so that it is still read and searched as typed.
    fn encode(&mut self, text: &str, size: f64) -> (Vec<(usize, Vec<u8>)>, f64) {
        use crate::shaping::{Char, Placed};
        let mut chars = Vec::new();
        for c in text.chars() {
            chars.push(match self.glyph(c) {
                Some((face, glyph)) => Char { c, face, glyph },
                None => {
                    let question = self.faces.first().and_then(|inter| inter.charmap.map('?'));
                    Char { c: '?', face: 0, glyph: question.unwrap_or(skrifa::GlyphId::NOTDEF) }
                }
            });
        }
        let faces = &self.faces;
        let font = |face: usize| faces.get(face).map(|f| f.font.clone());
        let advance = |face: usize, glyph: skrifa::GlyphId| {
            faces.get(face).and_then(|f| f.advances.advance_width(glyph)).unwrap_or(0.0) as f64
        };
        let placed = crate::shaping::layout(&chars, &font, &advance, 1000.0, &self.shapers);
        let width: f64 = placed.iter().map(|g| g.advance).sum();
        let mut runs: Vec<(usize, Vec<u8>)> = Vec::new();
        let mut rest = placed.as_slice();
        while let Some(first) = rest.first() {
            let same = |g: &Placed| g.face == first.face && g.shaped == first.shaped;
            let (run, after) = rest.split_at(rest.iter().take_while(|g| same(g)).count().max(1));
            rest = after;
            let Some(face) = self.faces.get_mut(first.face) else { continue };
            let mut show = String::new();
            if first.shaped {
                show.push_str("/Span << /ActualText <FEFF");
                for code in run.iter().flat_map(|g| g.text.encode_utf16()) {
                    let _ = write!(show, "{code:04X}");
                }
                show.push_str("> >> BDC [");
                // Where the pen should be and where the glyphs shown so far left it, 1/1000 em.
                let (mut pen, mut shown, mut rise) = (0.0, 0.0, 0.0);
                for g in run {
                    let (cid, own) = face.code(&g.text, g.glyph);
                    if (g.y - rise).abs() > 1e-6 {
                        rise = g.y;
                        let _ = write!(show, "] TJ {} Ts [", num(rise / 1000.0 * size));
                    }
                    let gap: f64 = pen + g.x - shown;
                    if gap.abs() > 1e-6 {
                        let _ = write!(show, "{} ", num(-gap));
                    }
                    let _ = write!(show, "<{cid:04X}>");
                    shown = pen + g.x + own;
                    pen += g.advance;
                }
                // The next run starts where this one's advances end.
                if (pen - shown).abs() > 1e-6 {
                    let _ = write!(show, " {}", num(shown - pen));
                }
                show.push_str("] TJ ");
                if rise != 0.0 {
                    show.push_str("0 Ts ");
                }
                show.push_str("EMC ");
            } else {
                show.push('<');
                for g in run {
                    let (cid, _) = face.code(&g.text, g.glyph);
                    let _ = write!(show, "{cid:04X}");
                }
                show.push_str("> Tj ");
            }
            runs.push((first.face, show.into_bytes()));
        }
        (runs, width / 1000.0)
    }

    /// The font resources (`/F2` for the first face, then `/F3`..., each after
    /// `prefix`) of the faces in use with their objects, numbered from `first`.
    fn objects(self, first: usize, prefix: &str) -> (String, Vec<Vec<u8>>) {
        let mut resources = String::new();
        let mut objects = Vec::new();
        for (i, face) in self.faces.into_iter().enumerate().filter(|(_, face)| !face.glyphs.is_empty()) {
            let number = first + objects.len();
            let _ = write!(resources, " /{prefix}F{} {number} 0 R", i + 2);
            objects.extend(face.objects(number, i));
        }
        (resources, objects)
    }
}

/// Whether `font` has TrueType outlines (what `subset` writes) and its
/// license allows embedding a subset (OS/2 `fsType`: not restricted, not
/// bitmap-only, subsetting allowed).
pub(crate) fn embeddable(font: &skrifa::FontRef) -> bool {
    let has = |tag: &[u8; 4]| font.table_data(skrifa::Tag::new(tag)).is_some();
    has(b"glyf") && has(b"loca") && allows_embedding(font)
}

/// Whether the license of `font` lets a document embed a subset of it.
fn allows_embedding(font: &skrifa::FontRef) -> bool {
    let table = font.table_data(skrifa::Tag::new(b"OS/2")).map(|d| d.as_bytes());
    let fs_type = table.and_then(|t| Some(u16::from_be_bytes([*t.get(8)?, *t.get(9)?]))).unwrap_or(0);
    fs_type & 0x000f != 0x0002 && fs_type & 0x0300 == 0
}

/// How a PDF writes the text of a chosen font.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PdfUse {
    /// With a subset of the font embedded.
    Embedded,
    /// As shapes: the font may be embedded, but its outlines are not
    /// TrueType (the ones [`subset`] writes).
    Outlines,
    /// In Inter: the font's license does not allow embedding.
    Refused,
}

fn pdf_use(font: &cc_core::TextFont) -> PdfUse {
    match crate::text_fonts::face(font) {
        Some(face) if !allows_embedding(&face.font) => PdfUse::Refused,
        Some(face) if !embeddable(&face.font) => PdfUse::Outlines,
        _ => PdfUse::Embedded,
    }
}

/// The families of `drawing` whose license does not let a PDF embed them:
/// [`to_pdf`] writes their texts in Inter.
pub fn pdf_refused_fonts(drawing: &Drawing2D) -> Vec<String> {
    let fonts: std::collections::BTreeSet<&cc_core::TextFont> = drawing
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { font: Some(font), text, .. } if !text.trim().is_empty() => Some(font.as_ref()),
            _ => None,
        })
        .collect();
    let mut names: Vec<String> =
        fonts.into_iter().filter(|f| pdf_use(f) == PdfUse::Refused).map(|f| f.family.clone()).collect();
    names.dedup();
    names
}

/// A standalone TrueType font with the tables of `font` a PDF reader uses,
/// keeping only the outlines of `.notdef`, the glyphs `keep` and those they
/// are composed of: the others stay as empty glyphs, so glyph ids do not
/// change. `None` when `font` has no TrueType outlines or they are malformed.
fn subset(font: &skrifa::FontRef, keep: impl IntoIterator<Item = u16>) -> Option<Vec<u8>> {
    let table = |tag: &[u8; 4]| font.table_data(skrifa::Tag::new(tag)).map(|d| d.as_bytes());
    let be16 = |data: &[u8], at: usize| Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
    let (head, maxp, hhea, glyf, loca) =
        (table(b"head")?, table(b"maxp")?, table(b"hhea")?, table(b"glyf")?, table(b"loca")?);
    let glyph_count = be16(maxp, 4)? as usize;
    let long = be16(head, 50)? != 0;
    let offset = |g: usize| -> Option<usize> {
        if long {
            let at = 4 * g;
            Some(u32::from_be_bytes(loca.get(at..at + 4)?.try_into().ok()?) as usize)
        } else {
            Some(2 * be16(loca, 2 * g)? as usize)
        }
    };
    let outline = |g: usize| -> Option<&[u8]> { glyf.get(offset(g)?..offset(g + 1)?) };
    // The kept glyphs and, through composite glyphs, their components.
    let mut kept = vec![false; glyph_count];
    let mut pending: Vec<usize> = keep.into_iter().map(usize::from).chain([0]).collect();
    while let Some(g) = pending.pop() {
        let Some(seen) = kept.get_mut(g) else { continue };
        if std::mem::replace(seen, true) {
            continue;
        }
        let data = outline(g)?;
        if data.len() < 10 || i16::from_be_bytes([data[0], data[1]]) >= 0 {
            continue;
        }
        // A composite glyph: flags, glyph index, arguments and transform of each component.
        let mut at = 10;
        loop {
            let flags = be16(data, at)?;
            pending.push(be16(data, at + 2)? as usize);
            at += 4 + if flags & 0x0001 != 0 { 4 } else { 2 };
            at += match flags {
                f if f & 0x0008 != 0 => 2,
                f if f & 0x0040 != 0 => 4,
                f if f & 0x0080 != 0 => 8,
                _ => 0,
            };
            if flags & 0x0020 == 0 {
                break;
            }
        }
    }
    let mut new_glyf = Vec::new();
    let mut new_loca = Vec::with_capacity(4 * (glyph_count + 1));
    for (g, keep) in kept.iter().enumerate() {
        new_loca.extend(u32::try_from(new_glyf.len()).ok()?.to_be_bytes());
        if *keep {
            new_glyf.extend(outline(g)?);
            new_glyf.resize(new_glyf.len().next_multiple_of(4), 0);
        }
    }
    new_loca.extend(u32::try_from(new_glyf.len()).ok()?.to_be_bytes());
    // Long offsets, and the checksum adjustment is set once the file is written.
    let mut new_head = head.to_vec();
    new_head.get_mut(8..12)?.fill(0);
    new_head.get_mut(50..52)?.copy_from_slice(&1u16.to_be_bytes());
    // Metrics of the glyphs left out are zeroed (the PDF gives its own widths).
    let mut hmtx = table(b"hmtx")?.to_vec();
    let long_metrics = be16(hhea, 34)? as usize;
    for (g, _) in kept.iter().enumerate().filter(|(_, keep)| !**keep) {
        let range = if g < long_metrics {
            4 * g..4 * g + 4
        } else {
            4 * long_metrics + 2 * (g - long_metrics)..4 * long_metrics + 2 * (g - long_metrics) + 2
        };
        if let Some(bytes) = hmtx.get_mut(range) {
            bytes.fill(0);
        }
    }
    let mut tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"glyf", new_glyf),
        (b"head", new_head),
        (b"hhea", hhea.to_vec()),
        (b"hmtx", hmtx),
        (b"loca", new_loca),
        (b"maxp", maxp.to_vec()),
    ];
    for tag in [b"OS/2", b"cvt ", b"fpgm", b"prep"] {
        if let Some(data) = table(tag) {
            tables.push((tag, data.to_vec()));
        }
    }
    tables.sort_by_key(|(tag, _)| **tag);
    Some(sfnt(&tables))
}

/// The TrueType checksum of `data`: the sum of its big-endian words, zero padded.
fn table_checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, word| {
        let mut bytes = [0; 4];
        bytes[..word.len()].copy_from_slice(word);
        sum.wrapping_add(u32::from_be_bytes(bytes))
    })
}

/// A TrueType file of `tables` (sorted by tag, `head` among them).
fn sfnt(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let count = tables.len() as u16;
    let power = 1u16 << (15 - count.max(1).leading_zeros().min(15));
    let search_range = power.wrapping_mul(16);
    let mut out = Vec::new();
    out.extend(0x0001_0000u32.to_be_bytes());
    for v in [count, search_range, power.trailing_zeros() as u16, (count * 16).wrapping_sub(search_range)] {
        out.extend(v.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    let mut head_at = None;
    for (tag, data) in tables {
        if *tag == b"head" {
            head_at = Some(offset);
        }
        out.extend(*tag);
        out.extend(table_checksum(data).to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        offset += data.len().next_multiple_of(4);
    }
    for (_, data) in tables {
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    let adjustment = 0xB1B0_AFBAu32.wrapping_sub(table_checksum(&out));
    if let Some(bytes) = head_at.and_then(|at| out.get_mut(at + 8..at + 12)) {
        bytes.copy_from_slice(&adjustment.to_be_bytes());
    }
    out
}

/// The syntax of path data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathFormat {
    Svg,
    Pdf,
}

/// Writes glyph outlines as path data, through `at` (glyph to page).
struct GlyphPen<'a> {
    d: &'a mut String,
    at: &'a dyn Fn(f32, f32) -> DVec2,
    format: PathFormat,
    /// Where the pen is, in the glyph.
    last: (f32, f32),
}

impl GlyphPen<'_> {
    /// An operator (as SVG and PDF write it) with its points, the last one
    /// where the pen goes.
    fn write(&mut self, (svg, pdf): (&str, &str), points: &[(f32, f32)]) {
        if self.format == PathFormat::Svg {
            self.d.push_str(svg);
        }
        for (x, y) in points {
            let p = (self.at)(*x, *y);
            let _ = write!(self.d, "{} {} ", num(p.x), num(p.y));
            self.last = (*x, *y);
        }
        if self.format == PathFormat::Pdf {
            self.d.push_str(pdf);
            self.d.push(' ');
        }
    }
}

impl skrifa::outline::OutlinePen for GlyphPen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.write(("M", "m"), &[(x, y)]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.write(("L", "l"), &[(x, y)]);
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        if self.format == PathFormat::Svg {
            return self.write(("Q", ""), &[(cx0, cy0), (x, y)]);
        }
        // PDF paths have cubic curves only.
        let (x0, y0) = self.last;
        let toward = |from: f32, control: f32| from + (control - from) * 2.0 / 3.0;
        let (a, b) = ((toward(x0, cx0), toward(y0, cy0)), (toward(x, cx0), toward(y, cy0)));
        self.write(("C", "c"), &[a, b, (x, y)]);
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.write(("C", "c"), &[(cx0, cy0), (cx1, cy1), (x, y)]);
    }
    fn close(&mut self) {
        self.write(("Z", "h"), &[]);
    }
}

/// Path data of `text` set in `fonts` (each character from the first
/// font that has it; no kerning; runs with combining marks, Thai or Lao
/// shaped, see [`crate::shaping`]), placed like the SVG writer's text: `size`
/// millimeters high, offset from its point (see [`anchor_offsets`]) and
/// rotated, through `page` (the drawing's
/// paper to the page: SVG's y runs down).
fn glyph_path(
    fonts: &[skrifa::FontRef],
    shapers: &crate::shaping::Shapers,
    text: &str,
    (pos, size, (base, frac), angle): (DVec2, f64, (f64, f64), f64),
    page: &dyn Fn(DVec2) -> DVec2,
    format: PathFormat,
) -> String {
    use skrifa::MetadataProvider;
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::DrawSettings;
    let em = Size::new(size as f32);
    let location = LocationRef::default();
    let charmaps: Vec<_> = fonts.iter().map(|f| f.charmap()).collect();
    let metrics: Vec<_> = fonts.iter().map(|f| f.glyph_metrics(em, location)).collect();
    let outlines: Vec<_> = fonts.iter().map(|f| f.outline_glyphs()).collect();
    let chars: Vec<crate::shaping::Char> = text
        .chars()
        .map(|c| {
            let (face, glyph) = pick_glyph(&charmaps, c);
            crate::shaping::Char { c, face, glyph }
        })
        .collect();
    let advance = |f: usize, g: skrifa::GlyphId| metrics.get(f).and_then(|m| m.advance_width(g)).unwrap_or(0.0) as f64;
    let glyphs = crate::shaping::layout(&chars, &|f| fonts.get(f).cloned(), &advance, size, shapers);
    let width: f64 = glyphs.iter().map(|g| g.advance).sum();
    let along = DVec2::new(angle.cos(), angle.sin());
    let up = along.perp();
    let origin = pos - up * (base * size) - along * (frac * width);
    let mut d = String::new();
    let mut x = 0.0;
    for g in glyphs {
        if let Some(glyph) = outlines.get(g.face).and_then(|o| o.get(g.glyph)) {
            let at = |gx: f32, gy: f32| page(origin + along * (x + g.x + gx as f64) + up * (g.y + gy as f64));
            let mut pen = GlyphPen { d: &mut d, at: &at, format, last: (0.0, 0.0) };
            // A glyph that fails to draw is left out.
            let _ = glyph.draw(DrawSettings::unhinted(em, location), &mut pen);
        }
        x += g.advance;
    }
    d
}

/// The font (index in `charmaps`) and glyph of `c`: the first font that
/// has it, else the first font's missing-glyph box.
pub(crate) fn pick_glyph(charmaps: &[skrifa::charmap::Charmap], c: char) -> (usize, skrifa::GlyphId) {
    charmaps.iter().enumerate().find_map(|(i, m)| m.map(c).map(|g| (i, g))).unwrap_or((0, skrifa::GlyphId::NOTDEF))
}

/// A view's drawing (meters, drawn at 1:`scale`; text sizes in paper
/// millimeters) laid out on paper: the drawing in millimeters with `margin`
/// around it, and the paper size.
pub fn view_on_paper(drawing: &Drawing2D, scale: u32, margin: f64) -> (Drawing2D, DVec2) {
    layout_on_paper(drawing, scale, margin, None)
}

/// Lay out a standalone PDF view, including the extents of embedded text.
pub fn view_on_pdf_paper(drawing: &Drawing2D, scale: u32, margin: f64) -> (Drawing2D, DVec2) {
    layout_on_paper(drawing, scale, margin, PdfUnicodeFont::new())
}

fn layout_on_paper(
    drawing: &Drawing2D,
    scale: u32,
    margin: f64,
    mut unicode: Option<PdfUnicodeFont>,
) -> (Drawing2D, DVec2) {
    let k = 1000.0 / scale.max(1) as f64;
    let mut lo = DVec2::splat(f64::INFINITY);
    let mut hi = DVec2::splat(f64::NEG_INFINITY);
    let mut grow = |p: DVec2, r: DVec2| {
        if p.is_finite() && r.is_finite() {
            lo = lo.min(p - r);
            hi = hi.max(p + r);
        }
    };
    for prim in &drawing.prims {
        match prim {
            Prim::Line { a, b, .. } => {
                grow(*a * k, DVec2::ZERO);
                grow(*b * k, DVec2::ZERO);
            }
            Prim::Fill { pts, .. } => pts.iter().for_each(|p| grow(*p * k, DVec2::ZERO)),
            // Text runs off its anchor: a generous box (any rotation).
            Prim::Text { pos, text, size, anchor, angle, font, .. } => {
                // Ideographs and other wide characters take a full em.
                let ems: f64 = text.chars().map(|c| if c >= '\u{1100}' { 1.0 } else { 0.6 }).sum();
                let width = font.as_ref().map_or(ems * size, |font| crate::text_fonts::width(text, *size, font));
                let pos = *pos * k;
                grow(pos, DVec2::splat(width.max(*size)));
                if font.is_some() {
                    continue;
                }
                if let Some(width) = unicode
                    .as_mut()
                    .and_then(|font| font.needs_embedding(text).then(|| font.encode(text, *size).1 * size))
                {
                    let (base, frac) = anchor_offsets(*anchor);
                    let (sin, cos) = angle.sin_cos();
                    let along = DVec2::new(cos, sin);
                    let origin = pos - along.perp() * (base * size) - along * (frac * width);
                    let pad = DVec2::splat(*size);
                    grow(origin, pad);
                    grow(origin + along * width, pad);
                }
            }
            Prim::Image { origin, u, v, .. } => {
                for p in Prim::image_corners(*origin, *u, *v) {
                    grow(p * k, DVec2::ZERO);
                }
            }
        }
    }
    if !(lo.is_finite() && hi.is_finite()) {
        (lo, hi) = (DVec2::ZERO, DVec2::splat(10.0));
    }
    let origin = lo - DVec2::splat(margin);
    let map = |p: DVec2| p * k - origin;
    let prims = drawing.prims.iter().map(|prim| prim.mapped(map)).collect();
    (
        Drawing2D {
            prims,
            fit_elements: drawing.fit_elements,
            background: drawing.background.clone(),
            datum: drawing.datum.clone(),
            yielding: drawing.yielding.clone(),
            tags: Vec::new(),
            fitting_tags: Vec::new(),
            sections: Vec::new(),
            callouts: Vec::new(),
            marks: Vec::new(),
            bubbles: Vec::new(),
            interior_arrows: Vec::new(),
            levels: Vec::new(),
            crop: None,
            pick_areas: Vec::new(),
            underlay: drawing.underlay,
            overlay: drawing.overlay,
            index: Default::default(),
        },
        hi - lo + DVec2::splat(2.0 * margin),
    )
}

/// PNG image of `drawing` on a sheet of `paper` millimeters at `dpi` dots
/// per inch, on white; text is drawn as outlines of Inter (embedded), with
/// the system's fallback fonts (`fonts::fallbacks`: CJK, Lao, Thai) for the
/// characters Inter lacks.
pub fn to_png(drawing: &Drawing2D, paper: DVec2, dpi: f64) -> Result<Vec<u8>, String> {
    use resvg::{tiny_skia, usvg};
    if !(dpi.is_finite() && dpi > 0.0) {
        return Err("the resolution must be positive".into());
    }
    let px = (paper / 25.4 * dpi).round();
    if !(px.is_finite() && px.x >= 1.0 && px.y >= 1.0) || px.x * px.y > MAX_PIXELS as f64 {
        return Err(format!("the image would be {} x {} pixels: lower the resolution", px.x, px.y));
    }
    let (w, h) = (px.x as u32, px.y as u32);
    let mut fonts = vec![skrifa::FontRef::new(INTER).map_err(|e| e.to_string())?];
    fonts.extend(crate::fonts::fallbacks().filter_map(|f| f.font_ref()));
    let source = svg(drawing, paper, &fonts);
    let tree = usvg::Tree::from_str(&source, &usvg::Options::default()).map_err(|e| e.to_string())?;
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("the image is too large")?;
    pixmap.fill(tiny_skia::Color::WHITE);
    let size = tree.size();
    let transform = tiny_skia::Transform::from_scale(w as f32 / size.width(), h as f32 / size.height());
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let per_meter = (dpi / 0.0254).round() as u32;
    encoder.set_pixel_dims(Some(png::PixelDimensions { xppu: per_meter, yppu: per_meter, unit: png::Unit::Meter }));
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    // Opaque pixels: premultiplied and straight alpha are the same.
    writer.write_image_data(pixmap.data()).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LineStyle;

    fn sample() -> Drawing2D {
        let mut d = Drawing2D::default();
        d.line(DVec2::new(10.0, 10.0), DVec2::new(100.0, 10.0), LineStyle::Cut, None);
        d.line(DVec2::new(10.0, 20.0), DVec2::new(100.0, 20.0), LineStyle::Hidden, None);
        d.fill(vec![DVec2::ZERO, DVec2::new(5.0, 0.0), DVec2::new(5.0, 5.0)], [200, 0, 0, 128], None);
        d.text_at(DVec2::new(50.0, 50.0), "Planta <Térreo> & (cobertura) — 1:50", 3.0, Anchor::Center, 0.3);
        d
    }

    #[test]
    fn svg_has_every_primitive() {
        let svg = to_svg(&sample(), DVec2::new(420.0, 297.0));
        assert!(svg.contains(r#"width="420mm" height="297mm" viewBox="0 0 420 297""#));
        assert_eq!(svg.matches("<line ").count(), 2);
        assert!(svg.contains("stroke-dasharray"));
        assert!(svg.contains("fill-opacity"));
        assert!(svg.contains("Planta &lt;Térreo&gt; &amp; (cobertura) — 1:50"));
        assert!(svg.contains("rotate("));
        // Paper y is flipped: the line at y = 10 sits at 287 from the top.
        assert!(svg.contains(r#"y1="287""#));
    }

    /// A text in its own color is written in it by SVG, PDF and DXF; texts
    /// without one keep the ink they always had.
    #[test]
    fn texts_keep_their_own_color() {
        let mut d = Drawing2D::default();
        d.text_at(DVec2::new(10.0, 10.0), "Ink", 3.0, Anchor::Center, 0.0);
        let paper = DVec2::new(100.0, 100.0);
        let svg = to_svg(&d, paper);
        let pdf = String::from_utf8_lossy(&to_pdf(&d, paper)).into_owned();
        assert!(svg.contains(r#"fill="rgb(20,20,20)""#) && !svg.contains("rgb(200,10,30)"));
        assert!(pdf.contains("BT 0.078 g") && !pdf.contains(" rg /F1"), "{pdf}");
        let red = (Some([200, 10, 30]), &cc_core::TextFont::default());
        d.styled_text(DVec2::new(20.0, 20.0), "Red", 3.0, (Anchor::Center, 0.0), None, red);
        let svg = to_svg(&d, paper);
        let pdf = String::from_utf8_lossy(&to_pdf(&d, paper)).into_owned();
        assert!(svg.contains(r#"fill="rgb(200,10,30)""#));
        assert!(pdf.contains("BT 0.784 0.039 0.118 rg /F1"), "{pdf}");
        let dxf = crate::dxf::to_dxf(&d, crate::dxf::DxfScale::model(50), &|_| "A".into());
        let dxf = String::from_utf8_lossy(&dxf).into_owned();
        let lines: Vec<&str> = dxf.lines().map(str::trim).collect();
        let colors: Vec<&str> = lines.windows(2).filter(|w| w[0] == "62").map(|w| w[1]).collect();
        let red = crate::dxf::aci([200, 10, 30]).to_string();
        assert_eq!(colors[colors.len().saturating_sub(2)..], ["7", red.as_str()], "the texts' colors come last");
    }

    #[test]
    fn pdf_structure_is_consistent() {
        let pdf = to_pdf(&sample(), DVec2::new(420.0, 297.0));
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        let find = |needle: &[u8]| pdf.windows(needle.len()).position(|w| w == needle).unwrap();
        let rfind = |needle: &[u8]| pdf.windows(needle.len()).rposition(|w| w == needle).unwrap();
        let ascii = |a: usize, b: usize| String::from_utf8(pdf[a..b].to_vec()).unwrap();
        // startxref points at the xref table.
        let sx = rfind(
            b"startxref
",
        ) + 10;
        let start: usize = ascii(sx, pdf.len()).lines().next().unwrap().parse().unwrap();
        assert!(pdf[start..].starts_with(b"xref"));
        // Every object offset in the table points at its "N 0 obj".
        let table = ascii(start, pdf.len());
        for (i, line) in table.lines().skip(3).take(6).enumerate() {
            let off: usize = line[..10].parse().unwrap();
            assert!(pdf[off..].starts_with(format!("{} 0 obj", i + 1).as_bytes()), "object {}", i + 1);
        }
        // Stream length matches its content.
        let s = find(
            b"stream
",
        ) + 7;
        let e = find(
            b"
endstream",
        );
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains(&format!("/Length {}", e - s)));
        assert!(text.contains("/GS0 gs"));
        assert!(text.contains("1190.551 841.89"));
        // Parentheses are escaped; the em dash is WinAnsi 0x97.
        assert!(pdf.windows(2).any(|w| w == b"\\("));
        assert!(pdf.contains(&0x97));
    }

    #[test]
    fn glyphs_come_from_the_first_font_that_has_them() {
        use skrifa::MetadataProvider;
        let inter = skrifa::FontRef::new(INTER).unwrap();
        let maps = [inter.charmap()];
        assert_eq!(pick_glyph(&maps, 'A').0, 0);
        // A character no font has: the first font's box.
        assert_eq!(pick_glyph(&maps, '\u{4E2D}'), (0, skrifa::GlyphId::NOTDEF));
        // With the system's CJK font (when there is one), ideographs come from it.
        if let Some(cjk) = crate::fonts::cjk().first().and_then(|f| f.font_ref()) {
            let maps = [inter.charmap(), cjk.charmap()];
            assert_eq!(pick_glyph(&maps, 'A').0, 0);
            let (font, glyph) = pick_glyph(&maps, '\u{4E2D}');
            assert_eq!(font, 1);
            assert_ne!(glyph, skrifa::GlyphId::NOTDEF);
        }
    }

    #[test]
    fn png_draws_text_as_glyph_outlines() {
        let mut d = Drawing2D::default();
        d.text(DVec2::new(4.0, 4.0), "Sala 1", 5.0);
        let font = skrifa::FontRef::new(INTER).unwrap();
        let svg = svg(&d, DVec2::new(40.0, 12.0), &[font]);
        assert!(svg.contains("<path d=\"M") && !svg.contains("<text"), "{svg}");
        // 40 x 12 mm at 254 dpi: 400 x 120 pixels.
        let png = to_png(&d, DVec2::new(40.0, 12.0), 254.0).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let be = |i: usize| u32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]);
        assert_eq!((be(16), be(20)), (400, 120));
        assert!(to_png(&d, DVec2::new(40.0, 12.0), 1e6).is_err(), "too many pixels");
        // A view at 1:100 lands on paper in millimeters, with the margin.
        let mut v = Drawing2D::default();
        v.line(DVec2::ZERO, DVec2::new(10.0, 5.0), crate::LineStyle::Cut, None);
        let (_, paper) = view_on_paper(&v, 100, 5.0);
        assert!((paper - DVec2::new(110.0, 60.0)).length() < 1e-9, "{paper}");
    }
    /// The data of the stream of object `number` (as stored, not decoded).
    fn pdf_stream(pdf: &[u8], number: &str) -> Vec<u8> {
        let find = |from: usize, needle: &[u8]| {
            from + pdf[from..].windows(needle.len()).position(|w| w == needle).unwrap() + needle.len()
        };
        let head = find(0, format!("\n{number} 0 obj\n<< /Length ").as_bytes());
        let end = pdf[head..].iter().position(|b| !b.is_ascii_digit()).unwrap() + head;
        let length: usize = std::str::from_utf8(&pdf[head..end]).unwrap().parse().unwrap();
        let start = find(head, b"stream\n");
        pdf[start..start + length].to_vec()
    }

    /// The number of the object `key` refers to in the dictionary of object `number`.
    fn pdf_reference(pdf: &[u8], number: &str, key: &str) -> String {
        let text = String::from_utf8_lossy(pdf);
        let object = text.split_once(&format!("\n{number} 0 obj\n")).unwrap().1;
        let dictionary = object.split_once("\nendobj").unwrap().0;
        dictionary.split_once(&format!("{key} ")).unwrap().1.split(' ').next().unwrap().to_string()
    }

    /// The objects of the page's fonts, by resource name (`F1`, `F2`...).
    fn pdf_fonts(pdf: &[u8]) -> Vec<(String, String)> {
        let text = String::from_utf8_lossy(pdf);
        let fonts = text.split_once("/Font << ").unwrap().1.split_once(" >>").unwrap().0;
        let words: Vec<&str> = fonts.split(' ').collect();
        words.chunks(4).map(|w| (w[0].trim_start_matches('/').to_string(), w[1].to_string())).collect()
    }

    /// The ToUnicode map of the composite font `object`: code to text.
    fn pdf_to_unicode(pdf: &[u8], object: &str) -> std::collections::HashMap<String, String> {
        let cmap = pdf_stream(pdf, &pdf_reference(pdf, object, "/ToUnicode"));
        let mut unicode = std::collections::HashMap::new();
        let mut in_map = false;
        for line in String::from_utf8(cmap).unwrap().lines() {
            match line {
                l if l.ends_with("beginbfchar") => in_map = true,
                "endbfchar" => in_map = false,
                l if in_map => {
                    let (code, value) = l.split_once(' ').unwrap();
                    let units: Vec<u16> = value
                        .trim_matches(['<', '>'])
                        .as_bytes()
                        .chunks(4)
                        .map(|c| u16::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
                        .collect();
                    unicode.insert(code.trim_matches(['<', '>']).to_string(), String::from_utf16(&units).unwrap());
                }
                _ => {}
            }
        }
        unicode
    }

    /// The runs of each text object: font resource name and string (a
    /// Helvetica string unescaped, or the hex codes of a composite font).
    fn pdf_runs(pdf: &[u8]) -> Vec<Vec<(String, String)>> {
        let text = String::from_utf8_lossy(pdf);
        let mut out = Vec::new();
        for line in text.lines().filter(|l| l.starts_with("BT ") && l.ends_with(" Tj ET")) {
            let mut runs = Vec::new();
            let mut font = String::new();
            for piece in line.trim_end_matches("ET").split(" Tj ").filter(|p| !p.trim().is_empty()) {
                if let Some((before, after)) = piece.split_once(" Tf ") {
                    font = before.rsplit_once('/').unwrap().1.split(' ').next().unwrap().to_string();
                    let string = after.split_once(" Tm ").map_or(after, |(_, s)| s);
                    runs.push((font.clone(), string.to_string()));
                } else {
                    runs.push((font.clone(), piece.to_string()));
                }
            }
            out.push(runs);
        }
        out
    }

    /// The text a PDF reader extracts from each text object: Helvetica strings
    /// as written, composite font strings decoded through their ToUnicode maps.
    fn pdf_texts(pdf: &[u8]) -> Vec<String> {
        let fonts: std::collections::HashMap<String, String> = pdf_fonts(pdf).into_iter().collect();
        let mut out = Vec::new();
        for runs in pdf_runs(pdf) {
            let mut line = String::new();
            for (font, string) in runs {
                if let Some(hex) = string.strip_prefix('<') {
                    let unicode = pdf_to_unicode(pdf, &fonts[&font]);
                    let hex = hex.trim_end_matches('>');
                    line.extend((0..hex.len() / 4).map(|i| unicode[&hex[4 * i..4 * i + 4]].as_str()));
                } else {
                    line.push_str(&string[1..string.len() - 1].replace("\\(", "(").replace("\\)", ")"));
                }
            }
            out.push(line);
        }
        out
    }

    /// The glyph ids the first text object sets in the composite font `font`
    /// (through its CID to glyph map), and that font's embedded file, decoded.
    fn pdf_glyphs(pdf: &[u8], font: &str) -> (Vec<u32>, Vec<u8>) {
        let fonts: std::collections::HashMap<String, String> = pdf_fonts(pdf).into_iter().collect();
        let cid_font = pdf_reference(pdf, &fonts[font], "/DescendantFonts").trim_start_matches('[').to_string();
        let map = pdf_stream(pdf, &pdf_reference(pdf, &cid_font, "/CIDToGIDMap"));
        let descriptor = pdf_reference(pdf, &cid_font, "/FontDescriptor");
        let file = pdf_stream(pdf, &pdf_reference(pdf, &descriptor, "/FontFile2"));
        let file = miniz_oxide::inflate::decompress_to_vec_zlib(&file).unwrap();
        let runs = pdf_runs(pdf).into_iter().find(|runs| runs.iter().any(|(f, _)| f == font)).unwrap();
        let mut glyphs = Vec::new();
        for (_, string) in runs.iter().filter(|(f, _)| f == font) {
            let hex = string.trim_matches(['<', '>']);
            for i in 0..hex.len() / 4 {
                let cid = usize::from_str_radix(&hex[4 * i..4 * i + 4], 16).unwrap();
                glyphs.push(u32::from(u16::from_be_bytes([map[2 * cid], map[2 * cid + 1]])));
            }
        }
        (glyphs, file)
    }

    /// Issue #641: marks that stack on a letter (a Thai tone mark over an upper
    /// vowel; here two combining accents, which Inter has) were all drawn at
    /// the height the font gives a lone mark, on top of each other. Their run
    /// is shaped: each glyph is moved to where the font's layout puts it, the
    /// second mark raised above the first, and the run still reads as typed.
    #[test]
    fn pdf_stacks_combining_marks() {
        let label = "x\u{0302}\u{0301}";
        let mut d = Drawing2D::default();
        d.text_at(DVec2::new(10.0, 20.0), label, 10.0, Anchor::LeftBottom, 0.0);
        d.text_at(DVec2::new(10.0, 40.0), "Room № 3", 10.0, Anchor::LeftBottom, 0.0);
        let pdf = to_pdf(&d, DVec2::new(100.0, 100.0));
        let text = String::from_utf8_lossy(&pdf);
        let line = text.lines().find(|l| l.contains("BDC")).expect("a shaped run");
        // The run is a span that reads as the text typed.
        assert!(line.contains("/Span << /ActualText <FEFF007803020301> >> BDC ["), "{line}");
        assert!(line.trim_end().ends_with("0 Ts EMC ET"), "{line}");
        // One glyph per character, shown one by one; the last mark is raised above the first.
        let shown = line.split_once("BDC").unwrap().1;
        assert_eq!(shown.matches('<').count(), 3, "{line}");
        let rises: Vec<f64> =
            shown.split(" Ts").filter_map(|before| before.rsplit(' ').next().and_then(|n| n.parse().ok())).collect();
        let top = rises.iter().copied().fold(0.0, f64::max);
        assert!(top > 0.5 && top < 5.0, "millimeters at a 10 mm text height: {rises:?} in {line}");
        assert_eq!(rises.last(), Some(&0.0), "{line}");
        // Each code still maps to its character for readers that ignore the span.
        let fonts: std::collections::HashMap<String, String> = pdf_fonts(&pdf).into_iter().collect();
        let unicode = pdf_to_unicode(&pdf, &fonts["F2"]);
        for c in ["x", "\u{0302}", "\u{0301}"] {
            assert!(unicode.values().any(|v| v == c), "{c:?} in {unicode:?}");
        }
        // Text without such marks is written as before: a string shown at once.
        assert_eq!(pdf_texts(&pdf), ["Room № 3"]);
        // The outlines of the SVG (and so the PNG) stack the marks too: with the second
        // mark the text reaches higher up the page than with the first alone.
        let font = skrifa::FontRef::new(INTER).unwrap();
        let shapers = crate::shaping::Shapers::default();
        let top_of = |text: &str| -> f64 {
            let d = glyph_path(
                std::slice::from_ref(&font),
                &shapers,
                text,
                (DVec2::ZERO, 10.0, anchor_offsets(Anchor::LeftBottom), 0.0),
                &|p| DVec2::new(p.x, 50.0 - p.y),
                PathFormat::Svg,
            );
            let numbers: Vec<f64> = d
                .split(|c: char| c.is_ascii_alphabetic() || c.is_whitespace() || c == ',')
                .filter_map(|n| n.parse::<f64>().ok())
                .collect();
            // Coordinates come in pairs; SVG's y runs down.
            numbers.chunks(2).filter_map(|xy| xy.get(1).copied()).fold(f64::INFINITY, f64::min)
        };
        let (stacked, one) = (top_of(label), top_of("x\u{0302}"));
        assert!(stacked < one - 0.5, "{stacked} {one}");
    }

    /// Cyrillic text is drawn with the embedded Inter whatever the interface
    /// language, so it can be read and copied instead of turning into `?`.
    #[test]
    fn pdf_keeps_cyrillic_text() {
        for label in ["Гостиная 101 (м²)", "Площа (м²): ґанок, їдальня, Євро", "Room № 3 — Обʼєм (м³) · п’ять…"]
        {
            let mut d = Drawing2D::default();
            d.text_at(DVec2::new(10.0, 10.0), "Room", 3.0, Anchor::Center, 0.0);
            d.text_at(DVec2::new(10.0, 20.0), label, 3.0, Anchor::Center, 0.0);
            let pdf = to_pdf(&d, DVec2::new(100.0, 100.0));
            assert_eq!(pdf_texts(&pdf), ["Room", label]);
            let text = String::from_utf8_lossy(&pdf);
            assert!(
                text.contains("/F1 5 0 R /F2 ") && text.contains("+Inter-Regular /Encoding /Identity-H"),
                "{label}"
            );
            assert!(text.contains("BT 0.078 g /F1 3 Tf"), "Latin text keeps Helvetica");
        }
    }

    /// Issue #602: Romanian ă, ș, ț (outside WinAnsi) came out as `?`. They are
    /// set in the embedded font: Identity-H codes whose ToUnicode entries give
    /// back the letters, and whose glyphs are Inter's.
    #[test]
    fn pdf_keeps_romanian_text() {
        use skrifa::MetadataProvider;
        let label = "Bucătărie șț ĂȘȚ";
        let mut drawing = Drawing2D::default();
        drawing.text(DVec2::new(10.0, 10.0), label, 3.0);
        let pdf = to_pdf(&drawing, DVec2::splat(100.0));
        assert_eq!(pdf_texts(&pdf), [label]);
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Encoding /Identity-H") && text.contains("/CIDToGIDMap "));
        assert!(!text.lines().any(|l| l.starts_with("BT ") && l.contains('?')), "no `?` substitute");
        for c in ['ă', 'ș', 'ț', 'Ă', 'Ș', 'Ț'] {
            assert!(text.contains(&format!("> <{:04X}>\n", c as u32)), "ToUnicode maps a code to {c}");
        }
        let inter = skrifa::FontRef::new(INTER).unwrap();
        let (glyphs, file) = pdf_glyphs(&pdf, "F2");
        assert_eq!(glyphs.len(), label.chars().count());
        for (c, glyph) in label.chars().zip(&glyphs) {
            assert_eq!(Some(*glyph), inter.charmap().map(c).map(|g| g.to_u32()), "{c}");
        }
        // The embedded subset draws them.
        let subset = skrifa::FontRef::new(&file).unwrap();
        for (c, glyph) in label.chars().zip(&glyphs) {
            assert_eq!(draws(&subset, skrifa::GlyphId::new(*glyph)), c != ' ', "{c}");
        }
    }

    /// A drawing with `text` in `font`, 10 mm high, at the middle of a 100 mm page.
    fn chosen(text: &str, font: &cc_core::TextFont, anchor: Anchor) -> Drawing2D {
        let mut d = Drawing2D::default();
        d.styled_text(DVec2::new(50.0, 50.0), text, 10.0, (anchor, 0.0), None, (None, font));
        d
    }

    /// The smallest and largest coordinates of the outlines of an SVG.
    fn outline_box(svg: &str) -> (DVec2, DVec2) {
        let d = svg.split("<path d=\"").nth(1).unwrap().split('"').next().unwrap();
        let n: Vec<f64> =
            d.split(|c: char| c.is_ascii_alphabetic() || c == ' ').filter_map(|v| v.parse().ok()).collect();
        n.chunks(2).fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(DVec2::new(p[0], p[1])), hi.max(DVec2::new(p[0], p[1])))
        })
    }

    /// Text in a chosen font is written in it: embedded as a subset by PDF
    /// (found and copied as typed), as outlines by SVG.
    #[test]
    fn a_chosen_font_is_embedded_and_outlined() {
        let paper = DVec2::splat(100.0);
        let serif = cc_core::TextFont { bold: true, ..cc_core::TextFont::of("Source Serif 4") };
        let drawing = chosen("Ground floor", &serif, Anchor::Center);
        let pdf = to_pdf(&drawing, paper);
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/C0F2 10 Tf") && text.contains("+SourceSerif4-Bold"), "{text}");
        assert!(!text.contains("/F1 10 Tf"), "nothing is left in Helvetica");
        assert!(text.contains("> <0047>\n"), "the G reads as typed");
        let file = crate::text_fonts::face(&serif).unwrap().data.len();
        assert!(pdf.len() < file / 8, "{} bytes for a font of {file}", pdf.len());
        let svg = to_svg(&drawing, paper);
        assert!(svg.contains("<path d=") && !svg.contains("<text"));
        // Centered across and up.
        let (lo, hi) = outline_box(&svg);
        assert!(((lo.x + hi.x) / 2.0 - 50.0).abs() < 0.6 && ((lo.y + hi.y) / 2.0 - 50.0).abs() < 1.2, "{lo} {hi}");
        let width = crate::text_fonts::width("Ground floor", 10.0, &serif);
        assert!((hi.x - lo.x - width).abs() < 1.5, "{lo} {hi} {width}");
        assert!(to_png(&drawing, paper, 50.0).is_ok());
        // The right end of the text is at its point.
        let (_, hi) = outline_box(&to_svg(&chosen("Hall", &serif, Anchor::RightBottom), paper));
        assert!((hi.x - 50.0).abs() < 1.0 && hi.y < 50.0, "{hi}");
    }

    /// Two chosen fonts and the default one in one PDF keep apart.
    #[test]
    fn fonts_of_a_pdf_keep_apart() {
        let mut d = chosen("One", &cc_core::TextFont::of("Inter"), Anchor::Center);
        d.prims.extend(chosen("Two", &cc_core::TextFont::of("IBM Plex Mono"), Anchor::Center).prims);
        d.text(DVec2::new(10.0, 10.0), "Plain", 3.0);
        d.text(DVec2::new(10.0, 20.0), "Δ", 3.0);
        let pdf = to_pdf(&d, DVec2::splat(100.0));
        let text = String::from_utf8_lossy(&pdf);
        for font in ["/C0F2 10 Tf", "/C1F2 10 Tf", "/F1 3 Tf", "/F2 3 Tf", "+IBMPlexMono"] {
            assert!(text.contains(font), "{font} in {text}");
        }
        for resource in [" /F2 ", " /C0F2 ", " /C1F2 "] {
            let object = text.split(resource).nth(1).and_then(|s| s.split(' ').next()).unwrap();
            assert!(text.contains(&format!("\n{object} 0 obj\n<< /Type /Font /Subtype /Type0")), "{resource}{object}");
        }
    }

    /// A letter the chosen font lacks comes from Inter; a font this
    /// computer lacks is Inter throughout.
    #[test]
    fn missing_letters_and_fonts_are_inter() {
        let paper = DVec2::splat(100.0);
        let pdf = to_pdf(&chosen("a№", &cc_core::TextFont::of("Architects Daughter"), Anchor::Center), paper);
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/C0F2 ") && text.contains("/C0F3 ") && text.contains("+Inter"), "{text}");
        let gone = chosen("Hall", &cc_core::TextFont::of("No Such Font"), Anchor::Center);
        assert_eq!(
            to_svg(&gone, paper),
            to_svg(&chosen("Hall", &cc_core::TextFont::of("Inter"), Anchor::Center), paper)
        );
        assert!(pdf_refused_fonts(&gone).is_empty());
    }

    /// The license bits of a font (OS/2 `fsType`) decide what a PDF does.
    #[test]
    fn embedding_follows_the_license() {
        let data = std::fs::read("../../assets/fonts/Inter-Regular.ttf").unwrap();
        let with = |fs_type: u16| {
            let mut data = data.clone();
            let at = data.windows(4).position(|w| w == b"OS/2").unwrap();
            let table = u32::from_be_bytes(data[at + 8..at + 12].try_into().unwrap()) as usize;
            data[table + 8..table + 10].copy_from_slice(&fs_type.to_be_bytes());
            allows_embedding(&skrifa::FontRef::new(&data).unwrap())
        };
        assert!(with(0) && with(4) && with(8), "installable, preview and print, editable");
        assert!(!with(2) && !with(0x100) && !with(0x200), "restricted, no subsets, bitmaps only");
    }

    /// Outlines are written in PDF's own path operators.
    #[test]
    fn pdf_outlines_have_cubic_curves() {
        let font = skrifa::FontRef::new(INTER).unwrap();
        let place = (DVec2::ZERO, 10.0, (0.0, 0.0), 0.0);
        let path = glyph_path(&[font], &Default::default(), "So", place, &|p| p, PathFormat::Pdf);
        assert!(path.contains(" m ") && path.contains(" c ") && path.ends_with("h "), "{path}");
        assert!(!path.contains(|c: char| c.is_ascii_uppercase()), "{path}");
    }

    /// Whether glyph `glyph` of `font` has an outline.
    fn draws(font: &skrifa::FontRef, glyph: skrifa::GlyphId) -> bool {
        use skrifa::MetadataProvider;
        use skrifa::instance::{LocationRef, Size};
        let mut path = String::new();
        let at = |x: f32, y: f32| DVec2::new(x as f64, y as f64);
        let mut pen = GlyphPen { d: &mut path, at: &at, format: PathFormat::Svg, last: (0.0, 0.0) };
        let outline = font.outline_glyphs().get(glyph).unwrap();
        outline
            .draw(skrifa::outline::DrawSettings::unhinted(Size::new(1000.0), LocationRef::default()), &mut pen)
            .unwrap();
        !path.is_empty()
    }

    /// The number of glyphs of `font`.
    fn glyph_count(font: &skrifa::FontRef) -> u16 {
        let maxp = font.table_data(skrifa::Tag::new(b"maxp")).unwrap();
        u16::from_be_bytes([maxp.as_bytes()[4], maxp.as_bytes()[5]])
    }

    /// The embedded font holds only the outlines of the glyphs used (and
    /// keeps every glyph id), so a label costs a few kilobytes, not Inter's
    /// 400 KB.
    #[test]
    fn pdf_embeds_a_subset_of_inter() {
        use skrifa::MetadataProvider;
        let mut drawing = Drawing2D::default();
        drawing.text(DVec2::new(10.0, 10.0), "Bucătărie", 3.0);
        // Ǻ is a composite glyph: its components come along.
        drawing.text(DVec2::new(10.0, 20.0), "Ǻ ș", 3.0);
        let pdf = to_pdf(&drawing, DVec2::splat(100.0));
        assert!(pdf.len() < 40_000, "{} bytes", pdf.len());
        let (_, file) = pdf_glyphs(&pdf, "F2");
        let subset = skrifa::FontRef::new(&file).unwrap();
        let inter = skrifa::FontRef::new(INTER).unwrap();
        assert_eq!(glyph_count(&subset), glyph_count(&inter));
        let drawn = |c: char| draws(&subset, inter.charmap().map(c).unwrap());
        assert!("Bucătărieș".chars().all(drawn) && drawn('Ǻ'));
        assert!(!drawn('Ж') && !drawn('Z'), "glyphs not used are left out");
        // The file checks out: its checksum adjustment makes the whole sum the magic number.
        assert_eq!(table_checksum(&file), 0xB1B0_AFBA);
    }

    /// Characters Inter lacks (ideographs) come from the system's CJK font
    /// when it has TrueType outlines and allows embedding, as a second font
    /// in the same line; otherwise they keep the `?` of old.
    #[test]
    fn pdf_embeds_cjk_from_a_system_font() {
        use skrifa::MetadataProvider;
        let label = "Sala 中文";
        let mut drawing = Drawing2D::default();
        drawing.text(DVec2::new(10.0, 10.0), label, 3.0);
        let pdf = to_pdf(&drawing, DVec2::splat(100.0));
        let font = crate::fonts::fallbacks()
            .filter_map(|f| f.font_ref())
            .filter(embeddable)
            .position(|f| f.charmap().map('中').is_some());
        let Some(face) = font else {
            assert_eq!(pdf_texts(&pdf), ["Sala ??"]);
            return;
        };
        assert_eq!(pdf_texts(&pdf), [label]);
        let resource = format!("F{}", face + 3);
        let runs: Vec<String> = pdf_runs(&pdf)[0].iter().map(|(font, _)| font.clone()).collect();
        assert_eq!(runs, ["F2".to_string(), resource.clone()]);
        let (glyphs, file) = pdf_glyphs(&pdf, &resource);
        assert_eq!(glyphs.len(), 2);
        assert!(file.len() < 2_000_000, "a subset, {} bytes", file.len());
    }

    #[test]
    fn pdf_keeps_greek_text_and_symbols() {
        let labels = ["ΔU (%)", "№ 177", "Δοκιμή Αθήνα"];
        let exported = labels.map(|label| {
            let mut drawing = Drawing2D::default();
            drawing.text(DVec2::new(10.0, 10.0), label, 3.0);
            pdf_texts(&to_pdf(&drawing, DVec2::splat(100.0)))
        });
        assert_eq!(exported, labels.map(|label| vec![label]));
    }

    /// WinAnsi characters without a byte in the writer's table came out as `?`;
    /// each one alone now selects Inter.
    #[test]
    fn pdf_keeps_unmapped_win_ansi_symbols() {
        for c in "ƒ†‡ˆ‰Š‹ŒŽ˜™š›œžŸ".chars() {
            let label = format!("Brand{c}");
            let mut drawing = Drawing2D::default();
            drawing.text(DVec2::new(10.0, 10.0), label.clone(), 3.0);
            assert_eq!(pdf_texts(&to_pdf(&drawing, DVec2::splat(100.0))), [label], "{c}");
        }
    }

    #[test]
    fn pdf_keeps_legacy_fallbacks() {
        // No fallback font has emoji; ideographs: `pdf_embeds_cjk_from_a_system_font`.
        for (label, fallback) in [("A😀?", "A??"), ("\u{10FFFD}", "?")] {
            let mut drawing = Drawing2D::default();
            drawing.text(DVec2::new(10.0, 10.0), label, 3.0);
            let mut expected = Drawing2D::default();
            expected.text(DVec2::new(10.0, 10.0), fallback, 3.0);
            let paper = DVec2::splat(100.0);
            assert!(to_pdf(&drawing, paper) == to_pdf(&expected, paper), "{label}");
        }
    }

    #[test]
    fn wide_greek_text_fits_pdf_paper() {
        let mut drawing = Drawing2D::default();
        drawing.text(DVec2::ZERO, "Δ".repeat(50), 3.0);
        let (_, svg_paper) = view_on_paper(&drawing, 1, 5.0);
        let (_, pdf_paper) = view_on_pdf_paper(&drawing, 1, 5.0);
        assert!(pdf_paper.x > svg_paper.x, "SVG {svg_paper}, PDF {pdf_paper}");
    }

    /// Each code of an Inter string selects its character's glyph and advance.
    #[test]
    fn pdf_codes_select_inter_glyphs_and_widths() {
        use skrifa::MetadataProvider;
        use skrifa::instance::{LocationRef, Size};
        let label = "Обʼєм п’ять ΔU";
        let mut drawing = Drawing2D::default();
        drawing.text(DVec2::new(10.0, 10.0), label, 3.0);
        let pdf = to_pdf(&drawing, DVec2::splat(100.0));
        let text = String::from_utf8_lossy(&pdf);
        let after = |key: &str| text.split_once(key).unwrap().1;
        let map_object = after("/CIDToGIDMap ").split(' ').next().unwrap();
        let widths: Vec<&str> = after("/W [1 [").split("]]").next().unwrap().split(' ').collect();
        let find = |from: usize, needle: &[u8]| {
            from + pdf[from..].windows(needle.len()).position(|w| w == needle).unwrap() + needle.len()
        };
        let head = find(0, format!("\n{map_object} 0 obj\n<< /Length ").as_bytes());
        let length: usize = std::str::from_utf8(&pdf[head..find(head, b" ") - 1]).unwrap().parse().unwrap();
        let start = find(head, b"stream\n");
        let map = &pdf[start..start + length];
        let line = text.lines().find(|l| l.starts_with("BT ") && l.contains("/F2 ")).unwrap();
        let hex = line.split_once('<').unwrap().1.split_once('>').unwrap().0;
        let font = skrifa::FontRef::new(INTER).unwrap();
        let advances = font.glyph_metrics(Size::new(1000.0), LocationRef::default());
        assert_eq!(hex.len(), 4 * label.chars().count());
        for (i, c) in label.chars().enumerate() {
            let cid = usize::from_str_radix(&hex[4 * i..4 * i + 4], 16).unwrap();
            let glyph = font.charmap().map(c).unwrap();
            assert_eq!(u32::from(u16::from_be_bytes([map[2 * cid], map[2 * cid + 1]])), glyph.to_u32(), "{c}");
            assert_eq!(widths[cid - 1], num(advances.advance_width(glyph).unwrap() as f64), "{c}");
        }
    }

    /// Wide Inter text aligned on its right or center stays on the PDF page.
    #[test]
    fn aligned_wide_text_stays_on_pdf_paper() {
        let label = "Ш".repeat(50);
        let width = PdfUnicodeFont::new().unwrap().encode(&label, 3.0).1 * 3.0;
        for anchor in [Anchor::RightBottom, Anchor::CenterBottom] {
            let mut drawing = Drawing2D::default();
            drawing.text_at(DVec2::ZERO, label.clone(), 3.0, anchor, 0.0);
            let (laid, paper) = view_on_pdf_paper(&drawing, 1, 5.0);
            let Prim::Text { pos, .. } = &laid.prims[0] else { panic!("text expected") };
            let left = pos.x - width * anchor_offsets(anchor).1;
            assert!(left >= 0.0 && left + width <= paper.x, "{left} + {width} on {}", paper.x);
        }
    }

    /// Blank text is not drawn, so it does not widen the PDF page either.
    #[test]
    fn blank_text_keeps_pdf_paper() {
        let mut drawing = Drawing2D::default();
        drawing.text(DVec2::ZERO, "\u{2009}\u{2003}", 3.0);
        let (_, svg_paper) = view_on_paper(&drawing, 1, 5.0);
        let (_, pdf_paper) = view_on_pdf_paper(&drawing, 1, 5.0);
        assert_eq!(pdf_paper, svg_paper);
    }

    /// A drawing with WinAnsi text uses only the standard Helvetica font.
    #[test]
    fn pdf_with_win_ansi_text_embeds_no_font() {
        let pdf = to_pdf(&sample(), DVec2::new(420.0, 297.0));
        let text = String::from_utf8_lossy(&pdf);
        assert!(!text.contains("/F2") && !text.contains("Inter") && !text.contains("FontFile2"));
        assert_eq!(text.matches(" 0 obj").count(), 6, "catalog, pages, page, contents, Helvetica, info");
        assert_eq!(pdf_texts(&pdf).len(), 1);
    }

    /// The smallest and largest coordinates of the outlines of an SVG.
    fn outline_box(svg: &str) -> (DVec2, DVec2) {
        let d = svg.split("<path d=\"").nth(1).unwrap().split('"').next().unwrap();
        let n: Vec<f64> =
            d.split(|c: char| c.is_ascii_alphabetic() || c == ' ').filter_map(|v| v.parse().ok()).collect();
        n.chunks(2).fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(DVec2::new(p[0], p[1])), hi.max(DVec2::new(p[0], p[1])))
        })
    }

    /// Text in the default font stands where the views show it: over its
    /// point, or centered on it, in the PDF, the SVG and the PNG's outlines.
    #[test]
    fn default_text_stands_on_its_point() {
        let paper = DVec2::splat(100.0);
        let inter = skrifa::FontRef::new(INTER).unwrap();
        for (anchor, baseline, side) in [
            (Anchor::LeftBottom, 52.8, "start"),
            (Anchor::CenterBottom, 52.8, "middle"),
            (Anchor::RightBottom, 52.8, "end"),
            (Anchor::Center, 46.5, "middle"),
        ] {
            let mut d = Drawing2D::default();
            d.text_at(DVec2::splat(50.0), "HALL", 10.0, anchor, 0.0);
            // SVG's y runs down the page, PDF's up.
            let svg = to_svg(&d, paper);
            let at = format!(r#"y="{}""#, num(100.0 - baseline));
            assert!(svg.contains(&at) && svg.contains(&format!(r#"text-anchor="{side}""#)), "{anchor:?}: {svg}");
            let pdf = to_pdf(&d, paper);
            let pdf = String::from_utf8_lossy(&pdf);
            assert!(pdf.contains(&format!(" {} Tm ", num(baseline))), "{anchor:?}: {pdf}");
            let (lo, hi) = outline_box(&super::svg(&d, paper, std::slice::from_ref(&inter)));
            assert!((hi.y - (100.0 - baseline)).abs() < 0.2, "{anchor:?}: {lo} {hi}");
            if anchor == Anchor::Center {
                assert!(((lo.y + hi.y) / 2.0 - 50.0).abs() < 0.3, "{lo} {hi}");
            }
        }
    }
}
