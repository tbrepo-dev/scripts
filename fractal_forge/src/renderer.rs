//! Preview / final-frame renderer: fractal pass (accumulating) + tonemap pass.

use crate::env::EnvData;
use crate::gpu::{shader_source, Uniforms};
use eframe::wgpu;
use half::f16;
use wgpu::util::DeviceExt;

pub struct Targets {
    pub w: u32,
    pub h: u32,
    pub accum: wgpu::Texture,
    pub accum_view: wgpu::TextureView,
    pub display: wgpu::Texture,
    pub display_view: wgpu::TextureView,
    tm_bg: wgpu::BindGroup,
    bl_a: wgpu::Texture,
    bl_a_view: wgpu::TextureView,
    bl_b: wgpu::Texture,
    bl_b_view: wgpu::TextureView,
    bg_down: wgpu::BindGroup,
    bg_h: wgpu::BindGroup,
    bg_v: wgpu::BindGroup,
}

pub struct Renderer {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    ubuf: wgpu::Buffer,
    bgl0: wgpu::BindGroupLayout,
    bgl_tm: wgpu::BindGroupLayout,
    bind0: wgpu::BindGroup,
    pipe_render: wgpu::RenderPipeline,
    pipe_path: std::cell::OnceCell<wgpu::RenderPipeline>,
    module: wgpu::ShaderModule,
    pl_render: wgpu::PipelineLayout,
    pipe_tm: wgpu::RenderPipeline,
    pipe_tm_hdr: wgpu::RenderPipeline,
    pipe_bloom: [wgpu::RenderPipeline; 3],
    dummy_view: wgpu::TextureView,
    _dummy: wgpu::Texture,
    env_tex: wgpu::Texture,
    env_view: wgpu::TextureView,
    env_smp: wgpu::Sampler,
    matcap_tex: wgpu::Texture,
    matcap_view: wgpu::TextureView,
}

pub const ACCUM_FMT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const DISPLAY_FMT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn make_env_texture(device: &wgpu::Device, queue: &wgpu::Queue, env: &EnvData) -> (wgpu::Texture, wgpu::TextureView) {
    let (w0, h0, _) = &env.levels[0];
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("env"),
        size: wgpu::Extent3d { width: *w0, height: *h0, depth_or_array_layers: 1 },
        mip_level_count: env.levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (i, (w, h, bits)) in env.levels.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: i as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            bytemuck::cast_slice(bits),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(*h) },
            wgpu::Extent3d { width: *w, height: *h, depth_or_array_layers: 1 },
        );
    }
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn make_matcap_texture(device: &wgpu::Device, queue: &wgpu::Queue, rgba: &[u8]) -> (wgpu::Texture, wgpu::TextureView) {
    let n = crate::matcap::SIZE as u32;
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("matcap"),
        size: wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        rgba,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n * 4), rows_per_image: Some(n) },
        wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, env: &EnvData) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fractal"),
            source: wgpu::ShaderSource::Wgsl(shader_source()),
        });
        let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let vis = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let bgl0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bgl0"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: vis,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let bgl_tm = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bgl_tm"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let env_smp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("env_smp"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let (env_tex, env_view) = make_env_texture(device, queue, env);
        let (matcap_tex, matcap_view) = make_matcap_texture(device, queue, &crate::matcap::generate(0));
        let bind0 = Self::make_bind0(device, &bgl0, &ubuf, &env_view, &env_smp, &matcap_view);

        let pl_render = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pl_render"),
            bind_group_layouts: &[Some(&bgl0)],
            immediate_size: 0,
        });
        let pl_tm = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pl_tm"),
            bind_group_layouts: &[Some(&bgl0), Some(&bgl_tm)],
            immediate_size: 0,
        });
        let blend_const = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Constant,
            dst_factor: wgpu::BlendFactor::OneMinusConstant,
            operation: wgpu::BlendOperation::Add,
        };
        let mk_render = |entry: &str| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(entry),
            layout: Some(&pl_render),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: ACCUM_FMT,
                    blend: Some(wgpu::BlendState { color: blend_const, alpha: blend_const }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let pipe_render = mk_render("fs_main");
        let pipe_tm = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tonemap"),
            layout: Some(&pl_tm),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_tm"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_tm"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: DISPLAY_FMT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let pipe_tm_hdr = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tonemap_hdr"),
            layout: Some(&pl_tm),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_tm"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_tm"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::Rgba16Float, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let mk_bloom = |entry: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("bloom"),
                layout: Some(&pl_tm),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_tm"), compilation_options: Default::default(), buffers: &[] },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format: ACCUM_FMT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipe_bloom = [mk_bloom("fs_bloom_down"), mk_bloom("fs_bloom_h"), mk_bloom("fs_bloom_v")];
        let dummy = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dummy"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ACCUM_FMT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let dummy_view = dummy.create_view(&wgpu::TextureViewDescriptor::default());
        Renderer {
            device: device.clone(),
            queue: queue.clone(),
            ubuf,
            bgl0,
            bgl_tm,
            bind0,
            pipe_render,
            pipe_path: std::cell::OnceCell::new(),
            module,
            pl_render,
            pipe_tm,
            pipe_tm_hdr,
            pipe_bloom,
            dummy_view,
            _dummy: dummy,
            env_tex,
            env_view,
            env_smp,
            matcap_tex,
            matcap_view,
        }
    }

    fn make_bind0(device: &wgpu::Device, bgl: &wgpu::BindGroupLayout, ubuf: &wgpu::Buffer, env: &wgpu::TextureView, smp: &wgpu::Sampler, mc: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bind0"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(env) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(smp) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(mc) },
            ],
        })
    }

    pub fn set_env(&mut self, env: &EnvData) {
        let (t, v) = make_env_texture(&self.device, &self.queue, env);
        self.env_tex = t;
        self.env_view = v;
        self.bind0 = Self::make_bind0(&self.device, &self.bgl0, &self.ubuf, &self.env_view, &self.env_smp, &self.matcap_view);
    }

    pub fn set_matcap(&mut self, rgba: &[u8]) {
        let (t, v) = make_matcap_texture(&self.device, &self.queue, rgba);
        self.matcap_tex = t;
        self.matcap_view = v;
        self.bind0 = Self::make_bind0(&self.device, &self.bgl0, &self.ubuf, &self.env_view, &self.env_smp, &self.matcap_view);
    }

    pub fn make_targets(&self, w: u32, h: u32) -> Targets {
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let accum = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("accum"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ACCUM_FMT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let display = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("display"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DISPLAY_FMT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let accum_view = accum.create_view(&wgpu::TextureViewDescriptor::default());
        let display_view = display.create_view(&wgpu::TextureViewDescriptor::default());
        let bsize = wgpu::Extent3d { width: (w / 4).max(1), height: (h / 4).max(1), depth_or_array_layers: 1 };
        let mk_bl = |label: &str| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: bsize,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ACCUM_FMT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let bl_a = mk_bl("bloom_a");
        let bl_b = mk_bl("bloom_b");
        let bl_a_view = bl_a.create_view(&wgpu::TextureViewDescriptor::default());
        let bl_b_view = bl_b.create_view(&wgpu::TextureViewDescriptor::default());
        let mk_bg = |label: &str, src: &wgpu::TextureView, aux: &wgpu::TextureView| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.bgl_tm,
                entries: &[
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(src) },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(aux) },
                ],
            })
        };
        let tm_bg = mk_bg("tm_bg", &accum_view, &bl_a_view);
        let bg_down = mk_bg("bg_down", &accum_view, &self.dummy_view);
        let bg_h = mk_bg("bg_h", &bl_a_view, &self.dummy_view);
        let bg_v = mk_bg("bg_v", &bl_b_view, &self.dummy_view);
        Targets { w, h, accum, accum_view, display, display_view, tm_bg, bl_a, bl_a_view, bl_b, bl_b_view, bg_down, bg_h, bg_v }
    }

    /// Render one sample into the accumulation buffer. `n` = samples already accumulated.
    /// `rect` optionally restricts to a tile (x, y, w, h).
    pub fn draw(&self, t: &Targets, u: &Uniforms, n: u32, rect: Option<[u32; 4]>) {
        self.queue.write_buffer(&self.ubuf, 0, bytemuck::bytes_of(u));
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("draw") });
        {
            let load = if n == 0 && rect.is_none() { wgpu::LoadOp::Clear(wgpu::Color::BLACK) } else { wgpu::LoadOp::Load };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("fractal"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.accum_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let w = 1.0 / (n as f64 + 1.0);
            // path tracing (standard material only) uses its own pipeline, built the first time it is needed
            let path = u.ex[7][3] > 0.5 && u.ex[0][0] < 0.5;
            pass.set_pipeline(if path { self.path_pipeline() } else { &self.pipe_render });
            pass.set_bind_group(0, &self.bind0, &[]);
            pass.set_blend_constant(wgpu::Color { r: w, g: w, b: w, a: w });
            if let Some([x, y, rw, rh]) = rect {
                pass.set_scissor_rect(x, y, rw.min(t.w - x), rh.min(t.h - y));
            }
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(enc.finish()));
    }

    fn path_pipeline(&self) -> &wgpu::RenderPipeline {
        self.pipe_path.get_or_init(|| {
            let t0 = std::time::Instant::now();
            eprintln!("building the path tracer (first use only; can take a few minutes)...");
            let blend = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Constant, dst_factor: wgpu::BlendFactor::OneMinusConstant, operation: wgpu::BlendOperation::Add };
            let p = self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("path"),
                layout: Some(&self.pl_render),
                vertex: wgpu::VertexState { module: &self.module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.module,
                    entry_point: Some("fs_path"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format: ACCUM_FMT, blend: Some(wgpu::BlendState { color: blend, alpha: blend }), write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            });
            eprintln!("path tracer ready after {:.0}s", t0.elapsed().as_secs_f32());
            p
        })
    }

    pub fn tonemap(&self, t: &Targets, u: &Uniforms) {
        self.tonemap_to(t, u, &t.display_view, &self.pipe_tm);
    }

    /// HDR10 frame: PQ-encoded Rec.2020 RGB as 16-bit values (0..65535), 3 per pixel.
    /// `peak` = highlight headroom above paper white (e.g. 5 = ~1000 nits).
    pub fn render_hdr10(&self, t: &Targets, u: &Uniforms, peak: f32) -> Vec<u16> {
        let mut u2 = *u;
        u2.ex[52][1] = 1.0;
        u2.ex[52][2] = peak;
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("display_hdr"),
            size: wgpu::Extent3d { width: t.w, height: t.h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        self.tonemap_to(t, &u2, &view, &self.pipe_tm_hdr);
        let raw = self.readback(&tex, t.w, t.h, 8);
        let halves: &[u16] = bytemuck::cast_slice(&raw);
        halves.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).map(|b| (f16::from_bits(b).to_f32().clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).collect()
    }

    fn tonemap_to(&self, t: &Targets, u: &Uniforms, out_view: &wgpu::TextureView, out_pipe: &wgpu::RenderPipeline) {
        self.queue.write_buffer(&self.ubuf, 0, bytemuck::bytes_of(u));
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("tonemap") });
        if u.ex[18][0] > 0.0 || u.ex[20][2] > 0.0 {
            // bloom: bright-pass/downsample (accum -> A), blur horizontally (A -> B), blur vertically (B -> A)
            let steps: [(&wgpu::TextureView, &wgpu::BindGroup, &wgpu::RenderPipeline); 3] = [
                (&t.bl_a_view, &t.bg_down, &self.pipe_bloom[0]),
                (&t.bl_b_view, &t.bg_h, &self.pipe_bloom[1]),
                (&t.bl_a_view, &t.bg_v, &self.pipe_bloom[2]),
            ];
            for (target, bg, pipe) in steps {
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bloom"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, &self.bind0, &[]);
                pass.set_bind_group(1, bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tonemap"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: out_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(out_pipe);
            pass.set_bind_group(0, &self.bind0, &[]);
            pass.set_bind_group(1, &t.tm_bg, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit(Some(enc.finish()));
    }

    pub fn wait(&self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }

    fn readback(&self, tex: &wgpu::Texture, w: u32, h: u32, bpp: u32) -> Vec<u8> {
        let row = w * bpp;
        let padded = (row + 255) / 256 * 256;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (padded * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("rb") });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(enc.finish()));
        let slice = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        let _ = rx.recv();
        let data = slice.get_mapped_range().expect("map");
        let mut out = Vec::with_capacity((row * h) as usize);
        for y in 0..h {
            let s = (y * padded) as usize;
            out.extend_from_slice(&data[s..s + row as usize]);
        }
        drop(data);
        buf.unmap();
        out
    }

    /// 8-bit sRGB RGBA (premultiplied alpha, as rendered)
    pub fn read_ldr(&self, t: &Targets) -> Vec<u8> {
        self.readback(&t.display, t.w, t.h, 4)
    }

    /// put a picture rendered elsewhere (linear, premultiplied) into the accumulation buffer, ready for `tonemap`
    pub fn upload(&self, t: &Targets, px: &[[f32; 4]]) {
        let bits: Vec<u16> = px.iter().flat_map(|p| p.map(|v| half::f16::from_f32(v).to_bits())).collect();
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &t.accum, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            bytemuck::cast_slice(&bits),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(t.w * 8), rows_per_image: Some(t.h) },
            wgpu::Extent3d { width: t.w, height: t.h, depth_or_array_layers: 1 },
        );
    }

    /// linear float RGBA (premultiplied)
    pub fn read_hdr(&self, t: &Targets) -> Vec<f32> {
        let raw = self.readback(&t.accum, t.w, t.h, 8);
        let halves: &[u16] = bytemuck::cast_slice(&raw);
        halves.iter().map(|&b| f16::from_bits(b).to_f32()).collect()
    }
}

#[allow(dead_code)]
pub fn _unused(_: &dyn DeviceExt) {}
