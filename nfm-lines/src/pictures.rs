//! The pictures that programs put among a terminal's text, with the Kitty
//! graphics protocol. Where they are is sent with the rows. Their pixels are
//! sent once, in pieces, which come when they come: until then, what is drawn
//! goes without.
use super::form;
use bincode::Options as _;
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

/// A part of a picture, which is sent as the file of one: a PNG.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub image: u32,
    /// As in `Placed`.
    pub pixels: u64,
    /// How long the file is.
    pub length: u32,
    /// Where in it the bytes are. Those of one picture come in turn, with none
    /// of another's between them.
    pub from: u32,
    pub bytes: Vec<u8>,
}

impl Piece {
    pub fn encode(&self) -> Vec<u8> {
        form().serialize(self).expect("a piece serializes")
    }

    /// The piece `encode` gave these bytes for.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        form().deserialize(bytes).map_err(|error| error.to_string())
    }
}
