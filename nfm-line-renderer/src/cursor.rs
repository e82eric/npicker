//! The cursor, and the text that an input method composes at it.
use crate::Theme;
use crate::fonts::{Fit, Mark, Placed};
use crate::row::{Row, Width, glyph_of, width_at};
use crate::sheet::{Reader, Sheet};
use crate::cells::{self, Glyph, Kind};
use crate::Look;
use nfm_lines::{Colors, CursorShape, Line, Page};
use std::ops::Range;

/// A lock, in the font for symbols.
const LOCK: char = '\u{f023}';

/// The cursor of `page` as it is drawn on its row, which has been built, and is row `at`
/// of the cells of band `band`. `reader` is for text of the size of that.
pub(crate) fn cursor(page: &Page, colors: &Colors, theme: &Theme, look: &Look<'_>, rows: &[Row], (band, at): (usize, u16), reader: &mut Reader<'_>) -> Option<cells::Cursor> {
    let cursor = &page.cursor;
    let [x, y] = cursor.at?;
    let mark = if cursor.password_input {
        None
    } else if !cursor.visible || (look.focused && cursor.blinking && !look.blink_visible) {
        return None;
    } else if !look.focused {
        Some(Mark::HollowCursor)
    } else {
        Some(match cursor.shape {
            CursorShape::Bar => Mark::BarCursor,
            CursorShape::Block => Mark::BlockCursor,
            CursorShape::Underline => Mark::UnderlineCursor,
            CursorShape::HollowBlock => Mark::HollowCursor,
        })
    };
    // It is on the whole of a wide character.
    let line = page.lines.get(usize::from(y));
    let (x, cells) = match line.map_or(Width::Narrow, |line: &Line| width_at(line, x)) {
        Width::Wide => (x, 2),
        Width::Tail => (x - 1, 2),
        Width::Narrow | Width::Filler => (x, 1),
    };
    let placed = match mark {
        Some(mark) => reader.mark(mark, cells),
        None => {
            let lock = reader.find(LOCK)?;
            reader.place(lock, Fit { codepoint: 0, cells, room: 1 })
        }
    };
    if placed.size.contains(&0) {
        return None;
    }
    let [r, g, b] = cursor.color.or(theme.cursor).unwrap_or(colors.foreground);
    let behind = rows[usize::from(y)].behind(x).unwrap_or(colors.background);
    Some(cells::Cursor {
        band,
        glyph: Glyph { kind: Kind::Cursor, ..glyph_of(&placed, [x, at], [r, g, b, 255], behind) },
        under: (mark == Some(Mark::BlockCursor)).then(|| (cells.into(), cursor.text.or(theme.cursor_text).unwrap_or(colors.background))),
    })
}

/// Text that is composed, as it is drawn: its characters, and whether each takes
/// two cells.
pub(crate) struct Composed {
    characters: Vec<(char, bool)>,
    pub(crate) row: u16,
    pub(crate) columns: Range<u16>,
}

impl Composed {
    /// None if there is nothing to draw, or nowhere.
    pub(crate) fn new(text: &str, page: &Page, sheet: &Sheet) -> Option<Self> {
        let mut characters: Vec<_> = text.chars().map(|c| (c, sheet.width(c))).filter(|(_, width)| *width > 0).map(|(c, width)| (c, width > 1)).collect();
        let [x, row] = page.cursor.at.filter(|_| !characters.is_empty())?;
        // What does not fit after the cursor goes on before it, up to a row of
        // it. As Ghostty has it, one too wide for the cells after the cursor loses
        // characters at its start.
        let cells = |(_, wide): &(char, bool)| if *wide { 2 } else { 1 };
        let room = usize::from(page.columns - x);
        let mut width = 0;
        let first = characters.iter().rposition(|character| {
            width += cells(character);
            width > room
        });
        characters.drain(..first.unwrap_or(0));
        let start = usize::from(x).saturating_sub(width.saturating_sub(room)) as u16;
        Some(Self { characters, row, columns: start..start + width as u16 })
    }

    /// Add it to its row, which was built without what is in its columns, as row `at` of
    /// cells.
    pub(crate) fn draw(&self, row: &mut Row, at: u16, columns: u16, colors: &Colors, reader: &mut Reader<'_>) {
        let [r, g, b] = colors.foreground;
        let mut put = |placed: Placed, x| {
            if !placed.size.contains(&0) {
                // As Ghostty has it, one with colors of its own is read from the
                // texture of those without.
                row.glyphs.push(Glyph { kind: Kind::Letter, ..glyph_of(&placed, [x, at], [r, g, b, 255], colors.background) });
            }
        };
        let mut x = self.columns.start;
        for (character, wide) in &self.characters {
            if let Some(glyph) = reader.find(*character) {
                put(reader.place(glyph, Fit { codepoint: 0, cells: 0, room: 1 }), x);
                put(reader.mark(Mark::Underline, 1), x);
                if *wide && x + 1 < columns {
                    put(reader.mark(Mark::Underline, 1), x + 1);
                }
            }
            x += if *wide { 2 } else { 1 };
        }
    }
}
