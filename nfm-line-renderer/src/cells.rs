//! Draws cells of one size with wgpu: see cells.wgsl.
use crate::context::{Context, Frame, Target};
use crate::pictures::Image;
use nfm_lines::pictures::Layer;
use std::collections::HashMap;
use std::ops::Range;
use std::mem::{offset_of, size_of, size_of_val};
use std::sync::atomic::{AtomicU64, Ordering};
use wgpu::VertexFormat as Format;

/// Cells of a row that have one color behind them.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fill {
    /// The first, by its column and row.
    pub(crate) cell: [u16; 2],
    pub(crate) cells: u32,
    pub(crate) color: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Glyph {
    /// Its place in the texture, and its size.
    pub(crate) at: [u16; 2],
    pub(crate) size: [u16; 2],
    /// Its left from that of the cell, and its top up from the cell's bottom.
    pub(crate) offset: [i16; 2],
    pub(crate) cell: [u16; 2],
    pub(crate) color: [u8; 4],
    /// The color that the cell has behind it.
    pub(crate) behind: [u8; 3],
    pub(crate) kind: Kind,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Kind {
    #[default]
    Letter = 0,
    /// One with colors of its own, which is in another texture.
    Colored = 1,
    Cursor = 2,
}

/// Where a picture is drawn, in pixels but for the cell.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Quad {
    /// The one it starts in, which can be outside.
    pub(crate) cell: [f32; 2],
    pub(crate) offset: [f32; 2],
    pub(crate) size: [f32; 2],
    /// The part of the picture that is drawn: its place and its size.
    pub(crate) source: [[f32; 2]; 2],
}

/// As in cells.wgsl.
#[repr(C)]
#[derive(Clone, Copy)]
struct Globals {
    scale: [f32; 2],
    shift: [f32; 2],
    cell: [f32; 2],
    cursor: [u32; 2],
    cursor_cells: u32,
    cursor_text: [u8; 4],
}

/// How many bytes of immediate data the device has to take: see `Context::new`.
pub const IMMEDIATE_SIZE: u32 = size_of::<Globals>() as u32;

/// What pictures of cells are drawn with, one for each `Context`.
pub(crate) struct Pipelines {
    fill: wgpu::RenderPipeline,
    text: wgpu::RenderPipeline,
    picture: wgpu::RenderPipeline,
    textures: wgpu::BindGroupLayout,
    pixels: wgpu::BindGroupLayout,
    smooth: wgpu::Sampler,
    /// In place of a texture that has nothing yet.
    nothing: wgpu::TextureView,
}

impl Pipelines {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Cells"),
            source: wgpu::ShaderSource::Wgsl(include_str!("cells.wgsl").into()),
        });
        let texture = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let textures = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Glyphs"),
            entries: &[texture(0, false), texture(1, false)],
        });
        let sampler = wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let pixels = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Picture"),
            entries: &[texture(0, true), sampler],
        });
        let smooth = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pipeline = |name: &str, groups: &[Option<&wgpu::BindGroupLayout>], size: usize, attributes: &[(usize, Format)], blend| {
            let attributes: Vec<_> = attributes
                .iter()
                .zip(0..)
                .map(|((offset, format), shader_location)| wgpu::VertexAttribute { format: *format, offset: *offset as u64, shader_location })
                .collect();
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(name),
                    bind_group_layouts: groups,
                    immediate_size: IMMEDIATE_SIZE,
                })),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(&format!("{name}_vertex")),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(&format!("{name}_fragment")),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format: Target::FORMAT, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let fill = pipeline(
            "fill",
            &[],
            size_of::<Fill>(),
            &[(offset_of!(Fill, cell), Format::Uint16x2), (offset_of!(Fill, cells), Format::Uint32), (offset_of!(Fill, color), Format::Uint8x4)],
            None,
        );
        let over = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let text = pipeline(
            "text",
            &[Some(&textures)],
            size_of::<Glyph>(),
            &[
                (offset_of!(Glyph, at), Format::Uint16x2),
                (offset_of!(Glyph, size), Format::Uint16x2),
                (offset_of!(Glyph, offset), Format::Sint16x2),
                (offset_of!(Glyph, cell), Format::Uint16x2),
                (offset_of!(Glyph, color), Format::Uint8x4),
                (offset_of!(Glyph, behind), Format::Uint8x4),
            ],
            over,
        );
        let picture = pipeline(
            "picture",
            &[Some(&pixels)],
            size_of::<Quad>(),
            &[
                (offset_of!(Quad, cell), Format::Float32x2),
                (offset_of!(Quad, offset), Format::Float32x2),
                (offset_of!(Quad, size), Format::Float32x2),
                (offset_of!(Quad, source), Format::Float32x4),
            ],
            over,
        );
        let nothing = texture_of(device, [1, 1], wgpu::TextureFormat::R8Unorm).create_view(&Default::default());
        Self { fill, text, picture, textures, pixels, smooth, nothing }
    }
}

/// The textures that the glyphs of a font are in: those of one color, and those
/// that have their own. Each is there once something is in it.
#[derive(Default)]
pub(crate) struct Textures {
    of: [Option<wgpu::Texture>; 2],
    /// Another whenever one of them is, and no two sheets have the same: what is bound
    /// can go from one to another.
    made: u64,
    /// It was said that one cannot be as large as the font's.
    full: bool,
    #[cfg(any(test, feature = "inspect"))]
    counted: Option<crate::context::Counted>,
}

/// A part of a texture, from its first corner to its last.
pub(crate) type Part = [[u32; 2]; 2];

fn texture_of(device: &wgpu::Device, [width, height]: [u32; 2], format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Glyphs or a picture"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

impl Textures {
    /// Take `part` of the pixels of a texture, which has `side` squared of them,
    /// or all if there is none of that size yet. One that would be too large for
    /// the GPU stays as it is, without the glyphs that are past its end.
    pub(crate) fn put(&mut self, context: &Context, colored: bool, side: u32, pixels: &[u8], part: Part) {
        let held = &mut self.of[usize::from(colored)];
        let mut part = part;
        if held.as_ref().is_none_or(|texture| texture.width() != side) {
            match context.fits([side, side]) {
                Ok(()) => {
                    static MADE: AtomicU64 = AtomicU64::new(1);
                    self.made = MADE.fetch_add(1, Ordering::Relaxed);
                    let format = if colored { wgpu::TextureFormat::Bgra8UnormSrgb } else { wgpu::TextureFormat::R8Unorm };
                    *held = Some(texture_of(context.device(), [side, side], format));
                    part = [[0, 0], [side, side]];
                }
                Err(error) if !self.full => {
                    self.full = true;
                    context.report("There is no room for more characters of a font", &error);
                }
                Err(_) => {}
            }
        }
        let Some(texture) = held else { return };
        let [[left, top], end] = part;
        let [right, bottom] = end.map(|end| end.min(texture.width()));
        if left >= right || top >= bottom {
            return;
        }
        let texel = if colored { 4 } else { 1 };
        context.queue().write_texture(
            wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x: left, y: top, z: 0 }, ..texture.as_image_copy() },
            pixels,
            wgpu::TexelCopyBufferLayout { offset: u64::from((top * side + left) * texel), bytes_per_row: Some(side * texel), rows_per_image: None },
            wgpu::Extent3d { width: right - left, height: bottom - top, depth_or_array_layers: 1 },
        );
        #[cfg(any(test, feature = "inspect"))]
        {
            let bytes = self.bytes();
            self.counted.get_or_insert_with(|| context.count()).has(bytes);
        }
    }

    /// What `Canvas` draws glyphs with.
    pub(crate) fn bound(&self, context: &Context, bound: &mut Bound) {
        if bound.group.is_some() && bound.made == self.made {
            return;
        }
        let pipelines = context.cells();
        let views = self.of.each_ref().map(|texture| texture.as_ref().map(|texture| texture.create_view(&Default::default())));
        let entry = |i: usize| wgpu::BindGroupEntry {
            binding: i as u32,
            resource: wgpu::BindingResource::TextureView(views[i].as_ref().unwrap_or(&pipelines.nothing)),
        };
        let group = context.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Glyphs"),
            layout: &pipelines.textures,
            entries: &[entry(0), entry(1)],
        });
        *bound = Bound { group: Some(group), made: self.made };
    }

    #[cfg(any(test, feature = "inspect"))]
    fn bytes(&self) -> u64 {
        self.of.iter().flatten().map(|texture| u64::from(texture.width()).pow(2) * u64::from(texture.format().block_copy_size(None).unwrap())).sum()
    }
}

/// Textures as something draws with them, which can go on when there are others.
#[derive(Default)]
pub(crate) struct Bound {
    group: Option<wgpu::BindGroup>,
    made: u64,
}

/// A buffer of vertices that grows.
#[derive(Default)]
struct Vertices {
    buffer: Option<wgpu::Buffer>,
    /// How many are drawn.
    count: u32,
}

impl Vertices {
    /// Have these from the next picture on.
    fn set<T: Copy>(&mut self, context: &Context, items: &[T]) {
        self.count = items.len() as u32;
        let size = size_of_val(items) as u64;
        if size == 0 {
            return;
        }
        let buffer = match &self.buffer {
            Some(buffer) if buffer.size() >= size => buffer,
            _ => self.buffer.insert(context.device().create_buffer(&wgpu::BufferDescriptor {
                label: Some("Cells"),
                size: size.next_power_of_two().max(256),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })),
        };
        context.queue().write_buffer(buffer, 0, bytes(items));
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, which: Range<u32>) {
        if let Some(buffer) = self.buffer.as_ref().filter(|_| !which.is_empty()) {
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..4, which);
        }
    }
}

/// `T` is one of the types here, none of which has a gap between its fields.
fn bytes<T: Copy>(items: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(items.as_ptr().cast(), size_of_val(items)) }
}

/// Draws pictures of cells, one after the other.
pub(crate) struct Canvas {
    context: Context,
    target: Option<Target>,
    fills: Vertices,
    glyphs: Vertices,
    cursor: Vertices,
    quads: Vertices,
    /// The layer of each of them, and its picture: see `Image::made`.
    placed: Vec<(Layer, u64)>,
    pictures: HashMap<u64, wgpu::BindGroup>,
    /// The first is for the text of a terminal, and the others for that of other sizes.
    pub(crate) bound: Vec<Bound>,
    #[cfg(any(test, feature = "inspect"))]
    counted: crate::context::Counted,
}

/// Rows of cells of one size, by what of `Canvas::set` they are. All of a terminal are one.
pub(crate) struct Band {
    /// Where its first cell is from the picture's, and the size of a cell, in pixels.
    pub(crate) at: [f32; 2],
    pub(crate) cell: [f32; 2],
    /// Which of `Canvas::bound` its glyphs are in.
    pub(crate) bound: usize,
    pub(crate) fills: Range<u32>,
    pub(crate) glyphs: Range<u32>,
}

/// All that a picture is drawn from but for `Canvas::set`.
pub(crate) struct View<'a> {
    pub(crate) size: [u32; 2],
    pub(crate) cell: [u32; 2],
    pub(crate) bands: &'a [Band],
    /// Nothing is drawn above the first cell, nor this many pixels under that.
    pub(crate) clip: Option<u32>,
    /// What is left of and above the first cell, in pixels.
    pub(crate) edge: [u32; 2],
    pub(crate) background: [u8; 3],
    pub(crate) cursor: Option<Cursor>,
}

#[derive(Clone, Copy)]
pub(crate) struct Cursor {
    /// Which of the bands its cell is in.
    pub(crate) band: usize,
    pub(crate) glyph: Glyph,
    /// For one that is under the text: how many cells it is on, and what color the
    /// text on it has.
    pub(crate) under: Option<(u32, [u8; 3])>,
}

impl Canvas {
    pub(crate) fn new(context: &Context) -> Self {
        Self {
            context: context.clone(),
            target: None,
            fills: Default::default(),
            glyphs: Default::default(),
            cursor: Default::default(),
            quads: Default::default(),
            placed: Default::default(),
            pictures: Default::default(),
            bound: Default::default(),
            #[cfg(any(test, feature = "inspect"))]
            counted: context.count(),
        }
    }

    /// Have these from the next picture on.
    pub(crate) fn set(&mut self, fills: &[Fill], glyphs: &[Glyph]) {
        self.fills.set(&self.context, fills);
        self.glyphs.set(&self.context, glyphs);
    }

    /// Have these pictures from the next picture on, and no others.
    pub(crate) fn place(&mut self, quads: &[Quad], placed: Vec<(Layer, &Image)>) {
        self.pictures.retain(|known, _| placed.iter().any(|(_, image)| image.made == *known));
        for (_, image) in &placed {
            self.pictures.entry(image.made).or_insert_with(|| {
                let Image { size, rgba, .. } = *image;
                let pipelines = self.context.cells();
                let texture = texture_of(self.context.device(), *size, wgpu::TextureFormat::Rgba8UnormSrgb);
                self.context.queue().write_texture(
                    texture.as_image_copy(),
                    rgba,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0] * 4), rows_per_image: None },
                    texture.size(),
                );
                self.context.device().create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Picture"),
                    layout: &pipelines.pixels,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&texture.create_view(&Default::default())) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&pipelines.smooth) },
                    ],
                })
            });
        }
        self.quads.set(&self.context, quads);
        self.placed = placed.into_iter().map(|(layer, image)| (layer, image.made)).collect();
    }

    fn draw_pictures(&self, pass: &mut wgpu::RenderPass<'_>, pipelines: &Pipelines, globals: &Globals, layer: Layer) {
        for (i, (_, number)) in self.placed.iter().enumerate().filter(|(_, (of, _))| *of == layer) {
            pass.set_pipeline(&pipelines.picture);
            pass.set_immediates(0, bytes(&[*globals]));
            pass.set_bind_group(0, &self.pictures[number], &[]);
            self.quads.draw(pass, i as u32..i as u32 + 1);
        }
    }

    pub(crate) fn draw(&mut self, view: &View<'_>) -> Frame {
        if self.target.as_ref().is_none_or(|target| target.size != view.size) {
            self.target = Some(Target::new(view.size));
        }
        let texture = self.context.acquire(self.target.as_mut().unwrap());
        self.cursor.set(&self.context, view.cursor.map(|cursor| cursor.glyph).as_slice());
        let under = view.cursor.and_then(|cursor| cursor.under.map(|under| (cursor.glyph.cell, under)));
        let (at, (cursor_cells, [r, g, b])) = under.unwrap_or(([0, 0], (0, [0; 3])));
        let ([width, height], [left, top]) = (view.size.map(|side| side as f32), view.edge.map(|side| side as f32));
        let globals = Globals {
            // As Ghostty calculates them: another order can make a pixel of a
            // picture another by one.
            scale: [2.0 / width, 2.0 / -height],
            shift: [-(width - 2.0 * left) / width, -(height - 2.0 * top) / -height],
            cell: view.cell.map(|side| side as f32),
            cursor: at.map(u32::from),
            cursor_cells,
            cursor_text: [r, g, b, 255],
        };
        let of = |number: usize, band: &Band| Globals {
            shift: [0, 1].map(|i| globals.shift[i] + band.at[i] * globals.scale[i]),
            cell: band.cell,
            // The cells of each line can be the same as those of the others.
            cursor_cells: if view.cursor.is_some_and(|cursor| cursor.band == number) { cursor_cells } else { 0 },
            ..globals
        };
        let pipelines = self.context.cells();
        let mut encoder = self.context.device().create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Cells"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &texture.render,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(linear(view.background)), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            if let Some(under) = view.clip {
                let top = view.edge[1].min(view.size[1]);
                pass.set_scissor_rect(0, top, view.size[0], under.min(view.size[1] - top));
            }
            self.draw_pictures(&mut pass, pipelines, &globals, Layer::UnderCells);
            pass.set_pipeline(&pipelines.fill);
            for (number, band) in view.bands.iter().enumerate() {
                pass.set_immediates(0, bytes(&[of(number, band)]));
                self.fills.draw(&mut pass, band.fills.clone());
            }
            self.draw_pictures(&mut pass, pipelines, &globals, Layer::UnderText);
            pass.set_pipeline(&pipelines.text);
            let put = |pass: &mut wgpu::RenderPass<'_>, number: usize, vertices: &Vertices, range| {
                let band = &view.bands[number];
                pass.set_immediates(0, bytes(&[of(number, band)]));
                pass.set_bind_group(0, self.bound[band.bound].group.as_ref().expect("the textures of a font"), &[]);
                vertices.draw(pass, range);
            };
            // A block is under all text, and the others are over it.
            if let Some(cursor) = view.cursor.filter(|_| cursor_cells > 0) {
                put(&mut pass, cursor.band, &self.cursor, 0..1);
            }
            for (number, band) in view.bands.iter().enumerate() {
                put(&mut pass, number, &self.glyphs, band.glyphs.clone());
            }
            if let Some(cursor) = view.cursor.filter(|_| cursor_cells == 0) {
                put(&mut pass, cursor.band, &self.cursor, 0..1);
            }
            self.draw_pictures(&mut pass, pipelines, &globals, Layer::OverText);
        }
        #[cfg(any(test, feature = "inspect"))]
        self.counted.has(self.bytes());
        self.context.finish(encoder.finish(), self.target.as_ref().unwrap(), texture)
    }

    /// Let go of the textures that are kept for the next pictures.
    pub(crate) fn rest(&mut self) {
        self.target.iter_mut().for_each(Target::rest);
        #[cfg(any(test, feature = "inspect"))]
        self.counted.has(self.bytes());
    }

    /// Of what it has on the GPU, but for pictures and the textures of its font.
    #[cfg(any(test, feature = "inspect"))]
    fn bytes(&self) -> u64 {
        let buffers = [&self.fills, &self.glyphs, &self.cursor, &self.quads].into_iter().filter_map(|vertices| vertices.buffer.as_ref()).map(wgpu::Buffer::size);
        buffers.sum::<u64>() + self.target.as_ref().map_or(0, Target::bytes)
    }
}

/// An opaque color as the target takes it, which is stored as it was.
fn linear(color: [u8; 3]) -> wgpu::Color {
    let [r, g, b] = color.map(|part| {
        let part = f64::from(part) / 255.0;
        if part > 0.04045 { ((part + 0.055) / 1.055).powf(2.4) } else { part / 12.92 }
    });
    wgpu::Color { r, g, b, a: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A device that draws in software if there is one.
    fn context(report: fn(&str, &str)) -> Context {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let ask = |software| {
            let options = wgpu::RequestAdapterOptions { force_fallback_adapter: software, ..Default::default() };
            pollster::block_on(instance.request_adapter(&options))
        };
        let adapter = ask(true).or_else(|_| ask(false)).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::IMMEDIATES,
            required_limits: wgpu::Limits { max_immediate_size: IMMEDIATE_SIZE, ..Default::default() },
            ..Default::default()
        }))
        .unwrap();
        Context::readable(device, queue, Default::default(), report)
    }

    #[test]
    fn a_texture_that_the_gpu_cannot_have_stays_as_it_was() {
        static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let context = &context(|what, why| SAID.lock().unwrap().push(format!("{what}: {why}")));
        let largest = context.device().limits().max_texture_dimension_2d;
        let errors = context.device().push_error_scope(wgpu::ErrorFilter::Validation);
        let mut textures = Textures::default();
        textures.put(context, false, 4, &[1; 16], [[0, 0], [2, 2]]);
        let made = textures.made;
        // A row is all that is read of these.
        let pixels = vec![2; largest as usize * 2];
        for part in [[[2, 0], [9, 1]], [[5, 0], [9, 1]]] {
            textures.put(context, false, largest * 2, &pixels, part);
            assert_eq!((textures.made, textures.bytes(), textures.full), (made, 16, true));
        }
        assert!(pollster::block_on(errors.pop()).is_none());
        // It is said once.
        assert_eq!(SAID.lock().unwrap().len(), 1);
    }
}
