//! Compute helpers: camera probe (non-blocking) and batch evaluation for meshing.

use crate::gpu::{shader_source, Uniforms};
use eframe::wgpu;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kernel {
    Field,
    Eval,
    Points,
}

pub struct ComputeCtx {
    /// rest after every batch for as long as it took, so long jobs leave the GPU about half free
    pub gentle: bool,
    device: wgpu::Device,
    queue: wgpu::Queue,
    ubuf: wgpu::Buffer,
    bgl0: wgpu::BindGroupLayout,
    bgl1: wgpu::BindGroupLayout,
    bind0: wgpu::BindGroup,
    p_probe: wgpu::ComputePipeline,
    p_field: wgpu::ComputePipeline,
    p_eval: wgpu::ComputePipeline,
    p_points: wgpu::ComputePipeline,
    dummy: wgpu::Buffer,
    dummy_rw: wgpu::Buffer,
    // probe
    probe_buf: wgpu::Buffer,
    probe_read: wgpu::Buffer,
    probe_flag: Option<Arc<AtomicBool>>,
}

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

impl ComputeCtx {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fractal-compute"),
            source: wgpu::ShaderSource::Wgsl(shader_source()),
        });
        let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cu"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bgl0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cbgl0"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let bgl1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cbgl1"),
            entries: &[storage_entry(0, true), storage_entry(1, false), storage_entry(3, false)],
        });
        let bind0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cbind0"),
            layout: &bgl0,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cpl"),
            bind_group_layouts: &[Some(&bgl0), Some(&bgl1)],
            immediate_size: 0,
        });
        let mk = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pl),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let dummy = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dummy"),
            size: 64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let dummy_rw = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dummy_rw"),
            size: 64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let probe_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe"),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let probe_read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe_read"),
            size: 16,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        ComputeCtx {
            gentle: false,
            device: device.clone(),
            queue: queue.clone(),
            ubuf,
            bgl0,
            bgl1,
            bind0,
            p_probe: mk("cs_probe"),
            p_field: mk("cs_field"),
            p_eval: mk("cs_eval"),
            p_points: mk("cs_points"),
            dummy,
            dummy_rw,
            probe_buf,
            probe_read,
            probe_flag: None,
        }
    }

    fn bind1(&self, a: &wgpu::Buffer, b: &wgpu::Buffer, c: &wgpu::Buffer) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cbind1"),
            layout: &self.bgl1,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: a.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: b.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: c.as_entire_binding() },
            ],
        })
    }

    pub fn probe_busy(&self) -> bool {
        self.probe_flag.is_some()
    }

    /// Non-blocking camera probe. Returns (distance estimate at camera, centre-ray hit distance or <0)
    pub fn probe(&mut self, u: &Uniforms) -> Option<(f32, f32)> {
        let _ = self.device.poll(wgpu::PollType::Poll);
        if let Some(flag) = &self.probe_flag {
            if flag.load(Ordering::Acquire) {
                let v = {
                    let data = self.probe_read.slice(..).get_mapped_range().expect("map");
                    let f: &[f32] = bytemuck::cast_slice(&data);
                    (f[0], f[1])
                };
                self.probe_read.unmap();
                self.probe_flag = None;
                return Some(v);
            }
            return None;
        }
        self.queue.write_buffer(&self.ubuf, 0, bytemuck::bytes_of(u));
        let b1 = self.bind1(&self.dummy, &self.probe_buf, &self.dummy_rw);
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("probe") });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("probe"), timestamp_writes: None });
            pass.set_pipeline(&self.p_probe);
            pass.set_bind_group(0, &self.bind0, &[]);
            pass.set_bind_group(1, &b1, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        enc.copy_buffer_to_buffer(&self.probe_buf, 0, &self.probe_read, 0, 16);
        self.queue.submit(Some(enc.finish()));
        let flag = Arc::new(AtomicBool::new(false));
        let f2 = flag.clone();
        self.probe_read.slice(..).map_async(wgpu::MapMode::Read, move |_| f2.store(true, Ordering::Release));
        self.probe_flag = Some(flag);
        None
    }

    /// Blocking batch run.  `items` = thread count (grid2.y is set here).
    /// Returns (out_v4, out_f) with the requested lengths.
    pub fn run(&self, k: Kernel, u: &Uniforms, input: &[[f32; 4]], items: usize, v4_len: usize, f_len: usize) -> (Vec<[f32; 4]>, Vec<f32>) {
        let mut uu = *u;
        let groups = (items + 63) / 64;
        let gx = groups.min(65535).max(1);
        let gy = (groups + gx - 1) / gx;
        uu.grid2[1] = items as f32;
        uu.grid2[2] = (gx * 64) as f32;
        self.queue.write_buffer(&self.ubuf, 0, bytemuck::bytes_of(&uu));

        let mk = |size: usize, usage: wgpu::BufferUsages| {
            self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: size.max(16) as u64, usage, mapped_at_creation: false })
        };
        let in_buf = mk(input.len() * 16, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST);
        if !input.is_empty() {
            self.queue.write_buffer(&in_buf, 0, bytemuck::cast_slice(input));
        }
        let out_v4 = mk(v4_len * 16, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let out_f = mk(f_len * 4, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let b1 = self.bind1(&in_buf, &out_v4, &out_f);
        let pipe = match k {
            Kernel::Field => &self.p_field,
            Kernel::Eval => &self.p_eval,
            Kernel::Points => &self.p_points,
        };
        let rb_v4 = mk(v4_len * 16, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let rb_f = mk(f_len * 4, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("run") });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("run"), timestamp_writes: None });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &self.bind0, &[]);
            pass.set_bind_group(1, &b1, &[]);
            pass.dispatch_workgroups(gx as u32, gy as u32, 1);
        }
        if v4_len > 0 {
            enc.copy_buffer_to_buffer(&out_v4, 0, &rb_v4, 0, (v4_len * 16) as u64);
        }
        if f_len > 0 {
            enc.copy_buffer_to_buffer(&out_f, 0, &rb_f, 0, (f_len * 4) as u64);
        }
        let t0 = std::time::Instant::now();
        self.queue.submit(Some(enc.finish()));

        let (tx, rx) = std::sync::mpsc::channel();
        if v4_len > 0 {
            let tx = tx.clone();
            rb_v4.slice(..(v4_len * 16) as u64).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        }
        if f_len > 0 {
            let tx = tx.clone();
            rb_f.slice(..(f_len * 4) as u64).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        }
        drop(tx);
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        for _ in rx.iter() {}
        if self.gentle {
            std::thread::sleep(t0.elapsed().min(std::time::Duration::from_millis(500)));
        }
        let mut ov = Vec::new();
        let mut of = Vec::new();
        if v4_len > 0 {
            let d = rb_v4.slice(..(v4_len * 16) as u64).get_mapped_range().expect("map");
            ov = bytemuck::cast_slice::<u8, [f32; 4]>(&d).to_vec();
        }
        if f_len > 0 {
            let d = rb_f.slice(..(f_len * 4) as u64).get_mapped_range().expect("map");
            of = bytemuck::cast_slice::<u8, f32>(&d).to_vec();
        }
        (ov, of)
    }
}
