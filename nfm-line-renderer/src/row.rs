//! A row of a page as what is drawn for it: the colors behind its cells, and its
//! glyphs, in the order they are drawn in.
use crate::Theme;
use crate::fonts::{Char, Face, Fit, Mark, Placed, Shaped};
use crate::sheet::Reader;
use crate::cells::{Fill, Glyph, Kind};
use nfm_lines::{Color, Colors, Line, Page, Style, Text, Underline};
use crate::LinkCells;
use std::ops::Range;

/// Where a program can have a picture drawn, by a protocol that these rows know
/// nothing of. It is drawn as a space.
const PLACEHOLDER: u32 = 0x10eeee;
/// It covers its cell, so that what is behind it is not seen.
const FULL_BLOCK: u32 = 0x2588;

#[derive(Default)]
pub(crate) struct Row {
    pub(crate) fills: Vec<Fill>,
    pub(crate) glyphs: Vec<Glyph>,
}

impl Row {
    /// The color behind a cell, if it is not the page's.
    pub(crate) fn behind(&self, x: u16) -> Option<[u8; 3]> {
        let fill = self.fills.iter().find(|fill| (u32::from(fill.cell[0])..u32::from(fill.cell[0]) + fill.cells).contains(&x.into()))?;
        Some([fill.color[0], fill.color[1], fill.color[2]])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Width {
    Narrow,
    Wide,
    /// The second of a wide character.
    Tail,
    /// Left at the end of a row as a wide character did not fit.
    Filler,
}

#[derive(Clone, Copy)]
struct Cell {
    /// Zero for one with nothing in it.
    codepoint: u32,
    /// Those that follow it in the same character, in `Builder::more`.
    more: [u32; 2],
    /// As `Span::style`.
    style: u16,
    width: Width,
}

const BLANK: Cell = Cell { codepoint: 0, more: [0, 0], style: 0, width: Width::Narrow };

impl Cell {
    fn is_cluster(&self) -> bool {
        self.more[0] < self.more[1]
    }
}

/// What a row is built from but for its line.
pub(crate) struct Around<'a> {
    pub(crate) page: &'a Page,
    pub(crate) colors: &'a Colors,
    pub(crate) theme: &'a Theme,
    pub(crate) y: u16,
    /// Which row of cells it is drawn in: see `Band`.
    pub(crate) at: u16,
    pub(crate) links: &'a [LinkCells],
    /// The columns that composed text is drawn in, in place of what they have.
    pub(crate) composed: Option<Range<u16>>,
}

/// Builds rows. It keeps nothing of one for the next but its memory.
#[derive(Default)]
pub(crate) struct Builder {
    cells: Vec<Cell>,
    more: Vec<u32>,
    text: Vec<Char>,
    /// The glyphs of the row, at its own columns.
    shaped: Vec<Shaped>,
}

impl Builder {
    pub(crate) fn build(&mut self, row: &mut Row, line: &Line, around: &Around<'_>, reader: &mut Reader<'_>) {
        row.fills.clear();
        row.glyphs.clear();
        self.take(line, around.page.columns);
        let cursor = around.page.cursor.at.filter(|at| at[1] == around.y).map(|at| at[0].into());
        self.shape(around.page, line.selected, cursor, reader);
        self.draw(row, line.selected, around, reader);
    }

    fn take(&mut self, line: &Line, columns: u16) {
        self.cells.clear();
        self.more.clear();
        for span in &line.spans {
            let cell = Cell { style: span.style, ..BLANK };
            let mut put = |cell: Cell| {
                self.cells.push(cell);
                if cell.width == Width::Wide {
                    self.cells.push(Cell { codepoint: 0, more: [0, 0], width: Width::Tail, ..cell });
                }
            };
            match &span.text {
                Text::Narrow(text) => text.chars().for_each(|c| put(Cell { codepoint: c.into(), ..cell })),
                Text::Wide(text) => text.chars().for_each(|c| put(Cell { codepoint: c.into(), width: Width::Wide, ..cell })),
                Text::Cluster { text, cells } => {
                    let mut chars = text.chars().map(u32::from);
                    let codepoint = chars.next().unwrap_or(0);
                    let first = self.more.len() as u32;
                    self.more.extend(chars);
                    let more = [first, self.more.len() as u32];
                    put(Cell { codepoint, more, width: if *cells == 2 { Width::Wide } else { Width::Narrow }, ..cell });
                }
                Text::Blank(cells) => (0..*cells).for_each(|_| put(cell)),
                Text::Filler => put(Cell { width: Width::Filler, ..cell }),
            }
        }
        self.cells.resize(columns.into(), BLANK);
    }

    /// Take the row apart into texts that may be joined, and have their glyphs.
    fn shape(&mut self, page: &Page, selected: Option<[u16; 2]>, cursor: Option<usize>, reader: &mut Reader<'_>) {
        self.shaped.clear();
        let cells = &self.cells;
        let style = |cell: &Cell| style_of(page, cell.style);
        let drawn = |style: Style| Style { background: Color::Default, ..style };
        let has_text = |cell: &Cell| cell.codepoint != 0 || matches!(cell.width, Width::Wide | Width::Tail);
        let end = cells.iter().rposition(has_text).map_or(0, |last| last + 1);
        // A text ends where the selection does. As Ghostty has it, one of the first
        // cell alone does not take a text apart.
        let ends = |at: usize| selected.map(|cells| cells.map(usize::from)).is_some_and(|[first, last]| at == first || (last > 0 && at == last + 1));
        let mut start = 0;
        while start < end {
            let of = style(&cells[start]);
            if of.flags & Style::INVISIBLE != 0 {
                start += 1;
                continue;
            }
            let face = Face { bold: of.flags & Style::BOLD != 0, italic: of.flags & Style::ITALIC != 0 };
            self.text.clear();
            let mut next = start;
            while next < end {
                let cell = &cells[next];
                if next > start && ends(next) {
                    break;
                }
                if matches!(cell.width, Width::Tail | Width::Filler) {
                    next += 1;
                    continue;
                }
                if next > start {
                    let before = &cells[next - 1];
                    // What fonts join that is hard to read in cells.
                    let joins = matches!((before.codepoint, cell.codepoint), (0x66, 0x6c | 0x69) | (0x73, 0x74));
                    if joins && !before.is_cluster() && !cell.is_cluster() {
                        break;
                    }
                    // A text goes on over another background.
                    if before.style != cell.style && drawn(style(cell)) != drawn(of) {
                        break;
                    }
                }
                // The cursor is on a character of its own. One of several
                // codepoints stays in its text, and is joined as in it.
                if !cell.is_cluster() && cursor.is_some_and(|cursor| (start < cursor && next == cursor) || (start == cursor && next == start + 1)) {
                    break;
                }
                let codepoint = if matches!(cell.codepoint, 0 | PLACEHOLDER) { 0x20 } else { cell.codepoint };
                let more = &self.more[cell.more[0] as usize..cell.more[1] as usize];
                let more = if cell.codepoint == PLACEHOLDER { &[] } else { more };
                let at = (next - start) as u16;
                self.text.push(Char { codepoint, cell: at });
                self.text.extend(more.iter().map(|codepoint| Char { codepoint: *codepoint, cell: at }));
                next += 1;
            }
            if !self.text.is_empty() {
                let mut shaped = reader.shape(&self.text, face);
                // Where another font begins at the cursor, a text does too, and
                // that ends after it.
                if let Some(cursor) = cursor.filter(|cursor| (start + 1..next - 1).contains(cursor) && !cells[cursor + 1].is_cluster()) {
                    let at = (cursor - start) as u16;
                    let first = shaped.iter().position(|shaped| shaped.cell == at).filter(|first| *first > 0);
                    if cells[cursor].width == Width::Narrow && first.is_some_and(|first| shaped[first].glyph.font != shaped[first - 1].glyph.font) {
                        next = cursor + 1;
                        self.text.retain(|char| char.cell <= at);
                        shaped = reader.shape(&self.text, face);
                    }
                }
                self.shaped.extend(shaped.iter().map(|shaped| Shaped { cell: shaped.cell + start as u16, ..*shaped }));
            }
            start = next;
        }
    }

    fn draw(&mut self, row: &mut Row, selected: Option<[u16; 2]>, around: &Around<'_>, reader: &mut Reader<'_>) {
        let Around { page, colors, theme, y, at: row_at, links, ref composed } = *around;
        let mut shaped = self.shaped.iter().peekable();
        // The style of the cell before, resolved.
        let mut last: Option<(u16, Resolved)> = None;
        for (x, cell) in self.cells.iter().enumerate() {
            if let Some(composed) = composed {
                if composed.contains(&(x as u16)) {
                    continue;
                }
                if x == usize::from(composed.end) {
                    while shaped.next_if(|shaped| usize::from(shaped.cell) < x).is_some() {}
                }
            }
            let (_, of) = *match &mut last {
                Some(last) if last.0 == cell.style => last,
                last => last.insert((cell.style, Resolved::new(style_of(page, cell.style), colors))),
            };
            let x = x as u16;
            // Of a wide character both cells are selected or none is.
            let at = if cell.width == Width::Tail { x.saturating_sub(1) } else { x };
            let is_selected = selected.is_some_and(|[first, last]| (first..=last).contains(&at));
            let (color, behind) = if is_selected {
                (theme.selection_foreground.unwrap_or(colors.background), Some(theme.selection_background.unwrap_or(colors.foreground)))
            } else if of.inverse {
                // A cell that is covered has the color of its cover behind it.
                let behind = if cell.codepoint == FULL_BLOCK { of.background.unwrap_or(colors.background) } else { of.foreground };
                (of.background.unwrap_or(colors.background), Some(behind))
            } else {
                (of.foreground, of.background.map(|background| if cell.codepoint == FULL_BLOCK { of.foreground } else { background }))
            };
            if let Some([r, g, b]) = behind {
                let color = [r, g, b, 255];
                match row.fills.last_mut() {
                    Some(last) if last.color == color && u32::from(last.cell[0]) + last.cells == u32::from(x) => last.cells += 1,
                    _ => row.fills.push(Fill { cell: [x, row_at], cells: 1, color }),
                }
            }
            if of.style.flags & Style::INVISIBLE != 0 {
                continue;
            }
            let behind = behind.unwrap_or(colors.background);
            let alpha = if of.style.flags & Style::FAINT != 0 { FAINT } else { 255 };
            let mut put = |placed: Placed, [right, up]: [i16; 2], [r, g, b]: [u8; 3]| {
                if !placed.size.contains(&0) {
                    let glyph = glyph_of(&placed, [x, row_at], [r, g, b, alpha], behind);
                    let offset = [glyph.offset[0] + right, glyph.offset[1] + up];
                    row.glyphs.push(Glyph { offset, ..glyph });
                }
            };
            let linked = links.iter().any(|link| link.y == y && (link.first..=link.last).contains(&x));
            let underline = match (of.style.underline, linked) {
                // A link that has a line has another then.
                (Underline::Single, true) | (Underline::Double, false) => Some(Mark::DoubleUnderline),
                (_, true) | (Underline::Single, false) => Some(Mark::Underline),
                (Underline::Curly, false) => Some(Mark::CurlyUnderline),
                (Underline::Dotted, false) => Some(Mark::DottedUnderline),
                (Underline::Dashed, false) => Some(Mark::DashedUnderline),
                (Underline::None, false) => None,
            };
            if let Some(underline) = underline {
                put(reader.mark(underline, 1), [0, 0], of.underline.unwrap_or(color));
            }
            if of.style.flags & Style::OVERLINE != 0 {
                put(reader.mark(Mark::Overline, 1), [0, 0], color);
            }
            while let Some(shaped) = shaped.next_if(|shaped| shaped.cell == x) {
                let cells = if cell.width == Width::Wide { 2 } else { 1 };
                let fit = Fit { codepoint: cell.codepoint, cells, room: self.room(x.into()) };
                put(reader.place(shaped.glyph, fit), shaped.offset, color);
            }
            if of.style.flags & Style::STRIKETHROUGH != 0 {
                put(reader.mark(Mark::Strikethrough, 1), [0, 0], color);
            }
        }
    }

    /// How many cells the glyph of a cell may be drawn over: a symbol goes on over
    /// a blank after it.
    fn room(&self, x: usize) -> u8 {
        let cell = &self.cells[x];
        if cell.width == Width::Wide {
            return 2;
        }
        let Some(next) = self.cells.get(x + 1).filter(|_| is_symbol(cell.codepoint)) else { return 1 };
        // Symbols in a row are of one size.
        let before = x.checked_sub(1).map_or(0, |before| self.cells[before].codepoint);
        if is_symbol(before) && !is_graphic(before) {
            return 1;
        }
        if matches!(next.codepoint, 0 | 0x20 | 0x2002) { 2 } else { 1 }
    }
}

pub(crate) fn glyph_of(placed: &Placed, cell: [u16; 2], color: [u8; 4], behind: [u8; 3]) -> Glyph {
    Glyph {
        at: placed.at.map(|at| at as u16),
        size: placed.size.map(|size| size as u16),
        offset: placed.offset.map(|offset| offset as i16),
        cell,
        color,
        behind,
        kind: if placed.colored { Kind::Colored } else { Kind::Letter },
    }
}

/// How wide the character is that a cell of a row belongs to, or that it is its
/// second.
pub(crate) fn width_at(line: &Line, x: u16) -> Width {
    let mut from = 0;
    for span in &line.spans {
        let cells = span.text.cells();
        if usize::from(x) < from + cells {
            return match &span.text {
                Text::Wide(_) | Text::Cluster { cells: 2, .. } if (usize::from(x) - from) % 2 == 0 => Width::Wide,
                Text::Wide(_) | Text::Cluster { cells: 2, .. } => Width::Tail,
                Text::Filler => Width::Filler,
                _ => Width::Narrow,
            };
        }
        from += cells;
    }
    Width::Narrow
}

/// How much is seen of faint text, of 255.
const FAINT: u8 = 128;

/// The default is none: it is another for text than for what is behind that.
pub(crate) fn resolved(color: Color, colors: &Colors) -> Option<[u8; 3]> {
    match color {
        Color::Default | Color::Theme(_) => None,
        Color::Palette(i) => Some(colors.palette[usize::from(i)]),
        Color::Rgb(rgb) => Some(rgb),
    }
}

#[derive(Clone, Copy)]
struct Resolved {
    style: Style,
    inverse: bool,
    foreground: [u8; 3],
    background: Option<[u8; 3]>,
    underline: Option<[u8; 3]>,
}

impl Resolved {
    fn new(style: Style, colors: &Colors) -> Self {
        let color = |color| resolved(color, colors);
        Self {
            style,
            inverse: style.flags & Style::INVERSE != 0,
            foreground: color(style.foreground).unwrap_or(colors.foreground),
            background: color(style.background),
            underline: color(style.underline_color),
        }
    }
}

fn style_of(page: &Page, style: u16) -> Style {
    usize::from(style).checked_sub(1).and_then(|at| page.styles.get(at)).copied().unwrap_or_default()
}

/// What Ghostty takes for a symbol: what is for private use, and what is in
/// certain blocks.
fn is_symbol(codepoint: u32) -> bool {
    matches!(
        codepoint,
        0x2190..=0x21ff // Arrows
            | 0x2460..=0x24ff // Enclosed Alphanumerics
            | 0x2600..=0x26ff // Miscellaneous Symbols
            | 0x2700..=0x27bf // Dingbats
            | 0xe000..=0xf8ff
            | 0x1f100..=0x1f1ff // Enclosed Alphanumeric Supplement
            | 0x1f300..=0x1f5ff // Miscellaneous Symbols and Pictographs
            | 0x1f600..=0x1f64f // Emoticons
            | 0x1f680..=0x1f6ff // Transport and Map Symbols
            | 0xf0000..=0xffffd
            | 0x100000..=0x10fffd
    )
}

/// Boxes, blocks, and what Powerline has.
fn is_graphic(codepoint: u32) -> bool {
    matches!(codepoint, 0x2500..=0x259f | 0x1fb00..=0x1fbff | 0x1cc00..=0x1cebf | 0xe0b0..=0xe0d7)
}
