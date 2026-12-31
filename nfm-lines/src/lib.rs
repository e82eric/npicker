//! Styled rows of text as plain data: what a terminal shows, or anything
//! else drawn as one. Colors are left unresolved, so that the palette can
//! change without the rows. How many cells a character takes is said by
//! whoever made the rows, and is never worked out from the text again.

pub mod document;
pub mod pictures;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub columns: u16,
    pub rows: u16,
    /// From the top. Rows past the last are blank.
    pub lines: Vec<Line>,
    /// How many cells of the first line are above the page, if that is higher than one.
    pub above: u32,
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
    /// How many cells at its start are no part of the text, which the row before it goes
    /// on in: the bar of a quote, or the indent of a list.
    pub hang: u16,
    pub prompt: Prompt,
    /// Whether a cell of it is a prompt's.
    pub prompt_cells: bool,
    /// The first cell of what was typed at a prompt.
    pub input_column: Option<u16>,
    /// The cells that are selected, by the first and the last. Rows of a
    /// history say nothing of it.
    pub selected: Option<[u16; 2]>,
    /// None for one that is a cell high, as all of a terminal are.
    pub form: Option<Form>,
}

/// How many parts the size of a cell has where that of something is said in cells.
pub const CELL: u32 = 100;

/// A line that has a height of its own: a heading, or one with a figure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Form {
    /// In hundredths of a cell, and no less than one.
    pub height: u32,
    /// How large its text is, in hundredths of the page's. So much larger is each cell of
    /// it, and so many fewer there are. They are at the line's top.
    pub size: u16,
    /// A thin line across the page, along the bottom of the text.
    pub rule: Option<[u8; 3]>,
    pub figure: Option<Figure>,
}

impl Default for Form {
    /// What a line has without one.
    fn default() -> Self {
        Self { height: CELL, size: CELL as u16, rule: None, figure: None }
    }
}

/// A picture that is a line, at the line's top.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Figure {
    /// Which it is, by who made the page.
    pub number: u64,
    /// The column it starts in.
    pub column: u16,
    /// Its width and its height, in hundredths of a cell's.
    pub size: [u32; 2],
    /// A line around it: something is on it.
    pub frame: Option<Color>,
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

/// The mark OSC 133 left on the row, which can be on one that has no cell of a prompt. It,
/// `Line::prompt_cells` and `Line::input_column` are for who reads the rows: nothing is
/// drawn for them.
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
    /// What whoever draws the page has for something that whoever made it names by this
    /// number. It is to be put in its place first: until then it is none.
    Theme(u8),
}

/// What the unresolved colors stand for.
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
    /// Of the text that a block is on. None for that of whoever draws the page. It is
    /// not sent.
    #[serde(skip)]
    pub text: Option<[u8; 3]>,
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
        (ours.selected, ours.form) == (theirs.selected, theirs.form)
            && ours.spans.len() == theirs.spans.len()
            && ours.spans.iter().zip(&theirs.spans).all(|(a, b)| a.text == b.text && self.style(a) == other.style(b))
    }

    /// Whether all its lines are a cell high, and the first at its top.
    pub fn is_even(&self) -> bool {
        self.above == 0 && self.lines.iter().all(|line| line.form.is_none())
    }

    /// Where each of its lines is, in hundredths of a cell from its top down: the first can
    /// be above it. A blank row is one too.
    pub fn tops(&self) -> impl Iterator<Item = i64> {
        let mut next = -i64::from(self.above) * i64::from(CELL);
        (0..usize::from(self.rows)).map(move |y| {
            let height = self.lines.get(y).and_then(|line| line.form).map_or(CELL, |form| form.height);
            next += i64::from(height);
            next - i64::from(height)
        })
    }

    pub fn style(&self, span: &Span) -> Option<&Style> {
        self.styles.get(usize::from(span.style).checked_sub(1)?)
    }

    pub fn link(&self, span: &Span) -> Option<&str> {
        self.links.get(usize::from(span.link).checked_sub(1)?).map(String::as_str)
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

/// As large as the text of a line, and as high as one, can be.
const MOST_SIZE: u16 = 400;
const MOST_HEIGHT: u32 = 10_000 * CELL;

impl Page {
    /// Whether its indices are into its tables and its rows fit it: to be asked of one that
    /// comes from elsewhere.
    pub fn check(&self) -> Result<(), &'static str> {
        let rows = usize::from(self.rows);
        if self.columns == 0 || rows == 0 || self.lines.len() > rows {
            return Err("a page of no such size");
        }
        if self.cursor.at.is_some_and(|[x, y]| x >= self.columns || y >= self.rows) {
            return Err("a cursor outside the page");
        }
        if self.above > 0 && self.lines.first().and_then(|line| line.form).is_none_or(|form| form.height / CELL <= self.above) {
            return Err("a page that starts under its first line");
        }
        self.lines.iter().try_for_each(|line| line.check(self.columns, self))
    }
}

impl Line {
    /// Whether it is one of `page`'s, `columns` wide.
    pub fn check(&self, columns: u16, page: &Page) -> Result<(), &'static str> {
        let form = self.form.unwrap_or_default();
        if form.height < CELL || !(CELL as u16..=MOST_SIZE).contains(&form.size) || form.height > MOST_HEIGHT {
            return Err("a line of no such size");
        }
        if form.figure.is_some_and(|figure| figure.size.contains(&0) || figure.size[0] > MOST_HEIGHT || figure.size[1] > form.height) {
            return Err("a figure of no such size");
        }
        // Larger text has room for fewer cells.
        let room = (usize::from(columns) * CELL as usize / usize::from(form.size)).max(1);
        if self.spans.iter().map(|span| span.text.cells()).sum::<usize>() > room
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
                hang: 1,
                input_column: Some(2),
                selected: Some([1, 3]),
                form: Some(Form { height: 1200, figure: Some(Figure { number: 7, column: 2, size: [3050, 1170], frame: None }), ..Form::default() }),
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
            above: 11,
            styles,
            links: vec!["https://example.org/ü".into()],
            colors: None,
            cursor: Cursor {
                at: None,
                shape: CursorShape::Bar,
                visible: true,
                blinking: true,
                password_input: false,
                color: Some([9, 8, 7]),
                text: None,
            },
        }
    }

    #[test]
    fn a_page_that_is_wrong_is_an_error() {
        assert_eq!(page().check(), Ok(()));
        // Its first line is higher than a cell.
        let cursor = Cursor { at: Some([0, 1]), ..Cursor::default() };
        assert_eq!(Page { cursor, ..page() }.check(), Ok(()));
        let refused = |change: &dyn Fn(&mut Page)| {
            let mut page = page();
            change(&mut page);
            page.check().unwrap_err()
        };
        assert_eq!(refused(&|page| page.columns = 0), "a page of no such size");
        assert_eq!(refused(&|page| page.rows = 2), "a page of no such size");
        assert_eq!(refused(&|page| page.cursor.at = Some([312, 0])), "a cursor outside the page");
        assert_eq!(refused(&|page| page.lines[0].spans[3].text = Text::Blank(301)), "a row wider than the page");
        assert_eq!(refused(&|page| page.lines[1].input_column = Some(312)), "a row wider than the page");
        assert_eq!(refused(&|page| page.lines[1].selected = Some([3, 312])), "a row wider than the page");
        assert_eq!(refused(&|page| page.lines[0].spans[0].style = 3), "a style or a link that is not there");
        assert_eq!(refused(&|page| page.links.clear()), "a style or a link that is not there");
        assert_eq!(refused(&|page| page.above = 12), "a page that starts under its first line");
        assert_eq!(refused(&|page| page.lines[0].form = None), "a page that starts under its first line");
        let form = |change: &dyn Fn(&mut Form)| refused(&|page| change(page.lines[0].form.as_mut().unwrap()));
        assert_eq!(form(&|form| form.size = 200), "a row wider than the page");
        assert_eq!(form(&|form| form.size = 99), "a line of no such size");
        assert_eq!(form(&|form| form.height = u32::MAX), "a line of no such size");
        assert_eq!(form(&|form| form.figure.as_mut().unwrap().size[1] = 1201), "a figure of no such size");
    }

    #[test]
    fn a_line_is_under_those_before_it() {
        assert_eq!(page().tops().take(4).collect::<Vec<_>>(), [-1100, 100, 200, 300]);
        assert!(!page().is_even());
    }
}
