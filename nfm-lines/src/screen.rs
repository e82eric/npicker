//! What a terminal shows, and how a copy of it is kept elsewhere: the whole of
//! it is sent once, and then what is different, each `Change` from the screen
//! that the one before it made. Rows that only moved are not sent again.
use super::pictures::Pictures;
use super::{Colors, Cursor, Line, Page, Span, Style, Styles, form};
use bincode::Options as _;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};

/// What a terminal shows at one moment. `more` is what else is known of it, by who sends it
/// and who draws it: it is sent along each time.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen<M = ()> {
    /// With colors.
    pub page: Page,
    pub pictures: Pictures,
    pub more: M,
}

/// What makes one screen of another.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change<M = ()> {
    columns: u16,
    rows: u16,
    /// The rows from the top. Those after the last part are blank.
    parts: Vec<Part>,
    /// For the lines among the parts, as a page has them.
    styles: Vec<Style>,
    links: Vec<String>,
    colors: Option<Colors>,
    pictures: Option<Pictures>,
    cursor: Cursor,
    more: M,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Part {
    /// So many rows of the screen before, from this one on. None of it is
    /// taken twice.
    Kept { from: u16, count: u16 },
    Lines(Vec<Line>),
}

/// The most styles or links a copy has gathered before it lets go of those
/// that no row has any more.
const MOST_GATHERED: usize = 4096;

impl<M: Clone + Default + PartialEq> Screen<M> {
    /// One with nothing on it, for the whole of another to be taken into.
    pub fn blank() -> Self {
        Self {
            page: Page {
                columns: 1,
                rows: 1,
                lines: Vec::new(),
                styles: Vec::new(),
                links: Vec::new(),
                colors: None,
                cursor: Cursor::default(),
            },
            pictures: Pictures::default(),
            more: M::default(),
        }
    }

    /// What makes this of `old`, or of any without one. None if nothing does.
    pub fn since(&self, old: Option<&Self>) -> Option<Change<M>> {
        let (new, old_page) = (&self.page, old.map(|old| &old.page));
        let rows = usize::from(new.rows);
        // Where each row was. One that is where it was is found first, so that
        // no other is taken from there.
        let mut from: Vec<Option<usize>> = vec![None; rows];
        if let Some(old) = old_page {
            let mut taken = vec![false; usize::from(old.rows)];
            for y in 0..rows.min(taken.len()) {
                if new.same_row(y, old, y) {
                    (from[y], taken[y]) = (Some(y), true);
                }
            }
            if from.iter().any(Option::is_none) {
                moved(new, old, &mut from, &mut taken);
            }
        }

        let mut styles = Styles::default();
        let mut links = Links::default();
        let mut parts: Vec<Part> = Vec::new();
        for (y, from) in from.into_iter().enumerate() {
            match (from, parts.last_mut()) {
                (Some(at), Some(Part::Kept { from, count })) if usize::from(*from + *count) == at => *count += 1,
                (Some(at), _) => parts.push(Part::Kept { from: at as u16, count: 1 }),
                (None, last) => {
                    let line = new.lines.get(y).map_or_else(Line::default, |line| line.retabled(new, &mut styles, &mut links));
                    match last {
                        Some(Part::Lines(lines)) => lines.push(line),
                        _ => parts.push(Part::Lines(vec![line])),
                    }
                }
            }
        }
        let all_kept = matches!(parts.as_slice(), [Part::Kept { from: 0, count }] if *count == new.rows);
        let pictures = Some(&self.pictures).filter(|pictures| old.is_none_or(|old| old.pictures != **pictures));
        if all_kept && pictures.is_none() && old.is_some_and(|old| {
            (old.page.columns, old.page.rows, old.page.cursor) == (new.columns, new.rows, new.cursor)
                && old.page.colors == new.colors
                && old.more == self.more
        }) {
            return None;
        }
        Some(Change {
            columns: new.columns,
            rows: new.rows,
            parts,
            styles: styles.list,
            links: links.list,
            colors: new.colors.clone().filter(|colors| old_page.is_none_or(|old| old.colors.as_ref() != Some(colors))),
            pictures: pictures.cloned(),
            cursor: new.cursor,
            more: self.more.clone(),
        })
    }

    /// Make it what `change` makes of it. Which rows are drawn anew: those that
    /// are another line, or every one of another size. After an error it is no
    /// screen of anything until the whole of one is taken.
    pub fn take(&mut self, change: Change<M>) -> Result<Vec<u16>, String> {
        let page = &mut self.page;
        let resized = (page.columns, page.rows) != (change.columns, change.rows);
        let mut old = std::mem::take(&mut page.lines);
        old.resize_with(usize::from(page.rows), Line::default);
        if !change.parts.iter().any(|part| matches!(part, Part::Kept { .. })) {
            (page.styles, page.links) = (Vec::new(), Vec::new());
        }
        let mut styles = Styles::of(std::mem::take(&mut page.styles));
        let mut links = Links::of(std::mem::take(&mut page.links));
        let mut lines = Vec::with_capacity(usize::from(change.rows).min(1024));
        let mut changed = Vec::new();
        let given = Page { lines: Vec::new(), styles: change.styles, links: change.links, colors: None, ..*page };
        for part in change.parts {
            let y = lines.len();
            match part {
                Part::Kept { from, count } => {
                    let from = usize::from(from);
                    let kept = old.get_mut(from..from + usize::from(count)).ok_or("rows that are not there")?;
                    lines.extend(kept.iter_mut().map(std::mem::take));
                    if from != y || resized {
                        changed.extend(y as u16..lines.len() as u16);
                    }
                }
                Part::Lines(new) => {
                    for line in &new {
                        line.check(change.columns, &given)?;
                        lines.push(line.retabled(&given, &mut styles, &mut links));
                    }
                    changed.extend(y as u16..lines.len() as u16);
                }
            }
            if lines.len() > usize::from(change.rows) {
                return Err("more rows than there are".into());
            }
        }
        if resized {
            changed = (0..change.rows).collect();
        } else {
            changed.extend(lines.len() as u16..change.rows);
        }
        (page.columns, page.rows, page.cursor) = (change.columns, change.rows, change.cursor);
        (page.lines, page.styles, page.links) = (lines, styles.list, links.list);
        page.colors = change.colors.or(page.colors.take());
        self.more = change.more;
        if let Some(pictures) = change.pictures {
            self.pictures = pictures;
        }
        if page.colors.is_none() {
            return Err("a screen without colors".into());
        }
        page.check()?;
        if page.styles.len().max(page.links.len()) > MOST_GATHERED {
            self.forget_unused();
        }
        Ok(changed)
    }

    /// Leave out of its tables what no row has.
    fn forget_unused(&mut self) {
        let mut styles = Styles::default();
        let mut links = Links::default();
        let lines = self.page.lines.iter().map(|line| line.retabled(&self.page, &mut styles, &mut links)).collect();
        (self.page.lines, self.page.styles, self.page.links) = (lines, styles.list, links.list);
    }

    /// Whether it is as `other`, whose tables may be in another order.
    pub fn shows_as(&self, other: &Self) -> bool {
        self.since(Some(other)).is_none()
    }
}

/// Find where in `old` the rows of `new` were that are not where they were,
/// with those after each other before any others.
fn moved(new: &Page, old: &Page, from: &mut [Option<usize>], taken: &mut [bool]) {
    let hasher = BuildHasherDefault::<DefaultHasher>::default();
    let mut places: HashMap<u64, Vec<usize>> = HashMap::new();
    // From the bottom, so that the first of rows that are alike is the last.
    for y in (0..taken.len()).rev().filter(|y| !taken[*y]) {
        if !old.is_blank(y) {
            places.entry(hasher.hash_one(old.row(y))).or_default().push(y);
        }
    }
    let mut last: Option<usize> = None;
    for y in 0..from.len() {
        if from[y].is_none() && !new.is_blank(y) {
            let follows = last.map(|last| last + 1).filter(|at| *at < taken.len() && !taken[*at] && new.same_row(y, old, *at));
            let at = follows.or_else(|| {
                let places = places.get_mut(&hasher.hash_one(new.row(y)))?;
                while let Some(at) = places.pop() {
                    if !taken[at] && new.same_row(y, old, at) {
                        return Some(at);
                    }
                }
                None
            });
            if let Some(at) = at {
                (from[y], taken[at]) = (Some(at), true);
            }
        }
        last = from[y];
    }
}

/// A row with what its spans' indices stand for.
#[derive(PartialEq)]
struct Row<'a> {
    page: &'a Page,
    line: Option<&'a Line>,
}

impl std::hash::Hash for Row<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let Some(line) = self.line else { return };
        (line.wraps, line.prompt, line.prompt_cells, line.input_column, line.selected).hash(state);
        for span in &line.spans {
            (&span.text, self.page.style(span), self.page.link(span)).hash(state);
        }
    }
}

impl Page {
    fn row(&self, y: usize) -> Row<'_> {
        Row { page: self, line: self.lines.get(y) }
    }

    fn is_blank(&self, y: usize) -> bool {
        self.lines.get(y).is_none_or(|line| *line == Line::default())
    }

    /// Whether row `y` is in every way row `z` of `other`.
    fn same_row(&self, y: usize, other: &Page, z: usize) -> bool {
        let empty = Line::default();
        let ours = self.lines.get(y).unwrap_or(&empty);
        let theirs = other.lines.get(z).unwrap_or(&empty);
        (ours.wraps, ours.prompt, ours.prompt_cells, ours.input_column, ours.selected)
            == (theirs.wraps, theirs.prompt, theirs.prompt_cells, theirs.input_column, theirs.selected)
            && ours.spans.len() == theirs.spans.len()
            && ours
                .spans
                .iter()
                .zip(&theirs.spans)
                .all(|(a, b)| a.text == b.text && self.style(a) == other.style(b) && self.link(a) == other.link(b))
    }

    pub fn link(&self, span: &Span) -> Option<&str> {
        self.links.get(usize::from(span.link).checked_sub(1)?).map(String::as_str)
    }
}

impl Line {
    /// The same line of `page`, with its indices into other tables.
    fn retabled(&self, page: &Page, styles: &mut Styles, links: &mut Links) -> Line {
        let span = |span: &Span| Span {
            style: page.style(span).map_or(0, |style| styles.place(*style)),
            link: page.link(span).map_or(0, |link| links.place(link)),
            text: span.text.clone(),
        };
        Line { spans: self.spans.iter().map(span).collect(), ..*self }
    }
}

/// The links of a page, each of them once.
#[derive(Default)]
struct Links {
    list: Vec<String>,
    places: HashMap<String, u16>,
}

impl Links {
    fn of(list: Vec<String>) -> Self {
        let places = list.iter().zip(1..).map(|(link, place)| (link.clone(), place)).collect();
        Self { list, places }
    }

    fn place(&mut self, link: &str) -> u16 {
        if let Some(place) = self.places.get(link) {
            return *place;
        }
        let Ok(next) = u16::try_from(self.list.len() + 1) else { return 0 };
        self.list.push(link.to_owned());
        self.places.insert(link.to_owned(), next);
        next
    }
}

impl<M: Serialize + DeserializeOwned> Change<M> {
    pub fn encode(&self) -> Vec<u8> {
        form().serialize(self).expect("a change serializes")
    }

    /// The change `encode` gave these bytes for. What is wrong with one that is
    /// of a daemon on another machine is found as it is taken.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        form().deserialize(bytes).map_err(|error| error.to_string())
    }
}

impl<M> Change<M> {
    /// Whether it makes a screen of any other.
    pub fn is_whole(&self) -> bool {
        self.colors.is_some() && !self.parts.iter().any(|part| matches!(part, Part::Kept { .. }))
    }

    /// How many rows it has in it.
    pub fn sent(&self) -> usize {
        self.parts.iter().map(|part| if let Part::Lines(lines) = part { lines.len() } else { 0 }).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pictures::{Layer, Placed};
    use crate::{Color, Text};

    type Screen = super::Screen;
    type Change = super::Change;

    fn screen(rows: u16, texts: &[(&str, u8)]) -> Screen {
        let mut styles = Styles::default();
        let lines = texts
            .iter()
            .map(|(text, color)| {
                let style = styles.place(Style { foreground: Color::Palette(*color), ..Style::default() });
                Line { spans: vec![Span { style, link: 0, text: Text::Narrow((*text).into()) }], ..Line::default() }
            })
            .collect();
        let colors = Colors { foreground: [255; 3], background: [0; 3], palette: [[7; 3]; 256] };
        let page = Page { columns: 20, rows, lines, styles: styles.list, colors: Some(colors), ..Screen::blank().page };
        Screen { page, ..Screen::blank() }
    }

    fn taken(old: &Screen, new: &Screen) -> (Change, Vec<u16>) {
        let change = Change::decode(&new.since(Some(old)).unwrap().encode()).unwrap();
        let mut copy = old.clone();
        let changed = copy.take(change.clone()).unwrap();
        assert!(copy.shows_as(new), "{copy:?}\nis not\n{new:?}");
        (change, changed)
    }

    #[test]
    fn rows_that_moved_are_not_sent_again() {
        let old = screen(5, &[("a", 1), ("b", 2), ("c", 3), ("d", 4), ("$", 5)]);
        assert!(old.since(Some(&old)).is_none());
        // Scrolled by one, with a line that a program keeps at the bottom.
        let new = screen(5, &[("b", 2), ("c", 3), ("d", 4), ("e", 1), ("$", 5)]);
        let (change, changed) = taken(&old, &new);
        assert_eq!((change.sent(), changed), (1, vec![0, 1, 2, 3]));
        assert!(!change.is_whole() && change.colors.is_none());
        // A line put in, and one that is in another color.
        let new = screen(5, &[("a", 1), ("x", 2), ("b", 2), ("c", 4), ("d", 4)]);
        assert_eq!(taken(&old, &new).0.sent(), 2);
        // Lines that are alike are each taken once.
        let same = screen(4, &[("x", 1), ("~", 1), ("~", 1), ("y", 1)]);
        let new = screen(4, &[("~", 1), ("~", 1), ("~", 1), ("~", 1)]);
        assert_eq!(taken(&same, &new).0.sent(), 2);
        // Another size.
        assert_eq!(taken(&old, &screen(3, &[("c", 3), ("d", 4), ("$", 5)])).1, [0, 1, 2]);
        assert_eq!(taken(&old, &screen(7, &[("a", 1)])).0.sent(), 6);
        // The whole of one makes it of any other.
        let whole = new.since(None).unwrap();
        assert!(whole.is_whole());
        let mut copy = old;
        copy.take(whole).unwrap();
        assert!(copy.shows_as(&new) && copy.page.styles == new.page.styles);
    }

    #[test]
    fn pictures_are_sent_when_they_are_others() {
        let old = screen(3, &[("a", 1), ("b", 2)]);
        let mut new = old.clone();
        let placed = Placed { image: 1, pixels: 7, cell: [0, -2], offset: [1, 2], size: [30, 40], source: [[0, 0], [3, 4]], layer: Layer::UnderText };
        new.pictures = Pictures { cell: [8, 16], placed: vec![placed] };
        let (change, changed) = taken(&old, &new);
        assert_eq!((change.sent(), changed), (0, vec![]));
        let mut next = new.clone();
        next.page.cursor.at = Some([3, 1]);
        assert!(taken(&new, &next).0.pictures.is_none());
        assert_eq!(taken(&next, &old).0.pictures, Some(Pictures::default()));
        // The whole of a screen takes away what another had.
        next.take(old.since(None).unwrap()).unwrap();
        assert!(next.shows_as(&old));
    }

    #[test]
    fn what_else_is_known_of_a_screen_is_sent_with_it() {
        let old = super::Screen::<Option<u8>>::blank();
        let new = super::Screen { more: Some(7), ..old.clone() };
        assert!(old.since(Some(&old)).is_none());
        let change = new.since(Some(&old)).unwrap();
        assert_eq!((change.sent(), change.more), (0, Some(7)));
    }

    #[test]
    fn a_copy_lets_go_of_styles_that_no_row_has() {
        let mut copy = Screen::blank();
        let mut old = None;
        for round in 0..100u32 {
            let mut new = screen(100, &[("a", 1); 100]);
            new.page.styles = (0..100)
                .map(|y| Style { foreground: Color::Rgb([round as u8, y, 1]), ..Style::default() })
                .collect();
            for (line, style) in new.page.lines.iter_mut().zip(1..) {
                line.spans[0].style = style;
            }
            // The first row stays, so that no change is a whole screen.
            new.page.styles[0] = Style { flags: Style::BOLD, ..Style::default() };
            copy.take(new.since(old.as_ref()).unwrap()).unwrap();
            assert!(copy.shows_as(&new));
            assert!(copy.page.styles.len() <= MOST_GATHERED);
            old = Some(new);
        }
    }

    #[test]
    fn a_change_that_is_wrong_is_an_error() {
        let old = screen(3, &[("a", 1), ("b", 2), ("c", 3)]);
        let good = screen(3, &[("b", 1), ("a", 1), ("c", 3)]).since(Some(&old)).unwrap();
        let refused = |change: &dyn Fn(&mut Change)| {
            let mut wrong = good.clone();
            change(&mut wrong);
            old.clone().take(wrong).unwrap_err()
        };
        assert!(old.clone().take(good.clone()).is_ok());
        assert_eq!(refused(&|change| change.parts.push(Part::Kept { from: 2, count: 2 })), "rows that are not there");
        assert_eq!(refused(&|change| change.parts.push(Part::Lines(vec![Line::default(); 3]))), "more rows than there are");
        assert_eq!(refused(&|change| change.styles.clear()), "a style or a link that is not there");
        assert_eq!(refused(&|change| change.columns = 0), "a row wider than the page");
        assert_eq!(refused(&|change| change.cursor.at = Some([20, 0])), "a cursor outside the page");
        assert_eq!(Screen::blank().take(Change { parts: Vec::new(), colors: None, ..good.clone() }).unwrap_err(), "a screen without colors");
        let bytes = good.encode();
        for end in 0..bytes.len() {
            assert!(Change::decode(&bytes[..end]).is_err(), "cut at {end}");
        }
    }
}
