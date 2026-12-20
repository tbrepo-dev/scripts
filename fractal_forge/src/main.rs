#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod compute;
mod cpu;
mod env;
mod explore;
mod gpu;
mod matcap;
mod mesh;
mod preview;
mod uv;
mod renderer;
mod scene;
mod theme;

use eframe::egui;
use eframe::wgpu;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 && (args[1] == "--shot" || args[1] == "--mesh" || args[1] == "--de") {
        if let Err(e) = headless(&args) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1680.0, 1000.0])
            .with_min_inner_size([1000.0, 640.0])
            .with_title("Fractal Forge")
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("icon")),
        ..Default::default()
    };
    eframe::run_native("Fractal Forge", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}

/// Headless helpers (used for testing presets and the mesher without the UI):
///   --shot <preset index | all> <out dir> [width height samples]
///   --mesh <preset index> <out file .obj/.ply> [resolution]
fn headless(args: &[String]) -> Result<(), String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .map_err(|e| format!("{e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| format!("{e}"))?;
    eprintln!("adapter: {} ({:?})", adapter.get_info().name, adapter.get_info().backend);

    let sel = args.get(2).cloned().unwrap_or_else(|| "0".into());
    let presets: Vec<usize> = if sel == "all" { (0..scene::PRESETS.len()).collect() } else { vec![sel.parse().map_err(|_| "bad preset")?] };

    if args[1] == "--de" {
        // --de <preset> x,y,z;x,y,z;...
        let mut sc = scene::Scene::default();
        sc.apply_preset(&scene::PRESETS[presets[0]]);
        if let Ok(c) = std::env::var("FF_P") {
            for kv in c.split(',') {
                let mut it = kv.split(':');
                if let (Some(i), Some(v)) = (it.next().and_then(|s| s.trim().parse::<usize>().ok()), it.next().and_then(|s| s.trim().parse::<f32>().ok())) {
                    if i < 16 { sc.params[i] = v; }
                }
            }
        }
        let pts: Vec<[f32; 4]> = args[3]
            .split(';')
            .map(|t| {
                let v: Vec<f32> = t.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                [v[0], v[1], v[2], 0.0]
            })
            .collect();
        let ctx = compute::ComputeCtx::new(&device, &queue);
        let u = gpu::Uniforms::build(&sc, &gpu::EnvInfo::default(), 64, 64, [0.0; 2], 0, 0.0);
        let (_, f) = ctx.run(compute::Kernel::Eval, &u, &pts, pts.len(), 0, pts.len());
        for (p, d) in pts.iter().zip(f.iter()) {
            println!("{:?} -> {}", &p[..3], d);
        }
        return Ok(());
    }
    if args[1] == "--mesh" {
        let out = std::path::PathBuf::from(args.get(3).ok_or("missing output")?);
        let res: u32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(192);
        let mut sc = scene::Scene::default();
        sc.apply_preset(&scene::PRESETS[presets[0]]);
        if let Ok(c) = std::env::var("FF_MAT") {
            sc.apply_material(c.parse().unwrap_or(0));
        }
        if let Ok(c) = std::env::var("FF_GR") {
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 6 {
                sc.grunge.edge = v[0]; sc.grunge.dirt = v[1]; sc.grunge.bump = v[2]; sc.grunge.scale = v[3]; sc.grunge.albedo_var = v[4]; sc.grunge.rough = v[5];
            }
        }
        if let Ok(c) = std::env::var("FF_TXT") {
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() >= 1 { sc.texture.apply_preset(v[0] as u32); }
            if v.len() >= 3 { sc.texture.scale = v[1]; sc.texture.bump = v[2]; }
            if v.len() >= 4 { sc.texture.contrast = v[3]; }
        }
        if let Ok(c) = std::env::var("FF_NOISE") {
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 6 {
                sc.noise.kind = v[0] as u32; sc.noise.mode = v[1] as u32; sc.noise.amp = v[2]; sc.noise.freq = v[3]; sc.noise.warp = v[4]; sc.noise.threshold = v[5];
            }
        }
        let (c, h) = mesh::default_bounds(sc.fractal);
        let ms = mesh::MeshSettings {
            center: c,
            half: h,
            ext: [h; 3],
            resolution: res,
            format: match out.extension().and_then(|e| e.to_str()) {
                Some("ply") => mesh::MeshFormat::Ply,
                Some("glb") => mesh::MeshFormat::Glb,
                _ => mesh::MeshFormat::Obj,
            },
            tex_size: std::env::var("FF_TEX").ok().and_then(|s| s.parse().ok()).unwrap_or(1024),
            ..Default::default()
        };
        let mut ms = ms;
        if let Ok(b) = std::env::var("FF_BOX") {
            // cx,cy,cz,ex,ey,ez
            let v: Vec<f32> = b.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 6 {
                ms.center = [v[0], v[1], v[2]];
                ms.ext = [v[3], v[4], v[5]];
            }
        }
        let mut ctx = compute::ComputeCtx::new(&device, &queue);
        ctx.gentle = std::env::var("FF_GENTLE").is_ok();
        let pr = mesh::Progress::new();
        if let Ok(png) = std::env::var("FF_PVPNG") {
            let mut s = ms.clone();
            s.bake = false;
            s.half = s.ext[0].max(s.ext[1]).max(s.ext[2]);
            let t0 = std::time::Instant::now();
            let me = mesh::extract(&ctx, &sc, &gpu::EnvInfo::default(), &s, &pr)?;
            let t1 = std::time::Instant::now();
            let (w, h) = (960usize, 600usize);
            let mode: u8 = std::env::var("FF_PVMODE").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
            let wire = std::env::var("FF_PVWIRE").is_ok();
            let px = preview::render(&me, &sc.camera, w, h, mode, wire, false);
            image::save_buffer(&png, &px, w as u32, h as u32, image::ColorType::Rgba8).map_err(|e| e.to_string())?;
            eprintln!("preview: {} tris, extract {:.1}s, raster {:.0}ms", me.tris.len(), (t1 - t0).as_secs_f32(), t1.elapsed().as_secs_f32() * 1000.0);
            return Ok(());
        }
        let t0 = std::time::Instant::now();
        let r = mesh::export(&ctx, &sc, &gpu::EnvInfo::default(), &ms, &out, &pr)?;
        eprintln!("{r}  ({:.1}s)", t0.elapsed().as_secs_f32());
        return Ok(());
    }

    let dir = std::path::PathBuf::from(args.get(3).ok_or("missing out dir")?);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let w: u32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(640);
    let h: u32 = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(400);
    let spp: u32 = args.get(6).and_then(|s| s.parse().ok()).unwrap_or(8);
    let mut sc = scene::Scene::default();
    let envd = env::build_for(&sc.light, &mut None)?;
    let r = renderer::Renderer::new(&device, &queue, &envd);
    let t = r.make_targets(w, h);
    let mut r = r;
    for p in presets {
        sc.apply_preset(&scene::PRESETS[p]);
        // test overrides: FF_CAM="x,y,z,tx,ty,tz"  FF_P="idx:val,idx:val"  FF_ITERS=n  FF_VAR=n
        if let Some(seed) = std::env::var("FF_HYB").ok().and_then(|s| s.parse::<u64>().ok()) {
            sc.randomize_hybrid(seed);
        }
        if let Ok(c) = std::env::var("FF_CAM") {
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 6 {
                sc.camera.look_at([v[0], v[1], v[2]], [v[3], v[4], v[5]]);
            }
        }
        if let Ok(c) = std::env::var("FF_P") {
            for kv in c.split(',') {
                let mut it = kv.split(':');
                if let (Some(i), Some(v)) = (it.next().and_then(|s| s.trim().parse::<usize>().ok()), it.next().and_then(|s| s.trim().parse::<f32>().ok())) {
                    if i < 16 {
                        sc.params[i] = v;
                    }
                }
            }
        }
        if let Ok(c) = std::env::var("FF_NOISE") {
            // kind,mode,amp,freq,warp,threshold
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 6 {
                sc.noise.kind = v[0] as u32;
                sc.noise.mode = v[1] as u32;
                sc.noise.amp = v[2];
                sc.noise.freq = v[3];
                sc.noise.warp = v[4];
                sc.noise.threshold = v[5];
            }
        }
        if let Ok(c) = std::env::var("FF_STYLE") {
            sc.apply_style(c.parse().unwrap_or(0));
        }
        if let Ok(c) = std::env::var("FF_MARCH") {
            // max_steps,detail,step_mult
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() >= 3 { sc.march.max_steps = v[0] as u32; sc.march.detail = v[1]; sc.march.step_mult = v[2]; }
        }
        if let Ok(c) = std::env::var("FF_GI") {
            // bounces[,sun softness in degrees]
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if !v.is_empty() { sc.shading.gi_bounces = v[0] as u32; }
            if v.len() >= 2 { sc.shading.sun_soft = v[1]; }
        }
        if std::env::var("FF_NOSHADOW").is_ok() { sc.shading.shadows = false; }
        if let Ok(c) = std::env::var("FF_FORM") {
            // form_size[,colour detail]
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if !v.is_empty() { sc.shading.form_px = v[0]; }
            if v.len() >= 2 { sc.color.detail = v[1]; }
        }
        if let Ok(c) = std::env::var("FF_AO") {
            // strength,radius
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 2 { sc.shading.ao_strength = v[0]; sc.shading.ao_radius = v[1]; }
        }
        if let Ok(c) = std::env::var("FF_AOT") {
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 3 { sc.shading.ao_tint = [v[0], v[1], v[2]]; }
        }
        if let Ok(c) = std::env::var("FF_SSS") {
            // amount,depth,soft,r,g,b
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() >= 3 { sc.material.scatter = v[0]; sc.material.scatter_depth = v[1]; sc.material.scatter_soft = v[2]; }
            if v.len() >= 6 { sc.material.scatter_col = [v[3], v[4], v[5]]; }
        }
        if let Ok(c) = std::env::var("FF_SUN") {
            // azimuth,elevation (degrees)
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 2 { sc.light.sun_az = v[0]; sc.light.sun_el = v[1]; }
        }
        if let Ok(c) = std::env::var("FF_GRAD") {
            // "off", a preset index, or an image path to extract colours from
            if c == "off" {
                sc.color.grad_on = false;
            } else if let Ok(i) = c.parse::<usize>() {
                sc.color.grad_on = true;
                sc.color.stops = scene::gradient_preset(i);
            } else {
                let st = scene::gradient_from_image(std::path::Path::new(&c), 6)?;
                for s in &st { eprintln!("stop {:.2}: {:.2} {:.2} {:.2}", s.pos, s.col[0], s.col[1], s.col[2]); }
                sc.color.grad_on = true;
                sc.color.stops = st;
            }
        }
        if let Ok(c) = std::env::var("FF_VORTEX") {
            // cells,arms,cell_size
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() >= 3 { sc.vortex.on = true; sc.vortex.cells = v[0] as u32; sc.vortex.arms = v[1] as i32; sc.vortex.cell_size = v[2]; }
            if v.len() >= 6 { sc.vortex.offset = [v[3], v[4], v[5]]; }
            if v.len() >= 9 { sc.vortex.cell_rot = [v[6], v[7], v[8]]; }
        }
        if let Ok(c) = std::env::var("FF_VXB") {
            // blend,curl
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 2 { sc.vortex.blend = v[0]; sc.vortex.curl = v[1]; }
        }
        if let Ok(c) = std::env::var("FF_PAL") {
            sc.set_palette(c.parse().unwrap_or(0));
        }
        if let Ok(c) = std::env::var("FF_COL") {
            // mode,scale,offset,trap_mix
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() >= 3 { sc.color.mode = v[0] as u32; sc.color.scale = v[1]; sc.color.offset = v[2]; }
            if v.len() >= 4 { sc.color.trap_mix = v[3]; }
        }
        if let Ok(c) = std::env::var("FF_TONE") {
            // exposure,contrast,saturation
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 3 { sc.tone.exposure = v[0]; sc.tone.contrast = v[1]; sc.tone.saturation = v[2]; }
        }
        if let Ok(c) = std::env::var("FF_CBLUR") {
            sc.color.blur_px = c.parse().unwrap_or(0.0);
        }
        if let Ok(c) = std::env::var("FF_DOF") {
            // aperture,focus
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 2 { sc.camera.aperture = v[0]; sc.camera.focus = v[1]; }
        }
        if let Ok(c) = std::env::var("FF_MAT") {
            sc.apply_material(c.parse().unwrap_or(0));
        }
        if let Ok(c) = std::env::var("FF_GR") {
            // edge,dirt,bump,scale,albedo_var,rough
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 6 {
                sc.grunge.edge = v[0]; sc.grunge.dirt = v[1]; sc.grunge.bump = v[2]; sc.grunge.scale = v[3]; sc.grunge.albedo_var = v[4]; sc.grunge.rough = v[5];
            }
        }
        if let Ok(c) = std::env::var("FF_FOG") {
            // mode,density,start,end
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 4 {
                sc.shading.fog_mode = v[0] as u32; sc.shading.fog_density = v[1]; sc.shading.fog_start = v[2]; sc.shading.fog_end = v[3];
            }
        }
        if let Ok(c) = std::env::var("FF_LIGHT") {
            // x,y,z,r,g,b,intensity,radius ; multiple lights separated by ';'
            for part in c.split(';') {
                let v: Vec<f32> = part.split(',').filter_map(|s| s.trim().parse().ok()).collect();
                if v.len() >= 8 {
                    let mut l = scene::Light { pos: [v[0], v[1], v[2]], color: [v[3], v[4], v[5]], intensity: v[6], radius: v[7], ..Default::default() };
                    if v.len() >= 16 {
                        // kind,cone,soft,volume,vol_size,dx,dy,dz
                        l.kind = v[8] as u32;
                        l.cone = v[9];
                        l.soft = v[10];
                        l.volume = v[11];
                        l.vol_size = v[12];
                        l.aim(glam::Vec3::new(v[13], v[14], v[15]));
                    }
                    sc.lights.push(l);
                }
            }
        }
        if let Ok(c) = std::env::var("FF_SKY") {
            sc.light.sky = scene::SkyKind::ALL[c.parse::<usize>().unwrap_or(0) % scene::SkyKind::ALL.len()];
        }
        if let Ok(c) = std::env::var("FF_CINE") {
            sc.apply_cinematic(c.parse().unwrap_or(1.0));
        }
        if let Ok(c) = std::env::var("FF_LOOK") {
            sc.apply_look(c.parse().unwrap_or(0));
        }
        if let Ok(c) = std::env::var("FF_TXT") {
            // id,scale,bump
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() >= 1 { sc.texture.apply_preset(v[0] as u32); }
            if v.len() >= 3 { sc.texture.scale = v[1]; sc.texture.bump = v[2]; }
            if v.len() >= 4 { sc.texture.contrast = v[3]; }
        }
        if let Ok(c) = std::env::var("FF_FOGBLUR") {
            sc.shading.fog_blur = c.parse().unwrap_or(3.0);
        }
        if let Ok(c) = std::env::var("FF_FOGB") {
            sc.shading.fog_bright = c.parse().unwrap_or(1.0);
        }
        if let Ok(c) = std::env::var("FF_FRES") {
            // amount,power,dark
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            if v.len() == 3 { sc.fresnel.amount = v[0]; sc.fresnel.power = v[1]; sc.fresnel.dark = v[2]; }
        }
        let mc_tex = scene::Scene::default().material.matcap;
        let _ = mc_tex;
        if let Some(n) = std::env::var("FF_ITERS").ok().and_then(|s| s.parse().ok()) {
            sc.iterations = n;
        }
        if let Some(n) = std::env::var("FF_VAR").ok().and_then(|s| s.parse().ok()) {
            sc.variant = n;
        }
        if let Some(hit) = std::env::var("FF_INSIDE").ok().and_then(|s| s.parse::<f32>().ok()) {
            // 'go inside' from the current camera; the value is the distance to the surface ahead
            let ctx = compute::ComputeCtx::new(&device, &queue);
            let t0 = std::time::Instant::now();
            match explore::find_room(&ctx, &sc, hit, mesh::default_bounds(sc.fractal).1 * sc.scale) {
                Some(m) => {
                    eprintln!("room at {:?} clearance {:.4} view {:.3} ({:.2}s)", m.pos, m.clearance, (m.look - m.pos).length(), t0.elapsed().as_secs_f32());
                    sc.camera.look_at(m.pos.to_array(), m.look.to_array());
                }
                None => eprintln!("no room found ({:.2}s)", t0.elapsed().as_secs_f32()),
            }
        }
        // FF_SCENE=file : render a saved scene instead.  FF_SAVE=file : write the scene (opens in the app with Ctrl+O)
        if let Ok(f) = std::env::var("FF_SCENE") {
            let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(f).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            sc = serde_json::from_value(v.get("scene").cloned().unwrap_or(v)).map_err(|e| e.to_string())?;
        }
        if let Ok(f) = std::env::var("FF_SAVE") {
            std::fs::write(f, serde_json::to_string_pretty(&sc).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        }
        let envd = env::build_for(&sc.light, &mut None)?;
        r.set_env(&envd);
        if sc.material.kind == 1 {
            r.set_matcap(&matcap::generate(sc.material.matcap as usize));
        }
        let t0 = std::time::Instant::now();
        // FF_CPU=noise threshold[,bounces[,threads[,max ray[,fill]]]] : render with the CPU path tracer
        let cpu = std::env::var("FF_CPU").ok();
        if let Some(c) = &cpu {
            let v: Vec<f32> = c.split(',').filter_map(|s| s.trim().parse().ok()).collect();
            let g = |i: usize, d: f32| v.get(i).copied().unwrap_or(d);
            let set = cpu::Settings { samples: spp, noise: g(0, 0.0), bounces: g(1, 4.0) as u32, threads: g(2, 0.0) as usize, max_ray: g(3, 20.0), fill: g(4, 0.0), ..Default::default() };
            let u = gpu::Uniforms::build(&sc, &envd.info, w, h, [0.0; 2], 0, 0.0);
            let job = cpu::Job::new(&u, &envd, &matcap::generate(sc.material.matcap as usize), set);
            let no = std::sync::atomic::AtomicBool::new(false);
            let img = job.render(&cpu::Progress { cancel: &no, pass: &|_, _| {} }).ok_or("cancelled")?;
            r.upload(&t, &img);
        }
        for s in 0..if cpu.is_some() { 0 } else { spp } {
            let jit = if s == 0 { [0.0, 0.0] } else { [app::halton(s, 2) - 0.5, app::halton(s, 3) - 0.5] };
            let u = gpu::Uniforms::build(&sc, &envd.info, w, h, jit, s, 0.0);
            // tile to stay well below the GPU watchdog
            let ts = 256;
            let mut y = 0;
            while y < h {
                let mut x = 0;
                while x < w {
                    r.draw(&t, &u, s, Some([x, y, ts, ts]));
                    r.wait();
                    x += ts;
                }
                y += ts;
            }
        }
        let u = gpu::Uniforms::build(&sc, &envd.info, w, h, [0.0; 2], 0, 0.0);
        r.tonemap(&t, &u);
        let px = r.read_ldr(&t);
        if std::env::var("FF_MEAN").is_ok() {
            let v = r.read_hdr(&t);
            let m = |k: usize| v.iter().skip(k).step_by(4).sum::<f32>() / (v.len() / 4) as f32;
            eprintln!("mean {:.4} {:.4} {:.4}", m(0), m(1), m(2));
        }
        let rgb: Vec<u8> = px.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        if let Ok(pk) = std::env::var("FF_HDR") {
            let peak: f32 = pk.parse().unwrap_or(5.0);
            let v = r.render_hdr10(&t, &u, peak);
            let hp = dir.join(format!("preset_{p:02}_hdr10.png"));
            image::save_buffer(&hp, bytemuck::cast_slice(&v), w, h, image::ColorType::Rgb16).map_err(|e| e.to_string())?;
            eprintln!("HDR10 -> {}", hp.display());
        }
        let tag = std::env::var("FF_TAG").unwrap_or_default();
        let path = dir.join(format!("preset_{p:02}{tag}.png"));
        image::save_buffer(&path, &rgb, w, h, image::ColorType::Rgb8).map_err(|e| e.to_string())?;
        eprintln!("{} -> {} ({:.2}s)", scene::PRESETS[p].name, path.display(), t0.elapsed().as_secs_f32());
    }
    Ok(())
}
