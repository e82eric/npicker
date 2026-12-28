//! Styled rows of text as plain data: what a terminal shows, or anything
//! else drawn as one. Colors are left unresolved, so that the palette can
//! change without the rows. How many cells a character takes is said by
//! whoever made the rows, and is never worked out from the text again.
//!
//! `Page::encode` is how they are sent, and `screen` how only what changed is.

pub mod pictures;
pub mod screen;

use bincode::Options as _;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub columns: u16,
    pub rows: u16,
    /// From the top. Rows past the last are blank.
    pub lines: Vec<Line>,
    /// What `Span::style` and `Span::link` are indices into.
    pub styles: Vec<Style>,
    pub links: Vec<String>,
    /// None for the colors of whoever draws the page. They are not sent.
    #[serde(skip)]
    pub colors: Option<Colors>,
    pub cursor: Cursor,
}

/// One row. Blank cells at its end that have no style are left out; spaces
/// that were printed are text.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub spans: Vec<Span>,
    /// Whether the next row goes on with this one's text.
    pub wraps: bool,
    pub prompt: Prompt,
    /// Whether a cell of it is a prompt's.
    pub prompt_cells: bool,
    /// The first cell of what was typed at a prompt.
    pub input_column: Option<u16>,
    /// The cells that are selected, by the first and the last. Rows of a
    /// history say nothing of it.
    pub selected: Option<[u16; 2]>,
}

/// Text of one style. Its style and link are indices into the page's tables,
/// counted from one: zero is none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub style: u16,
    pub link: u16,
    pub text: Text,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Text {
    /// One codepoint to a cell.
    Narrow(String),
    /// One codepoint to two cells.
    Wide(String),
    /// One character of several codepoints, which takes one cell or two.
    Cluster { text: String, cells: u8 },
    /// Cells that nothing was printed in.
    Blank(u16),
    /// The last cell of a row, left as a wide character did not fit there.
    Filler,
}

/// The mark OSC 133 left on the row. It is Ghostty's own, which decides
/// whether the row's background is drawn on into the padding, and it can be
/// on a row that has no cell of a prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Prompt {
    #[default]
    None,
    Primary,
    Continuation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Style {
    pub foreground: Color,
    pub background: Color,
    pub underline_color: Color,
    pub underline: Underline,
    /// `Style::BOLD` and so on.
    pub flags: u8,
}

impl Style {
    pub const BOLD: u8 = 1 << 0;
    pub const ITALIC: u8 = 1 << 1;
    pub const FAINT: u8 = 1 << 2;
    pub const BLINK: u8 = 1 << 3;
    pub const INVERSE: u8 = 1 << 4;
    pub const INVISIBLE: u8 = 1 << 5;
    pub const STRIKETHROUGH: u8 = 1 << 6;
    pub const OVERLINE: u8 = 1 << 7;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Color {
    #[default]
    Default,
    Palette(u8),
    Rgb([u8; 3]),
}

/// What the unresolved colors stand for, as Ghostty lays them out too.
#[repr(C)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(into = "Vec<[u8; 3]>", try_from = "Vec<[u8; 3]>")]
pub struct Colors {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub palette: [[u8; 3]; 256],
}

impl From<Colors> for Vec<[u8; 3]> {
    fn from(colors: Colors) -> Self {
        [&[colors.foreground, colors.background], colors.palette.as_slice()].concat()
    }
}

impl TryFrom<Vec<[u8; 3]>> for Colors {
    type Error = &'static str;

    fn try_from(colors: Vec<[u8; 3]>) -> Result<Self, Self::Error> {
        let [foreground, background, palette @ ..] = colors.as_slice() else { return Err("no colors") };
        let palette = palette.try_into().map_err(|_| "a palette of another size")?;
        Ok(Self { foreground: *foreground, background: *background, palette })
    }
}

/// The styles of a page, each of them once.
#[derive(Default)]
pub struct Styles {
    pub list: Vec<Style>,
    places: HashMap<Style, u16>,
}

impl Styles {
    pub fn of(list: Vec<Style>) -> Self {
        let places = list.iter().copied().zip(1..).collect();
        Self { list, places }
    }

    /// What a span has for `style`: one more than its place in the list.
    pub fn place(&mut self, style: Style) -> u16 {
        if style == Style::default() {
            return 0;
        }
        // One past the most there can be is drawn as none.
        let next = u16::try_from(self.list.len() + 1).unwrap_or(0);
        if next == 0 {
            return self.places.get(&style).copied().unwrap_or(0);
        }
        *self.places.entry(style).or_insert_with(|| {
            self.list.push(style);
            next
        })
    }
}

/// Add the text of `span` to the last one if it is of the same kind and style.
pub fn push(spans: &mut Vec<Span>, span: Span) {
    if let Some(last) = spans.last_mut().filter(|last| (last.style, last.link) == (span.style, span.link)) {
        match (&mut last.text, &span.text) {
            (Text::Narrow(last), Text::Narrow(more)) | (Text::Wide(last), Text::Wide(more)) => return last.push_str(more),
            (Text::Blank(cells), Text::Blank(more)) => return *cells += more,
            _ => {}
        }
    }
    spans.push(span);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    /// Its column and row, or none when it is out of view. It is given for a
    /// hidden cursor too: text is shaped apart around it.
    pub at: Option<[u16; 2]>,
    pub shape: CursorShape,
    pub visible: bool,
    pub blinking: bool,
    /// Whether a password is being typed, which is shown in its place.
    pub password_input: bool,
    /// The color the program gave it (OSC 12).
    pub color: Option<[u8; 3]>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CursorShape {
    Bar,
    #[default]
    Block,
    Underline,
    HollowBlock,
}

impl Page {
    /// Whether row `y` is drawn as it is in `other`, whose tables may have
    /// the same styles in other places.
    pub fn draws_as(&self, other: &Page, y: usize) -> bool {
        let empty = Line::default();
        let ours = self.lines.get(y).unwrap_or(&empty);
        let theirs = other.lines.get(y).unwrap_or(&empty);
        (ours.prompt, ours.selected) == (theirs.prompt, theirs.selected)
            && ours.spans.len() == theirs.spans.len()
            && ours.spans.iter().zip(&theirs.spans).all(|(a, b)| a.text == b.text && self.style(a) == other.style(b))
    }

    pub fn style(&self, span: &Span) -> Option<&Style> {
        self.styles.get(usize::from(span.style).checked_sub(1)?)
    }
}

impl Text {
    /// How many cells it takes.
    pub fn cells(&self) -> usize {
        match self {
            Self::Narrow(text) => text.chars().count(),
            Self::Wide(text) => text.chars().count() * 2,
            Self::Cluster { cells, .. } => usize::from(*cells),
            Self::Blank(cells) => usize::from(*cells),
            Self::Filler => 1,
        }
    }
}

/// How all of this is sent, for what is sent with it. Numbers take a byte as long as
/// they are small, and nothing is named, so the two ends must be of one version.
pub fn form() -> impl bincode::Options {
    bincode::DefaultOptions::new()
}

impl Page {
    /// The page as it is sent.
    pub fn encode(&self) -> Vec<u8> {
        form().serialize(self).expect("a page serializes")
    }

    /// The page `encode` gave these bytes for. They can be of a daemon on
    /// another machine, and be anything: what is given back is a page whose
    /// indices are into its tables and whose rows fit it.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        let page: Self = form().deserialize(bytes).map_err(|error| error.to_string())?;
        page.check().map_err(str::to_owned)?;
        Ok(page)
    }

    /// Whether its indices are into its tables and its rows fit it: to be asked of one
    /// that came in something else than `decode` reads.
    pub fn check(&self) -> Result<(), &'static str> {
        let rows = usize::from(self.rows);
        if self.columns == 0 || rows == 0 || self.lines.len() > rows {
            return Err("a page of no such size");
        }
        if self.cursor.at.is_some_and(|[x, y]| x >= self.columns || y >= self.rows) {
            return Err("a cursor outside the page");
        }
        self.lines.iter().try_for_each(|line| line.check(self.columns, self))
    }
}

impl Line {
    /// Whether it is one of `page`'s, `columns` wide.
    fn check(&self, columns: u16, page: &Page) -> Result<(), &'static str> {
        if self.spans.iter().map(|span| span.text.cells()).sum::<usize>() > usize::from(columns)
            || self.input_column.is_some_and(|column| column >= columns)
            || self.selected.is_some_and(|[first, last]| first > last || last >= columns)
        {
            return Err("a row wider than the page");
        }
        let known = |span: &Span| {
            usize::from(span.style) <= page.styles.len() && usize::from(span.link) <= page.links.len()
        };
        if self.spans.iter().all(known) { Ok(()) } else { Err("a style or a link that is not there") }
    }
}

/// How many rows each page of a history has, but the last: few, so that
/// little memory is used at a time, and no more than can all be of other
/// styles.
pub fn history_step(columns: u16) -> u16 {
    (u16::MAX / columns.max(1)).min(64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With something in every field that is sent.
    fn page() -> Page {
        let span = |style, link, text| Span { style, link, text };
        let lines = vec![
            Line {
                spans: vec![
                    span(1, 0, Text::Narrow("a => é".into())),
                    span(0, 1, Text::Wide("中文".into())),
                    span(2, 1, Text::Cluster { text: "e\u{301}".into(), cells: 1 }),
                    span(2, 0, Text::Blank(300)),
                    span(0, 0, Text::Filler),
                ],
                wraps: true,
                prompt: Prompt::Primary,
                prompt_cells: true,
                input_column: Some(2),
                selected: Some([1, 3]),
            },
            Line::default(),
            Line { prompt: Prompt::Continuation, ..Line::default() },
        ];
        let styles = vec![
            Style { foreground: Color::Palette(9), underline: Underline::Curly, flags: Style::BOLD, ..Style::default() },
            Style { background: Color::Rgb([1, 2, 3]), underline_color: Color::Rgb([255, 0, 7]), ..Style::default() },
        ];
        Page {
            columns: 312,
            rows: 24,
            lines,
            styles,
            links: vec!["https://example.org/ü".into()],
            colors: None,
            cursor: Cursor {
                at: Some([311, 23]),
                shape: CursorShape::Bar,
                visible: true,
                blinking: true,
                password_input: false,
                color: Some([9, 8, 7]),
            },
        }
    }

    #[test]
    fn a_page_is_the_same_once_it_was_sent() {
        let page = page();
        assert_eq!(Page::decode(&page.encode()), Ok(page));
    }

    #[test]
    fn a_page_that_was_cut_or_is_wrong_is_an_error() {
        let good = page().encode();
        for end in 0..good.len() {
            assert!(Page::decode(&good[..end]).is_err(), "cut at {end}");
        }
        assert!(Page::decode(&[good.clone(), vec![0]].concat()).is_err());
        let refused = |change: &dyn Fn(&mut Page)| {
            let mut page = page();
            change(&mut page);
            Page::decode(&page.encode()).unwrap_err()
        };
        assert_eq!(refused(&|page| page.columns = 0), "a page of no such size");
        assert_eq!(refused(&|page| page.rows = 2), "a page of no such size");
        assert_eq!(refused(&|page| page.cursor.at = Some([312, 0])), "a cursor outside the page");
        assert_eq!(refused(&|page| page.lines[0].spans[3].text = Text::Blank(301)), "a row wider than the page");
        assert_eq!(refused(&|page| page.lines[1].input_column = Some(312)), "a row wider than the page");
        assert_eq!(refused(&|page| page.lines[1].selected = Some([3, 312])), "a row wider than the page");
        assert_eq!(refused(&|page| page.lines[0].spans[0].style = 3), "a style or a link that is not there");
        assert_eq!(refused(&|page| page.links.clear()), "a style or a link that is not there");
    }

    /// Whatever the bytes are, reading them ends with a page or an error.
    #[test]
    fn damaged_bytes_bring_nothing_down() {
        let good = page().encode();
        for at in 0..good.len() {
            for byte in [0, 1, 0x7f, 250, 251, 252, 253, 254, 255] {
                let mut bad = good.clone();
                bad[at] = byte;
                let _ = Page::decode(&bad);
                // A length that claims far more than is there.
                bad.splice(at..at + 1, [253, 255, 255, 255, 255, 255, 255, 255, byte]);
                let _ = Page::decode(&bad);
            }
        }
    }
}
