//! How an elevation or a section shows each level: the level's line across
//! the view and its heads (a symbol with the level's name and elevation) at
//! the line's ends. Each view keeps its own [`LevelHead`] per level in
//! [`crate::View::level_heads`]; a level with none is drawn as by default,
//! with its head at the end (the right) of its line.

use crate::tag::TagSymbol;
use crate::view_mark::MarkText;
use crate::{ElementType, ElementTypeId, LevelId, TypeData, View, ViewKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Farthest a head's elbow moves it from its line, meters in the view.
pub const MAX_ELBOW: f64 = 1000.0;
/// Farthest a level's line end is kept from the origin of the view, meters.
pub const MAX_EXTENT: f64 = 1e5;
/// Largest level head symbol, paper millimeters.
pub const MAX_SYMBOL: f64 = 50.0;

/// Which ends of a level's line carry a head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LevelHeads {
    /// At the end (the right) only.
    #[default]
    End,
    /// At the start (the left) only.
    Start,
    /// At both ends.
    Both,
    /// None: the line alone.
    None,
}

impl LevelHeads {
    pub const ALL: [LevelHeads; 4] = [LevelHeads::End, LevelHeads::Start, LevelHeads::Both, LevelHeads::None];

    pub fn at_start(self) -> bool {
        matches!(self, LevelHeads::Start | LevelHeads::Both)
    }

    pub fn at_end(self) -> bool {
        matches!(self, LevelHeads::End | LevelHeads::Both)
    }

    /// The name commands read and write.
    pub fn code(self) -> &'static str {
        match self {
            LevelHeads::End => "end",
            LevelHeads::Start => "start",
            LevelHeads::Both => "both",
            LevelHeads::None => "none",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|h| h.code() == code)
    }

    /// Heads at the start, the end, both or neither.
    pub fn at(start: bool, end: bool) -> Self {
        match (start, end) {
            (false, true) => LevelHeads::End,
            (true, false) => LevelHeads::Start,
            (true, true) => LevelHeads::Both,
            (false, false) => LevelHeads::None,
        }
    }
}

/// How one elevation or section shows one level.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct LevelHead {
    /// The level is not drawn in this view (line and heads).
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Which ends carry a head.
    #[serde(default, skip_serializing_if = "is_end")]
    pub heads: LevelHeads,
    /// How far the end head is moved up (negative: down) from the line,
    /// meters in the view, with an elbow leader back to it: so the heads of
    /// levels close together do not overlap.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub elbow: f64,
    /// The same for the start head.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start_elbow: f64,
    /// Where the line ends on the right and on the left, x in the view's
    /// drawing (meters): dragged there; `None`
    /// runs the line a little past what the view draws.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    /// How far back along the line from the end head its elbow's kink
    /// reaches the head's height, meters in the view (`None`: a few paper
    /// millimeters); the kink slants down to the line from there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elbow_at: Option<f64>,
    /// The same for the start head.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_elbow_at: Option<f64>,
}

impl LevelHead {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_end(h: &LevelHeads) -> bool {
    *h == LevelHeads::End
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Whether views of this kind draw the levels (elevations and sections).
pub fn shows_levels(kind: &ViewKind) -> bool {
    matches!(kind, ViewKind::Elevation { .. } | ViewKind::Section { .. })
}

/// Repair a view's level heads against the project's `levels`: heads of
/// missing levels or kept by views that draw no levels go, elbows out of
/// reach or not finite are reset, and heads left as the default are
/// removed. Returns how many problems were fixed.
pub fn repair_view_level_heads(view: &mut View, levels: &BTreeSet<LevelId>) -> usize {
    let mut n = 0;
    let shown = shows_levels(&view.kind);
    let heads: &mut BTreeMap<LevelId, LevelHead> = &mut view.level_heads;
    heads.retain(|id, h| {
        if !(shown && levels.contains(id)) {
            n += 1;
            return false;
        }
        for e in [&mut h.elbow, &mut h.start_elbow] {
            if !(e.is_finite() && e.abs() <= MAX_ELBOW) {
                *e = 0.0;
                n += 1;
            }
        }
        for x in [&mut h.end, &mut h.start] {
            if x.is_some_and(|x| !(x.is_finite() && x.abs() <= MAX_EXTENT)) {
                *x = None;
                n += 1;
            }
        }
        for at in [&mut h.elbow_at, &mut h.start_elbow_at] {
            if at.is_some_and(|a| !(a.is_finite() && (0.0..=MAX_ELBOW).contains(&a))) {
                *at = None;
                n += 1;
            }
        }
        !h.is_default()
    });
    n
}

/// What a level head type (`TypeData::LevelHead`, category `Level`) draws
/// at the ends of a level's line in elevations and sections: the level
/// head "family". Each level is drawn with its own type
/// ([`crate::Level::head_type`]), else the project's first, else
/// [`LevelHeadStyle::default`], the head views have always drawn.
///
/// The texts are templates whose `{Field}`s are `Name` (the level's name)
/// and `Elevation` (its elevation, as the views write it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LevelHeadStyle {
    /// The symbol at the head: `Triangle` (pointing down to the line),
    /// `Circle` (a datum target), `Diamond`, `None` (the texts alone), or a
    /// detail component drawn at paper size (a component meter being 1000
    /// paper mm, its origin on the line's end) whose texts' fields are filled in.
    pub symbol: TagSymbol,
    /// Height of the symbol, paper millimeters.
    pub size: f64,
    /// The text above the line.
    pub name: MarkText,
    /// The text below the line.
    pub elevation: MarkText,
    /// Color of the head, its texts and the level's line (`None`: the
    /// annotation ink, or the view's *Levels* graphics).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
    /// Pen weight of the level's line and head, paper millimeters (`None`:
    /// the annotation pen, or the view's *Levels* graphics).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_weight: Option<f64>,
    /// The font of the texts.
    #[serde(skip_serializing_if = "crate::TextFont::is_default")]
    pub font: crate::TextFont,
}

impl Default for LevelHeadStyle {
    fn default() -> Self {
        Self {
            symbol: TagSymbol::Triangle,
            size: 2.0,
            name: MarkText { text: "{Name}".into(), size: 2.5 },
            elevation: MarkText { text: "{Elevation}".into(), size: 2.0 },
            color: None,
            line_weight: None,
            font: Default::default(),
        }
    }
}

impl LevelHeadStyle {
    /// Bring every value within its limits; returns how many were changed.
    /// A component symbol is checked against the project by
    /// [`crate::tag::repair_tag_types`].
    pub fn repair(&mut self) -> usize {
        let mut n = 0;
        if !(self.size.is_finite() && (0.0..=MAX_SYMBOL).contains(&self.size)) {
            self.size = 2.0;
            n += 1;
        }
        for (t, size) in [(&mut self.name, 2.5), (&mut self.elevation, 2.0)] {
            if t.text.chars().count() > crate::view_mark::MAX_TEXT {
                t.text = t.text.chars().take(crate::view_mark::MAX_TEXT).collect();
                n += 1;
            }
            if !(t.size.is_finite()
                && (crate::view_mark::MIN_TEXT_SIZE..=crate::view_mark::MAX_TEXT_SIZE).contains(&t.size))
            {
                t.size = size;
                n += 1;
            }
        }
        if self
            .line_weight
            .is_some_and(|w| !(w.is_finite() && (crate::tag::MIN_PEN..=crate::tag::MAX_PEN).contains(&w)))
        {
            self.line_weight = None;
            n += 1;
        }
        n + self.font.repair()
    }
}

/// Whether `ty` is a level head type.
pub fn is_level_head_type(ty: Option<&ElementType>) -> bool {
    matches!(ty.map(|t| &t.data), Some(TypeData::LevelHead { .. }))
}

impl crate::Project {
    /// The project's level head types, in id order.
    pub fn level_head_types(&self) -> impl Iterator<Item = &ElementType> {
        self.types.values().filter(|t| matches!(t.data, TypeData::LevelHead { .. }))
    }

    /// The level head type `level` is drawn with: its own, else the
    /// project's first (`None`: there is none, and the default style applies).
    pub fn level_head_type_for(&self, level: LevelId) -> Option<&ElementType> {
        self.level(level)
            .and_then(|l| l.head_type)
            .and_then(|id| self.element_type(id))
            .filter(|t| is_level_head_type(Some(t)))
            .or_else(|| self.level_head_types().next())
    }

    /// The style `level`'s heads are drawn with.
    pub fn level_head_style(&self, level: LevelId) -> std::borrow::Cow<'_, LevelHeadStyle> {
        match self.level_head_type_for(level).map(|t| &t.data) {
            Some(TypeData::LevelHead { style }) => std::borrow::Cow::Borrowed(style),
            _ => std::borrow::Cow::Owned(LevelHeadStyle::default()),
        }
    }

    /// Adds a level head type with the default style when the project has
    /// none, named `name`; returns its id.
    pub fn ensure_level_head_type(&mut self, name: &str) -> ElementTypeId {
        if let Some(t) = self.level_head_types().next() {
            return t.id;
        }
        let id = ElementTypeId(self.alloc_id());
        let data = TypeData::LevelHead { style: LevelHeadStyle::default() };
        let ty =
            ElementType { id, name: name.to_string(), data, info: Default::default(), uid: crate::Uid::generate() };
        self.types.insert(id, ty);
        id
    }
}

/// Repair the levels' head types against the project's `types`: a head
/// type that is gone or no level head type goes. Returns how many.
pub fn repair_level_head_types(levels: &mut [crate::Level], types: &BTreeMap<ElementTypeId, ElementType>) -> usize {
    let mut n = 0;
    for l in levels {
        if l.head_type.is_some_and(|t| !is_level_head_type(types.get(&t))) {
            l.head_type = None;
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Direction, ViewId};

    #[test]
    fn repair_drops_missing_levels_and_bad_elbows() {
        let mut v = View::new(ViewId(1), "South", 100, ViewKind::Elevation { direction: Direction::South });
        v.level_heads.insert(LevelId(1), LevelHead { elbow: f64::NAN, hidden: true, ..Default::default() });
        v.level_heads.insert(LevelId(2), LevelHead { elbow: 0.5, ..Default::default() });
        v.level_heads.insert(LevelId(3), LevelHead { start_elbow: f64::INFINITY, ..Default::default() });
        let levels = BTreeSet::from([LevelId(1), LevelId(3)]);
        assert_eq!(repair_view_level_heads(&mut v, &levels), 3);
        assert_eq!(v.level_heads.len(), 1, "the level gone and the head left as the default go");
        assert_eq!(v.level_heads.get(&LevelId(1)), Some(&LevelHead { hidden: true, ..Default::default() }));
    }

    #[test]
    fn views_without_levels_keep_no_level_heads() {
        let mut v = View::new(ViewId(1), "Drafting", 10, ViewKind::Drafting {});
        v.level_heads.insert(LevelId(1), LevelHead { hidden: true, ..Default::default() });
        assert_eq!(repair_view_level_heads(&mut v, &BTreeSet::from([LevelId(1)])), 1);
        assert!(v.level_heads.is_empty());
    }

    #[test]
    fn heads_codes_round_trip() {
        for h in LevelHeads::ALL {
            assert_eq!(LevelHeads::from_code(h.code()), Some(h));
        }
    }
}
