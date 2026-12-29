//! The wgpu device as those who draw panes have it, and the frames that they
//! draw.
//!
//! Frames are rendered into textures pooled per target. A finished frame is
//! handed to egui as that texture, without a copy; the texture returns to the
//! pool when the frame is dropped. The queue orders every submission, so neither
//! side waits on the GPU: a pooled texture rendered again after that is written
//! by a submission that follows egui's read.
use std::sync::{Arc, Mutex, OnceLock};

/// Textures kept per target: one the host shows, one waiting to be taken, and
/// one being rendered. More are created if needed, then dropped.
const POOLED: usize = 3;

/// What says that something could not be drawn: what, and why. Any thread may call it.
pub type Report = fn(&str, &str);

/// Clones share all of it.
#[derive(Clone)]
pub struct Context {
    core: Arc<Core>,
}

struct Core {
    submission: Arc<Mutex<()>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    report: Report,
    /// What frame textures are used for.
    frame_usage: wgpu::TextureUsages,
    /// Made when something first draws with them: see `cells`.
    cells: OnceLock<crate::cells::Pipelines>,
    /// The bytes of what each `Counted` is of, and the number of the next.
    #[cfg(any(test, feature = "inspect"))]
    counted: Mutex<(std::collections::HashMap<u64, u64>, u64)>,
}

/// A texture of a target's pool.
pub(crate) struct Pooled {
    /// The view rendered to, in the target's format.
    pub(crate) render: wgpu::TextureView,
    /// The view the host samples: the stored bytes, without sRGB decoding,
    /// which is what the compositor writes to the window.
    sample: wgpu::TextureView,
}

/// What frames of one size are rendered to.
pub(crate) struct Target {
    pub(crate) size: [u32; 2],
    /// A texture is free when the pool holds its only reference.
    pool: Vec<Arc<Pooled>>,
}

/// A finished frame. Dropping it returns its texture to the pool of what drew it,
/// to be rendered again, so drop it only after the egui frame that last sampled
/// it has been submitted.
pub struct Frame {
    texture: Arc<Pooled>,
    pub size: [u32; 2],
    #[cfg(any(test, feature = "inspect"))]
    _counted: Counted,
}

impl Frame {
    /// What to sample it by, in the shader of whoever shows it: the bytes of its colors,
    /// which are sRGB, and as they are.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.texture.sample
    }
}

impl Context {
    /// One that draws on `device`, which has `wgpu::Features::IMMEDIATES` and as many
    /// bytes of them as `IMMEDIATE_SIZE` says. `submission` is held for each submission
    /// to `queue`: a host that presents a window on another thread holds it too.
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, submission: Arc<Mutex<()>>, report: Report) -> Self {
        Self::with_frame_usage(device, queue, submission, report, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
    }

    fn with_frame_usage(device: wgpu::Device, queue: wgpu::Queue, submission: Arc<Mutex<()>>, report: Report, frame_usage: wgpu::TextureUsages) -> Self {
        Self {
            core: Arc::new(Core {
                submission,
                device,
                queue,
                report,
                frame_usage,
                cells: OnceLock::new(),
                #[cfg(any(test, feature = "inspect"))]
                counted: Default::default(),
            }),
        }
    }

    /// Whether a texture can be of so many pixels. wgpu only logs one that is
    /// too large or has none, and then nothing in the window is drawn.
    pub fn fits(&self, [width, height]: [u32; 2]) -> Result<(), String> {
        let limit = self.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 {
            return Err(format!("{width} by {height} pixels"));
        }
        if width.max(height) > limit {
            return Err(format!("{width} by {height} pixels, of {limit} at the most"));
        }
        Ok(())
    }

    pub(crate) fn report(&self, what: &str, why: &str) {
        (self.core.report)(what, why);
    }

    /// What it draws on.
    pub fn device(&self) -> &wgpu::Device {
        &self.core.device
    }

    pub(crate) fn queue(&self) -> &wgpu::Queue {
        &self.core.queue
    }

    pub(crate) fn cells(&self) -> &crate::cells::Pipelines {
        self.core.cells.get_or_init(|| crate::cells::Pipelines::new(&self.core.device))
    }

    pub(crate) fn acquire(&self, target: &mut Target) -> Arc<Pooled> {
        target.acquire(&self.core.device, self.core.frame_usage)
    }

    fn submit(&self, commands: wgpu::CommandBuffer) {
        let _submission = self.core.submission.lock().unwrap_or_else(|e| e.into_inner());
        self.core.queue.submit([commands]);
    }

    /// Submit what renders to a texture of `target`, and give the frame that it is.
    pub(crate) fn finish(&self, commands: wgpu::CommandBuffer, target: &Target, texture: Arc<Pooled>) -> Frame {
        self.submit(commands);
        Frame {
            texture,
            size: target.size,
            #[cfg(any(test, feature = "inspect"))]
            _counted: self.count(),
        }
    }
}

/// For looking at what was drawn.
#[cfg(any(test, feature = "inspect"))]
impl Context {
    /// One whose frames can be read back.
    pub fn readable(device: wgpu::Device, queue: wgpu::Queue, submission: Arc<Mutex<()>>, report: Report) -> Self {
        use wgpu::TextureUsages as Usage;
        Self::with_frame_usage(device, queue, submission, report, Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING | Usage::COPY_SRC)
    }

    /// The bytes of a frame, row by row, as RGBA.
    pub fn read(&self, frame: &Frame) -> Vec<u8> {
        let [width, height] = frame.size;
        let row = width * 4;
        let stride = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.core.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Frame bytes"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.core.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            frame.texture.render.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.submit(encoder.finish());
        buffer.slice(..).map_async(wgpu::MapMode::Read, |mapped| mapped.unwrap());
        self.core.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = buffer.slice(..).get_mapped_range().unwrap();
        mapped.chunks_exact(stride as usize).flat_map(|line| &line[..row as usize]).copied().collect()
    }

    /// How many canvases, fonts and frames there are, and the bytes of the buffers
    /// and textures that they have.
    pub fn usage(&self) -> (usize, u64) {
        let counted = &self.core.counted.lock().unwrap().0;
        (counted.len(), counted.values().sum())
    }

    pub(crate) fn count(&self) -> Counted {
        let (counted, next) = &mut *self.core.counted.lock().unwrap();
        *next += 1;
        counted.insert(*next, 0);
        Counted(self.clone(), *next)
    }
}

/// Something with resources of the GPU's: see `Context::usage`.
#[cfg(any(test, feature = "inspect"))]
pub(crate) struct Counted(Context, u64);

#[cfg(any(test, feature = "inspect"))]
impl Counted {
    pub(crate) fn has(&self, bytes: u64) {
        self.0.core.counted.lock().unwrap().0.insert(self.1, bytes);
    }
}

#[cfg(any(test, feature = "inspect"))]
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.core.counted.lock().unwrap().0.remove(&self.1);
    }
}

impl Target {
    /// Of its frames, whose bytes are sRGB.
    pub(crate) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

    pub(crate) fn new(size: [u32; 2]) -> Self {
        Self { size, pool: Vec::new() }
    }

    #[cfg(any(test, feature = "inspect"))]
    pub(crate) fn bytes(&self) -> u64 {
        self.pool.len() as u64 * u64::from(self.size[0]) * u64::from(self.size[1]) * 4
    }

    /// Let go of the textures that no frame holds.
    pub(crate) fn rest(&mut self) {
        self.pool.retain(|texture| Arc::strong_count(texture) > 1);
    }

    /// A texture that no frame holds, created if every one is in use.
    fn acquire(&mut self, device: &wgpu::Device, usage: wgpu::TextureUsages) -> Arc<Pooled> {
        if let Some(free) = self.pool.iter().find(|t| Arc::strong_count(t) == 1) {
            return free.clone();
        }
        let sample_format = Self::FORMAT.remove_srgb_suffix();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Frame"),
            size: wgpu::Extent3d { width: self.size[0], height: self.size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Self::FORMAT,
            usage,
            view_formats: &[sample_format],
        });
        let pooled = Arc::new(Pooled {
            render: texture.create_view(&Default::default()),
            sample: texture.create_view(&wgpu::TextureViewDescriptor { format: Some(sample_format), ..Default::default() }),
        });
        self.pool.push(pooled.clone());
        // Drop surplus free textures once the host catches up.
        while self.pool.len() > POOLED {
            let Some(index) = self.pool.iter().position(|t| Arc::strong_count(t) == 1 && !Arc::ptr_eq(t, &pooled)) else {
                break;
            };
            self.pool.swap_remove(index);
        }
        pooled
    }
}
