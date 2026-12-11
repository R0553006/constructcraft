//! Survey bearings: directions in plan given as an angle from north.
//!
//! A bearing is written either as a **quadrant bearing**, an angle of 0° to
//! 90° from north or south towards east or west (`N 45°30'00" E`,
//! `S 12°15'30" W`), or as an **azimuth**, an angle of 0° to 360° measured
//! clockwise from north (`45.5`, `225°30'`). Angles are degrees, minutes and
//! seconds (`45°30'15"`, `45 30 15`, `45d30m15s`) or decimal degrees
//! (`45.5`, `45,5`).
//!
//! Inside this module a direction is always an azimuth in degrees,
//! clockwise from north, in `[0, 360)`. Which north that is (true north, or
//! the project's north) is up to the caller.

use std::fmt;

/// Seconds of arc in a full turn.
const TURN_SECONDS: i64 = 360 * 3600;
/// Seconds of arc in a quarter turn.
const QUARTER_SECONDS: i64 = 90 * 3600;
/// Longest text read as a bearing (a guard against crafted input).
const MAX_TEXT: usize = 64;

/// Why a text is not a bearing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BearingError {
    /// Nothing written.
    Empty,
    /// Characters that make no angle, or numbers out of place.
    Syntax,
    /// An angle out of range: more than 90° in a quadrant bearing, 360° or
    /// more in an azimuth, 60 or more minutes or seconds.
    Range,
}

impl fmt::Display for BearingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BearingError::Empty => "no bearing given",
            BearingError::Syntax => "not a bearing (write N 45°30'00\" E, or an azimuth in degrees such as 45.5)",
            BearingError::Range => "angle out of range (0° to 90° in a quadrant bearing, 0° to 360° in an azimuth)",
        })
    }
}

impl std::error::Error for BearingError {}

/// An azimuth brought into `[0, 360)`; `None` when it is not finite.
pub fn normalize(azimuth: f64) -> Option<f64> {
    if !azimuth.is_finite() {
        return None;
    }
    let a = azimuth.rem_euclid(360.0);
    // rem_euclid can round up to 360 itself for tiny negative values.
    Some(if a >= 360.0 { 0.0 } else { a })
}

/// Reads a quadrant bearing (`N 45°30'00" E`) or an azimuth (`45.5`,
/// `225°30'`) as an azimuth in degrees, clockwise from north, in `[0, 360)`.
pub fn parse(text: &str) -> Result<f64, BearingError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(BearingError::Empty);
    }
    if text.chars().count() > MAX_TEXT {
        return Err(BearingError::Syntax);
    }
    let first = text.chars().next().map(|c| c.to_ascii_uppercase());
    let last = text.chars().next_back().map(|c| c.to_ascii_uppercase());
    match (first, last) {
        (Some(ns @ ('N' | 'S')), Some(ew @ ('E' | 'W'))) => {
            let inner = &text[1..text.len() - 1];
            let angle = parse_angle(inner)?;
            if angle > 90.0 + 1e-12 {
                return Err(BearingError::Range);
            }
            let angle = angle.min(90.0);
            let azimuth = match (ns, ew) {
                ('N', 'E') => angle,
                ('S', 'E') => 180.0 - angle,
                ('S', _) => 180.0 + angle,
                _ => 360.0 - angle,
            };
            normalize(azimuth).ok_or(BearingError::Syntax)
        }
        // A letter at one end only: half a quadrant bearing (an azimuth may
        // end with the mark of its last part, `30m`, `15s`).
        (Some(c), _) if c.is_ascii_alphabetic() => Err(BearingError::Syntax),
        (_, Some(c)) if c.is_ascii_alphabetic() && !matches!(c, 'D' | 'M' | 'S') => Err(BearingError::Syntax),
        _ => {
            // A minus sign turns counter-clockwise, as a negative number does (`-30` is 330°).
            let (sign, rest) = match text.strip_prefix('-') {
                Some(rest) => (-1.0, rest.trim_start()),
                None => (1.0, text),
            };
            let angle = parse_angle(rest)?;
            if angle > 360.0 + 1e-12 {
                return Err(BearingError::Range);
            }
            normalize(sign * angle).ok_or(BearingError::Syntax)
        }
    }
}

/// Which part of an angle a mark after a number names: degrees (0),
/// minutes (1) or seconds (2); `None` for a plain separator.
fn mark_part(c: char) -> Option<usize> {
    match c {
        '°' | 'º' | '˚' | 'd' | 'D' => Some(0),
        '\'' | '′' | '’' | 'm' | 'M' => Some(1),
        '"' | '″' | '”' | 's' | 'S' => Some(2),
        _ => None,
    }
}

/// Whether `c` separates the numbers of an angle without naming a part.
fn is_separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '-' | ':')
}

/// Reads degrees, minutes and seconds (`45°30'15"`, `45 30 15`, `45-30-15`)
/// or decimal degrees (`45.5`, `45,5`): one to three numbers, only the last
/// with a fraction, minutes and seconds under 60. A marked number is the
/// part its mark names (`30'` is half a degree, `45°15"` is 45°00'15"); an
/// unmarked one is the part after the previous number's.
fn parse_angle(text: &str) -> Result<f64, BearingError> {
    // Each number with the part its mark names, if any.
    let mut numbers: Vec<(String, Option<usize>)> = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() || c == '.' || c == ',' {
            current.push(if c == ',' { '.' } else { c });
            continue;
        }
        let part = mark_part(c);
        if part.is_none() && !is_separator(c) {
            return Err(BearingError::Syntax);
        }
        if !current.is_empty() {
            numbers.push((std::mem::take(&mut current), part));
        } else if part.is_some() || (c == '-' && numbers.is_empty()) {
            // A mark with no number before it (`d45`, `45°'`), or a sign:
            // an angle here is never negative.
            match numbers.last_mut() {
                Some((_, p @ None)) if part.is_some() => *p = part,
                _ => return Err(BearingError::Syntax),
            }
        }
    }
    if !current.is_empty() {
        numbers.push((current, None));
    }
    if numbers.is_empty() {
        return Err(BearingError::Empty);
    }
    if numbers.len() > 3 {
        return Err(BearingError::Syntax);
    }
    let mut parts = [0.0; 3];
    let mut next = 0;
    for (i, (n, mark)) in numbers.iter().enumerate() {
        let fraction = n.contains('.');
        // Only the last part may have a fraction (45°30.5' is fine, 45.5°30' is not).
        if fraction && i + 1 < numbers.len() {
            return Err(BearingError::Syntax);
        }
        if n.matches('.').count() > 1 || n.starts_with('.') && n.len() == 1 {
            return Err(BearingError::Syntax);
        }
        let v: f64 = n.parse().map_err(|_| BearingError::Syntax)?;
        if !v.is_finite() {
            return Err(BearingError::Syntax);
        }
        // Parts in order, each once: degrees, then minutes, then seconds.
        let part = mark.unwrap_or(next);
        let Some(slot) = parts.get_mut(part).filter(|_| part >= next) else {
            return Err(BearingError::Syntax);
        };
        *slot = v;
        next = part + 1;
    }
    let [degrees, minutes, seconds] = parts;
    if minutes >= 60.0 || seconds >= 60.0 {
        return Err(BearingError::Range);
    }
    Ok(degrees + minutes / 60.0 + seconds / 3600.0)
}

/// Whole seconds of arc of an azimuth, in `[0, 360 * 3600)`.
fn azimuth_seconds(azimuth: f64) -> i64 {
    let a = normalize(azimuth).unwrap_or(0.0);
    ((a * 3600.0).round() as i64).rem_euclid(TURN_SECONDS)
}

/// `D°MM'SS"` of a number of seconds of arc.
fn dms(seconds: i64) -> String {
    let (d, rest) = (seconds / 3600, seconds % 3600);
    format!("{d}°{:02}'{:02}\"", rest / 60, rest % 60)
}

/// An azimuth as a quadrant bearing to the nearest second: `N 45°30'00" E`.
/// Due north is `N 0°00'00" E`, due south `S 0°00'00" E`.
pub fn format_quadrant(azimuth: f64) -> String {
    let s = azimuth_seconds(azimuth);
    let half = 2 * QUARTER_SECONDS;
    let (ns, angle, ew) = if s <= QUARTER_SECONDS {
        ('N', s, 'E')
    } else if s <= half {
        ('S', half - s, 'E')
    } else if s <= 3 * QUARTER_SECONDS {
        ('S', s - half, 'W')
    } else {
        ('N', TURN_SECONDS - s, 'W')
    };
    format!("{ns} {} {ew}", dms(angle))
}

/// An azimuth in degrees, minutes and seconds to the nearest second: `225°30'00"`.
pub fn format_azimuth(azimuth: f64) -> String {
    dms(azimuth_seconds(azimuth))
}

/// The azimuth of the direction `d` in plan, clockwise from the north whose
/// direction is turned `north_deg` counter-clockwise from the plan's +Y;
/// `None` for a zero or non-finite direction.
pub fn azimuth_of(d: glam::DVec2, north_deg: f64) -> Option<f64> {
    if !d.is_finite() || d.length_squared() < 1e-24 || !north_deg.is_finite() {
        return None;
    }
    let (north, east) = axes(north_deg);
    normalize(d.dot(east).atan2(d.dot(north)).to_degrees())
}

/// The unit direction in plan of `azimuth`, clockwise from the north whose
/// direction is turned `north_deg` counter-clockwise from the plan's +Y.
pub fn direction(azimuth: f64, north_deg: f64) -> glam::DVec2 {
    let (north, east) = axes(north_deg);
    let a = azimuth.to_radians();
    north * a.cos() + east * a.sin()
}

/// The plan directions of north and east for a north turned `north_deg`
/// counter-clockwise from +Y.
fn axes(north_deg: f64) -> (glam::DVec2, glam::DVec2) {
    let t = north_deg.to_radians();
    let north = glam::DVec2::new(-t.sin(), t.cos());
    (north, glam::DVec2::new(north.y, -north.x))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec2;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn reads_quadrant_bearings_in_many_spellings() {
        for text in [
            "N 45°30'00\" E",
            "N45°30'00\"E",
            "n 45 30 00 e",
            "N45.5E",
            "N 45,5 E",
            "N 45d30m00s E",
            "N 45-30 E",
            "N 45º30′00″ E",
            "  N 45°30' E  ",
        ] {
            assert!(near(parse(text).unwrap(), 45.5), "{text}");
        }
        assert!(near(parse("S 45°30' E").unwrap(), 134.5));
        assert!(near(parse("S 45°30' W").unwrap(), 225.5));
        assert!(near(parse("N 45°30' W").unwrap(), 314.5));
        assert!(near(parse("N 0 E").unwrap(), 0.0));
        assert!(near(parse("N 0 W").unwrap(), 0.0));
        assert!(near(parse("S 90 W").unwrap(), 270.0));
        assert!(near(parse("N 12°34'56\" E").unwrap(), 12.0 + 34.0 / 60.0 + 56.0 / 3600.0));
    }

    #[test]
    fn reads_azimuths() {
        assert!(near(parse("45.5").unwrap(), 45.5));
        assert!(near(parse("225°30'").unwrap(), 225.5));
        assert!(near(parse("0").unwrap(), 0.0));
        assert!(near(parse("360").unwrap(), 0.0));
        assert!(near(parse("359 59 59").unwrap(), 359.0 + 59.0 / 60.0 + 59.0 / 3600.0));
        // A marked number is the part its mark names, wherever it stands.
        assert!(near(parse("45°15\"").unwrap(), 45.0 + 15.0 / 3600.0));
        assert!(near(parse("30'").unwrap(), 0.5));
        assert!(near(parse("45d15s").unwrap(), 45.0 + 15.0 / 3600.0));
        // A minus sign, like a negative number, turns the other way.
        assert!(near(parse("-30").unwrap(), 330.0));
        assert!(near(parse("- 30°30'").unwrap(), 329.5));
    }

    #[test]
    fn refuses_garbage_without_panicking() {
        for (text, error) in [
            ("", BearingError::Empty),
            ("   ", BearingError::Empty),
            ("NE", BearingError::Empty),
            ("N 91 E", BearingError::Range),
            ("N 45 60 E", BearingError::Range),
            ("N 45 30 60 E", BearingError::Range),
            ("361", BearingError::Range),
            ("N 45 E x", BearingError::Syntax),
            ("E 45 N", BearingError::Syntax),
            ("N 45", BearingError::Syntax),
            ("45 E", BearingError::Syntax),
            ("S 45", BearingError::Syntax),
            ("d45", BearingError::Syntax),
            ("N 45.5 30 E", BearingError::Syntax),
            ("1 2 3 4", BearingError::Syntax),
            ("4.5.6", BearingError::Syntax),
            ("abc", BearingError::Syntax),
            ("N . E", BearingError::Syntax),
            ("∞", BearingError::Syntax),
            ("N 45°30'00\" Ę", BearingError::Syntax),
            ("N 45 S 30 E", BearingError::Syntax),
            ("45\" 30'", BearingError::Syntax),
            ("45° 30°", BearingError::Syntax),
            ("N -45 E", BearingError::Syntax),
            ("--30", BearingError::Syntax),
        ] {
            assert_eq!(parse(text), Err(error), "{text}");
        }
        let long = "1".repeat(400);
        assert!(parse(&long).is_err());
        // Multi-byte characters at the ends are not sliced through.
        assert!(parse("Ñ 45 É").is_err());
        assert!(parse("°").is_err());
    }

    #[test]
    fn formats_quadrants_to_the_second() {
        assert_eq!(format_quadrant(45.5), "N 45°30'00\" E");
        assert_eq!(format_quadrant(134.5), "S 45°30'00\" E");
        assert_eq!(format_quadrant(225.5), "S 45°30'00\" W");
        assert_eq!(format_quadrant(314.5), "N 45°30'00\" W");
        assert_eq!(format_quadrant(0.0), "N 0°00'00\" E");
        assert_eq!(format_quadrant(90.0), "N 90°00'00\" E");
        assert_eq!(format_quadrant(180.0), "S 0°00'00\" E");
        assert_eq!(format_quadrant(270.0), "S 90°00'00\" W");
        // Rounding carries into minutes, degrees and around north.
        assert_eq!(format_quadrant(10.0 + 59.0 / 60.0 + 59.9 / 3600.0), "N 11°00'00\" E");
        assert_eq!(format_quadrant(359.99999), "N 0°00'00\" E");
        assert_eq!(format_quadrant(-30.0), "N 30°00'00\" W");
        assert_eq!(format_quadrant(f64::NAN), "N 0°00'00\" E");
        assert_eq!(format_azimuth(225.5), "225°30'00\"");
    }

    #[test]
    fn formatted_bearings_read_back() {
        for i in 0..3600 {
            let a = i as f64 * 0.1 + 0.0123;
            let s = format_quadrant(a);
            let back = parse(&s).unwrap();
            let diff = (back - a).rem_euclid(360.0);
            assert!(diff.min(360.0 - diff) <= 0.5 / 3600.0 + 1e-9, "{a} {s} {back}");
            let back = parse(&format_azimuth(a)).unwrap();
            let diff = (back - a).rem_euclid(360.0);
            assert!(diff.min(360.0 - diff) <= 0.5 / 3600.0 + 1e-9);
        }
    }

    #[test]
    fn directions_follow_true_north() {
        // North is +Y with no true north, east +X.
        assert!(direction(0.0, 0.0).distance(DVec2::Y) < 1e-12);
        assert!(direction(90.0, 0.0).distance(DVec2::X) < 1e-12);
        // True north turned 90° counter-clockwise: north is -X, east +Y.
        assert!(direction(0.0, 90.0).distance(-DVec2::X) < 1e-12);
        assert!(direction(90.0, 90.0).distance(DVec2::Y) < 1e-12);
        for north in [0.0, 17.5, -40.0, 200.0] {
            for az in [0.0, 33.3, 90.0, 181.0, 359.0] {
                assert!(near(azimuth_of(direction(az, north), north).unwrap(), az));
            }
        }
        assert_eq!(azimuth_of(DVec2::ZERO, 0.0), None);
        assert_eq!(azimuth_of(DVec2::new(f64::NAN, 1.0), 0.0), None);
    }
}
