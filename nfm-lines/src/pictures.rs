//! The pictures that programs put among a terminal's text, with the Kitty
//! graphics protocol. They are known by the number of their pixels, which come
//! on their own, and when they come: until then, what is drawn goes without.
use serde::{Deserialize, Serialize};

/// Where a terminal shows pictures, those drawn first before the others.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pictures {
    /// The size of a cell where all sizes on the screen are as they are said,
    /// in pixels.
    pub cell: [u32; 2],
    pub placed: Vec<Placed>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    /// The program's number for the picture.
    pub image: u32,
    /// Which pixels it has now: no two pictures of a daemon's have the same,
    /// nor one picture with other pixels.
    pub pixels: u64,
    /// The column and the row that it starts in, which can be outside the
    /// screen.
    pub cell: [i32; 2],
    /// How far from that cell's left and top, in pixels.
    pub offset: [u32; 2],
    /// How large it is drawn, in pixels.
    pub size: [u32; 2],
    /// The part of the picture that is drawn, in its own pixels: its place and
    /// its size.
    pub source: [[u32; 2]; 2],
    pub layer: Layer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum Layer {
    /// Under the backgrounds of the cells that have one.
    UnderCells = 0,
    /// Over the backgrounds and under the text.
    UnderText = 1,
    OverText = 2,
}
