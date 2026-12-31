//! Draws the picture with wgpu: each layer's YUV planes are uploaded as R8
//! textures and drawn, bottom to top, with a YUV→RGB shader. The preview has
//! a thread for it; export and the pictures agents see use a [`Compositor`].
//!
//! On macOS it draws into a surface on the native view under the webview. On
//! Linux it draws offscreen and hands each picture to a GTK widget under the
//! webview (see `linux.rs`), which works the same on X11 and Wayland.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

use super::lut::Cube;
use super::{FrameSlot, Layer, Look, Picture, Plane, RenderMsg, VideoFrame};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    basis: [f32; 4],
    part: [f32; 4],
    offset: [f32; 2],
    opacity: f32,
    matrix: u32,
    full_range: u32,
    soften: u32,
    _pad: [u32; 2],
    tint: [f32; 4],
    gain: [f32; 4],
    tone: [f32; 4],
    lut_from: [f32; 4],
    lut_to: [f32; 4],
    edge: [f32; 4],
    hole_at: [f32; 4],
    hole: [f32; 4],
}

/// A drawn picture: BGRA, 8 bits a channel, rows `width * 4` bytes apart.
/// That is Cairo's `ARGB32` on little-endian machines.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Image {
    /// Copies it into a BGRA frame of the same size.
    pub fn copy_into(&self, frame: &mut ffmpeg_next::frame::Video) {
        let (stride, row) = (frame.stride(0), self.width as usize * 4);
        for (to, from) in frame.data_mut(0).chunks_mut(stride).zip(self.data.chunks(row)) {
            to[..row].copy_from_slice(from);
        }
    }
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

/// The textures of one layer: the three planes and how solid it is.
struct Planes {
    /// Each texture's size; frames of the same sizes can use them again.
    sizes: [(u32, u32); 4],
    textures: [wgpu::Texture; 4],
    params: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// What they hold, so a frame that stays on screen isn't uploaded again.
    frame: Option<Arc<VideoFrame>>,
}

/// Solid all over.
static SOLID: Plane = Plane { data: Vec::new(), stride: 1, width: 1, height: 1 };

fn planes_of(frame: &VideoFrame) -> [&Plane; 4] {
    let [y, u, v] = &frame.planes;
    [y, u, v, frame.alpha.as_ref().unwrap_or(&SOLID)]
}

/// A connection to the graphics drivers.
pub fn instance() -> wgpu::Instance {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    // Debug builds would name each object they make for graphics debuggers.
    // Many versions of Linux's Vulkan loader crash on that when another
    // thread makes or drops a device just then.
    if cfg!(target_os = "linux") {
        desc.flags.remove(wgpu::InstanceFlags::DEBUG);
    }
    wgpu::Instance::new(desc)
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
    /// One for each layer of the picture.
    planes: Vec<Planes>,
    lut_layout: wgpu::BindGroupLayout,
    /// Bound for a layer with no LUT.
    no_lut: wgpu::BindGroup,
    /// The LUTs last used, the latest at the end.
    luts: Vec<(Arc<Cube>, wgpu::BindGroup)>,
    picture: Option<Arc<Picture>>,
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
                tex_entry(5),
            ],
        });
        let lut_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lut"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D3,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("yuv"),
            bind_group_layouts: &[Some(&layout), Some(&lut_layout)],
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
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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

        let no_lut = bind_lut(&device, &queue, &lut_layout, 1, &[[0; 4]]);
        Ok(Self {
            target,
            device,
            queue,
            size: (1, 1),
            backend: adapter.get_info().backend,
            pipeline,
            layout,
            sampler,
            planes: Vec::new(),
            lut_layout,
            no_lut,
            luts: Vec::new(),
            picture: None,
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

    fn make_planes(&self, sizes: [(u32, u32); 4]) -> Planes {
        let textures = sizes.map(|(width, height)| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("plane"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        });
        let params = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("params"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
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
                wgpu::BindGroupEntry { binding: 4, resource: params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&views[3]) },
            ],
        });
        Planes { sizes, textures, params, bind_group, frame: None }
    }

    fn upload(&self, frame: &Arc<VideoFrame>, planes: &mut Planes) {
        for (plane, texture) in planes_of(frame).into_iter().zip(&planes.textures) {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                if std::ptr::eq(plane, &SOLID) { &[255] } else { &plane.data },
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(plane.stride),
                    rows_per_image: Some(plane.height),
                },
                wgpu::Extent3d { width: plane.width, height: plane.height, depth_or_array_layers: 1 },
            );
        }
        planes.frame = Some(frame.clone());
    }

    /// Shows `picture` from the next draw on. Uploads it first.
    pub fn show(&mut self, picture: Arc<Picture>) -> Result<(), String> {
        let max = self.device.limits().max_texture_dimension_2d;
        for layer in &picture.layers {
            let (w, h) = (layer.frame.planes[0].width, layer.frame.planes[0].height);
            if w > max || h > max {
                return Err(format!("{w}x{h} video is larger than this GPU's {max}px texture limit"));
            }
        }
        // Textures already holding a layer's frame stay with it; the other
        // layers use what is left over that fits them.
        let mut spare = std::mem::take(&mut self.planes);
        let mut held: Vec<Option<Planes>> = picture
            .layers
            .iter()
            .map(|l| {
                let i = spare.iter().position(|p| p.frame.as_ref().is_some_and(|f| Arc::ptr_eq(f, &l.frame)))?;
                Some(spare.swap_remove(i))
            })
            .collect();
        for (layer, held) in picture.layers.iter().zip(&mut held) {
            if held.is_none() {
                let sizes = planes_of(&layer.frame).map(|p| (p.width, p.height));
                let mut planes = match spare.iter().position(|p| p.sizes == sizes) {
                    Some(i) => spare.swap_remove(i),
                    None => self.make_planes(sizes),
                };
                self.upload(&layer.frame, &mut planes);
                *held = Some(planes);
            }
        }
        self.planes = held.into_iter().flatten().collect();
        self.upload_luts(&picture);
        self.picture = Some(picture);
        Ok(())
    }

    /// Puts the LUTs `picture` uses on the GPU, keeping some others for when
    /// they come round again.
    fn upload_luts(&mut self, picture: &Picture) {
        let used: Vec<&Arc<Cube>> = picture.layers.iter().filter_map(|l| l.look.lut.as_ref()).collect();
        for &lut in &used {
            let entry = match self.luts.iter().position(|(l, _)| Arc::ptr_eq(l, lut)) {
                Some(i) => self.luts.remove(i),
                None => (lut.clone(), bind_lut(&self.device, &self.queue, &self.lut_layout, lut.size as u32, &lut.texels())),
            };
            self.luts.push(entry);
        }
        let extra = self.luts.len().saturating_sub(MAX_LUTS.max(used.len()));
        self.luts.drain(..extra);
    }

    fn lut_of(&self, look: &Look) -> &wgpu::BindGroup {
        let held = look.lut.as_ref().and_then(|lut| self.luts.iter().find(|(l, _)| Arc::ptr_eq(l, lut)));
        held.map_or(&self.no_lut, |(_, bind_group)| bind_group)
    }

    /// How much of the target the frame of a picture of this shape takes up,
    /// across and down.
    fn fit(&self, aspect: f64) -> (f64, f64) {
        // Letterbox: fit the frame inside the target.
        let target = f64::from(self.size.0) / f64::from(self.size.1);
        let (w, h) = if aspect > target { (1.0, target / aspect) } else { (aspect / target, 1.0) };
        let zoom = f64::from(self.view.zoom);
        (w * zoom, h * zoom)
    }

    /// Where `layer` goes in a frame of this shape.
    fn params(&self, layer: &Layer, aspect: f64) -> Params {
        let Layer { frame, placement: p, own_size, look, effect, edge } = layer;
        let (gain, tone) = grading(look);
        let (lut_from, lut_to) = look.lut.as_ref().map_or(([0.0; 4], [0.0; 4]), |lut| {
            let ([r, g, b], [r2, g2, b2]) = (lut.from, lut.to);
            ([r, g, b, look.lut_amount() as f32], [r2, g2, b2, lut.size as f32])
        });
        let (w, h) = match own_size {
            Some((w, h)) => (w * p.scale, h * p.scale),
            None => p.size(frame.display_aspect, aspect),
        };
        let (fit_w, fit_h) = self.fit(aspect);
        let (sin, cos) = p.rotation.to_radians().sin_cos();
        // Turned in units of half the frame's height, where both ways are
        // alike, then stretched to the frame.
        let (half_w, half_h) = (w * aspect, h);
        let (x, y) = (fit_w / aspect, fit_h);
        // In parts of the layer's height.
        let half = [(1.0 - p.crop.left - p.crop.right) * half_w / half_h / 2.0, (1.0 - p.crop.top - p.crop.bottom) / 2.0];
        let hole = edge.and_then(|e| e.hole);
        let (hole_at, hole) = hole.map_or(([0.0; 4], [0.0; 4]), |h| {
            // From the middle of what is drawn, not of the whole layer.
            let off = ((p.crop.left - p.crop.right) / 2.0 * half_w / half_h, (p.crop.top - p.crop.bottom) / 2.0);
            let (sin, cos) = h.rotation.to_radians().sin_cos();
            ([h.at.0 - off.0, h.at.1 - off.1, cos, sin], [h.size.0 / 2.0, h.size.1 / 2.0, h.corner, 1.0])
        });
        let edge = edge.map_or([0.0, 0.0, -1.0, 0.0], |e| [half[0], half[1], e.corner, e.blur]);
        // Clip space is two wide and points up.
        let offset = [p.x * 2.0 * fit_w + f64::from(self.view.x) * 2.0, -p.y * 2.0 * fit_h - f64::from(self.view.y) * 2.0];
        Params {
            basis: [half_w * cos * x, -half_w * sin * y, half_h * sin * x, half_h * cos * y].map(|v| v as f32),
            part: [p.crop.left, p.crop.top, 1.0 - p.crop.right, 1.0 - p.crop.bottom].map(|v| v as f32),
            offset: offset.map(|v| v as f32),
            opacity: p.opacity as f32,
            matrix: frame.matrix,
            full_range: u32::from(frame.full_range),
            soften: u32::from(p.rotation % 90.0 != 0.0),
            _pad: [0; 2],
            tint: effect.tint.map_or([0.0; 4], |(c, much)| [f32::from(c.r) / 255.0, f32::from(c.g) / 255.0, f32::from(c.b) / 255.0, much as f32]),
            gain,
            tone,
            lut_from,
            lut_to,
            edge: edge.map(|v| v as f32),
            hole_at: hole_at.map(|v| v as f32),
            hole: hole.map(|v| v as f32),
        }
    }

    /// Where a part of the frame (left, top, right, bottom, from 0 to 1) is on
    /// the target, in pixels: left, top, width and height. `None` when it is
    /// all off the target.
    fn frame_rect(&self, aspect: f64, [left, top, right, bottom]: [f64; 4]) -> Option<(u32, u32, u32, u32)> {
        let (fit_w, fit_h) = self.fit(aspect);
        let span = |size: u32, fit: f64, off: f32, from: f64, to: f64| {
            let (size, middle) = (f64::from(size), 0.5 + f64::from(off));
            let at = |part: f64| ((middle + fit * (part - 0.5)) * size).round().clamp(0.0, size) as u32;
            (at(from), at(to).saturating_sub(at(from)))
        };
        let ((x, w), (y, h)) = (span(self.size.0, fit_w, self.view.x, left, right), span(self.size.1, fit_h, self.view.y, top, bottom));
        (w > 0 && h > 0).then_some((x, y, w, h))
    }

    /// Records drawing the current picture (or black) into `view`.
    fn encode(&self, view: &wgpu::TextureView) -> wgpu::CommandEncoder {
        if let Some(picture) = &self.picture {
            for (layer, planes) in picture.layers.iter().zip(&self.planes) {
                self.queue.write_buffer(&planes.params, 0, bytemuck::bytes_of(&self.params(layer, picture.aspect)));
            }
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
            if let Some(picture) = &self.picture {
                pass.set_pipeline(&self.pipeline);
                for (layer, planes) in picture.layers.iter().zip(&self.planes) {
                    // What a layer has outside the frame isn't drawn.
                    let part = layer.effect.window.unwrap_or([0.0, 0.0, 1.0, 1.0]);
                    let Some((x, y, w, h)) = self.frame_rect(picture.aspect, part) else { continue };
                    pass.set_scissor_rect(x, y, w, h);
                    pass.set_bind_group(0, &planes.bind_group, &[]);
                    pass.set_bind_group(1, self.lut_of(&layer.look), &[]);
                    pass.draw(0..4, 0..1);
                }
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

/// LUTs kept on the GPU, unless more are on screen together. A large one is
/// 17 MB.
const MAX_LUTS: usize = 4;

fn bind_lut(device: &wgpu::Device, queue: &wgpu::Queue, layout: &wgpu::BindGroupLayout, size: u32, texels: &[[u16; 4]]) -> wgpu::BindGroup {
    let extent = wgpu::Extent3d { width: size, height: size, depth_or_array_layers: size };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lut"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(texels),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size * 8), rows_per_image: Some(size) },
        extent,
    );
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("lut"),
        layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&texture.create_view(&Default::default())) }],
    })
}

/// What a screen raises video to, to turn it into light.
const GAMMA: f64 = 2.4;

/// The shader's `gain` and `tone` for a look.
fn grading(look: &Look) -> ([f32; 4], [f32; 4]) {
    let g = &look.grade;
    if !g.adjusts() {
        return ([1.0, 1.0, 1.0, 0.0], [1.0, 0.0, 0.0, 1.0]);
    }
    // Light, not the numbers standing for it, is what a camera takes in more
    // of. Multiplying light by some amount is multiplying those numbers by
    // that amount to the power 1/GAMMA.
    let warmth = [0.6 * g.temperature, 0.0, -0.6 * g.temperature];
    let magenta = [0.2 * g.tint, -0.4 * g.tint, 0.2 * g.tint];
    let light: [f64; 3] = std::array::from_fn(|i| (warmth[i] + magenta[i]).exp2());
    // Warmer or cooler, it stays as bright.
    let bright = 0.2126 * light[0] + 0.7152 * light[1] + 0.0722 * light[2];
    let [r, g_, b] = light.map(|l| (l / bright * g.exposure.exp2()).powf(1.0 / GAMMA) as f32);
    ([r, g_, b, 1.0], [g.contrast.exp2(), g.highlights, g.shadows, 1.0 + g.saturation].map(|v| v as f32))
}

/// Draws pictures at one size, off screen: for export and for agents.
pub struct Compositor(Renderer);

impl Compositor {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        let mut renderer = Renderer::new(instance(), Output::Offscreen(Box::new(|_| {})))?;
        renderer.resize(width, height);
        if renderer.size != (width, height) {
            return Err(format!("{width}x{height} is larger than this GPU can draw"));
        }
        Ok(Self(renderer))
    }

    pub fn draw(&mut self, picture: Arc<Picture>) -> Result<Image, String> {
        self.0.show(picture)?;
        match &self.0.target {
            Target::Offscreen { texture: Some((drawn, readback)), .. } => self.0.draw_offscreen(drawn, readback),
            _ => Err("nothing to draw into".into()),
        }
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
        if let Some(picture) = slot.take() {
            let t = Instant::now();
            match renderer.show(picture) {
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
