//! The pictures among the rows of a page: their pixels, and how they are drawn.
use crate::cells::{Canvas, Quad};
use crate::context::Context;
use crate::{Scene, pixels};
use nfm_lines::CELL;
use nfm_lines::pictures::{Layer, Pictures, Placed};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// A picture's pixels, which are never others.
pub struct Image {
    /// The number that whoever placed it has for it: see `Placed::image`.
    image: u32,
    /// In pixels.
    pub(crate) size: [u32; 2],
    /// Four bytes a pixel. The colors are not multiplied by the alpha.
    pub(crate) rgba: Vec<u8>,
    /// No two of them have the same.
    pub(crate) made: u64,
    /// It was said that it cannot be drawn.
    refused: AtomicBool,
}

/// The pictures there are, by what `Placed` calls their pixels.
pub type Album = HashMap<u64, Arc<Image>>;

/// The pixels of the lines that are figures, by the number of each: see
/// `nfm_lines::Figure`.
pub type Figures = HashMap<u64, Arc<Image>>;

impl Image {
    /// Picture `image`, of these pixels.
    pub fn new(image: u32, size: [u32; 2], rgba: Vec<u8>) -> Result<Self, String> {
        if rgba.len() as u64 != 4 * u64::from(size[0]) * u64::from(size[1]) {
            return Err(format!("{} bytes for a picture of {}x{}", rgba.len(), size[0], size[1]));
        }
        static MADE: AtomicU64 = AtomicU64::new(0);
        Ok(Self { image, size, rgba, made: MADE.fetch_add(1, Ordering::Relaxed), refused: AtomicBool::new(false) })
    }

    /// The number that whoever placed it has for it.
    pub fn number(&self) -> u32 {
        self.image
    }

    fn has(&self, [at, size]: [[u32; 2]; 2]) -> bool {
        [0, 1].iter().all(|i| at[*i].checked_add(size[*i]).is_some_and(|end| end <= self.size[*i]))
    }
}

/// Have `canvas` draw the pictures and the figures of `scene` from the next picture on,
/// and no others: those that there are pixels of. `cell` is the size of those that it
/// draws.
pub(crate) fn place(canvas: &mut Canvas, context: &Context, cell: [u32; 2], scene: &Scene<'_>) {
    let Scene { page, pictures, album, figures, .. } = *scene;
    // The sizes are for the cells that the terminal has where it is.
    let scaled = |sides: [u32; 2]| {
        [0, 1].map(|i| match pictures.cell[i] {
            0 => sides[i] as f32,
            theirs => (u64::from(sides[i]) * u64::from(cell[i])).div_ceil(theirs.into()) as u32 as f32,
        })
    };
    // The pixels of each number that a program gave.
    let mut images: Vec<(u32, &Arc<Image>)> = Vec::new();
    let mut quads = Vec::new();
    let mut drawn = Vec::new();
    let fits = |image: &Image| match context.fits(image.size) {
        Ok(()) => true,
        Err(error) => {
            if !image.refused.swap(true, Ordering::Relaxed) {
                context.report("A picture cannot be drawn at its size", &error);
            }
            false
        }
    };
    for placed in &pictures.placed {
        let Some((_, image)) = image_of(album, placed).filter(|(_, image)| image.has(placed.source)) else { continue };
        if !fits(image) {
            continue;
        }
        let known = images.iter().find(|(number, _)| *number == placed.image).map(|(_, image)| *image);
        let image = known.unwrap_or_else(|| {
            images.push((placed.image, image));
            image
        });
        quads.push(Quad {
            cell: placed.cell.map(|at| at as f32),
            offset: scaled(placed.offset),
            size: scaled(placed.size),
            source: placed.source.map(|sides| sides.map(|side| side as f32)),
        });
        drawn.push((placed.layer, &**image));
    }
    for (line, top) in page.lines.iter().zip(page.tops()) {
        let Some(figure) = line.form.and_then(|form| form.figure) else { continue };
        let Some(image) = figures.get(&figure.number).filter(|image| fits(image)) else { continue };
        quads.push(Quad {
            cell: [figure.column.into(), 0.0],
            offset: [0.0, (top as f32 * cell[1] as f32 / CELL as f32).round()],
            size: pixels(figure.size, cell).map(|side| side as f32),
            source: [[0.0; 2], image.size.map(|side| side as f32)],
        });
        // What marks its cells is seen.
        drawn.push((Layer::UnderCells, &**image));
    }
    canvas.place(&quads, drawn);
}

/// Whether one of `pictures` is drawn with other pixels from `now` than from
/// `before`.
pub fn completes(now: &Album, before: &Album, pictures: &Pictures) -> bool {
    let drawn = |album, placed| image_of(album, placed).map(|(pixels, _)| pixels);
    pictures.placed.iter().any(|placed| drawn(now, placed).is_some_and(|now| drawn(before, placed) != Some(now)))
}

/// The pixels of a picture. Until those that it has now have come, they are the
/// last there are of it.
fn image_of<'a>(album: &'a Album, placed: &Placed) -> Option<(u64, &'a Arc<Image>)> {
    let now = album.get(&placed.pixels).map(|image| (placed.pixels, image));
    now.or_else(|| {
        let others = album.iter().filter(|(_, image)| image.image == placed.image);
        others.max_by_key(|(pixels, _)| **pixels).map(|(pixels, image)| (*pixels, image))
    })
}
