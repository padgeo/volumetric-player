use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use volumetric_core::{Packet, Topology};
use volumetric_format::Extent;
use wasm_bindgen::JsValue;
use web_sys::{HtmlCanvasElement, VideoFrame};
use wgpu::*;

use crate::camera::Camera;

const DEPTH: TextureFormat = TextureFormat::Depth24Plus;
const SAMPLES: u32 = 4;
const BACKGROUND: Color = Color {
    r: 0.075,
    g: 0.082,
    b: 0.102,
    a: 1.0,
};

/// Draws one mesh with one picture.
pub struct Renderer {
    device: Device,
    queue: Queue,
    surface: Surface<'static>,
    config: SurfaceConfiguration,
    pipeline: RenderPipeline,
    bindings: BindGroup,
    targets: Targets,
    scene: Buffer,
    indices: Buffer,
    uvs: Buffer,
    positions: Buffer,
    normals: Buffer,
    picture: Texture,
    index_count: u32,
    error: Arc<Mutex<Option<String>>>,
    lost: Arc<AtomicBool>,
    pub backend: Backend,
    pub camera: Camera,
    pub lit: bool,
}

fn failed(what: &str) -> impl Fn(&dyn std::fmt::Display) -> JsValue {
    move |e| format!("{what}: {e}").into()
}

impl Renderer {
    /// `backend` is `webgpu`, `webgl`, or `auto` to prefer WebGPU where it works.
    pub async fn new(canvas: HtmlCanvasElement, backend: &str, clip: &Extent) -> Result<Self, JsValue> {
        let size = [canvas.width().max(1), canvas.height().max(1)];
        let mut descriptor = InstanceDescriptor::new_without_display_handle();
        descriptor.backends = match backend {
            "auto" => Backends::BROWSER_WEBGPU | Backends::GL,
            "webgpu" => Backends::BROWSER_WEBGPU,
            "webgl" => Backends::GL,
            _ => return Err(format!("unknown graphics backend {backend:?}").into()),
        };
        let instance = util::new_instance_with_webgpu_detection(descriptor).await;
        let no_graphics = failed("this browser offers no usable graphics");
        let surface = instance
            .create_surface(SurfaceTarget::Canvas(canvas))
            .map_err(|e| no_graphics(&e))?;
        let options = RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        };
        let adapter = instance.request_adapter(&options).await.map_err(|e| no_graphics(&e))?;
        let limits = Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        let largest = limits.max_texture_dimension_2d;
        if clip.width.max(clip.height) > largest {
            return Err(format!("this device cannot show pictures over {largest} pixels wide").into());
        }
        let descriptor = DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        };
        let (device, queue) = adapter.request_device(&descriptor).await.map_err(|e| no_graphics(&e))?;
        let error = Arc::new(Mutex::new(None));
        let slot = error.clone();
        device.on_uncaptured_error(Arc::new(move |e: Error| {
            slot.lock().unwrap().get_or_insert(e.to_string());
        }));

        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |_, _| flag.store(true, Ordering::Relaxed));

        let mut config = surface.get_default_config(&adapter, size[0].min(largest), size[1].min(largest));
        let config = config.as_mut().ok_or("this device cannot draw to the page")?;
        // Pictures are already encoded for the screen, so nothing may convert them again.
        config.format = config.format.remove_srgb_suffix();
        let config = config.clone();
        surface.configure(&device, &config);

        let buffer = |label, size: usize, usage| {
            let usage = usage | BufferUsages::COPY_DST;
            device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage,
                mapped_at_creation: false,
            })
        };
        let indices = buffer("indices", clip.max_indices * 4, BufferUsages::INDEX);
        let uvs = buffer("uvs", clip.max_vertices * 8, BufferUsages::VERTEX);
        let positions = buffer("positions", clip.max_vertices * 12, BufferUsages::VERTEX);
        let normals = buffer("normals", clip.max_vertices * 12, BufferUsages::VERTEX);
        let scene = buffer("scene", 80, BufferUsages::UNIFORM);
        let picture = device.create_texture(&TextureDescriptor {
            label: Some("picture"),
            size: Extent3d {
                width: clip.width,
                height: clip.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            // Browsers require RENDER_ATTACHMENT to copy a video picture in.
            usage: TextureUsages::COPY_DST | TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let shader = device.create_shader_module(include_wgsl!("shader.wgsl"));
        let layout = |array_stride, attributes| {
            Some(VertexBufferLayout {
                array_stride,
                step_mode: VertexStepMode::Vertex,
                attributes,
            })
        };
        let position = vertex_attr_array![0 => Float32x3];
        let uv = vertex_attr_array![1 => Float32x2];
        let normal = vertex_attr_array![2 => Float32x3];
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("clip"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[layout(12, &position), layout(8, &uv), layout(12, &normal)],
            },
            // Both sides are drawn, as the glTF material says.
            primitive: PrimitiveState::default(),
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: MultisampleState {
                count: SAMPLES,
                ..Default::default()
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(config.format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let view = picture.create_view(&Default::default());
        let bindings = device.create_bind_group(&BindGroupDescriptor {
            label: Some("clip"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: scene.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(&view),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&sampler),
                },
            ],
        });
        Ok(Self {
            targets: Targets::new(&device, &config),
            camera: Camera::new(
                clip.min,
                clip.max,
                clip.radius,
                config.width as f32 / config.height as f32,
            ),
            backend: adapter.get_info().backend,
            index_count: 0,
            device,
            queue,
            surface,
            config,
            pipeline,
            bindings,
            scene,
            lit: false,
            indices,
            uvs,
            positions,
            normals,
            picture,
            error,
            lost,
        })
    }

    /// Whether WebGPU has lost the graphics device. For WebGL, the canvas gets a `webglcontextlost` event.
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    /// Matches the canvas after its size changed.
    pub fn resize(&mut self, width: u32, height: u32) {
        let largest = self.device.limits().max_texture_dimension_2d;
        self.config.width = width.clamp(1, largest);
        self.config.height = height.clamp(1, largest);
        self.surface.configure(&self.device, &self.config);
        self.targets = Targets::new(&self.device, &self.config);
        self.camera
            .set_aspect(self.config.width as f32 / self.config.height as f32);
    }

    /// Looks at the clip as another renderer did.
    pub fn take_view(&mut self, from: &Renderer) {
        (self.camera, self.lit) = (from.camera, from.lit);
        self.camera
            .set_aspect(self.config.width as f32 / self.config.height as f32);
    }

    pub fn set_topology(&mut self, t: &Topology) {
        self.queue
            .write_buffer(&self.indices, 0, bytemuck::cast_slice(&t.indices));
        self.queue.write_buffer(&self.uvs, 0, bytemuck::cast_slice(&t.uvs));
        self.index_count = t.indices.len() as u32;
    }

    pub fn set_shape(&mut self, p: &Packet) {
        self.queue
            .write_buffer(&self.positions, 0, bytemuck::cast_slice(&p.positions));
        self.queue
            .write_buffer(&self.normals, 0, bytemuck::cast_slice(&p.normals));
    }

    /// Copies the picture to the GPU. `frame` must stay open until the next [`Renderer::draw`] returns.
    pub fn set_picture(&mut self, frame: &VideoFrame) {
        let source = CopyExternalImageSourceInfo {
            // Not frame.clone(), which would open a second picture that nobody closes.
            source: ExternalImageSource::VideoFrame(Clone::clone(frame)),
            origin: Origin2d::ZERO,
            flip_y: false,
        };
        let target = CopyExternalImageDestInfo {
            texture: &self.picture,
            mip_level: 0,
            origin: Origin3d::ZERO,
            aspect: TextureAspect::All,
            color_space: PredefinedColorSpace::Srgb,
            premultiplied_alpha: false,
        };
        self.queue
            .copy_external_image_to_texture(&source, target, self.picture.size());
    }

    pub fn draw(&mut self) -> Result<(), JsValue> {
        let ([x, y, z], lit) = (self.camera.eye(), if self.lit { 1.0 } else { 0.0 });
        self.queue
            .write_buffer(&self.scene, 0, bytemuck::cast_slice(&self.camera.matrix()));
        self.queue
            .write_buffer(&self.scene, 64, bytemuck::cast_slice(&[x, y, z, lit]));
        let mut attempt = self.surface.get_current_texture();
        if matches!(attempt, CurrentSurfaceTexture::Outdated | CurrentSurfaceTexture::Lost) {
            self.surface.configure(&self.device, &self.config);
            attempt = self.surface.get_current_texture();
        }
        let (CurrentSurfaceTexture::Success(target) | CurrentSurfaceTexture::Suboptimal(target)) = attempt else {
            // Nothing to draw on right now, but the uploads must still go out before the picture closes.
            self.queue.submit([]);
            return self.check();
        };
        let view = target.texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("clip"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &self.targets.colour,
                    depth_slice: None,
                    resolve_target: Some(&view),
                    ops: Operations {
                        load: LoadOp::Clear(BACKGROUND),
                        store: StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &self.targets.depth,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(1.0),
                        store: StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bindings, &[]);
            pass.set_vertex_buffer(0, self.positions.slice(..));
            pass.set_vertex_buffer(1, self.uvs.slice(..));
            pass.set_vertex_buffer(2, self.normals.slice(..));
            pass.set_index_buffer(self.indices.slice(..), IndexFormat::Uint32);
            pass.draw_indexed(0..self.index_count, 0, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(target);
        self.check()
    }

    fn check(&self) -> Result<(), JsValue> {
        match self.error.lock().unwrap().take() {
            Some(e) => Err(format!("drawing failed: {e}").into()),
            None => Ok(()),
        }
    }
}

/// What a frame is drawn on before it reaches the page.
struct Targets {
    /// Several samples per pixel, for smooth edges.
    colour: TextureView,
    depth: TextureView,
}

impl Targets {
    fn new(device: &Device, config: &SurfaceConfiguration) -> Self {
        let view = |label, format| {
            let texture = device.create_texture(&TextureDescriptor {
                label: Some(label),
                size: Extent3d {
                    width: config.width,
                    height: config.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: SAMPLES,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            texture.create_view(&Default::default())
        };
        Self {
            colour: view("colour", config.format),
            depth: view("depth", DEPTH),
        }
    }
}
