//! What of a document is in view, and where that can go. A terminal's rows are all one
//! cell high; those of a page can each have a height of their own: a heading's, a
//! picture's.
use crate::copy_mode::CellPosition;
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// How many parts the height of a cell has where a row's is said.
pub const CELL: u32 = 100;

/// The heights of a document's rows, in hundredths of a cell. None is less than a cell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heights {
    /// Where each row ends.
    ends: Vec<u64>,
}

impl Heights {
    pub fn new(heights: impl IntoIterator<Item = u32>) -> Self {
        let mut end = 0;
        let ends = heights.into_iter().map(|height| {
            end += u64::from(height.max(CELL));
            end
        });
        Self { ends: ends.collect() }
    }
}

/// Where a view starts: at a row, or so many cells into one that is higher than one. A
/// view goes through a high picture by the cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Top {
    pub row: u64,
    pub into: u32,
}

impl From<u64> for Top {
    fn from(row: u64) -> Self {
        Self { row, into: 0 }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct View<'a> {
    pub cursor: CellPosition,
    pub viewport_top: Top,
    pub total_rows: u64,
    /// How many cells high it is.
    pub viewport_rows: u32,
    pub columns: u32,
    /// None if each row is one cell high.
    pub heights: Option<&'a Heights>,
}

/// Places from the document's top down are in hundredths of a cell here.
impl View<'_> {
    pub(crate) fn start(&self, row: u64) -> u64 {
        match self.heights {
            None => row.saturating_mul(CELL.into()),
            Some(_) if row == 0 => 0,
            Some(heights) => heights.ends.get(row as usize - 1).or(heights.ends.last()).copied().unwrap_or(0),
        }
    }

    pub(crate) fn end(&self, row: u64) -> u64 {
        self.start(row.saturating_add(1))
    }

    /// The row that is there, or the last.
    pub(crate) fn row_at(&self, place: u64) -> u64 {
        let row = match self.heights {
            None => place / u64::from(CELL),
            Some(heights) => heights.ends.partition_point(|end| *end <= place) as u64,
        };
        row.min(self.total_rows.saturating_sub(1))
    }

    /// How much of the document it shows at most: no more than there is.
    pub(crate) fn height(&self) -> u64 {
        (u64::from(self.viewport_rows.max(1)) * u64::from(CELL)).min(self.start(self.total_rows))
    }

    fn place(&self, top: Top) -> u64 {
        self.start(top.row).saturating_add(u64::from(top.into) * u64::from(CELL))
    }

    /// The last top that is not after `place`.
    fn top_before(&self, place: u64) -> Top {
        let row = self.row_at(place);
        let start = self.start(row);
        let steps = (self.end(row) - start) / u64::from(CELL);
        let into = (place.saturating_sub(start) / u64::from(CELL)).min(steps.saturating_sub(1));
        Top { row, into: into as u32 }
    }

    /// The first top that is not before `place`.
    fn top_after(&self, place: u64) -> Top {
        let top = self.top_before(place);
        if self.place(top) >= place { top } else { self.next(top) }
    }

    /// The one after `top`, or that if it is the last.
    fn next(&self, top: Top) -> Top {
        let into = Top { into: top.into + 1, ..top };
        if self.place(into) + u64::from(CELL) <= self.end(top.row) {
            into
        } else if top.row + 1 < self.total_rows {
            Top::from(top.row + 1)
        } else {
            top
        }
    }

    /// The last that it can start at.
    pub fn last_top(&self) -> Top {
        self.top_after(self.start(self.total_rows).saturating_sub(self.height()))
    }

    /// `top`, or the last there can be: of its row too, which can be lower than it was.
    pub fn within(&self, top: Top) -> Top {
        let last = self.end(top.row).saturating_sub(CELL.into());
        self.top_before(self.place(top).min(last)).min(self.last_top())
    }

    /// Where it starts once it went so many cells down, or up, as far as there are any. It
    /// always goes on, though a row with a part of a cell can make it more or less.
    pub fn moved(&self, down: bool, cells: u64) -> Top {
        let top = self.within(self.viewport_top);
        let (place, by) = (self.place(top), cells.saturating_mul(CELL.into()));
        if cells == 0 {
            top
        } else if down {
            self.top_before(place.saturating_add(by)).max(self.next(top)).min(self.last_top())
        } else if top == Top::default() {
            top
        } else {
            self.top_after(place.saturating_sub(by)).min(self.top_before(place - 1))
        }
    }

    /// The same view a page further down, or up, as far as there are rows.
    pub fn paged(mut self, down: bool) -> Self {
        self.viewport_top = self.moved(down, self.viewport_rows.into());
        self
    }

    /// Where it starts once `row` is in it with `padding` cells around, or as many as
    /// there is room for. It goes no further than that takes. Of a row that is higher
    /// than the view it shows some of what it has.
    pub fn revealed(&self, row: u64, padding: u32) -> Top {
        let (start, end) = (self.start(row), self.end(row));
        let height = self.height();
        let padding = self.padding(padding, end - start);
        let first = self.top_before(start.saturating_sub(padding));
        let last = self.top_after((end + padding).saturating_sub(height));
        self.within(self.viewport_top).clamp(first.min(last), first.max(last)).min(self.last_top())
    }

    /// So many cells above and below what is `high`, or as many as there is room for.
    pub(crate) fn padding(&self, cells: u32, high: u64) -> u64 {
        let room = self.height().saturating_sub(high) / 2 / u64::from(CELL);
        u64::from(cells).min(room) * u64::from(CELL)
    }

    /// Where it starts with the first of `row`, its middle or its last that far from the
    /// view's own.
    pub(crate) fn positioned(&self, row: u64, position: crate::copy_mode::ViewportPosition, padding: u32) -> Top {
        use crate::copy_mode::ViewportPosition;
        let (start, end) = (self.start(row), self.end(row));
        let cell = u64::from(CELL);
        let height = u64::from(self.viewport_rows.max(1)) * cell;
        let padding = u64::from(padding).min((u64::from(self.viewport_rows.max(1)) - 1) / 2) * cell;
        let top = match position {
            ViewportPosition::Top => self.top_before(start.saturating_sub(padding)),
            ViewportPosition::Center => self.top_before((start + (end - start - cell) / 2).saturating_sub(height / 2 / cell * cell)),
            ViewportPosition::Bottom => self.top_after((end + padding).saturating_sub(height)),
        };
        top.min(self.last_top())
    }

    /// The rows that some of is in view.
    pub fn visible(&self) -> Range<u64> {
        if self.total_rows == 0 || self.viewport_rows == 0 {
            return self.viewport_top.row..self.viewport_top.row;
        }
        let top = self.place(self.viewport_top);
        let height = u64::from(self.viewport_rows) * u64::from(CELL);
        self.viewport_top.row..self.row_at(top.saturating_add(height - 1)) + 1
    }

    /// The first and the last row that all of is in view, but for `padding` at each end.
    /// They are the wrong way around if there is none.
    pub(crate) fn whole(&self, padding: u64) -> [u64; 2] {
        let top = self.place(self.viewport_top);
        let first = self.row_at(top + padding);
        let first = if self.start(first) >= top + padding { first } else { first + 1 };
        let bottom = (top + self.height()).saturating_sub(padding);
        let last = self.row_at(bottom);
        [first, if self.end(last) <= bottom { last } else { last.saturating_sub(1) }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy_mode::ViewportPosition;

    /// How a view of rows that are alike goes, by the row.
    fn counted(top: u64, total: u64, height: u64, row: u64, padding: u64, by: u64) -> [u64; 8] {
        let last = total.saturating_sub(height);
        let top = top.min(last);
        let around = padding.min((height - 1) / 2);
        let high = height.min(total);
        let shown = padding.min((high - 1) / 2);
        let revealed = if row < top + shown {
            row.saturating_sub(shown)
        } else if row >= top + high - shown {
            row.saturating_sub(high - 1 - shown)
        } else {
            top
        };
        let positioned = [around, height / 2, height - 1 - around].map(|offset| row.saturating_sub(offset).min(last));
        let [a, b, c] = positioned;
        [last, (top + by).min(last), top.saturating_sub(by), revealed.min(last), a, b, c, (top + height).min(total)]
    }

    #[test]
    fn rows_that_are_alike_are_counted() {
        for total in [1, 2, 5, 9, 30] {
            let heights = Heights::new((0..total).map(|_| CELL));
            for height in [1, 2, 3, 8, 9, 40] {
                for (top, row) in (0..total).flat_map(|top| (0..total).map(move |row| (top, row))) {
                    for (padding, by) in [(0, 1), (1, 0), (3, 7), (20, 100)] {
                        for heights in [None, Some(&heights)] {
                            let view = View { viewport_top: top.into(), total_rows: total, viewport_rows: height, columns: 1, heights, ..View::default() };
                            let view = View { viewport_top: view.within(view.viewport_top), ..view };
                            let at = |position| view.positioned(row, position, padding);
                            let tops = [
                                view.last_top(),
                                view.moved(true, by),
                                view.moved(false, by),
                                view.revealed(row, padding),
                                at(ViewportPosition::Top),
                                at(ViewportPosition::Center),
                                at(ViewportPosition::Bottom),
                            ];
                            assert!(tops.iter().all(|top| top.into == 0));
                            let mut found = tops.map(|top| top.row).to_vec();
                            found.push(view.visible().end);
                            assert_eq!(found, counted(top, total, height.into(), row, padding.into(), by), "{view:?} {row} {padding} {by}");
                        }
                    }
                }
            }
        }
    }

    /// A title, text, a picture 12 cells high, a heading of one and seven tenths, and text.
    fn page() -> Heights {
        Heights::new([200, 100, 100, 1200, 170].into_iter().chain([100; 5]))
    }

    fn view(heights: &Heights, row: u64, into: u32, viewport_rows: u32) -> View<'_> {
        View { viewport_top: Top { row, into }, total_rows: 10, viewport_rows, columns: 1, heights: Some(heights), ..View::default() }
    }

    #[test]
    fn a_high_row_is_gone_through_by_the_cell() {
        let heights = page();
        let mut now = view(&heights, 0, 0, 10);
        let mut tops = Vec::new();
        while now.viewport_top != now.last_top() {
            now.viewport_top = now.moved(true, 1);
            tops.push((now.viewport_top.row, now.viewport_top.into));
        }
        // 22.7 cells in all: the last view starts where all after it is in it.
        let expected: Vec<_> = [(0, 1), (1, 0), (2, 0)].into_iter().chain((0..=9).map(|into| (3, into))).collect();
        assert_eq!(tops, expected);
        for top in tops.iter().rev().skip(1).chain([&(0, 0)]) {
            now.viewport_top = now.moved(false, 1);
            assert_eq!((now.viewport_top.row, now.viewport_top.into), *top);
        }
        assert_eq!(now.moved(false, 1), Top::default());
        // A heading with a part of a cell is left at once, and come to again.
        let low = view(&heights, 4, 0, 3);
        assert_eq!(low.moved(true, 1), 5.into());
        assert_eq!(view(&heights, 5, 0, 3).moved(false, 1), 4.into());
        assert_eq!(view(&heights, 5, 0, 3).moved(false, 3), Top { row: 3, into: 11 });
    }

    #[test]
    fn it_starts_in_a_row_that_there_is() {
        let heights = page();
        // Further into the picture than that is high.
        assert_eq!(view(&heights, 3, 40, 3).within(Top { row: 3, into: 40 }), Top { row: 3, into: 11 });
        // The last is a heading, and the view is lower than that.
        let heights = Heights::new([100, 170]);
        let one = View { total_rows: 2, ..view(&heights, 1, 0, 1) };
        assert_eq!((one.last_top(), one.moved(true, 1), one.visible()), (1.into(), 1.into(), 1..2));
    }

    #[test]
    fn what_is_in_view_goes_by_the_heights() {
        let heights = page();
        assert_eq!(view(&heights, 0, 0, 10).visible(), 0..4);
        assert_eq!(view(&heights, 0, 0, 4).visible(), 0..3);
        assert_eq!(view(&heights, 3, 10, 4).visible(), 3..6);
        assert_eq!(view(&heights, 0, 0, 10).whole(0), [0, 2]);
        assert_eq!(view(&heights, 0, 1, 16).whole(0), [1, 3]);
        assert_eq!(view(&heights, 3, 10, 4).whole(0), [4, 4]);
    }

    #[test]
    fn a_row_is_revealed_whole_if_there_is_room() {
        let heights = page();
        // The picture, from above and from below, with as much around it as there is room for.
        assert_eq!(view(&heights, 0, 0, 13).revealed(3, 3), 2.into());
        assert_eq!(view(&heights, 0, 0, 14).revealed(3, 0), 1.into());
        assert_eq!(view(&heights, 0, 0, 16).revealed(3, 3), 1.into());
        // One higher than the view stays where it is, and is come to at its nearer end.
        assert_eq!(view(&heights, 3, 2, 6).revealed(3, 2), Top { row: 3, into: 2 });
        assert_eq!(view(&heights, 0, 0, 6).revealed(3, 2), 3.into());
        assert_eq!(view(&heights, 5, 0, 5).revealed(3, 2), Top { row: 3, into: 7 });
        // The last row is in it with its end, whatever that leaves at the top.
        assert_eq!(view(&heights, 0, 0, 6).revealed(9, 0), 5.into());
    }
}
