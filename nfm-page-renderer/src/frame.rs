//! Frames painted in egui: pixel for pixel, or small.
use nfm_line_renderer::{Context, Frame};
use egui_wgpu::wgpu;
use std::sync::Arc;

/// The pipeline that draws frames into egui's pass. A host puts one into the callback
/// resources of its `egui_wgpu::Renderer`: nothing is painted without it.
pub struct Compositor {
    /// Pixel for pixel, and then a miniature by its reads along each side.
    pipelines: Vec<wgpu::RenderPipeline>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    smooth: wgpu::Sampler,
}

/// Per-draw values, as immediate data. Must match `Pane` in the shader.
#[repr(C)]
#[derive(Clone, Copy)]
struct PaneImmediates {
    pane_size: [f32; 2],
    texture_scale: [f32; 2],
    background: [f32; 4],
    radius: f32,
    _padding: [f32; 3],
}

/// How many bytes of immediate data a device has to have for this crate, which is more
/// than rows are drawn with.
pub const IMMEDIATE_SIZE: u32 = size_of::<PaneImmediates>() as u32;
const _: () = assert!(nfm_line_renderer::IMMEDIATE_SIZE <= IMMEDIATE_SIZE);

/// The pane that a miniature shows, as large as it is in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shrunk {
    /// In pixels.
    pub size: [f32; 2],
    /// Of its corners, in pixels.
    pub radius: f32,
}

/// The most reads along each side of what one pixel of a miniature covers.
/// Each averages two pixels a side, so this holds to an eighth of the size.
const MOST_READS: usize = 4;

const SHADER: &str = r#"
struct Pane {
    pane_size: vec2<f32>,
    texture_scale: vec2<f32>,
    background: vec4<f32>,
    radius: f32,
}
var<immediate> pane: Pane;
@group(0) @binding(0) var frame_texture: texture_2d<f32>;
@group(0) @binding(1) var frame_sampler: sampler;
@group(0) @binding(2) var smooth_sampler: sampler;
struct Vertex { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs(@builtin(vertex_index) i: u32) -> Vertex {
    let p = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0))[i];
    var out: Vertex;
    out.position = vec4(p, 0.0, 1.0);
    out.uv = vec2((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}
@fragment fn fs(in: Vertex) -> @location(0) vec4<f32> {
    let half = pane.pane_size * 0.5;
    let q = abs(in.uv * pane.pane_size - half) - (half - vec2(pane.radius));
    // Distance in pixels outside the rounded rectangle; pixels straddling
    // the edge are partly covered, so corners are antialiased.
    let distance = length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - pane.radius;
    let coverage = clamp(0.5 - distance, 0.0, 1.0);
    if (coverage == 0.0) { discard; }
    let p = in.uv * pane.texture_scale;
    let c = read(p);
    // Colors are premultiplied, so coverage scales every channel.
    return select(c, pane.background, p.x >= 1.0 || p.y >= 1.0) * coverage;
}
"#;

/// The shader's `read`: the frame's color at `p`. Without `reads` it is the
/// pixel there. With them it is a miniature's, one pixel of which covers
/// several of the frame's: the average of that many smoothed reads along each
/// side, spread over what it covers.
///
/// They are written out, as a loop over them takes many times as long where a
/// processor draws: it held up the window by a second (Microsoft Basic Render
/// Driver, a miniature 2840 pixels wide).
fn read(reads: usize) -> String {
    if reads == 0 {
        return "fn read(p: vec2<f32>) -> vec4<f32> { return textureSampleLevel(frame_texture, frame_sampler, p, 0.0); }".into();
    }
    let at = |i: usize| (i as f32 + 0.5) / reads as f32 - 0.5;
    let sum: Vec<String> = (0..reads * reads)
        .map(|i| format!("textureSampleLevel(frame_texture, smooth_sampler, p + vec2({:?}, {:?}) * covered, 0.0)", at(i % reads), at(i / reads)))
        .collect();
    format!(
        "fn read(p: vec2<f32>) -> vec4<f32> {{ let covered = pane.texture_scale / pane.pane_size; return ({}) / {:?}; }}",
        sum.join(" + "),
        (reads * reads) as f32
    )
}

/// How many reads along each side a miniature takes that shows `pane` pixels
/// on `shown`: enough to miss none of them, and no more, as each costs.
fn reads(pane: [f32; 2], shown: [f32; 2]) -> usize {
    let covered = (pane[0] / shown[0]).max(pane[1] / shown[1]);
    ((covered / 2.0).ceil() as usize).clamp(1, MOST_READS)
}

impl Compositor {
    /// For windows of `format`. Without `miniatures` there is less of it to make, and
    /// `miniature` paints as if each pixel were one of the frame's.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat, miniatures: bool) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Frame composition"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Frame composition"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: IMMEDIATE_SIZE,
        });
        let pipeline = |reads| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Frame composition"),
                source: wgpu::ShaderSource::Wgsl(format!("{SHADER}{}", read(reads)).into()),
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Frame composition"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    // Frames cover what egui drew beneath, except at partly
                    // covered corner pixels, which blend with it.
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = (0..=if miniatures { MOST_READS } else { 0 }).map(pipeline).collect();
        // Frames keep their pixel size while a pane resizes, so sampling is 1:1.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Frame composition"),
            ..Default::default()
        });
        // A miniature is not.
        let smooth = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Frame miniature"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipelines,
            layout,
            sampler,
            smooth,
        }
    }
}

/// What paints a frame, until it is given another.
pub struct FramePainter {
    context: Context,
    radius: f32,
    /// See `set_fill`.
    fill: egui::Color32,
    current: Option<Frame>,
    /// Bindings for `current`, created when first drawn.
    group: Option<wgpu::BindGroup>,
}

impl FramePainter {
    pub fn set_corner_radius(&mut self, radius: f32) {
        self.radius = radius;
    }

    /// What is past the frame where it is smaller than what it is drawn in.
    /// Until this says, black.
    pub fn set_fill(&mut self, color: egui::Color32) {
        self.fill = color;
    }

    pub fn new(context: &Context) -> Self {
        Self {
            context: context.clone(),
            radius: 0.0,
            fill: egui::Color32::BLACK,
            current: None,
            group: None,
        }
    }

    /// Show `frame` from now on. The frame it replaces was last sampled by an
    /// egui frame that has already been submitted, so it is released here.
    pub fn show(&mut self, frame: Frame) {
        self.group = None;
        self.current = Some(frame);
    }

    /// The size of the frame shown and its bytes, for a context whose frames
    /// can be read: see `Context::readable`.
    #[cfg(any(test, feature = "inspect"))]
    pub fn read(&self) -> Option<([u32; 2], Vec<u8>)> {
        let frame = self.current.as_ref()?;
        Some((frame.size, self.context.read(frame)))
    }

    /// Show nothing.
    pub fn destroy(&mut self) {
        self.group = None;
        self.current = None;
    }

    /// Draw the current frame over the callback's rectangle: pixel for pixel,
    /// or as it is in the pane that is `shrunk` to that rectangle.
    fn paint(
        &mut self,
        info: &egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        compositor: &Compositor,
        shrunk: Option<Shrunk>,
    ) {
        let Some(frame) = &self.current else {
            return;
        };
        let viewport = info.viewport_in_pixels();
        let (width, height) = (viewport.width_px as f32, viewport.height_px as f32);
        let group = self.group.get_or_insert_with(|| {
            self.context
                .device()
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Frame"),
                    layout: &compositor.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(frame.view()),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&compositor.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&compositor.smooth),
                        },
                    ],
                })
        });
        let background = self.fill;
        let immediates = PaneImmediates {
            pane_size: [width, height],
            // A miniature shows as much of the frame as the pane does.
            texture_scale: frame_texture_scale(frame.size, shrunk.map_or([width, height], |pane| pane.size)),
            background: [
                f32::from(background.r()) / 255.0,
                f32::from(background.g()) / 255.0,
                f32::from(background.b()) / 255.0,
                1.0,
            ],
            radius: shrunk.map_or(self.radius, |pane| pane.radius * width / pane.size[0]).min(width.min(height) / 2.0),
            _padding: [0.0; 3],
        };
        let reads = shrunk.map_or(0, |pane| reads(pane.size, [width, height]));
        pass.set_pipeline(&compositor.pipelines[reads.min(compositor.pipelines.len() - 1)]);
        pass.set_bind_group(0, &*group, &[]);
        pass.set_immediates(0, as_bytes(&immediates));
        pass.draw(0..3, 0..1);
    }
}

fn as_bytes(value: &PaneImmediates) -> &[u8] {
    // PaneImmediates is plain f32 data without padding bytes.
    unsafe {
        std::slice::from_raw_parts(
            (value as *const PaneImmediates).cast::<u8>(),
            std::mem::size_of::<PaneImmediates>(),
        )
    }
}

/// Renderer frames arrive asynchronously. Sample the previous frame at its
/// original pixel size instead of stretching it during resize.
fn frame_texture_scale(frame: [u32; 2], viewport: [f32; 2]) -> [f32; 2] {
    [
        viewport[0].max(0.0) / frame[0].max(1) as f32,
        viewport[1].max(0.0) / frame[1].max(1) as f32,
    ]
}

/// What a shape of egui's has to paint a frame with.
pub type PaintCallback = Arc<dyn std::any::Any + Send + Sync>;

struct Callback {
    painter: Arc<egui::mutex::Mutex<FramePainter>>,
    /// See `FramePainter::paint`.
    shrunk: Option<Shrunk>,
}

impl egui_wgpu::CallbackTrait for Callback {
    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(compositor) = resources.get::<Compositor>() {
            self.painter.lock().paint(&info, pass, compositor, self.shrunk);
        }
    }
}

/// The paint callback that draws `painter`'s current frame. The caller sets
/// the rectangle when adding it to a painter.
pub fn callback(painter: Arc<egui::mutex::Mutex<FramePainter>>) -> PaintCallback {
    let callback = Callback { painter, shrunk: None };
    egui_wgpu::Callback::new_paint_callback(egui::Rect::NOTHING, callback).callback
}

/// A paint callback that draws `pane`, which shows `painter`'s current frame,
/// scaled to the rectangle it is given.
pub fn miniature(painter: Arc<egui::mutex::Mutex<FramePainter>>, pane: Shrunk) -> PaintCallback {
    let callback = Callback { painter, shrunk: Some(pane) };
    egui_wgpu::Callback::new_paint_callback(egui::Rect::NOTHING, callback).callback
}

/// The frame that is shown, and what paints it. It is the main thread's: a
/// frame that is replaced is released at once, which is only right once the
/// egui frame that last sampled it has been submitted.
pub struct Picture {
    painter: Arc<egui::mutex::Mutex<FramePainter>>,
    /// Another for every frame, and the same until there is one.
    callback: PaintCallback,
    /// The pane that `callback` paints small, if it does.
    shrunk: Option<Shrunk>,
}

impl Picture {
    /// With nothing to show yet.
    pub fn new(context: &Context) -> Self {
        let painter = Arc::new(egui::mutex::Mutex::new(FramePainter::new(context)));
        Self { callback: callback(painter.clone()), shrunk: None, painter }
    }

    pub fn show(&mut self, frame: Frame) {
        self.painter.lock().show(frame);
        // The window presents what it shows again only once a shape in it is
        // another, and it does not look at frames.
        self.callback = callback(self.painter.clone());
        self.shrunk = None;
    }

    pub fn callback(&self) -> PaintCallback {
        self.callback.clone()
    }

    /// As `FramePainter::set_fill`.
    pub fn set_fill(&self, color: egui::Color32) {
        self.painter.lock().set_fill(color);
    }

    /// What paints `pane`, with the frame in it, scaled to its place.
    pub fn small(&mut self, pane: Shrunk) -> PaintCallback {
        if self.shrunk != Some(pane) {
            self.callback = miniature(self.painter.clone(), pane);
            self.shrunk = Some(pane);
        }
        self.callback()
    }

    /// Show nothing.
    pub fn clear(&self) {
        self.painter.lock().destroy();
    }

    #[cfg(any(test, feature = "inspect"))]
    pub fn read(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.painter.lock().read()
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // A callback that has yet to run may still hold the painter.
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn resizing_keeps_old_frame_pixels_at_the_same_size() {
        for viewport in [[400.0, 300.0], [800.0, 600.0], [1200.0, 900.0]] {
            let scale = super::frame_texture_scale([800, 600], viewport);
            // A texel at x=80/y=60 stays at that pixel position in every pane.
            assert!((0.1 / scale[0] * viewport[0] - 80.0).abs() < 0.001);
            assert!((0.1 / scale[1] * viewport[1] - 60.0).abs() < 0.001);
        }
    }

    #[test]
    fn a_miniature_takes_the_reads_its_size_calls_for() {
        let reads = |scale: f32| super::reads([800.0, 600.0], [800.0 * scale, 600.0 * scale]);
        assert_eq!([1.0, 0.74, 0.5].map(reads), [1; 3]);
        assert_eq!([0.49, 0.25].map(reads), [2; 2]);
        assert_eq!([0.24, 0.125, 0.01].map(reads), [3, 4, 4]);
    }
}
