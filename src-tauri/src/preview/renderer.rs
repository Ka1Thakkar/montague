//! Render thread: owns the wgpu device, uploads YUV planes as three R8
//! textures and draws them with a YUV→RGB shader.
//!
//! On macOS it draws into a surface on the native view under the webview. On
//! Linux it draws offscreen and hands each picture to a GTK widget under the
//! webview (see `linux.rs`), which works the same on X11 and Wayland.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

use super::{FrameSlot, RenderMsg, VideoFrame};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    scale: [f32; 2],
    offset: [f32; 2],
    matrix: u32,
    full_range: u32,
}

/// A drawn picture: BGRA, 8 bits a channel, rows `width * 4` bytes apart.
/// That is Cairo's `ARGB32` on little-endian machines.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// How the picture sits in the space it is drawn in: `zoom` times its fitted
/// size, with its centre `x` widths right of and `y` heights below the
/// space's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: 1.0, x: 0.0, y: 0.0 }
    }
}

/// Where the renderer's pictures go.
pub enum Output {
    /// A surface on a native view: presented directly.
    Surface(wgpu::Surface<'static>),
    /// Drawn offscreen, read back and handed to this function.
    Offscreen(Box<dyn FnMut(Image) + Send>),
}

enum Target {
    Surface { surface: wgpu::Surface<'static>, config: wgpu::SurfaceConfiguration },
    Offscreen {
        sink: Box<dyn FnMut(Image) + Send>,
        /// The texture drawn into and the buffer it is copied to, for the
        /// current size.
        texture: Option<(wgpu::Texture, wgpu::Buffer)>,
    },
}

/// Offscreen pictures are BGRA so they need no swizzle on the way to Cairo.
const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

struct Planes {
    size: (u32, u32),
    textures: [wgpu::Texture; 3],
    bind_group: wgpu::BindGroup,
}

pub struct Renderer {
    target: Target,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// The size drawn at, in pixels.
    size: (u32, u32),
    backend: wgpu::Backend,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    planes: Option<Planes>,
    frame: Option<Arc<VideoFrame>>,
    view: View,
    /// Nothing can be drawn until the UI has sent its first size.
    configured: bool,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    /// Frames presented in the last second.
    fps: u32,
    /// Mean CPU time to queue the plane uploads (`write_texture`), in
    /// milliseconds. Excludes surface acquire, submit and GPU time.
    upload_ms: f64,
    backend: String,
}

impl Renderer {
    pub fn new(instance: wgpu::Instance, output: Output) -> Result<Self, String> {
        let surface = match &output {
            Output::Surface(surface) => Some(surface),
            Output::Offscreen(_) => None,
        };
        let request = |force_fallback_adapter| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: surface,
                force_fallback_adapter,
                ..Default::default()
            }))
        };
        // A software adapter (such as Mesa's lavapipe) is slow but better
        // than no picture, so it is the fallback.
        let adapter = request(false)
            .or_else(|_| request(true))
            .map_err(|e| format!("no GPU adapter: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("montague-preview"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU device: {e}"))?;

        // Video samples are already gamma-encoded, so draw into a non-sRGB
        // target and pass values through unchanged.
        let (target, format) = match output {
            Output::Surface(surface) => {
                let caps = surface.get_capabilities(&adapter);
                let format = caps
                    .formats
                    .iter()
                    .copied()
                    .find(|f| !f.has_srgb_suffix())
                    .unwrap_or(caps.formats[0]);
                let config = wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    format,
                    width: 1,
                    height: 1,
                    present_mode: wgpu::PresentMode::Fifo,
                    desired_maximum_frame_latency: 2,
                    alpha_mode: wgpu::CompositeAlphaMode::Opaque,
                    view_formats: vec![],
                    color_space: wgpu::SurfaceColorSpace::Auto,
                };
                (Target::Surface { surface, config }, format)
            }
            Output::Offscreen(sink) => (Target::Offscreen { sink, texture: None }, OFFSCREEN_FORMAT),
        };

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("yuv"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("yuv"),
            entries: &[
                tex_entry(0),
                tex_entry(1),
                tex_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("yuv"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("yuv"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("yuv"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("params"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            target,
            device,
            queue,
            size: (1, 1),
            backend: adapter.get_info().backend,
            pipeline,
            layout,
            sampler,
            params,
            planes: None,
            frame: None,
            view: View::default(),
            configured: false,
        })
    }

    /// Zooms and moves the picture from the next draw on.
    pub fn set_view(&mut self, view: View) {
        self.view = view;
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let max = self.device.limits().max_texture_dimension_2d;
        let (width, height) = (width.clamp(1, max), height.clamp(1, max));
        if self.configured && (width, height) == self.size {
            return;
        }
        self.size = (width, height);
        self.configured = true;
        match &mut self.target {
            Target::Surface { surface, config } => {
                config.width = width;
                config.height = height;
                surface.configure(&self.device, config);
            }
            Target::Offscreen { texture, .. } => {
                let drawn = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("offscreen"),
                    size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: OFFSCREEN_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("readback"),
                    size: padded_row(width) as u64 * height as u64,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                *texture = Some((drawn, readback));
            }
        }
    }

    fn ensure_planes(&mut self, frame: &VideoFrame) {
        let size = (frame.planes[0].width, frame.planes[0].height);
        if self.planes.as_ref().is_some_and(|p| p.size == size) {
            return;
        }
        let textures = frame.planes.each_ref().map(|plane| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("plane"),
                size: wgpu::Extent3d { width: plane.width, height: plane.height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        });
        let views = textures.each_ref().map(|t| t.create_view(&Default::default()));
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("yuv"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&views[0]) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&views[1]) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&views[2]) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 4, resource: self.params.as_entire_binding() },
            ],
        });
        self.planes = Some(Planes { size, textures, bind_group });
    }

    fn upload(&mut self, frame: &VideoFrame) -> Result<(), String> {
        let max = self.device.limits().max_texture_dimension_2d;
        let (w, h) = (frame.planes[0].width, frame.planes[0].height);
        if w > max || h > max {
            return Err(format!("{w}x{h} video is larger than this GPU's {max}px texture limit"));
        }
        self.ensure_planes(frame);
        let planes = self.planes.as_ref().unwrap();
        for (plane, texture) in frame.planes.iter().zip(&planes.textures) {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &plane.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(plane.stride),
                    rows_per_image: Some(plane.height),
                },
                wgpu::Extent3d { width: plane.width, height: plane.height, depth_or_array_layers: 1 },
            );
        }
        Ok(())
    }

    /// Shows `frame` from the next draw on. Uploads it first.
    pub fn show(&mut self, frame: Arc<VideoFrame>) -> Result<(), String> {
        self.upload(&frame)?;
        self.frame = Some(frame);
        Ok(())
    }

    /// Records drawing the current frame (or black) into `view`.
    fn encode(&self, view: &wgpu::TextureView) -> wgpu::CommandEncoder {
        if let Some(frame) = &self.frame {
            // Letterbox: fit the display aspect inside the target.
            let video_aspect = frame.display_aspect;
            let target_aspect = self.size.0 as f64 / self.size.1 as f64;
            let scale = if video_aspect > target_aspect {
                [1.0, (target_aspect / video_aspect) as f32]
            } else {
                [(video_aspect / target_aspect) as f32, 1.0]
            };
            let View { zoom, x, y } = self.view;
            let scale = scale.map(|s| s * zoom);
            // Clip space is two wide and points up.
            let offset = [x * 2.0, y * -2.0];
            let params = Params { scale, offset, matrix: frame.matrix, full_range: frame.full_range as u32 };
            self.queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        }

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("preview"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if let (Some(_), Some(planes)) = (&self.frame, &self.planes) {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &planes.bind_group, &[]);
                pass.draw(0..4, 0..1);
            }
        }
        encoder
    }

    /// Draws the current frame (or black). Returns whether a picture was
    /// presented, or handed over when drawing offscreen.
    pub fn draw(&mut self) -> bool {
        if !self.configured {
            return false;
        }
        match &self.target {
            Target::Surface { surface, config } => {
                let surface_texture = match surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
                    wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                        surface.configure(&self.device, config);
                        return false;
                    }
                    _ => return false,
                };
                let view = surface_texture.texture.create_view(&Default::default());
                let encoder = self.encode(&view);
                self.queue.submit([encoder.finish()]);
                self.queue.present(surface_texture);
                true
            }
            Target::Offscreen { texture: Some((drawn, readback)), .. } => {
                let image = match self.draw_offscreen(drawn, readback) {
                    Ok(image) => image,
                    Err(e) => {
                        eprintln!("[preview] offscreen draw: {e}");
                        return false;
                    }
                };
                if let Target::Offscreen { sink, .. } = &mut self.target {
                    sink(image);
                }
                true
            }
            Target::Offscreen { texture: None, .. } => false,
        }
    }

    fn draw_offscreen(&self, drawn: &wgpu::Texture, readback: &wgpu::Buffer) -> Result<Image, String> {
        let (width, height) = self.size;
        let row = padded_row(width);
        let mut encoder = self.encode(&drawn.create_view(&Default::default()));
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: drawn,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(height) },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);

        let (tx, rx) = std::sync::mpsc::channel();
        readback.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;

        let tight = width as usize * 4;
        let mut data = Vec::with_capacity(tight * height as usize);
        {
            let mapped = readback.get_mapped_range(..).map_err(|e| e.to_string())?;
            for line in mapped.chunks(row as usize).take(height as usize) {
                data.extend_from_slice(&line[..tight]);
            }
        }
        readback.unmap();
        Ok(Image { width, height, data })
    }
}

/// Bytes per row in a readback buffer: wgpu copies whole rows of 256 bytes.
fn padded_row(width: u32) -> u32 {
    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

pub fn run(
    instance: wgpu::Instance,
    output: Output,
    rx: Receiver<RenderMsg>,
    slot: Arc<FrameSlot>,
    app: AppHandle,
) {
    let mut renderer = match Renderer::new(instance, output) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[preview] renderer init failed: {e}");
            let _ = app.emit("preview://error", e);
            return;
        }
    };
    let backend = renderer.backend.to_str().to_string();
    let log_stats = std::env::var_os("MONTAGUE_PREVIEW_STATS").is_some();
    let mut window_start = Instant::now();
    let (mut presented, mut upload_total, mut uploads) = (0u32, Duration::ZERO, 0u32);
    // Survives a failed draw (e.g. no drawable yet) so it is retried.
    let mut dirty = false;
    let mut size_error_reported = false;

    loop {
        // Block for the next message, then drain the queue so we only ever
        // draw the latest frame at the latest size.
        let first = match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(msg) => Some(msg),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut size = None;
        for msg in first.into_iter().chain(rx.try_iter()) {
            match msg {
                RenderMsg::Resize { width, height } => size = Some((width, height)),
                RenderMsg::View(view) => {
                    renderer.set_view(view);
                    dirty = true;
                }
                RenderMsg::FrameReady => {}
            }
        }
        if let Some((width, height)) = size {
            renderer.resize(width, height);
            dirty = true;
        }
        if let Some(frame) = slot.take() {
            let t = Instant::now();
            match renderer.show(frame) {
                Ok(()) => {
                    upload_total += t.elapsed();
                    uploads += 1;
                    dirty = true;
                }
                Err(e) if !size_error_reported => {
                    size_error_reported = true;
                    eprintln!("[preview] {e}");
                    let _ = app.emit("preview://error", e);
                }
                Err(_) => {}
            }
        }
        if dirty && renderer.draw() {
            presented += 1;
            dirty = false;
        }

        if window_start.elapsed() >= Duration::from_secs(1) {
            let upload_ms = if uploads > 0 { upload_total.as_secs_f64() * 1000.0 / uploads as f64 } else { 0.0 };
            if log_stats && presented > 0 {
                eprintln!(
                    "[render] {presented} presents/s, upload {upload_ms:.2} ms, at {}x{}",
                    renderer.size.0, renderer.size.1
                );
            }
            let _ = app.emit("preview://stats", Stats { fps: presented, upload_ms, backend: backend.clone() });
            window_start = Instant::now();
            presented = 0;
            uploads = 0;
            upload_total = Duration::ZERO;
        }
    }
}
