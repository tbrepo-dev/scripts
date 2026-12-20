//! The application: UI, viewport, fly camera, animation, render + export jobs.

use crate::compute::ComputeCtx;
use crate::env::{self, EnvMap, SunEstimate};
use crate::gpu::{EnvInfo, Uniforms};
use crate::preview;
use crate::mesh::{self, MeshFormat, MeshSettings, Progress};
use crate::renderer::{Renderer, Targets};
use crate::scene::*;
use crate::theme;
use eframe::egui::{self, Color32, RichText, Sense, Stroke};
use eframe::wgpu;
use glam::{Quat, Vec3};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn halton(mut i: u32, base: u32) -> f32 {
    let mut f = 1.0f32;
    let mut r = 0.0f32;
    while i > 0 {
        f /= base as f32;
        r += f * (i % base) as f32;
        i /= base;
    }
    r
}

fn hash_uniforms(u: &Uniforms) -> u64 {
    let mut uu = *u;
    uu.view[2] = 0.0;
    uu.view[3] = 0.0;
    uu.setup[3] = 0.0;
    uu.probe = [0.0; 4];
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytemuck::bytes_of(&uu) {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImgFmt {
    Png,
    Exr,
    /// 16-bit PNG holding PQ-encoded Rec.2020 (HDR10) pixels
    Hdr10,
}

struct RenderSettings {
    width: u32,
    height: u32,
    samples: u32,
    tile: u32,
    fmt: ImgFmt,
    dir: String,
    name: String,
    start: u32,
    end: u32,
    /// HDR10 highlight headroom above paper white (1.0 = 203 nits); 5 is about 1000 nits
    hdr_peak: f32,
    /// ray trace final renders whatever the live view uses
    trace: bool,
    bounces: u32,
    /// render on the processor with the Monte Carlo path tracer (cpu/)
    cpu: bool,
    /// a pixel is finished when its noise is below this
    noise: f32,
    fill: f32,
    cores: usize,
}

enum CpuMsg {
    Pass(Vec<[f32; 4]>, f32),
    Done(Vec<[f32; 4]>),
}
/// one frame being rendered on the processor, on its own threads
struct CpuFrame {
    cancel: Arc<std::sync::atomic::AtomicBool>,
    rx: Receiver<CpuMsg>,
    frac: f32,
}
impl Drop for CpuFrame {
    fn drop(&mut self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

struct RenderJob {
    base: Scene,
    scene_f: Scene,
    env: EnvInfo,
    targets: Targets,
    w: u32,
    h: u32,
    samples: u32,
    tiles: Vec<[u32; 4]>,
    tile_i: usize,
    samp_i: u32,
    frames: Vec<f32>,
    frame_i: usize,
    need_setup: bool,
    apply_anim: bool,
    fmt: ImgFmt,
    hdr_peak: f32,
    dir: PathBuf,
    name: String,
    sequence: bool,
    started: Instant,
    last_file: String,
    /// Some = this is a CPU render
    cpu: Option<crate::cpu::Settings>,
    cpu_frame: Option<CpuFrame>,
}

struct PreviewJob {
    progress: Arc<Progress>,
    rx: Receiver<Result<mesh::Mesh, String>>,
    started: Instant,
}

struct MeshJob {
    progress: Arc<Progress>,
    rx: Receiver<Result<String, String>>,
    started: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum LH {
    Marker,
    Plane,
    Axis(usize),
    Ring(usize),
    Uniform,
}

#[derive(Clone, Copy, PartialEq)]
enum BoxHandle {
    Center,
    /// 0:+X 1:-X 2:+Y 3:-Y 4:+Z 5:-Z
    Face(usize),
    Corner,
}
const BOX_AXES: [Vec3; 6] = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z];

const REST_TIP: &str = "Long renders and exports pause after every batch for as long as it took, so the GPU is about half free and runs cooler. The result is identical, but it takes up to twice as long";

/// camera travel for one zoom tick; `hit` = distance to the surface ahead (<= 0: nothing there)
fn dolly_step(hit: f32, coi: f32, amt: f32) -> f32 {
    let base = match (hit > 0.0, amt > 0.0) {
        (true, true) => hit,
        (true, false) => hit.max(coi),
        _ => coi,   // nothing ahead: steady steps, the orbit point moves with the camera
    };
    base.max(1e-6) * (1.0 - (-amt).exp())
}

fn project_pt(cam: &Camera, rect: egui::Rect, p: Vec3) -> Option<egui::Pos2> {
    let (r, u, f) = cam.basis();
    let v = p - cam.position();
    let z = v.dot(f);
    if z <= 1e-7 {
        return None;
    }
    let tf = (cam.fov.to_radians() * 0.5).tan();
    let aspect = rect.width() / rect.height();
    let nx = v.dot(r) / (z * tf * aspect);
    let ny = v.dot(u) / (z * tf);
    Some(egui::pos2(rect.left() + (nx * 0.5 + 0.5) * rect.width(), rect.top() + (0.5 - ny * 0.5) * rect.height()))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CaptureSave {
    center: [f32; 3],
    ext: [f32; 3],
    resolution: u32,
    iso: f32,
    tex_size: u32,
}

/// scene file: the scene plus the capture box (older plain-scene files still load)
#[derive(serde::Serialize, serde::Deserialize)]
struct SceneFile {
    format: String,
    scene: Scene,
    capture: Option<CaptureSave>,
    time: f32,
}

pub struct App {
    scene: Scene,
    renderer: Renderer,
    probe: ComputeCtx,
    rs: eframe::egui_wgpu::RenderState,
    targets: Option<Targets>,
    tex_id: Option<egui::TextureId>,
    env_info: EnvInfo,
    env_sun: Option<SunEstimate>,
    env_key: String,
    env_dirty: bool,
    env_last: Instant,
    env_err: Option<String>,
    hdri_cache: Option<(String, EnvMap)>,
    sample_count: u32,
    last_hash: u64,
    preview_scale: f32,
    max_preview_samples: u32,
    time: f32,
    playing: bool,
    play_started: Instant,
    play_from: f32,
    fly_mult: f32,
    coi: f32,
    sel_light: Option<usize>,
    light_tool: u8,
    light_drag: Option<(usize, LH)>,
    light_hover: Option<(usize, LH)>,
    pv_on: bool,
    pv_ghost: bool,
    pv_wire: bool,
    pv_mode: u8,
    /// light view: screen work at low resolution while the export keeps its own
    light_view: bool,
    /// long jobs (mesh, final render) pause between batches so the GPU is about half free
    gpu_rest: bool,
    rest_until: Instant,
    pv_res: u32,
    pv_mesh: Option<Arc<mesh::Mesh>>,
    pv_job: Option<PreviewJob>,
    pv_tex: Option<egui::TextureHandle>,
    pv_key: Vec<f32>,
    pv_box_key: Vec<f32>,
    pv_info: String,
    box_on: bool,
    box_place: bool,
    box_drag: Option<BoxHandle>,
    box_hover: Option<BoxHandle>,
    selected: Option<Vec3>,
    inflight_pick: Option<(Vec3, Vec3)>,
    matcap_key: String,
    probe_de: f32,
    probe_hit: f32,
    hyb_seed: u64,
    user_styles: Vec<UserStyle>,
    styles_path: std::path::PathBuf,
    style_name: String,
    pick_ndc: Option<[f32; 2]>,
    rsettings: RenderSettings,
    /// where meshes are saved (file name without extension); every export asks and remembers the answer
    mesh_dir: String,
    mesh_name: String,
    msettings: MeshSettings,
    seq_start: u32,
    seq_end: u32,
    seq_ply: bool,
    job: Option<RenderJob>,
    /// the CPU render in progress, shown in the viewport (its size goes with it)
    job_tex: Option<egui::TextureId>,
    matcap_px: Vec<u8>,
    auto_render: Option<String>,
    auto_quit: bool,
    mjob: Option<MeshJob>,
    enc_rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    status: String,
    scene_path: String,
    preset_sel: usize,
    fps_smooth: f32,
    show_hud: bool,
    viewport_rect: egui::Rect,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let rs = cc.wgpu_render_state.clone().expect("wgpu render state");
        let scene = Scene::default();
        let envd = env::build_for(&scene.light, &mut None).expect("env");
        let renderer = Renderer::new(&rs.device, &rs.queue, &envd);
        let probe = ComputeCtx::new(&rs.device, &rs.queue);
        let (c, half) = mesh::default_bounds(scene.fractal);
        let msettings = MeshSettings { center: c, half, ext: [half; 3], ..Default::default() };
        let docs = std::env::var("USERPROFILE").map(|p| format!("{p}\\Documents\\FractalForge")).unwrap_or_else(|_| ".".into());
        let styles_path = std::path::PathBuf::from(&docs).join("styles.json");
        let user_styles = load_user_styles(&styles_path);
        App {
            scene,
            renderer,
            probe,
            rs,
            targets: None,
            tex_id: None,
            env_info: envd.info.clone(),
            env_sun: envd.sun,
            env_key: String::new(),
            env_dirty: true,
            env_last: Instant::now(),
            env_err: None,
            hdri_cache: None,
            sample_count: 0,
            last_hash: 0,
            preview_scale: 1.0,   // native pixels: a smaller render stretched to the window looks soft
            max_preview_samples: 48,
            time: 0.0,
            playing: false,
            play_started: Instant::now(),
            play_from: 0.0,
            fly_mult: 0.8,
            coi: 2.9,
            sel_light: None,
            light_tool: 1,
            light_drag: None,
            light_hover: None,
            pv_on: false,
            pv_ghost: false,
            pv_wire: false,
            pv_mode: 0,
            light_view: false,
            gpu_rest: false,
            rest_until: Instant::now(),
            pv_res: 160,
            pv_mesh: None,
            pv_job: None,
            pv_tex: None,
            pv_key: Vec::new(),
            pv_box_key: Vec::new(),
            pv_info: String::new(),
            box_on: false,
            box_place: false,
            box_drag: None,
            box_hover: None,
            selected: None,
            inflight_pick: None,
            matcap_key: String::new(),
            probe_de: 1.0,
            probe_hit: -1.0,
            hyb_seed: 0,
            user_styles,
            styles_path,
            style_name: String::new(),
            pick_ndc: None,
            mesh_dir: docs.clone(),
            mesh_name: "fractal".into(),
            rsettings: RenderSettings { width: 1920, height: 1080, samples: 64, tile: 256, fmt: ImgFmt::Png, dir: docs, name: "fractal".into(), start: 0, end: 120, hdr_peak: 5.0, trace: false, bounces: 4, cpu: false, noise: 0.02, fill: 0.5, cores: crate::cpu::cores().saturating_sub(2).max(1) },
            msettings,
            seq_start: 0,
            seq_end: 48,
            seq_ply: true,
            job: None,
            job_tex: None,
            matcap_px: crate::matcap::generate(0),
            auto_render: std::env::var("FF_GUI_RENDER").ok(),
            auto_quit: false,
            mjob: None,
            enc_rx: None,
            status: "Ready".into(),
            scene_path: String::new(),
            preset_sel: 0,
            fps_smooth: 60.0,
            show_hud: true,
            viewport_rect: egui::Rect::NOTHING,
        }
    }

    // ---------------------------------------------------------------- env
    fn env_key_now(&self) -> String {
        let l = &self.scene.light;
        format!(
            "{:?}|{:.2}|{:.2}|{:.2}|{:.2}|{}|{:.1}|{}",
            l.sky, l.sun_az, l.sun_el, l.turbidity, l.ground, l.hdri_path, l.hdri_clamp, l.sun_from_sky
        )
    }

    fn refresh_matcap(&mut self) {
        let m = &self.scene.material;
        let key = format!("{}|{}", m.matcap, m.matcap_path);
        if key == self.matcap_key {
            return;
        }
        self.matcap_key = key;
        let data = if m.matcap_path.is_empty() {
            Ok(crate::matcap::generate(m.matcap as usize))
        } else {
            crate::matcap::load_file(&m.matcap_path)
        };
        match data {
            Ok(d) => {
                self.renderer.set_matcap(&d);
                self.matcap_px = d;
            }
            Err(e) => self.status = format!("Matcap load failed: {e}"),
        }
        self.sample_count = 0;
    }

    fn refresh_env(&mut self) {
        let key = self.env_key_now();
        if key != self.env_key {
            self.env_dirty = true;
        }
        if !self.env_dirty || self.env_last.elapsed() < Duration::from_millis(60) {
            return;
        }
        self.env_last = Instant::now();
        self.env_dirty = false;
        self.env_key = key;
        match env::build_for(&self.scene.light, &mut self.hdri_cache) {
            Ok(d) => {
                self.renderer.set_env(&d);
                self.env_info = d.info.clone();
                self.env_sun = d.sun;
                self.env_err = None;
            }
            Err(e) => {
                self.env_err = Some(e);
                self.scene.light.sky = SkyKind::Studio;
            }
        }
        self.sample_count = 0;
    }

    // ------------------------------------------------------------ viewport
    fn ensure_targets(&mut self, w: u32, h: u32) {
        let need = match &self.targets {
            Some(t) => t.w != w || t.h != h,
            None => true,
        };
        if need {
            let t = self.renderer.make_targets(w, h);
            let mut r = self.rs.renderer.write();
            if let Some(id) = self.tex_id.take() {
                r.free_texture(&id);
            }
            self.tex_id = Some(r.register_native_texture(&self.rs.device, &t.display_view, wgpu::FilterMode::Linear));
            drop(r);
            self.targets = Some(t);
            self.sample_count = 0;
        }
    }

    fn render_preview(&mut self, w: u32, h: u32) {
        self.ensure_targets(w, h);
        let light_view = self.light_view;
        // the light view never path traces, even when the scene will be rendered that way
        let build = |s: &Scene, e: &EnvInfo, jit: [f32; 2], n: u32| {
            let mut u = Uniforms::build(s, e, w, h, jit, n, 0.0);
            if light_view { u.ex[7][3] = 0.0; }
            u
        };
        let u0 = build(&self.scene, &self.env_info, [0.0, 0.0], 0);
        let hsh = hash_uniforms(&u0);
        if hsh != self.last_hash {
            self.last_hash = hsh;
            self.sample_count = 0;
        }
        // camera probe (centre ray every time; a clicked pixel when a pick is pending)
        let mut pu = u0;
        let cam = &self.scene.camera;
        let (right, up, fwd) = cam.basis();
        let tanf = (cam.fov.to_radians() * 0.5).tan();
        let pending_ray = self.pick_ndc.map(|n| {
            let aspect = w as f32 / h as f32;
            let d = (fwd + right * (n[0] * aspect * tanf) + up * (n[1] * tanf)).normalize();
            (cam.position(), d)
        });
        if let Some(n) = self.pick_ndc {
            pu.probe = [n[0], n[1], 0.0, 0.0];
        }
        let was_busy = self.probe.probe_busy();
        let res = self.probe.probe(&pu);
        if !was_busy && self.probe.probe_busy() {
            // a new probe was just submitted: remember whether it carries the pick
            self.inflight_pick = pending_ray;
            if pending_ray.is_some() {
                self.pick_ndc = None;
            }
        }
        if let Some((de, hit)) = res {
            if let Some((o, d)) = self.inflight_pick.take() {
                if hit > 0.0 {
                    let pt = o + d * hit;
                    self.selected = Some(pt);
                    if self.box_place {
                        self.box_place_at(pt);
                        self.box_place = false;
                    }
                    let (_, _, f) = self.scene.camera.basis();
                    self.scene.camera.focus = hit * d.dot(f);
                    self.status = format!("Selected point set (focus {:.4}). Press F to frame it.", self.scene.camera.focus);
                } else {
                    self.selected = None;
                    self.status = "Nothing under the cursor".into();
                }
            } else {
                self.probe_de = de;
                self.probe_hit = hit;
            }
        }
        if self.sample_count < self.preview_cap() {
            let n = self.sample_count;
            let jit = if n == 0 { [0.0, 0.0] } else { [halton(n, 2) - 0.5, halton(n, 3) - 0.5] };
            let u = build(&self.scene, &self.env_info, jit, n);
            let t = self.targets.as_ref().unwrap();
            self.renderer.draw(t, &u, n, None);
            self.renderer.tonemap(t, &u);
            self.sample_count += 1;
        }
    }

    /// Move along the view. The step is a share of the distance to the surface really ahead, so the zoom keeps
    /// going when the surface recedes and passes through openings; the orbit point follows along.
    fn dolly(&mut self, amt: f32) {
        let (_, _, f) = self.scene.camera.basis();
        let pos = self.scene.camera.position();
        let ahead = self.probe_hit > 0.0;
        let step = dolly_step(self.probe_hit, self.coi, amt);
        self.scene.camera.pos = (pos + f * step).to_array();
        if ahead {
            self.probe_hit = (self.probe_hit - step).max(1e-7);
            self.coi = self.probe_hit;
        }
    }

    /// Jump through the wall ahead into the nearest good room behind it
    fn go_inside(&mut self) {
        let size = mesh::default_bounds(self.scene.fractal).1 * self.scene.scale.max(1e-4);
        let hit = if self.probe_hit > 0.0 { self.probe_hit } else { self.coi };
        match crate::explore::find_room(&self.probe, &self.scene, hit, size) {
            Some(m) => {
                self.scene.camera.look_at(m.pos.to_array(), m.look.to_array());
                self.coi = self.scene.camera.focus;
                self.selected = None;
                self.probe_hit = -1.0;
                self.probe_de = m.clearance;
                self.playing = false;
                self.status = "Inside. G again = next room ahead, right mouse + WASD to fly, '.' = back to the start".into();
            }
            None => self.status = "No open room behind this spot: it is solid here. Aim somewhere else and press G again".into(),
        }
    }

    fn fly(&mut self, ctx: &egui::Context, resp: &egui::Response, dt: f32) {
        if self.job.is_some() {
            return;
        }
        let mut moved = false;
        let alt = ctx.input(|i| i.modifiers.alt);
        let shift = ctx.input(|i| i.modifiers.shift);
        let d = resp.drag_delta();
        let rmb = resp.dragged_by(egui::PointerButton::Secondary);
        let mmb = resp.dragged_by(egui::PointerButton::Middle);
        let lmb = resp.dragged_by(egui::PointerButton::Primary);
        let coi = self.coi.max(1e-7);
        let (r, u, f) = self.scene.camera.basis();
        let pos = self.scene.camera.position();
        let pivot = pos + f * coi;
        let tanf = (self.scene.camera.fov.to_radians() * 0.5).tan();
        if alt && lmb {
            // Maya tumble: orbit around the centre of interest
            let k = 0.005;
            let q = glam::Quat::from_axis_angle(Vec3::Y, -d.x * k) * glam::Quat::from_axis_angle(r, -d.y * k);
            let nq = (q * self.scene.camera.quat()).normalize();
            self.scene.camera.rot = nq.to_array();
            let nf = nq * Vec3::NEG_Z;
            self.scene.camera.pos = (pivot - nf * coi).to_array();
            moved = true;
        } else if alt && mmb {
            // Maya track: pan in the view plane
            let s = coi * 2.0 * tanf / resp.rect.height().max(1.0);
            self.scene.camera.pos = (pos + (-r * d.x + u * d.y) * s).to_array();
            moved = true;
        } else if alt && rmb {
            // Maya dolly: drag right = in
            let amt = d.x - d.y;
            self.dolly(amt * 0.006);
            moved = true;
        } else if shift && rmb {
            // rotate the environment light: horizontal drag spins sky + sun together
            let delta = d.x * 0.4;
            let l = &mut self.scene.light;
            if l.sky != SkyKind::Physical {
                l.env_rot = (l.env_rot + delta + 180.0).rem_euclid(360.0) - 180.0;
            }
            l.sun_az = (l.sun_az + delta).rem_euclid(360.0);
            self.status = format!("Environment rotation: sun azimuth {:.0} deg", l.sun_az);
        } else if rmb {
            // fly-mode mouse look
            let k = 0.0035 * (self.scene.camera.fov / 60.0);
            self.scene.camera.rotate_local(-d.x * k, -d.y * k, 0.0);
            moved = true;
        }
        if resp.hovered() {
            let sc = ctx.input(|i| i.smooth_scroll_delta.y);
            if sc.abs() > 0.0 {
                if rmb {
                    // while looking around, the wheel sets fly speed
                    self.fly_mult = (self.fly_mult * (1.0 + sc * 0.002)).clamp(0.02, 20.0);
                } else {
                    self.dolly(sc * 0.0015);
                    moved = true;
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::F)) {
                let target = self.selected.or_else(|| {
                    if self.probe_hit > 0.0 {
                        let (_, _, f) = self.scene.camera.basis();
                        Some(self.scene.camera.position() + f * self.probe_hit)
                    } else {
                        None
                    }
                });
                if let Some(t) = target {
                    // keep the distance, rotate to look at the point, orbit around it from now on
                    let p = self.scene.camera.position();
                    let d = (t - p).length().max(1e-7);
                    self.scene.camera.look_at(p.to_array(), t.to_array());
                    self.coi = d;
                    self.scene.camera.focus = d;
                    self.selected = Some(t);
                    self.status = format!("Framed: orbiting around that point (distance {:.3e})", d);
                    moved = true;
                } else {
                    self.status = "Nothing to frame: click a surface first".into();
                }
            }
            let rmb_now = ctx.input(|i| i.pointer.secondary_down());
            let mods_free = ctx.input(|i| !i.modifiers.any());
            if !rmb_now && mods_free && !ctx.egui_wants_keyboard_input() {
                for (k, t) in [(egui::Key::Q, 0u8), (egui::Key::W, 1), (egui::Key::E, 2), (egui::Key::R, 3)] {
                    if ctx.input(|i| i.key_pressed(k)) {
                        self.light_tool = t;
                        self.status = ["Select tool (Q)", "Move tool (W)", "Rotate tool (E)", "Scale tool (R)"][t as usize].into();
                    }
                }
                if ctx.input(|i| i.key_pressed(egui::Key::Delete)) {
                    if let Some(i) = self.sel_light.filter(|i| *i < self.scene.lights.len()) {
                        self.scene.lights.remove(i);
                        self.sel_light = None;
                    }
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::L)) {
                match self.selected {
                    Some(p) => self.drop_light(p),
                    None => self.status = "Click a surface first, then press L to drop a light".into(),
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::B)) {
                if let Some(p) = self.selected {
                    self.box_place_at(p);
                } else {
                    self.status = "Click a surface first, then press B to place the capture box there".into();
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::OpenBracket)) {
                self.box_scale(1.0 / 1.15);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::CloseBracket)) {
                self.box_scale(1.15);
            }
            if mods_free && ctx.input(|i| i.key_pressed(egui::Key::G)) {
                self.go_inside();
                moved = true;
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Period)) {
                self.go_home();
                moved = true;
            }
        }
        let active = resp.hovered() || resp.has_focus() || resp.dragged();
        // keys are blocked only when some *other* widget (e.g. a text box) has focus
        let other_focus = ctx.memory(|m| m.focused().map_or(false, |id| id != resp.id));
        let rmb_fly = ctx.input(|i| i.pointer.secondary_down());
        if active && !other_focus && rmb_fly {
            let (mut d, mut roll, boost) = ctx.input(|i| {
                let mut d = Vec3::ZERO;
                if i.key_down(egui::Key::W) { d.z += 1.0; }
                if i.key_down(egui::Key::S) { d.z -= 1.0; }
                if i.key_down(egui::Key::D) { d.x += 1.0; }
                if i.key_down(egui::Key::A) { d.x -= 1.0; }
                if i.key_down(egui::Key::E) || i.key_down(egui::Key::Space) { d.y += 1.0; }
                if i.key_down(egui::Key::Q) { d.y -= 1.0; }
                let mut roll = 0.0;
                if i.key_down(egui::Key::C) { roll += 1.0; }
                if i.key_down(egui::Key::Z) { roll -= 1.0; }
                (d, roll, if i.modifiers.shift { 4.0 } else if i.modifiers.ctrl { 0.25 } else { 1.0 })
            });
            if d != Vec3::ZERO {
                // distance-adaptive speed: slow near surfaces, fast in open space
                // (the estimate reads far too short around fine detail, so the view ahead sets a minimum)
                let de = self.probe_de.abs().max(self.probe_hit * 0.08).clamp(1e-6, 20.0);
                let s = de * self.fly_mult * boost * dt * 1.5;
                d = d.normalize() * s;
                self.scene.camera.move_local(d);
                moved = true;
            }
            if roll != 0.0 {
                roll *= dt * 1.2;
                self.scene.camera.rotate_local(0.0, 0.0, roll);
                moved = true;
            }
        }
        if moved && self.playing {
            self.playing = false;
        }
        if resp.clicked_by(egui::PointerButton::Primary) && self.box_hover.is_none() && self.box_drag.is_none() && self.light_hover.is_none() && self.light_drag.is_none() {
            if let Some(p) = resp.interact_pointer_pos() {
                let r = resp.rect;
                let nx = ((p.x - r.left()) / r.width()) * 2.0 - 1.0;
                let ny = -(((p.y - r.top()) / r.height()) * 2.0 - 1.0);
                self.pick_ndc = Some([nx, ny]);
            }
        }
    }

    // ------------------------------------------------------ lights
    fn drop_light(&mut self, at: Vec3) {
        if self.scene.lights.len() >= MAX_LIGHTS {
            self.status = format!("Max {} lights", MAX_LIGHTS);
            return;
        }
        let cam = self.scene.camera.position();
        let d = (at - cam).length().max(1e-6);
        // sit it a little off the surface, towards the camera, so it grazes the detail
        let pos = at + (cam - at).normalize_or_zero() * d * 0.22 + Vec3::Y * d * 0.08;
        let n = self.scene.lights.len();
        let (_, col) = LIGHT_COLORS[n % LIGHT_COLORS.len()];
        let mut l = Light { pos: pos.to_array(), color: col, radius: d * 0.3, ..Default::default() };
        l.aim(at - pos);
        self.scene.lights.push(l);
        self.sel_light = Some(n);
        if self.light_tool == 0 {
            self.light_tool = 1;
        }
        self.status = format!("Light {} dropped. W move, E rotate, R scale, Q select. Del removes it.", n + 1);
    }

    /// world length of a gizmo handle (about 90 px on screen at the light's depth)
    fn gizmo_len(cam: &Camera, rect: egui::Rect, pos: Vec3) -> f32 {
        let (_, _, f) = cam.basis();
        let z = (pos - cam.position()).dot(f).max(1e-6);
        let tf = (cam.fov.to_radians() * 0.5).tan();
        90.0 * 2.0 * tf * z / rect.height()
    }

    fn ring_basis(axis: usize) -> (Vec3, Vec3) {
        match axis {
            0 => (Vec3::Y, Vec3::Z),
            1 => (Vec3::Z, Vec3::X),
            _ => (Vec3::X, Vec3::Y),
        }
    }

    fn seg_dist(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
        let ab = b - a;
        let l2 = ab.x * ab.x + ab.y * ab.y;
        let t = if l2 > 1e-9 { (((p - a).x * ab.x + (p - a).y * ab.y) / l2).clamp(0.0, 1.0) } else { 0.0 };
        (p - (a + ab * t)).length()
    }

    fn gizmo_hit(&self, cam: &Camera, rect: egui::Rect, ptr: egui::Pos2) -> Option<(usize, LH)> {
        let i = self.sel_light?;
        let l = self.scene.lights.get(i)?;
        let c = Vec3::from_array(l.pos);
        let len = Self::gizmo_len(cam, rect, c);
        let pc = project_pt(cam, rect, c)?;
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        match self.light_tool {
            1 | 3 => {
                let tips: Vec<Option<egui::Pos2>> = axes.iter().map(|a| project_pt(cam, rect, c + *a * len)).collect();
                if self.light_tool == 3 {
                    if (pc - ptr).length() < 11.0 {
                        return Some((i, LH::Uniform));
                    }
                    for t in tips.iter().flatten() {
                        if (*t - ptr).length() < 10.0 {
                            return Some((i, LH::Uniform));
                        }
                    }
                    return None;
                }
                if (pc - ptr).length() < 10.0 {
                    return Some((i, LH::Plane));
                }
                let mut best: Option<(usize, f32)> = None;
                for (k, t) in tips.iter().enumerate() {
                    if let Some(t) = t {
                        let d = Self::seg_dist(ptr, pc, *t);
                        if d < 8.0 && best.map_or(true, |b| d < b.1) {
                            best = Some((k, d));
                        }
                    }
                }
                best.map(|(k, _)| (i, LH::Axis(k)))
            }
            2 => {
                let mut best: Option<(usize, f32)> = None;
                for k in 0..3 {
                    let (u, v) = Self::ring_basis(k);
                    let mut prev: Option<egui::Pos2> = None;
                    for s in 0..=48 {
                        let th = s as f32 / 48.0 * std::f32::consts::TAU;
                        let p = project_pt(cam, rect, c + (u * th.cos() + v * th.sin()) * len * 0.9);
                        if let (Some(a), Some(b)) = (prev, p) {
                            let d = Self::seg_dist(ptr, a, b);
                            if d < 7.0 && best.map_or(true, |bb| d < bb.1) {
                                best = Some((k, d));
                            }
                        }
                        prev = p;
                    }
                }
                best.map(|(k, _)| (i, LH::Ring(k)))
            }
            _ => None,
        }
    }

    fn light_interact(&mut self, ui: &egui::Ui, resp: &egui::Response, rect: egui::Rect) {
        let cam = self.scene.camera.clone();
        let alt = ui.input(|i| i.modifiers.alt);
        let ptr = ui.input(|i| i.pointer.hover_pos());
        if self.light_drag.is_none() {
            self.light_hover = None;
            if !alt && resp.hovered() && self.box_hover.is_none() {
                if let Some(p) = ptr {
                    self.light_hover = self.gizmo_hit(&cam, rect, p).or_else(|| {
                        self.scene
                            .lights
                            .iter()
                            .enumerate()
                            .filter_map(|(i, l)| project_pt(&cam, rect, Vec3::from_array(l.pos)).map(|q| (i, (q - p).length())))
                            .filter(|(_, d)| *d < 14.0)
                            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
                            .map(|(i, _)| (i, LH::Marker))
                    });
                }
            }
            if let Some((i, h)) = self.light_hover {
                if ui.input(|i| i.pointer.primary_pressed()) {
                    self.sel_light = Some(i);
                    self.light_drag = Some((i, h));
                }
            }
        }
        if let Some((i, h)) = self.light_drag {
            if i >= self.scene.lights.len() {
                self.light_drag = None;
                return;
            }
            let d = resp.drag_delta();
            if resp.dragged_by(egui::PointerButton::Primary) && (d.x != 0.0 || d.y != 0.0) {
                let (r, u, f) = cam.basis();
                let tf = (cam.fov.to_radians() * 0.5).tan();
                let c = Vec3::from_array(self.scene.lights[i].pos);
                let len = Self::gizmo_len(&cam, rect, c);
                match h {
                    LH::Marker | LH::Plane => {
                        let z = (c - cam.position()).dot(f).max(1e-6);
                        let ppu = rect.height() / (2.0 * tf * z);
                        let dw = (r * d.x - u * d.y) / ppu;
                        for k in 0..3 {
                            self.scene.lights[i].pos[k] += dw[k];
                        }
                    }
                    LH::Axis(k) => {
                        let axis = [Vec3::X, Vec3::Y, Vec3::Z][k];
                        if let (Some(a), Some(b)) = (project_pt(&cam, rect, c), project_pt(&cam, rect, c + axis * len)) {
                            let s = (b - a) / len;
                            let ss = s.x * s.x + s.y * s.y;
                            if ss > 1e-9 {
                                self.scene.lights[i].pos[k] += (d.x * s.x + d.y * s.y) / ss;
                            }
                        }
                    }
                    LH::Ring(k) => {
                        let (bu, bv) = Self::ring_basis(k);
                        // the ring point nearest the pointer gives the tangent direction on screen
                        if let Some(p) = ptr.or(resp.interact_pointer_pos()) {
                            let mut best = (0.0f32, f32::MAX);
                            for s in 0..96 {
                                let th = s as f32 / 96.0 * std::f32::consts::TAU;
                                if let Some(q) = project_pt(&cam, rect, c + (bu * th.cos() + bv * th.sin()) * len * 0.9) {
                                    let dd = (q - p).length();
                                    if dd < best.1 {
                                        best = (th, dd);
                                    }
                                }
                            }
                            let th = best.0;
                            let p0 = c + (bu * th.cos() + bv * th.sin()) * len * 0.9;
                            let p1 = c + (bu * (th + 0.05).cos() + bv * (th + 0.05).sin()) * len * 0.9;
                            if let (Some(a), Some(b)) = (project_pt(&cam, rect, p0), project_pt(&cam, rect, p1)) {
                                let t = (b - a) / 0.05;
                                let tt = t.x * t.x + t.y * t.y;
                                if tt > 1e-6 {
                                    let ang = (d.x * t.x + d.y * t.y) / tt;
                                    let axis = [Vec3::X, Vec3::Y, Vec3::Z][k];
                                    let q = Quat::from_xyzw(self.scene.lights[i].rot[0], self.scene.lights[i].rot[1], self.scene.lights[i].rot[2], self.scene.lights[i].rot[3]);
                                    self.scene.lights[i].rot = (Quat::from_axis_angle(axis, ang) * q).normalize().to_array();
                                }
                            }
                        }
                    }
                    LH::Uniform => {
                        let l = &mut self.scene.lights[i];
                        l.radius = (l.radius * ((d.x - d.y) * 0.01).exp()).clamp(1e-6, 1e6);
                    }
                }
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                self.light_drag = None;
            }
        }
    }

    fn draw_lights(&self, painter: &egui::Painter, rect: egui::Rect) {
        let cam = &self.scene.camera;
        let active = self.light_drag.or(self.light_hover);
        let hot = |lh: LH, i: usize| active == Some((i, lh));
        let axcol = [Color32::from_rgb(255, 70, 70), Color32::from_rgb(90, 230, 90), Color32::from_rgb(80, 130, 255)];
        for (i, l) in self.scene.lights.iter().enumerate() {
            let c3 = Vec3::from_array(l.pos);
            let Some(p) = project_pt(cam, rect, c3) else { continue };
            let col = Color32::from_rgb((l.color[0].min(1.0) * 255.0) as u8, (l.color[1].min(1.0) * 255.0) as u8, (l.color[2].min(1.0) * 255.0) as u8);
            let sel = self.sel_light == Some(i);
            let on = hot(LH::Marker, i) || sel;
            let dim = if l.on { 255 } else { 90 };
            let c = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), dim);
            painter.circle_filled(p, if on { 11.0 } else { 8.0 }, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 60));
            painter.circle(p, 5.0, c, Stroke::new(1.5, if sel { theme::ORANGE } else { Color32::WHITE }));
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let d = egui::vec2(a.cos(), a.sin());
                painter.line_segment([p + d * 9.0, p + d * 13.0], Stroke::new(1.0, c));
            }
            let tag = if l.kind == 1 { "S" } else { "P" };
            painter.text(p + egui::vec2(10.0, -14.0), egui::Align2::LEFT_BOTTOM, format!("{}{}", tag, i + 1), egui::FontId::monospace(10.5), c);
            let len = Self::gizmo_len(cam, rect, c3);
            // spot cone
            if l.kind == 1 {
                let dir = l.dir();
                let (bu, bv) = {
                    let t = if dir.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
                    let bu = dir.cross(t).normalize();
                    (bu, dir.cross(bu).normalize())
                };
                let half = (l.cone.clamp(1.0, 175.0) * 0.5).to_radians();
                let clen = len * 2.2;
                let rr = clen * half.tan().min(20.0);
                let cc = c3 + dir * clen;
                let st = Stroke::new(1.0, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), if sel { 200 } else { 90 }));
                let mut prev: Option<egui::Pos2> = None;
                for s in 0..=32 {
                    let th = s as f32 / 32.0 * std::f32::consts::TAU;
                    let q = project_pt(cam, rect, cc + (bu * th.cos() + bv * th.sin()) * rr);
                    if let (Some(a), Some(b)) = (prev, q) {
                        painter.line_segment([a, b], st);
                    }
                    if s % 8 == 0 {
                        if let Some(b) = q {
                            painter.line_segment([p, b], st);
                        }
                    }
                    prev = q;
                }
            }
            if !sel {
                continue;
            }
            let axes = [Vec3::X, Vec3::Y, Vec3::Z];
            match self.light_tool {
                1 => {
                    for k in 0..3 {
                        if let Some(t) = project_pt(cam, rect, c3 + axes[k] * len) {
                            let st = Stroke::new(if hot(LH::Axis(k), i) { 3.5 } else { 2.2 }, if hot(LH::Axis(k), i) { Color32::YELLOW } else { axcol[k] });
                            painter.line_segment([p, t], st);
                            let dv = (t - p).normalized();
                            let n = egui::vec2(-dv.y, dv.x);
                            painter.add(egui::Shape::convex_polygon(vec![t + dv * 11.0, t + n * 4.5, t - n * 4.5], st.color, Stroke::NONE));
                        }
                    }
                    painter.rect(egui::Rect::from_center_size(p, egui::vec2(12.0, 12.0)), 1.0, Color32::from_rgba_unmultiplied(255, 255, 255, if hot(LH::Plane, i) { 120 } else { 40 }), Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Middle);
                }
                2 => {
                    for k in 0..3 {
                        let (u, v) = Self::ring_basis(k);
                        let st = Stroke::new(if hot(LH::Ring(k), i) { 3.5 } else { 2.0 }, if hot(LH::Ring(k), i) { Color32::YELLOW } else { axcol[k] });
                        let mut prev: Option<egui::Pos2> = None;
                        for s in 0..=48 {
                            let th = s as f32 / 48.0 * std::f32::consts::TAU;
                            let q = project_pt(cam, rect, c3 + (u * th.cos() + v * th.sin()) * len * 0.9);
                            if let (Some(a), Some(b)) = (prev, q) {
                                painter.line_segment([a, b], st);
                            }
                            prev = q;
                        }
                    }
                }
                3 => {
                    let hotu = hot(LH::Uniform, i);
                    let st = Stroke::new(if hotu { 3.0 } else { 1.8 }, if hotu { Color32::YELLOW } else { Color32::WHITE });
                    for k in 0..3 {
                        if let Some(t) = project_pt(cam, rect, c3 + axes[k] * len) {
                            painter.line_segment([p, t], Stroke::new(1.8, axcol[k]));
                            painter.rect(egui::Rect::from_center_size(t, egui::vec2(10.0, 10.0)), 0.0, axcol[k], st, egui::StrokeKind::Middle);
                        }
                    }
                    painter.rect(egui::Rect::from_center_size(p, egui::vec2(13.0, 13.0)), 0.0, Color32::from_rgba_unmultiplied(255, 255, 255, 50), st, egui::StrokeKind::Middle);
                    // the falloff distance, as three great circles
                    for k in 0..3 {
                        let (u, v) = Self::ring_basis(k);
                        let mut prev: Option<egui::Pos2> = None;
                        for s in 0..=48 {
                            let th = s as f32 / 48.0 * std::f32::consts::TAU;
                            let q = project_pt(cam, rect, c3 + (u * th.cos() + v * th.sin()) * l.radius);
                            if let (Some(a), Some(b)) = (prev, q) {
                                painter.line_segment([a, b], Stroke::new(1.0, Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 120)));
                            }
                            prev = q;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // ------------------------------------------------------ capture box
    fn box_place_at(&mut self, pt: Vec3) {
        let d = (pt - self.scene.camera.position()).length().max(1e-6);
        let e = (d * 0.3).max(1e-5);
        self.msettings.center = pt.to_array();
        self.msettings.ext = [e; 3];
        self.box_on = true;
        self.status = "Capture box placed. Drag its handles, or use [ ] to scale it.".into();
    }

    fn box_scale(&mut self, k: f32) {
        for e in self.msettings.ext.iter_mut() {
            *e = (*e * k).max(1e-5);
        }
        self.box_on = true;
    }

    fn box_frame(&mut self) {
        let c = Vec3::from_array(self.msettings.center);
        let e = self.msettings.ext[0].max(self.msettings.ext[1]).max(self.msettings.ext[2]);
        let (_, _, f) = self.scene.camera.basis();
        let t = (self.scene.camera.fov.to_radians() * 0.5).tan();
        let dist = (e * 1.8 / t).max(1e-5);
        self.scene.camera.look_at((c - f * dist).to_array(), c.to_array());
        self.coi = dist;
    }

    fn box_handles(&self, cam: &Camera, rect: egui::Rect) -> Vec<(BoxHandle, egui::Pos2)> {
        let c = Vec3::from_array(self.msettings.center);
        let e = Vec3::from_array(self.msettings.ext);
        let mut v = Vec::new();
        if let Some(p) = project_pt(cam, rect, c) {
            v.push((BoxHandle::Center, p));
        }
        for i in 0..6 {
            if let Some(p) = project_pt(cam, rect, c + BOX_AXES[i] * e[i / 2]) {
                v.push((BoxHandle::Face(i), p));
            }
        }
        if let Some(p) = project_pt(cam, rect, c + e) {
            v.push((BoxHandle::Corner, p));
        }
        v
    }

    fn box_apply_drag(&mut self, h: BoxHandle, d: egui::Vec2, cam: &Camera, rect: egui::Rect) {
        let (r, u, f) = cam.basis();
        let tf = (cam.fov.to_radians() * 0.5).tan();
        let c = Vec3::from_array(self.msettings.center);
        let e = Vec3::from_array(self.msettings.ext);
        match h {
            BoxHandle::Center => {
                let z = (c - cam.position()).dot(f).max(1e-6);
                let ppu = rect.height() / (2.0 * tf * z);
                let dw = (r * d.x - u * d.y) / ppu;
                for k in 0..3 {
                    self.msettings.center[k] += dw[k];
                }
            }
            BoxHandle::Face(i) => {
                let k = i / 2;
                let sgn = if i % 2 == 0 { 1.0 } else { -1.0 };
                let axis = BOX_AXES[i];
                let pf = c + axis * e[k];
                let len = (e[k] * 0.25).max(1e-6);
                if let (Some(a), Some(b)) = (project_pt(cam, rect, pf), project_pt(cam, rect, pf + axis * len)) {
                    let s = (b - a) / len; // pixels per world unit along the outward axis
                    let ss = s.x * s.x + s.y * s.y;
                    if ss > 1e-6 {
                        let amount = (d.x * s.x + d.y * s.y) / ss; // outward distance the face moved
                        let new_e = (e[k] + amount * 0.5).max(1e-5);
                        let de = new_e - e[k];
                        self.msettings.ext[k] = new_e;
                        self.msettings.center[k] += sgn * de; // the opposite face stays put
                    }
                }
            }
            BoxHandle::Corner => {
                if let (Some(a), Some(b)) = (project_pt(cam, rect, c), project_pt(cam, rect, c + e)) {
                    let v = b - a;
                    let l = v.length().max(1e-6);
                    let amt = (d.x * v.x + d.y * v.y) / l;
                    self.box_scale((amt * 0.006).exp());
                }
            }
        }
    }

    fn draw_box(&self, painter: &egui::Painter, rect: egui::Rect) {
        let cam = &self.scene.camera;
        let c = Vec3::from_array(self.msettings.center);
        let e = Vec3::from_array(self.msettings.ext);
        let corner = |i: usize| c + Vec3::new(if i & 1 == 0 { -e.x } else { e.x }, if i & 2 == 0 { -e.y } else { e.y }, if i & 4 == 0 { -e.z } else { e.z });
        let col = Color32::from_rgba_unmultiplied(25, 230, 255, 230);
        let st = Stroke::new(1.6, col);
        for i in 0..8usize {
            for b in [1usize, 2, 4] {
                if i & b == 0 {
                    if let (Some(p), Some(q)) = (project_pt(cam, rect, corner(i)), project_pt(cam, rect, corner(i | b))) {
                        painter.line_segment([p, q], st);
                    }
                }
            }
        }
        let active = self.box_drag.or(self.box_hover);
        for (h, p) in self.box_handles(cam, rect) {
            let on = active == Some(h);
            let (fill, sz) = if on { (theme::ORANGE, 8.0) } else { (Color32::from_rgba_unmultiplied(8, 16, 24, 220), 6.0) };
            let sc = Stroke::new(1.5, if on { theme::ORANGE } else { col });
            match h {
                BoxHandle::Center => {
                    painter.circle(p, 6.0, fill, sc);
                    painter.line_segment([p + egui::vec2(-11.0, 0.0), p + egui::vec2(11.0, 0.0)], sc);
                    painter.line_segment([p + egui::vec2(0.0, -11.0), p + egui::vec2(0.0, 11.0)], sc);
                }
                BoxHandle::Face(_) => {
                    painter.rect(egui::Rect::from_center_size(p, egui::vec2(sz * 2.0, sz * 2.0)), 1.0, fill, sc, egui::StrokeKind::Middle);
                }
                BoxHandle::Corner => {
                    let pts = vec![p + egui::vec2(0.0, -sz - 3.0), p + egui::vec2(sz + 3.0, 0.0), p + egui::vec2(0.0, sz + 3.0), p + egui::vec2(-sz - 3.0, 0.0)];
                    painter.add(egui::Shape::convex_polygon(pts, fill, sc));
                }
            }
        }
        let m = &self.msettings;
        let hv = 2.0 * e.max_element() / m.resolution.max(1) as f32;
        let txt = format!(
            "CAPTURE BOX  {:.3e} x {:.3e} x {:.3e}   voxel {:.2e}   (drag squares = grow a side, diamond = scale, cross = move,  [ ] scale,  B = place at selection)",
            2.0 * e.x, 2.0 * e.y, 2.0 * e.z, hv
        );
        painter.text(rect.center_top() + egui::vec2(0.0, 12.0), egui::Align2::CENTER_TOP, txt, egui::FontId::monospace(10.5), col);
    }

    // ---------------------------------------------------------- scene files
    fn save_scene_to(&mut self, p: &std::path::Path) {
        let m = &self.msettings;
        let file = SceneFile {
            format: "fractal_forge_scene".into(),
            scene: self.scene.clone(),
            capture: Some(CaptureSave { center: m.center, ext: m.ext, resolution: m.resolution, iso: m.iso, tex_size: m.tex_size }),
            time: self.time,
        };
        match serde_json::to_string_pretty(&file).map_err(|e| e.to_string()).and_then(|s| std::fs::write(p, s).map_err(|e| e.to_string())) {
            Ok(_) => {
                self.status = format!("Saved {}", p.display());
                self.scene_path = p.display().to_string();
            }
            Err(e) => self.status = format!("Save failed: {e}"),
        }
    }

    fn load_scene_from(&mut self, p: &std::path::Path) {
        let res = std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|s| {
            let v: serde_json::Value = serde_json::from_str(&s).map_err(|e| e.to_string())?;
            if v.get("format").and_then(|f| f.as_str()) == Some("fractal_forge_scene") {
                serde_json::from_value::<SceneFile>(v).map_err(|e| e.to_string())
            } else {
                // older file: just a scene
                serde_json::from_value::<Scene>(v).map(|scene| SceneFile { format: String::new(), scene, capture: None, time: 0.0 }).map_err(|e| e.to_string())
            }
        });
        match res {
            Ok(f) => {
                self.scene = f.scene;
                self.coi = self.scene.camera.focus;
                self.selected = None;
                self.time = f.time;
                self.env_dirty = true;
                self.env_key.clear();
                self.matcap_key.clear();
                if let Some(c) = f.capture {
                    self.msettings.center = c.center;
                    self.msettings.ext = c.ext;
                    self.msettings.half = c.ext[0].max(c.ext[1]).max(c.ext[2]);
                    self.msettings.resolution = c.resolution.max(16);
                    self.msettings.iso = c.iso;
                    self.msettings.tex_size = c.tex_size.max(64);
                    self.box_on = true;
                }
                self.sample_count = 0;
                self.status = format!("Loaded {}", p.display());
                self.scene_path = p.display().to_string();
            }
            Err(e) => self.status = format!("Load failed: {e}"),
        }
    }

    fn save_scene_as(&mut self) {
        let mut dlg = rfd::FileDialog::new().add_filter("Fractal Forge scene", &["json"]).set_file_name("scene.json");
        if let Some(dir) = std::path::Path::new(&self.scene_path).parent().filter(|d| d.exists()) {
            dlg = dlg.set_directory(dir);
        }
        if let Some(p) = dlg.save_file() {
            self.save_scene_to(&p);
        }
    }

    fn save_scene(&mut self) {
        if self.scene_path.is_empty() {
            self.save_scene_as();
        } else {
            let p = PathBuf::from(self.scene_path.clone());
            self.save_scene_to(&p);
        }
    }

    fn open_scene(&mut self) {
        if let Some(p) = rfd::FileDialog::new().add_filter("Fractal Forge scene", &["json"]).pick_file() {
            self.load_scene_from(&p);
        }
    }

    fn go_home(&mut self) {
        let h = self.scene.home.clone();
        self.scene.camera.pos = h.pos;
        self.scene.camera.rot = h.rot;
        self.scene.camera.fov = h.fov;
        self.scene.camera.focus = h.focus;
        self.coi = h.focus;
        self.selected = None;
        self.status = "Camera reset to the default view".into();
    }

    // ---------------------------------------------------------- animation
    fn advance_time(&mut self) {
        if self.playing {
            let mut t = self.play_from + self.play_started.elapsed().as_secs_f32();
            let dur = self.scene.anim.duration.max(0.1);
            if t >= dur {
                if self.scene.anim.looping {
                    t %= dur;
                    self.play_from = t;
                    self.play_started = Instant::now();
                } else {
                    t = dur;
                    self.playing = false;
                }
            }
            self.time = t;
            self.scene.apply_animation(t);
        }
    }

    fn add_cam_key(&mut self) {
        let c = &self.scene.camera;
        let key = CamKey { t: self.time, pos: c.pos, rot: c.rot, fov: c.fov };
        let keys = &mut self.scene.anim.cam_keys;
        keys.retain(|k| (k.t - self.time).abs() > 0.02);
        keys.push(key);
        keys.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap());
    }
    fn add_param_key(&mut self) {
        let key = ParamKey { t: self.time, vals: self.scene.pack_anim() };
        let keys = &mut self.scene.anim.param_keys;
        keys.retain(|k| (k.t - self.time).abs() > 0.02);
        keys.push(key);
        keys.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap());
    }

    // ------------------------------------------------------------- jobs
    fn start_render(&mut self, sequence: bool) {
        let rs = &self.rsettings;
        let (w, h) = (rs.width.max(16), rs.height.max(16));
        let ts = rs.tile.clamp(32, 2048);
        let mut tiles = Vec::new();
        let mut y = 0;
        while y < h {
            let mut x = 0;
            while x < w {
                tiles.push([x, y, ts, ts]);
                x += ts;
            }
            y += ts;
        }
        let fps = self.scene.anim.fps.max(1) as f32;
        let frames: Vec<f32> = if sequence { (rs.start..=rs.end.max(rs.start)).map(|f| f as f32 / fps).collect() } else { vec![self.time] };
        let dir = PathBuf::from(&rs.dir);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.status = format!("Cannot create output folder: {e}");
            return;
        }
        let cpu = rs.cpu.then(|| crate::cpu::Settings { samples: rs.samples.max(1), noise: rs.noise, fill: rs.fill, bounces: rs.bounces, threads: rs.cores, ..Default::default() });
        let targets = self.renderer.make_targets(w, h);
        let mut base = self.scene.clone();
        if rs.trace && !rs.cpu {
            base.shading.gi_bounces = rs.bounces.clamp(1, 6);
        }
        self.job = Some(RenderJob {
            scene_f: base.clone(),
            base,
            env: self.env_info.clone(),
            targets,
            w,
            h,
            samples: rs.samples.max(1),
            tiles,
            tile_i: 0,
            samp_i: 0,
            frames,
            frame_i: 0,
            need_setup: true,
            apply_anim: sequence,
            fmt: rs.fmt,
            hdr_peak: rs.hdr_peak,
            dir,
            name: rs.name.clone(),
            sequence,
            started: Instant::now(),
            last_file: String::new(),
            cpu,
            cpu_frame: None,
        });
        self.playing = false;
    }

    fn step_job(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        let t0 = Instant::now();
        if job.need_setup {
            job.scene_f = job.base.clone();
            if job.apply_anim {
                job.scene_f.apply_animation(job.frames[job.frame_i]);
            }
            // sky may depend on time-varying sun parameters
            let mut cache = self.hdri_cache.take();
            match env::build_for(&job.scene_f.light, &mut cache) {
                Ok(d) => {
                    self.renderer.set_env(&d);
                    job.env = d.info.clone();
                    if let Some(mut set) = job.cpu {
                        set.frame = job.frame_i as u32;
                        let u = Uniforms::build(&job.scene_f, &job.env, job.w, job.h, [0.0; 2], 0, 0.0);
                        let matcap = self.matcap_px.clone();
                        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                        let (stop, (tx, rx)) = (cancel.clone(), channel());
                        std::thread::spawn(move || {
                            let j = crate::cpu::Job::new(&u, &d, &matcap, set);
                            drop(d);
                            let pass = tx.clone();
                            let img = j.render(&crate::cpu::Progress { cancel: &stop, pass: &|p, f| { let _ = pass.send(CpuMsg::Pass(p, f)); } });
                            if let Some(i) = img {
                                let _ = tx.send(CpuMsg::Done(i));
                            }
                        });
                        job.cpu_frame = Some(CpuFrame { cancel, rx, frac: 0.0 });
                    }
                }
                Err(e) => {
                    self.status = format!("Environment error: {e}");
                    if job.cpu.is_some() {
                        self.hdri_cache = cache;
                        self.job = None;
                        return;
                    }
                }
            }
            self.hdri_cache = cache;
            job.tile_i = 0;
            job.samp_i = 0;
            job.need_setup = false;
        }
        let mut finished_all = false;
        if let Some(f) = &mut job.cpu_frame {
            let (mut img, mut done, mut dead) = (None, false, false);
            loop {
                match f.rx.try_recv() {
                    Ok(CpuMsg::Pass(p, k)) => {
                        img = Some(p);
                        f.frac = k;
                    }
                    Ok(CpuMsg::Done(p)) => {
                        img = Some(p);
                        done = true;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(_) => {
                        dead = true;
                        break;
                    }
                }
            }
            if let Some(p) = img {
                self.renderer.upload(&job.targets, &p);
                let u = Uniforms::build(&job.scene_f, &job.env, job.w, job.h, [0.0; 2], 0, 0.0);
                self.renderer.tonemap(&job.targets, &u);
                if self.job_tex.is_none() {
                    self.job_tex = Some(self.rs.renderer.write().register_native_texture(&self.rs.device, &job.targets.display_view, wgpu::FilterMode::Linear));
                }
            }
            if dead && !done {
                self.status = "The CPU render stopped unexpectedly".into();
                self.job = None;
                return;
            }
            if !done {
                return;
            }
            job.cpu_frame = None;
            job.tile_i = job.tiles.len(); // the picture is complete: save it below
        }
        while t0.elapsed() < Duration::from_millis(70) || job.tile_i >= job.tiles.len() {
            if job.tile_i >= job.tiles.len() {
                // frame complete -> tone map + save
                let u = Uniforms::build(&job.scene_f, &job.env, job.w, job.h, [0.0; 2], 0, 0.0);
                self.renderer.tonemap(&job.targets, &u);
                let fname = if job.sequence {
                    format!("{}_{:04}", job.name, (job.frames[job.frame_i] * job.base.anim.fps as f32).round() as i32)
                } else {
                    job.name.clone()
                };
                let res = save_frame(&self.renderer, job, &fname, job.scene_f.light.transparent_bg, &u);
                match res {
                    Ok(p) => job.last_file = p,
                    Err(e) => {
                        self.status = format!("Save failed: {e}");
                        finished_all = true;
                        break;
                    }
                }
                job.frame_i += 1;
                if job.frame_i >= job.frames.len() {
                    finished_all = true;
                } else {
                    job.need_setup = true;
                }
                break;
            }
            let tile = job.tiles[job.tile_i];
            let n = job.samp_i;
            let jit = if job.samples == 1 { [0.0, 0.0] } else { [halton(n + 1, 2) - 0.5, halton(n + 1, 3) - 0.5] };
            let u = Uniforms::build(&job.scene_f, &job.env, job.w, job.h, jit, n + 1, 0.0);
            self.renderer.draw(&job.targets, &u, n, Some(tile));
            self.renderer.wait();
            job.samp_i += 1;
            if job.samp_i >= job.samples {
                job.samp_i = 0;
                job.tile_i += 1;
            }
        }
        if finished_all {
            let secs = job.started.elapsed().as_secs_f32();
            let msg = format!("Render finished in {:.1}s -> {}", secs, job.last_file);
            self.job = None;
            if !msg.is_empty() && !self.status.starts_with("Save failed") {
                self.status = msg;
            }
            self.env_dirty = true;
            self.env_key.clear();
        }
    }

    /// Ask where to save the mesh, remember it, then export. Cancelling the dialog cancels the export.
    fn ask_mesh(&mut self, sequence: bool) {
        let fmt = if sequence && self.seq_ply { MeshFormat::Ply } else { self.msettings.format };
        let (label, ext) = match fmt {
            MeshFormat::Ply => ("PLY mesh", "ply"),
            MeshFormat::Glb => ("GLB mesh", "glb"),
            _ => ("OBJ mesh", "obj"),
        };
        let title = if sequence { "Save mesh sequence (a frame number is added to the name)" } else { "Save mesh" };
        // the default folder may not exist yet, and the dialog ignores a missing one
        let _ = std::fs::create_dir_all(&self.mesh_dir);
        let Some(p) = rfd::FileDialog::new().set_title(title).add_filter(label, &[ext]).set_directory(&self.mesh_dir).set_file_name(format!("{}.{ext}", self.mesh_name)).save_file() else {
            self.status = "Mesh export cancelled".into();
            return;
        };
        let (Some(dir), Some(file)) = (p.parent(), p.file_name()) else { return };
        let file = file.to_string_lossy().to_string();
        // drop only a mesh extension: a dot inside the name ("cave.v2") belongs to the name
        let stem = match file.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() && ["obj", "glb", "ply"].contains(&e.to_lowercase().as_str()) => s.to_string(),
            _ => file,
        };
        self.mesh_dir = dir.display().to_string();
        self.mesh_name = stem;
        self.start_mesh(sequence);
    }

    fn start_mesh(&mut self, sequence: bool) {
        let dir = PathBuf::from(&self.mesh_dir);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.status = format!("Cannot create output folder: {e}");
            return;
        }
        let progress = Arc::new(Progress::new());
        let (tx, rx) = channel();
        let pr = progress.clone();
        let scene = self.scene.clone();
        let settings = self.msettings.clone();
        let device = self.rs.device.clone();
        let queue = self.rs.queue.clone();
        let name = self.mesh_name.clone();
        let (f0, f1, ply) = (self.seq_start, self.seq_end.max(self.seq_start), self.seq_ply);
        let gentle = self.gpu_rest;
        std::thread::spawn(move || {
            let mut ctx = ComputeCtx::new(&device, &queue);
            ctx.gentle = gentle;
            let envi = EnvInfo::default();
            let res = (|| -> Result<String, String> {
                if !sequence {
                    let ext = match settings.format { MeshFormat::Ply => "ply", MeshFormat::Glb => "glb", _ => "obj" };
                    let path = dir.join(format!("{name}.{ext}"));
                    let r = mesh::export(&ctx, &scene, &envi, &settings, &path, &pr)?;
                    return Ok(format!("{} -> {}", r, path.display()));
                }
                let fps = scene.anim.fps.max(1) as f32;
                let nframes = (f1 - f0 + 1) as f32;
                let mut st = settings.clone();
                if ply {
                    st.format = MeshFormat::Ply;
                }
                for (i, f) in (f0..=f1).enumerate() {
                    if pr.cancelled() {
                        return Err("cancelled".into());
                    }
                    let mut sc = scene.clone();
                    sc.apply_animation(f as f32 / fps);
                    let ext = match st.format { MeshFormat::Ply => "ply", MeshFormat::Glb => "glb", _ => "obj" };
                    let path = dir.join(format!("{name}_{f:04}.{ext}"));
                    let sub = Progress::new();
                    // forward cancel
                    let _ = &sub;
                    let r = mesh::export(&ctx, &sc, &envi, &st, &path, &pr);
                    r?;
                    pr.set(&format!("Frame {}/{} done", i + 1, nframes as u32), (i + 1) as f32 / nframes);
                }
                Ok(format!("Exported {} frames to {}", f1 - f0 + 1, dir.display()))
            })();
            let _ = tx.send(res);
        });
        self.mjob = Some(MeshJob { progress, rx, started: Instant::now() });
    }

    /// resolution of the surface preview (the export always uses msettings.resolution)
    fn preview_res(&self) -> u32 {
        if self.light_view { self.pv_res.min(self.msettings.resolution) } else { self.msettings.resolution }
    }

    fn box_key(&self) -> Vec<f32> {
        let m = &self.msettings;
        vec![m.center[0], m.center[1], m.center[2], m.ext[0], m.ext[1], m.ext[2], self.preview_res() as f32, m.iso]
    }

    fn start_preview(&mut self) {
        if self.pv_job.is_some() {
            return;
        }
        let progress = Arc::new(Progress::new());
        let (tx, rx) = channel();
        let pr = progress.clone();
        let scene = self.scene.clone();
        let mut s = self.msettings.clone();
        s.bake = false;
        s.resolution = self.preview_res();
        let gentle = self.gpu_rest;
        s.half = s.ext[0].max(s.ext[1]).max(s.ext[2]).max(1e-6);
        let (device, queue) = (self.rs.device.clone(), self.rs.queue.clone());
        self.pv_box_key = self.box_key();
        std::thread::spawn(move || {
            let mut ctx = ComputeCtx::new(&device, &queue);
            ctx.gentle = gentle;
            let _ = tx.send(mesh::extract(&ctx, &scene, &EnvInfo::default(), &s, &pr));
        });
        self.pv_job = Some(PreviewJob { progress, rx, started: Instant::now() });
        self.pv_on = true;
        self.status = "Building surface preview...".into();
    }

    fn poll_preview(&mut self) {
        let done = self.pv_job.as_ref().and_then(|j| j.rx.try_recv().ok().map(|r| (r, j.started.elapsed().as_secs_f32())));
        if let Some((res, secs)) = done {
            match res {
                Ok(m) => {
                    self.pv_info = format!("{} verts, {} tris ({:.1}s)", m.pos.len(), m.tris.len(), secs);
                    self.status = format!("Surface preview ready: {}", self.pv_info);
                    self.pv_mesh = Some(Arc::new(m));
                    self.pv_key.clear();
                }
                Err(e) => self.status = format!("Preview: {e}"),
            }
            self.pv_job = None;
        }
    }

    fn draw_preview(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let Some(m) = self.pv_mesh.clone() else { return };
        let scale = (1100.0 / rect.width().max(1.0)).min(1.0);
        let (w, h) = (((rect.width() * scale) as usize).max(16), ((rect.height() * scale) as usize).max(16));
        let c = &self.scene.camera;
        let mut key = vec![c.pos[0], c.pos[1], c.pos[2], c.rot[0], c.rot[1], c.rot[2], c.rot[3], c.fov, w as f32, h as f32, self.pv_mode as f32, self.pv_wire as u8 as f32, self.pv_ghost as u8 as f32];
        key.push(self.pv_info.len() as f32);
        if key != self.pv_key || self.pv_tex.is_none() {
            let px = preview::render(&m, c, w, h, self.pv_mode, self.pv_wire, self.pv_ghost);
            let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &px);
            match &mut self.pv_tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.pv_tex = Some(ui.ctx().load_texture("pv", img, egui::TextureOptions::LINEAR)),
            }
            self.pv_key = key;
        }
        if let Some(t) = &self.pv_tex {
            ui.painter().image(t.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
    }

    fn poll_encode(&mut self) {
        if let Some(rx) = &self.enc_rx {
            if let Ok(res) = rx.try_recv() {
                self.status = match res {
                    Ok(s) => format!("HDR10 video written: {s}"),
                    Err(e) => format!("HDR10 encode failed: {e}"),
                };
                self.enc_rx = None;
            }
        }
    }

    /// Encode the HDR10 PNG frames in the render folder into a 10-bit HEVC (HDR10) mp4 with ffmpeg.
    fn start_encode(&mut self, sequence: bool) {
        let rs = &self.rsettings;
        let dir = PathBuf::from(&rs.dir);
        let fps = self.scene.anim.fps.max(1);
        let out = dir.join(format!("{}_hdr10.mp4", rs.name));
        let mut cmd = std::process::Command::new("ffmpeg");
        cmd.arg("-hide_banner").args(["-loglevel", "error", "-y"]);
        if sequence {
            cmd.args(["-framerate", &fps.to_string(), "-start_number", &rs.start.to_string(), "-i"]);
            cmd.arg(dir.join(format!("{}_%04d.png", rs.name)));
        } else {
            // a single frame: hold it for 5 seconds so it plays as a video
            cmd.args(["-loop", "1", "-t", "5", "-framerate", &fps.to_string(), "-i"]);
            cmd.arg(dir.join(format!("{}.png", rs.name)));
        }
        cmd.args(["-vf", "scale=out_color_matrix=bt2020nc:out_range=tv,format=yuv420p10le"]);
        cmd.args(["-c:v", "libx265", "-preset", "medium", "-crf", "14", "-pix_fmt", "yuv420p10le", "-tag:v", "hvc1"]);
        cmd.args(["-color_primaries", "bt2020", "-color_trc", "smpte2084", "-colorspace", "bt2020nc"]);
        let peak_nits = (rs.hdr_peak * 203.0).round() as i32;
        cmd.args(["-x265-params", &format!("hdr10=1:repeat-headers=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll={peak_nits},400")]);
        cmd.arg(&out);
        let (tx, rx) = std::sync::mpsc::channel();
        self.enc_rx = Some(rx);
        self.status = "Encoding HDR10 video with ffmpeg...".into();
        std::thread::spawn(move || {
            let res = match cmd.output() {
                Ok(o) if o.status.success() => Ok(out.display().to_string()),
                Ok(o) => Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("ffmpeg failed").to_string()),
                Err(e) => Err(format!("could not run ffmpeg ({e}); install it and make sure it is on PATH")),
            };
            let _ = tx.send(res);
        });
    }

    fn poll_mesh(&mut self) {
        if let Some(j) = &self.mjob {
            if let Ok(res) = j.rx.try_recv() {
                let secs = j.started.elapsed().as_secs_f32();
                self.status = match res {
                    Ok(s) => format!("Mesh export done ({:.1}s): {}", secs, s),
                    Err(e) => format!("Mesh export: {}", e),
                };
                self.mjob = None;
            }
        }
    }
}

fn save_frame(r: &Renderer, job: &RenderJob, name: &str, transparent: bool, u: &Uniforms) -> Result<String, String> {
    match job.fmt {
        ImgFmt::Hdr10 => {
            let v = r.render_hdr10(&job.targets, u, job.hdr_peak);
            let path = job.dir.join(format!("{name}.png"));
            image::save_buffer(&path, bytemuck::cast_slice(&v), job.w, job.h, image::ColorType::Rgb16).map_err(|e| e.to_string())?;
            Ok(path.display().to_string())
        }
        ImgFmt::Png => {
            let data = r.read_ldr(&job.targets);
            let path = job.dir.join(format!("{name}.png"));
            if transparent {
                let mut out = data.clone();
                for px in out.chunks_exact_mut(4) {
                    let a = px[3] as f32 / 255.0;
                    if a > 0.0 {
                        for k in 0..3 {
                            px[k] = ((px[k] as f32 / a).min(255.0)) as u8;
                        }
                    }
                }
                image::save_buffer(&path, &out, job.w, job.h, image::ColorType::Rgba8).map_err(|e| e.to_string())?;
            } else {
                let rgb: Vec<u8> = data.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
                image::save_buffer(&path, &rgb, job.w, job.h, image::ColorType::Rgb8).map_err(|e| e.to_string())?;
            }
            Ok(path.display().to_string())
        }
        ImgFmt::Exr => {
            let data = r.read_hdr(&job.targets);
            let path = job.dir.join(format!("{name}.exr"));
            image::save_buffer(&path, bytemuck::cast_slice(&data), job.w, job.h, image::ColorType::Rgba32F).map_err(|e| e.to_string())?;
            Ok(path.display().to_string())
        }
    }
}

// ===========================================================================
//  UI
// ===========================================================================
fn slider(ui: &mut egui::Ui, v: &mut f32, r: std::ops::RangeInclusive<f32>, label: &str) -> egui::Response {
    ui.add(egui::Slider::new(v, r).text(label).smart_aim(false).trailing_fill(true))
}

fn sl(ui: &mut egui::Ui, v: &mut f32, lo: f32, hi: f32, label: &str) -> egui::Response {
    slider(ui, v, lo..=hi, label)
}

fn color3(ui: &mut egui::Ui, c: &mut [f32; 3], label: &str) {
    ui.horizontal(|ui| {
        ui.color_edit_button_rgb(c);
        ui.label(label);
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dt = ctx.input(|i| i.stable_dt).clamp(0.0005, 0.1);
        self.fps_smooth = self.fps_smooth * 0.9 + (1.0 / dt) * 0.1;
        self.poll_mesh();
        self.poll_encode();
        self.poll_preview();
        if self.pv_job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.advance_time();
        self.refresh_env();
        self.refresh_matcap();
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            if ctx.input(|i| i.modifiers.shift) {
                self.save_scene_as();
            } else {
                self.save_scene();
            }
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::O)) {
            self.open_scene();
        }
        // FF_GUI_RENDER=folder : testing. Render three small CPU frames through the window's own code, then quit
        if let Some(dir) = self.auto_render.take() {
            let r = &mut self.rsettings;
            (r.cpu, r.width, r.height, r.samples, r.start, r.end) = (true, 480, 270, 48, 0, 2);
            (r.dir, r.name) = (dir, "auto".into());
            self.start_render(true);
            self.auto_quit = true;
        }
        if self.auto_quit && self.job.is_none() {
            eprintln!("{}", self.status);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.job.is_some() {
            let now = Instant::now();
            if now >= self.rest_until {
                self.step_job();
                if self.job.as_ref().is_some_and(|j| j.cpu.is_some()) {
                    self.rest_until = now + Duration::from_millis(100); // the work is done elsewhere: just look in now and then
                } else if self.gpu_rest {
                    self.rest_until = Instant::now() + now.elapsed().min(Duration::from_millis(500));
                }
                ctx.request_repaint_after(self.rest_until.saturating_duration_since(Instant::now()));
            } else {
                ctx.request_repaint_after(self.rest_until - now);
            }
        }

        if self.job.is_none() {
            if let Some(id) = self.job_tex.take() {
                self.rs.renderer.write().free_texture(&id);
            }
        }

        // ---- header --------------------------------------------------------
        egui::Panel::top("header").exact_size(34.0).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new("[ FRACTAL FORGE ]").color(theme::CYAN).size(18.0).strong());
                ui.label(RichText::new("// RAY-MARCH FRACTAL STUDIO").color(theme::TEXT_DIM).size(11.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(&self.status).color(theme::ORANGE).size(11.5));
                });
            });
            let r = ui.max_rect();
            theme::glow_line(ui.painter(), egui::pos2(r.left(), r.bottom()), egui::pos2(r.right(), r.bottom()), theme::CYAN);
        });

        // ---- timeline ------------------------------------------------------
        egui::Panel::bottom("timeline").exact_size(112.0).show(ui, |ui| self.timeline_ui(ui));

        // ---- left: fractal -------------------------------------------------
        egui::Panel::left("left").default_size(330.0).resizable(true).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.left_ui(ui));
        });

        // ---- right: render / export ----------------------------------------
        egui::Panel::right("right").default_size(310.0).resizable(true).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.right_ui(ui));
        });

        // ---- viewport ------------------------------------------------------
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::BG).inner_margin(6.0)).show(ui, |ui| {
            let avail = ui.available_size();
            let ppp = ui.ctx().pixels_per_point();
            let view_scale = if self.light_view { self.preview_scale.min(0.5) } else { self.preview_scale };
            let w = ((avail.x * ppp * view_scale).round() as u32).clamp(64, 4096);
            let h = ((avail.y * ppp * view_scale).round() as u32).clamp(64, 4096);
            let (rect, resp) = ui.allocate_exact_size(avail, Sense::click_and_drag());
            self.viewport_rect = rect;
            if resp.clicked() || resp.drag_started() {
                resp.request_focus();
            }
            self.light_interact(ui, &resp, rect);
            // capture-box handles claim left-drags before the camera controls see them
            if self.box_on && self.job.is_none() {
                let cam = self.scene.camera.clone();
                let alt = ui.input(|i| i.modifiers.alt);
                if self.box_drag.is_none() {
                    let hs = self.box_handles(&cam, rect);
                    let ptr = ui.input(|i| i.pointer.hover_pos());
                    self.box_hover = if alt || !resp.hovered() {
                        None
                    } else {
                        ptr.and_then(|p| {
                            hs.iter()
                                .map(|(h, q)| (*h, (*q - p).length()))
                                .filter(|(_, d)| *d < 13.0)
                                .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
                                .map(|(h, _)| h)
                        })
                    };
                    if resp.drag_started_by(egui::PointerButton::Primary) && self.box_hover.is_some() {
                        self.box_drag = self.box_hover;
                    }
                }
                if let Some(h) = self.box_drag {
                    if resp.dragged_by(egui::PointerButton::Primary) {
                        let d = resp.drag_delta();
                        self.box_apply_drag(h, d, &cam, rect);
                    }
                    if !ui.input(|i| i.pointer.primary_down()) {
                        self.box_drag = None;
                    }
                }
            } else {
                self.box_hover = None;
                self.box_drag = None;
            }
            self.fly(ui.ctx(), &resp, dt);
            if self.job.is_none() {
                self.render_preview(w, h);
            }
            if let (Some(id), true) = (self.tex_id, ui.is_rect_visible(rect)) {
                // keep the render's aspect ratio inside the panel
                ui.painter().image(id, rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            }
            let cpu_pic = self.job.as_ref().and_then(|j| self.job_tex.map(|id| (id, j.w as f32, j.h as f32)));
            if let Some((id, jw, jh)) = cpu_pic {
                // the CPU render as it clears up
                ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
                let k = (rect.width() / jw).min(rect.height() / jh);
                let r = egui::Rect::from_center_size(rect.center(), egui::vec2(jw * k, jh * k));
                ui.painter().image(id, r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            }
            if self.pv_on && self.pv_mesh.is_some() && cpu_pic.is_none() {
                self.draw_preview(ui, rect);
            }
            if let Some(sp) = self.selected {
                let c = &self.scene.camera;
                let (r, u, f) = c.basis();
                let v = sp - c.position();
                let z = v.dot(f);
                if z > 1e-9 {
                    let tf = (c.fov.to_radians() * 0.5).tan();
                    let aspect = rect.width() / rect.height();
                    let nx = v.dot(r) / (z * tf * aspect);
                    let ny = v.dot(u) / (z * tf);
                    if nx.abs() < 1.0 && ny.abs() < 1.0 {
                        let sx = rect.left() + (nx * 0.5 + 0.5) * rect.width();
                        let sy = rect.top() + (0.5 - ny * 0.5) * rect.height();
                        let cc = egui::pos2(sx, sy);
                        let st = Stroke::new(1.5, theme::ORANGE);
                        ui.painter().circle_stroke(cc, 9.0, st);
                        ui.painter().line_segment([cc + egui::vec2(-14.0, 0.0), cc + egui::vec2(-5.0, 0.0)], st);
                        ui.painter().line_segment([cc + egui::vec2(14.0, 0.0), cc + egui::vec2(5.0, 0.0)], st);
                        ui.painter().line_segment([cc + egui::vec2(0.0, -14.0), cc + egui::vec2(0.0, -5.0)], st);
                        ui.painter().line_segment([cc + egui::vec2(0.0, 14.0), cc + egui::vec2(0.0, 5.0)], st);
                    }
                }
            }
            if self.box_on && cpu_pic.is_none() {
                self.draw_box(&ui.painter().with_clip_rect(rect), rect);
            }
            if cpu_pic.is_none() {
                self.draw_lights(&ui.painter().with_clip_rect(rect), rect);
            }
            theme::brackets(ui.painter(), rect.shrink(2.0), 22.0, theme::CYAN);
            if self.show_hud && cpu_pic.is_none() {
                let c = &self.scene.camera;
                let txt = format!(
                    "{:.0} fps  |  {}x{}  |  spl {}/{}\ncam {:+.4} {:+.4} {:+.4}\nDE {:.2e}   hit {}\nspeed x{:.2}   pivot {:.3e}",
                    self.fps_smooth,
                    w,
                    h,
                    self.sample_count,
                    self.preview_cap(),
                    c.pos[0],
                    c.pos[1],
                    c.pos[2],
                    self.probe_de,
                    if self.probe_hit > 0.0 { format!("{:.3e}", self.probe_hit) } else { "--".into() },
                    self.fly_mult,
                    self.coi
                );
                ui.painter().text(rect.left_top() + egui::vec2(14.0, 12.0), egui::Align2::LEFT_TOP, txt, egui::FontId::monospace(11.0), Color32::from_rgba_unmultiplied(25, 230, 255, 200));
                ui.painter().text(
                    rect.left_bottom() + egui::vec2(14.0, -10.0),
                    egui::Align2::LEFT_BOTTOM,
                    "RMB look | WASD move | Q/E down/up | Z/C roll | Shift fast | Ctrl slow | wheel speed | click = focus | F = orbit it | G = go inside",
                    egui::FontId::monospace(10.0),
                    Color32::from_rgba_unmultiplied(98, 140, 154, 220),
                );
            }
            if let Some(j) = &self.job {
                let total = (j.tiles.len() as u32 * j.samples) as f32;
                let f = match &j.cpu_frame {
                    Some(c) => c.frac,
                    None => (j.tile_i as f32 * j.samples as f32 + j.samp_i as f32) / total.max(1.0),
                };
                let overall = (j.frame_i as f32 + f) / j.frames.len() as f32;
                let at = if cpu_pic.is_some() { rect.center_bottom() - egui::vec2(0.0, 40.0) } else { rect.center() };
                let bar = egui::Rect::from_center_size(at, egui::vec2(420.0, 46.0));
                ui.painter().rect_filled(bar, 2.0, Color32::from_rgba_unmultiplied(3, 6, 10, 235));
                ui.painter().rect_stroke(bar, 2.0, Stroke::new(1.0, theme::CYAN), egui::StrokeKind::Inside);
                ui.painter().text(bar.left_top() + egui::vec2(10.0, 6.0), egui::Align2::LEFT_TOP, format!("RENDERING{}  frame {}/{}   {:.0}%   {:.0} s", if j.cpu.is_some() { " ON CPU" } else { "" }, j.frame_i + 1, j.frames.len(), overall * 100.0, j.started.elapsed().as_secs_f32()), egui::FontId::monospace(12.0), theme::CYAN);
                let pb = egui::Rect::from_min_size(bar.left_top() + egui::vec2(10.0, 28.0), egui::vec2(400.0 * overall.clamp(0.0, 1.0), 8.0));
                ui.painter().rect_filled(pb, 0.0, theme::ORANGE);
            }
        });

        if self.job.is_none() {
            ctx.request_repaint_after(Duration::from_millis(if self.sample_count < self.preview_cap() || self.playing { 0 } else { 100 }));
        }
        if self.mjob.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

impl App {
    /// hand-made colour gradient editor (Colour section)
    fn gradient_ui(&mut self, ui: &mut egui::Ui) {
        let c = &mut self.scene.color;
        ui.checkbox(&mut c.grad_on, "hand-made gradient").on_hover_text("Replace the cosine palette with colour stops you choose");
        if !c.grad_on {
            return;
        }
        // preview bar (one period: 0..1, plus the wrap shown faintly to the right)
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().min(260.0), 22.0), egui::Sense::hover());
        let p = ui.painter();
        let n = 96;
        for i in 0..n {
            let t = i as f32 / (n - 1) as f32;
            let col = eval_gradient(&c.stops, 2, t);
            let x0 = rect.left() + rect.width() * i as f32 / n as f32;
            let x1 = rect.left() + rect.width() * (i + 1) as f32 / n as f32 + 0.5;
            let c32 = egui::Color32::from_rgb((col[0].clamp(0.0, 1.0) * 255.0) as u8, (col[1].clamp(0.0, 1.0) * 255.0) as u8, (col[2].clamp(0.0, 1.0) * 255.0) as u8);
            p.rect_filled(egui::Rect::from_min_max(egui::pos2(x0, rect.top()), egui::pos2(x1, rect.bottom())), 0.0, c32);
        }
        for st in &c.stops {
            let x = rect.left() + rect.width() * st.pos.clamp(0.0, 1.0);
            p.line_segment([egui::pos2(x, rect.bottom() - 6.0), egui::pos2(x, rect.bottom())], egui::Stroke::new(2.0, egui::Color32::WHITE));
        }
        let mut preset = None;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("grad_preset").selected_text("presets...").width(110.0).show_ui(ui, |ui| {
                for (i, n) in GRADIENT_PRESETS.iter().enumerate() {
                    if ui.selectable_label(false, *n).clicked() {
                        preset = Some(i);
                    }
                }
            });
            egui::ComboBox::from_id_salt("grad_wrap").selected_text(GRAD_WRAPS[c.grad_wrap as usize % GRAD_WRAPS.len()]).width(70.0).show_ui(ui, |ui| {
                for (i, n) in GRAD_WRAPS.iter().enumerate() {
                    ui.selectable_value(&mut c.grad_wrap, i as u32, *n);
                }
            })
            .response
            .on_hover_text("What happens past the ends: repeat, mirror back and forth (no seams), or hold the end colour");
        });
        if let Some(i) = preset {
            c.stops = gradient_preset(i);
        }
        ui.horizontal(|ui| {
            if ui.button("from cosine palette").on_hover_text("Sample the current cosine palette into 6 editable stops").clicked() {
                c.stops = (0..6).map(|i| { let t = i as f32 / 5.0; GradStop { pos: t, col: eval_cosine(c, t) } }).collect();
            }
            if ui.button("from image...").on_hover_text("Pick a picture: its main colours become the stops, dark to light").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("images", &["png", "jpg", "jpeg", "webp", "bmp"]).pick_file() {
                    let k = c.stops.len().clamp(4, MAX_STOPS).max(6);
                    match gradient_from_image(&path, k) {
                        Ok(v) => { c.stops = v; self.status = format!("Gradient taken from {}", path.display()); }
                        Err(e) => self.status = format!("Could not read image: {e}"),
                    }
                }
            }
        });
        let c = &mut self.scene.color;
        let mut del = None;
        let ns = c.stops.len();
        for (i, st) in c.stops.iter_mut().enumerate() {
            ui.push_id(("stop", i), |ui| {
                ui.horizontal(|ui| {
                    ui.color_edit_button_rgb(&mut st.col);
                    ui.add(egui::Slider::new(&mut st.pos, 0.0..=1.0).show_value(true).text(""));
                    if ns > 2 && ui.small_button("x").on_hover_text("remove stop").clicked() {
                        del = Some(i);
                    }
                });
            });
        }
        if let Some(i) = del {
            c.stops.remove(i);
        }
        if c.stops.len() < MAX_STOPS && ui.button("+ add stop").on_hover_text("Adds a stop in the widest gap").clicked() {
            let mut st = c.stops.clone();
            st.sort_by(|a, b| a.pos.partial_cmp(&b.pos).unwrap_or(std::cmp::Ordering::Equal));
            let (mut best, mut gap) = (0.5, -1.0);
            for w in st.windows(2) {
                if w[1].pos - w[0].pos > gap { gap = w[1].pos - w[0].pos; best = 0.5 * (w[0].pos + w[1].pos); }
            }
            let col = eval_gradient(&c.stops, 2, best);
            c.stops.push(GradStop { pos: best, col });
        }
        ui.label(RichText::new("colour scale / offset above still stretch and slide the gradient").color(theme::TEXT_DIM).size(10.0));
    }

    /// stage-chain editor for the Hybrid Chain fractal
    /// path tracing is noisier, so the viewport keeps accumulating four times as long
    fn preview_cap(&self) -> u32 {
        if self.light_view {
            // one pass while a mesh is being built: the GPU has enough to do
            return if self.mjob.is_some() || self.pv_job.is_some() { 1 } else { self.max_preview_samples.min(8) };
        }
        if self.scene.shading.gi_bounces > 0 { self.max_preview_samples * 4 } else { self.max_preview_samples }
    }

    fn hybrid_ui(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.label(RichText::new("stage chain (runs top to bottom every iteration, then scale + add)").color(theme::TEXT_DIM).size(10.5));
        // randomizer
        ui.horizontal(|ui| {
            let mut seed = self.hyb_seed as f64;
            if ui.add(egui::DragValue::new(&mut seed).range(0.0..=1.0e9).speed(1.0).prefix("seed ")).changed() {
                self.hyb_seed = seed.max(0.0) as u64;
            }
            let fams = ["box", "kleinian", "kifs", "bulb", "spiral"];
            ui.label(RichText::new(fams[(self.hyb_seed % 5) as usize]).color(theme::TEXT_DIM).size(10.5));
            if ui.button("random").on_hover_text("Generate a chain from this seed (seed % 5 = family). Resets the camera").clicked() {
                self.scene.randomize_hybrid(self.hyb_seed);
                self.coi = self.scene.camera.focus;
            }
            if ui.button("next").on_hover_text("Next seed of the same family").clicked() {
                self.hyb_seed += 5;
                self.scene.randomize_hybrid(self.hyb_seed);
                self.coi = self.scene.camera.focus;
            }
        });
        enum Act { Up(usize), Down(usize), Del(usize), Dup(usize) }
        let mut act: Option<Act> = None;
        let n = self.scene.stages.len();
        for i in 0..n {
            let st = &mut self.scene.stages[i];
            let kd = &STAGE_KINDS[(st.kind as usize).min(STAGE_KINDS.len() - 1)];
            ui.push_id(("stage", i), |ui| {
                egui::Frame::group(ui.style()).inner_margin(4.0).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut st.on, "");
                        let mut kind = st.kind;
                        egui::ComboBox::from_id_salt("kind").selected_text(kd.name).width(120.0).show_ui(ui, |ui| {
                            for (k, d) in STAGE_KINDS.iter().enumerate() {
                                ui.selectable_value(&mut kind, k as u32, d.name).on_hover_text(d.tip);
                            }
                        });
                        if kind != st.kind {
                            let rot = st.rot;
                            *st = Stage::new(kind);
                            st.rot = rot;
                        }
                        if ui.small_button("^").on_hover_text("move up").clicked() && i > 0 { act = Some(Act::Up(i)); }
                        if ui.small_button("v").on_hover_text("move down").clicked() && i + 1 < n { act = Some(Act::Down(i)); }
                        if ui.small_button("+").on_hover_text("duplicate").clicked() && n < MAX_STAGES { act = Some(Act::Dup(i)); }
                        if ui.small_button("x").on_hover_text("remove").clicked() { act = Some(Act::Del(i)); }
                    });
                    let kd = &STAGE_KINDS[(st.kind as usize).min(STAGE_KINDS.len() - 1)];
                    let vals = [&mut st.a, &mut st.b, &mut st.c];
                    for (v, arg) in vals.into_iter().zip(kd.args.iter()) {
                        if !arg.0.is_empty() {
                            slider(ui, v, arg.1..=arg.2, arg.0);
                        }
                    }
                    egui::CollapsingHeader::new(RichText::new("rotate after").size(10.5)).id_salt("rot").default_open(st.rot != [0.0; 3]).show(ui, |ui| {
                        slider(ui, &mut st.rot[0], -180.0..=180.0, "rot X");
                        slider(ui, &mut st.rot[1], -180.0..=180.0, "rot Y");
                        slider(ui, &mut st.rot[2], -180.0..=180.0, "rot Z");
                    });
                });
            });
        }
        match act {
            Some(Act::Up(i)) => self.scene.stages.swap(i, i - 1),
            Some(Act::Down(i)) => self.scene.stages.swap(i, i + 1),
            Some(Act::Del(i)) => { self.scene.stages.remove(i); }
            Some(Act::Dup(i)) => { let s = self.scene.stages[i].clone(); self.scene.stages.insert(i + 1, s); }
            None => {}
        }
        if self.scene.stages.len() < MAX_STAGES {
            let mut add = None;
            egui::ComboBox::from_id_salt("add_stage").selected_text("+ add stage").width(160.0).show_ui(ui, |ui| {
                for (k, d) in STAGE_KINDS.iter().enumerate() {
                    if ui.selectable_label(false, d.name).on_hover_text(d.tip).clicked() {
                        add = Some(k as u32);
                    }
                }
            });
            if let Some(k) = add {
                self.scene.stages.push(Stage::new(k));
            }
        }
    }

    fn left_ui(&mut self, ui: &mut egui::Ui) {
        // ------------------------------------------------------ fractal
        theme::section(ui, "Fractal", true, |ui| {
            let cur = PRESETS.get(self.preset_sel).map(|p| p.name).unwrap_or("--");
            egui::ComboBox::from_label("preset").selected_text(cur).width(190.0).show_ui(ui, |ui| {
                for (i, p) in PRESETS.iter().enumerate() {
                    if ui.selectable_label(self.preset_sel == i, p.name).clicked() {
                        self.preset_sel = i;
                        self.scene.apply_preset(p);
                        self.coi = self.scene.camera.focus;
                        let (c, half) = mesh::default_bounds(p.fractal);
                        self.msettings.center = c;
                        self.msettings.half = half;
                        self.msettings.ext = [half; 3];
                        self.time = 0.0;
                    }
                }
            });
            let mut style = None;
            ui.horizontal(|ui| {
                if ui.button(RichText::new("[ RESET LOOK ]").color(theme::CYAN)).on_hover_text("Plain clay surface with no glow, grade or path tracing: easy to see while you find a view. Keeps the shape, the camera and lights you dropped yourself").clicked() {
                    style = Some(STYLE_CLEAN);
                    self.status = "Look reset".into();
                }
                if ui.button(RichText::new("[ RESET VIEW ]").color(theme::CYAN)).on_hover_text("Back to the starting camera for this shape (key: . )").clicked() {
                    self.go_home();
                }
            });
            if ui.button(RichText::new("[ GO INSIDE ]").color(theme::ORANGE)).on_hover_text("Finds an enclosed room behind the surface in the middle of the view and puts the camera in it (key: G). Press again for the next one").clicked() {
                self.go_inside();
            }
            let mut user_pick: Option<usize> = None;
            let mut user_del: Option<usize> = None;
            egui::ComboBox::from_label("style").selected_text("apply a full look...").width(190.0).show_ui(ui, |ui| {
                for (i, n) in STYLE_PRESETS.iter().enumerate() {
                    if ui.selectable_label(false, *n).clicked() {
                        style = Some(i);
                    }
                }
                if !self.user_styles.is_empty() {
                    ui.separator();
                    ui.label(RichText::new("my styles").color(theme::TEXT_DIM).size(10.5));
                    for (i, st) in self.user_styles.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.selectable_label(false, &st.name).clicked() {
                                user_pick = Some(i);
                            }
                            if ui.small_button("x").on_hover_text("delete this style").clicked() {
                                user_del = Some(i);
                            }
                        });
                    }
                }
            })
            .response
            .on_hover_text("Material, colour, cavity tint, haze and grade in one click . Also sets the sky, sun and its own lights, so a look is always the same whatever was on before. Keeps the shape, the camera and lights you dropped yourself");
            if let Some(i) = style {
                self.scene.apply_style(i);
                self.sel_light = None;
            }
            if let Some(i) = user_pick {
                self.user_styles[i].apply(&mut self.scene);
                self.sel_light = None;
                self.style_name = self.user_styles[i].name.clone();
                self.status = format!("Applied style '{}'", self.style_name);
            }
            if let Some(i) = user_del {
                let gone = self.user_styles.remove(i);
                self.status = match save_user_styles(&self.styles_path, &self.user_styles) {
                    Ok(()) => format!("Deleted style '{}'", gone.name),
                    Err(e) => format!("Could not save styles: {e}"),
                };
            }
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.style_name).hint_text("style name").desired_width(120.0));
                let name = self.style_name.trim().to_string();
                let exists = self.user_styles.iter().any(|s| s.name == name);
                let label = if exists { "update style" } else { "save as style" };
                if ui
                    .add_enabled(!name.is_empty(), egui::Button::new(label))
                    .on_hover_text("Save the current material, colour, AO, fog, sky, sun and grade as a reusable style (same name = overwrite)")
                    .clicked()
                {
                    let st = UserStyle::from_scene(&name, &self.scene);
                    if let Some(i) = self.user_styles.iter().position(|s| s.name == name) {
                        self.user_styles[i] = st;
                    } else {
                        self.user_styles.push(st);
                    }
                    self.status = match save_user_styles(&self.styles_path, &self.user_styles) {
                        Ok(()) => format!("Saved style '{name}' to {}", self.styles_path.display()),
                        Err(e) => format!("Could not save styles: {e}"),
                    };
                }
            });
            let f = self.scene.fractal;
            egui::ComboBox::from_label("type").selected_text(FRACTALS[f].name).width(190.0).show_ui(ui, |ui| {
                for (i, d) in FRACTALS.iter().enumerate() {
                    if ui.selectable_label(f == i, d.name).clicked() {
                        self.scene.set_fractal(i);
                        let (c, half) = mesh::default_bounds(i);
                        self.msettings.center = c;
                        self.msettings.half = half;
                        self.msettings.ext = [half; 3];
                    }
                }
            });
            let def = &FRACTALS[self.scene.fractal];
            let vcur = def.variants.get(self.scene.variant as usize).copied().unwrap_or("-");
            egui::ComboBox::from_label("variant").selected_text(vcur).width(190.0).show_ui(ui, |ui| {
                for (i, n) in def.variants.iter().enumerate() {
                    ui.selectable_value(&mut self.scene.variant, i as u32, *n);
                }
            });
            let mut it = self.scene.iterations as f32;
            if ui.add(egui::Slider::new(&mut it, 1.0..=def.max_iters as f32).text("iterations").integer()).changed() {
                self.scene.iterations = it as u32;
            }
            ui.separator();
            for p in def.params {
                if p.variants & (1 << self.scene.variant) == 0 {
                    continue;
                }
                let r = slider(ui, &mut self.scene.params[p.idx], p.min..=p.max, p.name);
                if !p.tip.is_empty() {
                    r.on_hover_text(p.tip);
                }
            }
            if self.scene.fractal == 7 {
                self.hybrid_ui(ui);
            }
            ui.separator();
            ui.label(RichText::new("spiral vortex (log-polar wrap around Z: shrinking copies coil to a centre)").color(theme::TEXT_DIM).size(10.5));
            {
                let v = &mut self.scene.vortex;
                ui.checkbox(&mut v.on, "spiral vortex").on_hover_text("Tile the fractal into cells that shrink toward the Z axis and coil into a spiral. Look along Z to see the tunnel");
                if v.on {
                    let mut cells = v.cells as f32;
                    if ui.add(egui::Slider::new(&mut cells, 1.0..=48.0).integer().text("cells per turn")).changed() { v.cells = cells as u32; }
                    let mut arms = v.arms as f32;
                    if ui.add(egui::Slider::new(&mut arms, -6.0..=6.0).integer().text("spiral arms")).on_hover_text("0 = concentric rings").changed() { v.arms = arms as i32; }
                    ui.add(egui::Slider::new(&mut v.cell_size, 0.25..=8.0).logarithmic(true).text("cell size")).on_hover_text("How much of the fractal fills one cell. 2 suits Menger / Apollonian");
                    ui.add(egui::Slider::new(&mut v.blend, 0.0..=1.0).text("fuse neighbours")).on_hover_text("Smoothly blend each piece with its neighbours so they join into continuous coils (slower: 5x the work). 0 = off");
                    ui.add(egui::Slider::new(&mut v.curl, -2.0..=2.0).text("curl")).on_hover_text("Twist the pieces along the spiral so they curl like tentacles");
                    ui.horizontal(|ui| {
                        ui.add(egui::Slider::new(&mut v.core_glow, 0.0..=4.0).text("core glow")).on_hover_text("Warm light from the eye of the vortex: tints and lights the pieces near the axis");
                        ui.color_edit_button_rgb(&mut v.core_col);
                    });
                    if v.core_glow > 0.0 {
                        ui.add(egui::Slider::new(&mut v.core_radius, 0.01..=2.0).logarithmic(true).text("glow reach"));
                    }
                    ui.collapsing("shape inside the cell", |ui| {
                        slider(ui, &mut v.offset[0], -3.0..=3.0, "offset X");
                        slider(ui, &mut v.offset[1], -3.0..=3.0, "offset Y");
                        slider(ui, &mut v.offset[2], -3.0..=3.0, "offset Z");
                        slider(ui, &mut v.cell_rot[0], -180.0..=180.0, "rotate X");
                        slider(ui, &mut v.cell_rot[1], -180.0..=180.0, "rotate Y");
                        slider(ui, &mut v.cell_rot[2], -180.0..=180.0, "rotate Z");
                    });
                }
            }
            ui.separator();
            ui.label(RichText::new("object transform").color(theme::TEXT_DIM).size(11.0));
            slider(ui, &mut self.scene.rot[0], -180.0..=180.0, "rotate X");
            slider(ui, &mut self.scene.rot[1], -180.0..=180.0, "rotate Y");
            slider(ui, &mut self.scene.rot[2], -180.0..=180.0, "rotate Z");
            ui.add(egui::Slider::new(&mut self.scene.scale, 0.01..=100.0).logarithmic(true).text("scale"));
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.scene.clip.on, "cut-away plane");
            });
            if self.scene.clip.on {
                slider(ui, &mut self.scene.clip.az, -180.0..=180.0, "plane azimuth");
                slider(ui, &mut self.scene.clip.el, -90.0..=90.0, "plane elevation");
                slider(ui, &mut self.scene.clip.offset, -3.0..=3.0, "plane offset");
            }
        });

        // ------------------------------------------------------ noise
        theme::section(ui, "3D noise", false, |ui| {
            let n = &mut self.scene.noise;
            egui::ComboBox::from_label("combine").selected_text(NOISE_MODES[n.mode as usize % NOISE_MODES.len()]).width(170.0).show_ui(ui, |ui| {
                for (i, m) in NOISE_MODES.iter().enumerate() {
                    ui.selectable_value(&mut n.mode, i as u32, *m);
                }
            });
            if n.mode != 0 {
                egui::ComboBox::from_label("noise").selected_text(NOISE_KINDS[n.kind as usize % NOISE_KINDS.len()]).width(170.0).show_ui(ui, |ui| {
                    for (i, k) in NOISE_KINDS.iter().enumerate() {
                        ui.selectable_value(&mut n.kind, i as u32, *k);
                    }
                });
                ui.add(egui::Slider::new(&mut n.freq, 0.05..=200.0).logarithmic(true).text("frequency"));
                if matches!(n.kind, 0..=2 | 9 | 10 | 11 | 13) {
                    let mut o = n.octaves as f32;
                    if ui.add(egui::Slider::new(&mut o, 1.0..=8.0).integer().text("octaves")).changed() {
                        n.octaves = o as u32;
                    }
                    slider(ui, &mut n.lacunarity, 1.5..=3.5, "lacunarity");
                    slider(ui, &mut n.gain, 0.2..=0.8, "gain");
                }
                if n.mode == 1 || n.mode == 6 {
                    ui.add(egui::Slider::new(&mut n.amp, 0.0..=0.5).logarithmic(true).text("displace amount"));
                }
                if n.mode == 7 {
                    ui.add(egui::Slider::new(&mut n.amp, 0.0..=0.5).logarithmic(true).text("erosion depth"));
                }
                if n.mode == 8 {
                    ui.add(egui::Slider::new(&mut n.blend, 0.005..=0.6).logarithmic(true).text("tunnel width"));
                }
                if n.mode == 2 || n.mode == 6 {
                    ui.add(egui::Slider::new(&mut n.warp, 0.0..=1.0).logarithmic(true).text("warp amount"));
                }
                if n.mode >= 3 && n.mode <= 5 || n.mode == 7 || n.mode == 8 {
                    slider(ui, &mut n.threshold, -1.0..=1.0, "threshold");
                }
                if n.mode == 3 {
                    ui.add(egui::Slider::new(&mut n.blend, 0.0..=0.5).logarithmic(true).text("blend radius"));
                }
                ui.horizontal(|ui| {
                    ui.label("offset");
                    ui.add(egui::DragValue::new(&mut n.offset[0]).speed(0.01));
                    ui.add(egui::DragValue::new(&mut n.offset[1]).speed(0.01));
                    ui.add(egui::DragValue::new(&mut n.offset[2]).speed(0.01));
                });
                ui.label(RichText::new("remap").color(theme::TEXT_DIM).size(10.5));
                ui.checkbox(&mut n.invert, "invert");
                slider(ui, &mut n.contrast, 0.3..=4.0, "contrast / sharpness");
                slider(ui, &mut n.bias, -1.0..=1.0, "bias (grow / shrink)");
                slider(ui, &mut n.color_mix, 0.0..=1.0, "colour by noise");
                ui.label(RichText::new("offset / amount / frequency are keyable with + PARAM KEY").color(theme::TEXT_DIM).size(10.0));
            }
        });

        // ------------------------------------------------------ colour
        theme::section(ui, "Colour", false, |ui| {
            let c = &mut self.scene.color;
            egui::ComboBox::from_label("mapping").selected_text(COLOR_MODES[c.mode as usize % COLOR_MODES.len()]).width(170.0).show_ui(ui, |ui| {
                for (i, n) in COLOR_MODES.iter().enumerate() {
                    ui.selectable_value(&mut c.mode, i as u32, *n);
                }
            });
            ui.add(egui::Slider::new(&mut c.blur_px, 0.0..=40.0).text("colour blur (px)")).on_hover_text("Smooths the swirls and hard seams in the orbit colouring (smooth spheres look smooth all the way round). Measured in pixels; needs a few samples to settle. 0 = off");
            if c.mode == 7 {
                ui.add(egui::Slider::new(&mut c.detail, 0.0..=1.0).text("detail in colour")).on_hover_text("Form exposure colours ridges and recesses in calm zones; this adds the fractal's own fine colour variation back on top");
            }
            let mut pal = c.palette;
            egui::ComboBox::from_label("palette").selected_text(PALETTES[pal.min(PALETTES.len() - 1)].name).width(170.0).show_ui(ui, |ui| {
                for (i, p) in PALETTES.iter().enumerate() {
                    ui.selectable_value(&mut pal, i, p.name);
                }
            });
            if pal != self.scene.color.palette {
                self.scene.set_palette(pal);
            }
            let c = &mut self.scene.color;
            slider(ui, &mut c.scale, 0.0..=6.0, "colour scale");
            slider(ui, &mut c.offset, -2.0..=2.0, "colour offset");
            slider(ui, &mut c.trap_mix, 0.0..=1.0, "orbit-trap RGB mix");
            ui.collapsing("custom cosine palette", |ui| {
                color3(ui, &mut c.a, "bias a");
                color3(ui, &mut c.b, "amplitude b");
                color3(ui, &mut c.c, "frequency c");
                color3(ui, &mut c.d, "phase d");
            });
            ui.separator();
            self.gradient_ui(ui);
        });

        // ------------------------------------------------------ material
        theme::section(ui, "Material & shading", false, |ui| {
            // ---- presets
            let mut apply: Option<usize> = None;
            egui::ComboBox::from_label("material preset").selected_text("choose...").width(170.0).show_ui(ui, |ui| {
                for (i, n) in MATERIAL_PRESETS.iter().enumerate() {
                    if ui.selectable_label(false, *n).clicked() {
                        apply = Some(i);
                    }
                }
            });
            if let Some(i) = apply {
                self.scene.apply_material(i);
            }
            let m = &mut self.scene.material;
            egui::ComboBox::from_label("shader").selected_text(MATERIAL_KINDS[m.kind as usize % MATERIAL_KINDS.len()]).width(170.0).show_ui(ui, |ui| {
                for (i, n) in MATERIAL_KINDS.iter().enumerate() {
                    ui.selectable_value(&mut m.kind, i as u32, *n);
                }
            });
            match m.kind {
                1 => {
                    let cur = if m.matcap_path.is_empty() { crate::matcap::NAMES[(m.matcap as usize).min(crate::matcap::NAMES.len() - 1)].to_string() } else { "custom image".to_string() };
                    egui::ComboBox::from_label("matcap").selected_text(cur).width(170.0).show_ui(ui, |ui| {
                        for (i, n) in crate::matcap::NAMES.iter().enumerate() {
                            if ui.selectable_label(false, *n).clicked() {
                                m.matcap = i as u32;
                                m.matcap_path.clear();
                            }
                        }
                    });
                    if ui.button("Load matcap image...").clicked() {
                        if let Some(p) = rfd::FileDialog::new().add_filter("images", &["png", "jpg", "jpeg"]).pick_file() {
                            m.matcap_path = p.display().to_string();
                        }
                    }
                    sl(ui, &mut m.matcap_tint, 0.0, 1.0, "tint by palette colour");
                }
                2 => {
                    ui.add(egui::Slider::new(&mut m.ior, 1.02..=2.6).text("index of refraction"));
                    ui.add(egui::Slider::new(&mut m.density, 0.0..=40.0).logarithmic(true).text("absorption density"));
                    color3(ui, &mut m.glass_col, "transmission colour");
                    ui.label(RichText::new("glass refracts through the fractal volume; raise max steps for clean results").color(theme::TEXT_DIM).size(10.0));
                }
                _ => {}
            }
            let s = &mut self.scene.shading;
            sl(ui, &mut s.roughness, 0.03, 1.0, "roughness");
            if m.kind == 0 {
                sl(ui, &mut s.metallic, 0.0, 1.0, "metallic");
                sl(ui, &mut s.spec, 0.0, 2.0, "specular");
                sl(ui, &mut m.wrap, 0.0, 1.0, "soft wrap (rubber/skin)");
                sl(ui, &mut m.sheen, 0.0, 2.0, "sheen");
                sl(ui, &mut m.sss, 0.0, 2.0, "back-light glow (cheap)");
                ui.separator();
                ui.label(RichText::new("subsurface scattering: light enters, scatters inside, exits soft and tinted").color(theme::TEXT_DIM).size(10.5));
                sl(ui, &mut m.scatter, 0.0, 3.0, "scattering").on_hover_text("Strength. Thin parts glow when lit from behind, shadow edges go soft and coloured");
                color3(ui, &mut m.scatter_col, "scatter colour");
                ui.add(egui::Slider::new(&mut m.scatter_depth, 0.0005..=2.0).logarithmic(true).text("scatter depth")).on_hover_text("How far light travels inside (world units). Parts thinner than this glow through");
                sl(ui, &mut m.scatter_soft, 0.0, 1.0, "shadow bleed").on_hover_text("How far scattered light spills past the light/shadow edge");
            }
            sl(ui, &mut s.reflect, 0.0, 1.0, "reflection");
            ui.checkbox(&mut s.reflect_bounce, "traced self-reflections (slower)");
            ui.horizontal(|ui| {
                ui.color_edit_button_rgb(&mut m.tint);
                ui.label("override colour");
            });
            sl(ui, &mut m.tint_amt, 0.0, 1.0, "override amount");
            ui.separator();
            sl(ui, &mut s.ao_strength, 0.0, 3.0, "AO strength");
            ui.add(egui::Slider::new(&mut s.ao_radius, 0.0005..=1.0).logarithmic(true).text("AO radius"));
            sl(ui, &mut s.step_ao, 0.0, 1.0, "step-count AO");
            ui.label(RichText::new("cavity tint (AO falloff per channel; higher = that colour fades first)").color(theme::TEXT_DIM).size(10.5));
            sl(ui, &mut s.ao_tint[0], 0.3, 3.0, "cavity red");
            sl(ui, &mut s.ao_tint[1], 0.3, 3.0, "cavity green");
            sl(ui, &mut s.ao_tint[2], 0.3, 3.0, "cavity blue");
            ui.horizontal(|ui| {
                if ui.button("warm cavities").clicked() { s.ao_tint = [1.0, 1.35, 2.1]; }
                if ui.button("cool cavities").clicked() { s.ao_tint = [2.0, 1.4, 1.0]; }
                if ui.button("neutral").clicked() { s.ao_tint = [1.0; 3]; }
            });
            ui.checkbox(&mut s.ao_bounce, "multi-bounce AO").on_hover_text("Cavities keep the surface colour (light bouncing around inside them) instead of going grey");
            ui.add(egui::Slider::new(&mut s.form_px, 1.0..=12.0).text("de-crumple (px)")).on_hover_text("Lighting ignores surface wrinkles smaller than this many pixels: removes the 'crumpled paper' look while every visible form stays sharp. 1 = off, 2-4 typical. Measured in pixels, so a large final render keeps more detail. Needs a few samples to settle");
            ui.separator();
            let mut gi = s.gi_bounces > 0;
            if ui.checkbox(&mut gi, "path traced lighting (GI)").on_hover_text("Real bounced light, sky light and soft shadows. Replaces the AO estimate (and its seams on Kleinian spheres). Slower, and needs more samples to clean up: use 256+ for final renders. Standard material only; subsurface scattering is not traced").changed() {
                s.gi_bounces = if gi { 3 } else { 0 };
            }
            if gi {
                ui.add(egui::Slider::new(&mut s.gi_bounces, 1..=6).text("light bounces"));
                ui.add(egui::Slider::new(&mut s.sun_soft, 0.0..=15.0).text("sun softness (deg)"));
            }
            ui.separator();
            ui.checkbox(&mut s.shadows, "soft shadows");
            if s.shadows {
                sl(ui, &mut s.shadow_strength, 0.0, 1.0, "shadow strength");
                sl(ui, &mut s.shadow_softness, 1.0, 64.0, "shadow sharpness");
            }
            ui.separator();
            sl(ui, &mut s.glow, 0.0, 8.0, "neon glow");
            if s.glow > 0.0 {
                color3(ui, &mut s.glow_col, "glow colour");
                sl(ui, &mut s.glow_falloff, 1.0, 60.0, "glow radius (px)");
            }
        });

        // ------------------------------------------------------ tiling texture
        theme::section(ui, "Surface texture (tiling)", false, |ui| {
            let t = &mut self.scene.texture;
            egui::ComboBox::from_label("texture preset").selected_text(TEXTURE_PRESETS[t.id as usize % TEXTURE_PRESETS.len()]).width(170.0).show_ui(ui, |ui| {
                for (i, n) in TEXTURE_PRESETS.iter().enumerate() {
                    if ui.selectable_label(t.id == i as u32, *n).clicked() && t.id != i as u32 {
                        t.apply_preset(i as u32);
                    }
                }
            });
            if t.id > 0 {
                ui.add(egui::Slider::new(&mut t.scale, 0.05..=60.0).logarithmic(true).text("tile scale"));
                sl(ui, &mut t.mix, 0.0, 1.0, "texture colour");
                sl(ui, &mut t.keep, 0.0, 1.0, "multiply by fractal colour");
                sl(ui, &mut t.bump, 0.0, 3.0, "bump strength");
                sl(ui, &mut t.rough, 0.0, 1.5, "roughness from height");
                sl(ui, &mut t.contrast, 0.3, 3.0, "contrast");
                if t.id == 11 || t.id == 12 || t.id == 13 {
                    sl(ui, &mut t.phase, 0.0, 1.0, "colour phase (keyable cycle)");
                }
                ui.label(RichText::new("projected triplanar; carries into baked PBR maps").color(theme::TEXT_DIM).size(10.0));
            }
        });

        // ------------------------------------------------------ fresnel
        theme::section(ui, "Fresnel / rim", false, |ui| {
            let f = &mut self.scene.fresnel;
            sl(ui, &mut f.amount, 0.0, 8.0, "rim intensity");
            color3(ui, &mut f.color, "rim colour");
            sl(ui, &mut f.power, 0.5, 10.0, "rim falloff (power)");
            sl(ui, &mut f.dark, 0.0, 1.0, "darken facing surfaces");
        });

        // ------------------------------------------------------ grunge
        theme::section(ui, "Grunge (curvature & AO)", false, |ui| {
            let g = &mut self.scene.grunge;
            egui::ComboBox::from_label("grunge noise").selected_text(GRUNGE_KINDS[g.kind as usize % GRUNGE_KINDS.len()]).width(150.0).show_ui(ui, |ui| {
                for (i, n) in GRUNGE_KINDS.iter().enumerate() {
                    ui.selectable_value(&mut g.kind, i as u32, *n);
                }
            });
            ui.add(egui::Slider::new(&mut g.scale, 0.2..=200.0).logarithmic(true).text("noise scale"));
            sl(ui, &mut g.contrast, 1.0, 8.0, "contrast");
            if g.kind <= 2 {
                let mut o = g.octaves as f32;
                if ui.add(egui::Slider::new(&mut o, 1.0..=8.0).integer().text("octaves")).changed() {
                    g.octaves = o as u32;
                }
            }
            ui.separator();
            ui.label(RichText::new("edge wear (convex curvature x noise)").color(theme::TEXT_DIM).size(10.5));
            sl(ui, &mut g.edge, 0.0, 3.0, "edge wear");
            color3(ui, &mut g.edge_col, "worn colour");
            sl(ui, &mut g.edge_metal, 0.0, 1.0, "worn metallic");
            sl(ui, &mut g.edge_gain, 0.2, 8.0, "edge sensitivity");
            ui.label(RichText::new("cavity dirt (concave curvature + AO x noise)").color(theme::TEXT_DIM).size(10.5));
            sl(ui, &mut g.dirt, 0.0, 3.0, "cavity dirt");
            color3(ui, &mut g.dirt_col, "dirt colour");
            sl(ui, &mut g.dirt_rough, 0.0, 1.0, "dirt roughness");
            sl(ui, &mut g.dirt_gain, 0.2, 8.0, "cavity sensitivity");
            ui.add(egui::Slider::new(&mut g.curv_px, 1.0..=40.0).text("curvature radius (px)"));
            ui.label(RichText::new("surface").color(theme::TEXT_DIM).size(10.5));
            sl(ui, &mut g.albedo_var, 0.0, 1.0, "colour variation");
            sl(ui, &mut g.rough, -1.0, 1.0, "roughness variation");
            sl(ui, &mut g.bump, 0.0, 2.0, "noise bump");
        });

        // ------------------------------------------------------ fog
        theme::section(ui, "Z-depth fog", false, |ui| {
            let s = &mut self.scene.shading;
            egui::ComboBox::from_label("fog type").selected_text(FOG_MODES[s.fog_mode as usize % FOG_MODES.len()]).width(170.0).show_ui(ui, |ui| {
                for (i, n) in FOG_MODES.iter().enumerate() {
                    ui.selectable_value(&mut s.fog_mode, i as u32, *n);
                }
            });
            if s.fog_mode < 2 {
                ui.add(egui::Slider::new(&mut s.fog_density, 0.0..=20.0).logarithmic(true).text("density"));
                if ui.small_button("fog off").clicked() {
                    s.fog_density = 0.0;
                }
            } else {
                ui.add(egui::Slider::new(&mut s.fog_start, 0.0..=200.0).logarithmic(false).text("start depth"));
                ui.add(egui::Slider::new(&mut s.fog_end, 0.01..=400.0).logarithmic(true).text("end depth"));
            }
            ui.checkbox(&mut s.fog_use_sky, "fog takes sky colour");
            if !s.fog_use_sky {
                color3(ui, &mut s.fog_col, "fog colour");
            }
            sl(ui, &mut s.fog_scatter, 0.0, 6.0, "sun in-scatter");
            ui.checkbox(&mut s.fog_sky, "fog also covers the sky");
            if s.fog_use_sky {
                sl(ui, &mut s.refl_soft, 0.0, 1.0, "reflection softness").on_hover_text("Blurs the reflected sky/ground on glossy non-metal surfaces so a hard horizon line never cuts across a smooth sphere. 0 = off, 0.4-0.6 typical");
                sl(ui, &mut s.fog_blur, 0.0, 10.0, "sky blur in haze").on_hover_text("How soft the sky colour in the haze is. High = smooth gradient with no horizon line showing through holes");
            }
            ui.label(RichText::new("depth = distance along the camera's forward axis").color(theme::TEXT_DIM).size(10.0));
        });

        // ------------------------------------------------------ lighting
        theme::section(ui, "Sky & lighting", false, |ui| {
            let l = &mut self.scene.light;
            egui::ComboBox::from_label("environment").selected_text(l.sky.name()).width(170.0).show_ui(ui, |ui| {
                for k in SkyKind::ALL {
                    ui.selectable_value(&mut l.sky, k, k.name());
                }
            });
            if l.sky == SkyKind::Hdri {
                ui.horizontal(|ui| {
                    if ui.button("Load HDRI...").clicked() {
                        if let Some(p) = rfd::FileDialog::new().add_filter("HDR images", &["hdr", "exr"]).pick_file() {
                            l.hdri_path = p.display().to_string();
                        }
                    }
                    let name = std::path::Path::new(&l.hdri_path).file_name().and_then(|n| n.to_str()).unwrap_or("none");
                    ui.label(RichText::new(name).color(theme::TEXT_DIM));
                });
                ui.add(egui::Slider::new(&mut l.hdri_clamp, 1.0..=2000.0).logarithmic(true).text("clamp (fireflies)"));
                ui.checkbox(&mut l.sun_from_sky, "extract sun when loading");
            }
            if let Some(e) = &self.env_err {
                ui.colored_label(theme::ORANGE, e);
            }
            slider(ui, &mut l.env_intensity, 0.0..=4.0, "sky intensity");
            if l.sky != SkyKind::Physical {
                slider(ui, &mut l.env_rot, -180.0..=180.0, "sky rotation");
            }
            if l.sky == SkyKind::Physical {
                slider(ui, &mut l.turbidity, 0.5..=10.0, "turbidity");
                slider(ui, &mut l.ground, 0.0..=1.0, "ground albedo");
            }
            ui.separator();
            ui.label(RichText::new("sun / key light").color(theme::TEXT_DIM).size(11.0));
            slider(ui, &mut l.sun_az, -180.0..=180.0, "azimuth");
            slider(ui, &mut l.sun_el, -10.0..=90.0, "elevation");
            slider(ui, &mut l.sun_intensity, 0.0..=15.0, "intensity");
            slider(ui, &mut l.sun_size, 0.1..=8.0, "disc size (deg)");
            color3(ui, &mut l.sun_color, "sun colour");
            if l.sky == SkyKind::Hdri {
                if let Some(s) = self.env_sun {
                    if ui.button("use sun found in HDRI").clicked() {
                        let el = s.dir.y.clamp(-1.0, 1.0).asin();
                        l.sun_el = el.to_degrees();
                        l.sun_az = s.dir.x.atan2(-s.dir.z).to_degrees();
                        l.sun_color = s.color;
                        l.sun_intensity = s.intensity;
                    }
                }
            }
            ui.checkbox(&mut l.show_bg, "show sky in background");
            ui.checkbox(&mut l.transparent_bg, "transparent background (alpha)");
            ui.separator();
            let t = &mut self.scene.tone;
            egui::ComboBox::from_label("tone map").selected_text(TONE_MODES[t.mode as usize % TONE_MODES.len()]).width(120.0).show_ui(ui, |ui| {
                for (i, n) in TONE_MODES.iter().enumerate() {
                    ui.selectable_value(&mut t.mode, i as u32, *n);
                }
            });
            ui.add(egui::Slider::new(&mut t.exposure, 0.05..=16.0).logarithmic(true).text("exposure"));
            slider(ui, &mut t.contrast, 0.5..=1.8, "contrast");
            slider(ui, &mut t.saturation, 0.0..=2.0, "saturation");
        });

        // ------------------------------------------------------ dropped lights
        let mut drop_here = false;
        theme::section(ui, "Lights (drop, select, move)", false, |ui| {
            ui.horizontal(|ui| {
                if ui.button(RichText::new("[ DROP LIGHT AT SELECTION ]").color(theme::CYAN)).clicked() {
                    drop_here = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("tool").color(theme::TEXT_DIM).size(10.5));
                for (t, n) in ["Q select", "W move", "E rotate", "R scale"].iter().enumerate() {
                    ui.selectable_value(&mut self.light_tool, t as u8, *n);
                }
            });
            ui.label(RichText::new("click a light's marker to select it. W/E/R show Maya-style gizmos (RMB + WASD still flies). L drops a light, Del removes the selected one.").color(theme::TEXT_DIM).size(9.5));
            // the list
            let n = self.scene.lights.len();
            for i in 0..n {
                let l = &self.scene.lights[i];
                let label = format!("{} {}  {}", if l.kind == 1 { "spot " } else { "point" }, i + 1, if l.on { "" } else { "(off)" });
                if ui.selectable_label(self.sel_light == Some(i), label).clicked() {
                    self.sel_light = Some(i);
                }
            }
            let mut remove: Option<usize> = None;
            if let Some(i) = self.sel_light.filter(|i| *i < self.scene.lights.len()) {
                let sel_pos = self.selected;
                let l = &mut self.scene.lights[i];
                ui.separator();
                ui.horizontal(|ui| {
                    ui.checkbox(&mut l.on, "on");
                    ui.color_edit_button_rgb(&mut l.color);
                    egui::ComboBox::from_id_salt(("lcol", i)).selected_text("colour preset").width(96.0).show_ui(ui, |ui| {
                        for (n, c) in LIGHT_COLORS {
                            if ui.selectable_label(false, *n).clicked() {
                                l.color = *c;
                            }
                        }
                    });
                    if ui.small_button("delete").clicked() {
                        remove = Some(i);
                    }
                });
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut l.kind, 0, "Point");
                    ui.selectable_value(&mut l.kind, 1, "Spot");
                    if l.kind == 1 && ui.small_button("aim at selection").clicked() {
                        if let Some(p) = sel_pos {
                            l.aim(p - Vec3::from_array(l.pos));
                        }
                    }
                });
                ui.add(egui::Slider::new(&mut l.intensity, 0.0..=80.0).text("intensity"));
                ui.add(egui::Slider::new(&mut l.radius, 0.00001..=50.0).logarithmic(true).text("falloff distance (R)"));
                if l.kind == 1 {
                    ui.add(egui::Slider::new(&mut l.cone, 3.0..=170.0).text("cone angle"));
                    ui.add(egui::Slider::new(&mut l.soft, 0.0..=1.0).text("edge softness"));
                }
                ui.label(RichText::new("glow volume (for bloom)").color(theme::TEXT_DIM).size(10.5));
                ui.add(egui::Slider::new(&mut l.volume, 0.0..=3.0).text("volume glow"));
                if l.volume > 0.0 {
                    ui.add(egui::Slider::new(&mut l.vol_size, 0.05..=4.0).logarithmic(true).text("glow size"));
                }
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut l.pos[0]).speed(l.radius * 0.02).prefix("x "));
                    ui.add(egui::DragValue::new(&mut l.pos[1]).speed(l.radius * 0.02).prefix("y "));
                    ui.add(egui::DragValue::new(&mut l.pos[2]).speed(l.radius * 0.02).prefix("z "));
                });
            }
            if let Some(i) = remove {
                self.scene.lights.remove(i);
                self.sel_light = None;
            }
        });
        if drop_here {
            match self.selected {
                Some(p) => self.drop_light(p),
                None => self.status = "Click a surface in the viewport first".into(),
            }
        }

        // ------------------------------------------------------ cinematic post
        theme::section(ui, "Cinematic post", false, |ui| {
            if self.scene.before_cinematic.is_some() {
                if ui.button(RichText::new("[ TURN OFF CINEMATIC SETUP ]").color(theme::CYAN)).on_hover_text("Puts back the sky, fog, grade and lights you had before. Lights you dropped yourself stay").clicked() {
                    self.scene.cinematic_off();
                    self.sel_light = None;
                    self.status = "Cinematic setup off: your previous sky, fog, grade and lights are back".into();
                }
            } else if ui.button(RichText::new("[ ONE-CLICK CINEMATIC SETUP ]").color(theme::ORANGE)).on_hover_text("dark stage sky + depth fog + key & fill lights + graded look. Everything stays editable, and the same button turns it off again.").clicked() {
                let dist = self.coi.max(1e-5);
                self.scene.cinematic_on(dist);
                self.sel_light = None;
                self.status = "Cinematic setup applied: drag the L1/L2 markers to relight, tweak fog and the grade below.".into();
            }
            let mut look: Option<usize> = None;
            egui::ComboBox::from_label("look").selected_text("apply a grade...").width(150.0).show_ui(ui, |ui| {
                for (i, n) in LOOK_PRESETS.iter().enumerate() {
                    if ui.selectable_label(false, *n).clicked() {
                        look = Some(i);
                    }
                }
            });
            if let Some(i) = look {
                self.scene.apply_look(i);
            }
            let p = &mut self.scene.post;
            ui.label(RichText::new("glow").color(theme::TEXT_DIM).size(10.5));
            sl(ui, &mut p.bloom, 0.0, 3.0, "bloom");
            sl(ui, &mut p.bloom_radius, 0.01, 0.2, "bloom size");
            sl(ui, &mut p.bloom_threshold, 0.0, 4.0, "bloom threshold");
            sl(ui, &mut p.halation, 0.0, 2.0, "halation (warm bleed)");
            ui.label(RichText::new("lens / film").color(theme::TEXT_DIM).size(10.5));
            sl(ui, &mut p.chroma, 0.0, 1.5, "chromatic aberration");
            sl(ui, &mut p.vignette, 0.0, 1.0, "vignette");
            sl(ui, &mut p.vignette_soft, 0.1, 1.0, "vignette softness");
            sl(ui, &mut p.grain, 0.0, 1.5, "film grain");
            let mut bars = p.letterbox > 0.0;
            if ui.checkbox(&mut bars, "cinema bars (2.39:1)").changed() {
                p.letterbox = if bars { 2.39 } else { 0.0 };
            }
            ui.label(RichText::new("grade").color(theme::TEXT_DIM).size(10.5));
            sl(ui, &mut p.warmth, -1.0, 1.0, "warm / cool");
            sl(ui, &mut p.tint, -1.0, 1.0, "green / magenta");
            color3(ui, &mut p.shadow_col, "shadow tint");
            sl(ui, &mut p.shadow_amt, 0.0, 1.0, "shadow tint amount");
            color3(ui, &mut p.high_col, "highlight tint");
            sl(ui, &mut p.high_amt, 0.0, 1.0, "highlight tint amount");
        });

        // ------------------------------------------------------ camera
        let mut home_clicked = false;
        theme::section(ui, "Camera", false, |ui| {
            let c = &mut self.scene.camera;
            slider(ui, &mut c.fov, 8.0..=140.0, "field of view");
            ui.add(egui::Slider::new(&mut c.focus, 0.001..=100.0).logarithmic(true).text("focus distance"));
            ui.add(egui::Slider::new(&mut c.aperture, 0.0..=0.5).text("aperture (DOF)"));
            ui.horizontal(|ui| {
                if ui.button("focus = centre hit").clicked() && self.probe_hit > 0.0 {
                    c.focus = self.probe_hit;
                }
                if ui.button("level roll").clicked() {
                    let (_, _, f) = c.basis();
                    let pos = c.position();
                    c.look_at(pos.to_array(), (pos + f).to_array());
                }
            });
            ui.add(egui::Slider::new(&mut self.fly_mult, 0.02..=20.0).logarithmic(true).text("fly speed"));
            if ui.button("home camera  ( . )").clicked() {
                home_clicked = true;
            }
            ui.label(RichText::new(format!("distance to surface at camera: {:.3e}", self.probe_de)).color(theme::TEXT_DIM).size(11.0));
        });

        if home_clicked {
            self.go_home();
        }

        // ------------------------------------------------------ quality
        theme::section(ui, "Ray march quality", false, |ui| {
            let m = &mut self.scene.march;
            let mut ms = m.max_steps as f32;
            if ui.add(egui::Slider::new(&mut ms, 40.0..=1200.0).text("max steps").integer()).changed() {
                m.max_steps = ms as u32;
            }
            ui.add(egui::Slider::new(&mut m.detail, 0.02..=2.0).logarithmic(true).text("detail (pixel eps)")).on_hover_text("How close a ray must get to count as a hit, in pixels. Keep it low (0.1-0.15): high values draw a lumpy shell around the fractal that changes as the camera moves");
            slider(ui, &mut m.step_mult, 0.2..=1.0, "step multiplier");
            ui.add(egui::Slider::new(&mut m.max_dist, 2.0..=2000.0).logarithmic(true).text("max distance"));
            ui.separator();
            slider(ui, &mut self.preview_scale, 0.2..=1.5, "preview resolution");
            let mut mp = self.max_preview_samples as f32;
            if ui.add(egui::Slider::new(&mut mp, 1.0..=512.0).logarithmic(true).text("preview AA samples").integer()).changed() {
                self.max_preview_samples = mp as u32;
            }
            ui.checkbox(&mut self.show_hud, "HUD");
        });
    }

    fn right_ui(&mut self, ui: &mut egui::Ui) {
        // ------------------------------------------------------ scene io (kept at the top, always visible)
        let (mut do_save, mut do_save_as, mut do_open) = (false, false, false);
        theme::section(ui, "Scene file", true, |ui| {
            ui.horizontal(|ui| {
                if ui.button(RichText::new("[ SAVE ]").color(theme::CYAN)).clicked() {
                    do_save = true;
                }
                if ui.button("Save as...").clicked() {
                    do_save_as = true;
                }
                if ui.button("Open...").clicked() {
                    do_open = true;
                }
            });
            ui.label(RichText::new("Ctrl+S save   Ctrl+Shift+S save as   Ctrl+O open").color(theme::TEXT_DIM).size(10.0));
            ui.label(RichText::new("saves the whole look + camera + animation keys + capture box").color(theme::TEXT_DIM).size(10.0));
            ui.label(RichText::new(if self.scene_path.is_empty() { "(unsaved)" } else { &self.scene_path }).color(theme::TEXT_DIM).size(10.0));
        });
        if do_save {
            self.save_scene();
        }
        if do_save_as {
            self.save_scene_as();
        }
        if do_open {
            self.open_scene();
        }

        // ------------------------------------------------------ render
        theme::section(ui, "Render image / sequence", self.auto_quit, |ui| {
            let r = &mut self.rsettings;
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut r.width).range(64..=16384).speed(8));
                ui.label("x");
                ui.add(egui::DragValue::new(&mut r.height).range(64..=16384).speed(8));
                egui::ComboBox::from_id_salt("respreset").selected_text("presets").width(80.0).show_ui(ui, |ui| {
                    for (n, w, h) in [("HD 1280x720", 1280, 720), ("FHD 1920x1080", 1920, 1080), ("QHD 2560x1440", 2560, 1440), ("4K 3840x2160", 3840, 2160), ("Square 2048", 2048, 2048), ("8K 7680x4320", 7680, 4320)] {
                        if ui.selectable_label(false, n).clicked() {
                            r.width = w;
                            r.height = h;
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("render with");
                ui.checkbox(&mut r.cpu, "CPU (path tracer)").on_hover_text("Renders on the processor with a Monte Carlo path tracer: real bounced light, soft shadows, reflections, ray traced glass and light inside waxy materials, in double precision. Slower than the GPU, but cleaner deep zooms, and the graphics card stays free. Untick to render on the GPU");
            });
            let mut s = r.samples as f32;
            let lbl = if r.cpu { "max samples" } else { "AA samples" };
            if ui.add(egui::Slider::new(&mut s, 1.0..=4096.0).logarithmic(true).text(lbl).integer()).changed() {
                r.samples = s as u32;
            }
            if r.cpu {
                ui.add(egui::Slider::new(&mut r.noise, 0.0..=0.1).text("noise limit").fixed_decimals(3)).on_hover_text("Each part of the picture stops once it is this clean, so the time goes where the noise is. 0.05 = quick test, 0.02 = good, 0.01 = very clean. 0 = always use every sample");
                ui.add(egui::Slider::new(&mut r.bounces, 0..=12).text("light bounces"));
                ui.add(egui::Slider::new(&mut r.fill, 0.0..=2.0).text("fill light")).on_hover_text("Soft light for closed rooms inside the fractal that no sun or sky can reach. 1 = about as bright as the normal view, 0 = strictly real: sealed caves come out black. Dropped lights (LIGHTS section) work there too");
                ui.add(egui::Slider::new(&mut r.cores, 1..=crate::cpu::cores()).text("CPU threads")).on_hover_text("Leave one or two free to keep the computer responsive");
            } else {
                ui.checkbox(&mut r.trace, "ray trace the final render").on_hover_text("Real bounced light and soft shadows in the saved frames, while the view you work in stays fast. Much slower than the normal render and needs more samples: try 64 for a test, 256+ for a clean result. The first use has to prepare the ray tracer, which can freeze the window for a few minutes. Standard material only (not glass or matcap)");
                if r.trace {
                    ui.add(egui::Slider::new(&mut r.bounces, 1..=6).text("light bounces"));
                }
                ui.checkbox(&mut self.gpu_rest, "go easy on the GPU (slower)").on_hover_text(REST_TIP);
                let mut t = r.tile as f32;
                if ui.add(egui::Slider::new(&mut t, 64.0..=1024.0).text("tile size").integer()).changed() {
                    r.tile = t as u32;
                }
            }
            ui.horizontal(|ui| {
                ui.selectable_value(&mut r.fmt, ImgFmt::Png, "PNG 8-bit");
                ui.selectable_value(&mut r.fmt, ImgFmt::Exr, "EXR 32-bit linear");
                ui.selectable_value(&mut r.fmt, ImgFmt::Hdr10, "HDR10 16-bit").on_hover_text("PQ-encoded Rec.2020 frames for HDR video: bloom and grade are kept and highlights extend above paper white. Looks washed out in a normal image viewer; it is meant for the HDR10 video encode below");
            });
            if r.fmt == ImgFmt::Hdr10 {
                ui.add(egui::Slider::new(&mut r.hdr_peak, 1.5..=10.0).text("HDR peak (x white)")).on_hover_text("Highlight headroom above paper white (203 nits). 5 = about 1000 nits, 10 = about 2000 nits");
            }
            ui.horizontal(|ui| {
                ui.label("folder");
                ui.text_edit_singleline(&mut r.dir);
                if ui.button("...").clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_folder() {
                        r.dir = p.display().to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("name");
                ui.text_edit_singleline(&mut r.name);
            });
            let busy = self.job.is_some();
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new(RichText::new("[ RENDER STILL ]").color(theme::CYAN))).clicked() {
                    self.start_render(false);
                }
                if busy && ui.button(RichText::new("[ CANCEL ]").color(theme::ORANGE)).clicked() {
                    self.job = None;
                    self.env_dirty = true;
                    self.env_key.clear();
                    self.status = "Render cancelled".into();
                }
            });
            ui.separator();
            let fps = self.scene.anim.fps;
            let r = &mut self.rsettings;
            ui.horizontal(|ui| {
                ui.label("frames");
                ui.add(egui::DragValue::new(&mut r.start).range(0..=100000));
                ui.label("to");
                ui.add(egui::DragValue::new(&mut r.end).range(0..=100000));
                if ui.small_button("full").clicked() {
                    r.start = 0;
                    r.end = (self.scene.anim.duration * fps as f32).round() as u32;
                }
            });
            if ui.add_enabled(!busy, egui::Button::new(RichText::new("[ RENDER SEQUENCE ]").color(theme::CYAN))).clicked() {
                self.start_render(true);
            }
            ui.label(RichText::new("Sequences evaluate the camera + parameter keys per frame.").color(theme::TEXT_DIM).size(10.5));
            if self.rsettings.fmt == ImgFmt::Hdr10 {
                ui.horizontal(|ui| {
                    let idle = self.enc_rx.is_none();
                    if ui.add_enabled(idle, egui::Button::new(RichText::new("[ ENCODE HDR10 VIDEO: SEQUENCE ]").color(theme::CYAN))).on_hover_text("Needs ffmpeg on PATH. Encodes the frames in the folder (name_0000.png...) to a 10-bit HEVC HDR10 .mp4").clicked() {
                        self.start_encode(true);
                    }
                    if ui.add_enabled(idle, egui::Button::new(RichText::new("[ STILL ]").color(theme::CYAN))).on_hover_text("Turns the single HDR10 frame (name.png) into a 5 second HDR10 clip").clicked() {
                        self.start_encode(false);
                    }
                });
            }
        });

        // ------------------------------------------------------ mesh
        let (mut act_sel, mut act_frame, mut do_pv) = (false, false, false);
        theme::section(ui, "Export geometry (area capture)", false, |ui| {
            let m = &mut self.msettings;
            ui.label(RichText::new("capture box").color(theme::TEXT_DIM).size(11.0));
            ui.checkbox(&mut self.box_on, "show box in viewport (drag its handles)");
            ui.separator();
            ui.label(RichText::new("surface preview").color(theme::TEXT_DIM).size(11.0));
            ui.horizontal(|ui| {
                let busy = self.pv_job.is_some();
                let lbl = if busy { "[ BUILDING... ]" } else if self.pv_mesh.is_some() { "[ REBUILD PREVIEW ]" } else { "[ PREVIEW SURFACE ]" };
                if ui.add_enabled(!busy, egui::Button::new(RichText::new(lbl).color(theme::CYAN))).clicked() {
                    do_pv = true;
                }
                if self.pv_mesh.is_some() {
                    ui.checkbox(&mut self.pv_on, "show");
                }
            });
            if self.pv_mesh.is_some() {
                ui.horizontal(|ui| {
                    for (i, n) in preview::MODES.iter().enumerate() {
                        ui.selectable_value(&mut self.pv_mode, i as u8, *n);
                    }
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.pv_wire, "wireframe");
                    ui.checkbox(&mut self.pv_ghost, "over live render");
                });
                let pr = if self.light_view { self.pv_res.min(m.resolution) } else { m.resolution };
                let stale = self.pv_box_key != vec![m.center[0], m.center[1], m.center[2], m.ext[0], m.ext[1], m.ext[2], pr as f32, m.iso];
                let note = if stale { format!("{}  - box or resolution changed, rebuild", self.pv_info) } else { self.pv_info.clone() };
                ui.label(RichText::new(note).color(if stale { theme::ORANGE } else { theme::TEXT_DIM }).size(10.0));
            }
            if let Some(j) = &self.pv_job {
                ui.add(egui::ProgressBar::new(j.progress.frac()).text(j.progress.stage()));
            }
            ui.label(RichText::new(if self.light_view {
                "low-res view is on: this shows the framing, not the final detail. The export uses the export resolution."
            } else {
                "same mesher at the same export resolution (the resolution slider), so it is the surface you will get (no textures). It uses the current look: textures and noise aren't baked here."
            }).color(theme::TEXT_DIM).size(9.5));
            ui.separator();
            ui.horizontal(|ui| {
                let lbl = if self.box_place { "[ CLICK A SURFACE... ]" } else { "[ PLACE: click surface ]" };
                if ui.button(RichText::new(lbl).color(if self.box_place { theme::ORANGE } else { theme::CYAN })).clicked() {
                    self.box_place = !self.box_place;
                    self.box_on = true;
                }
                if ui.button("box at selection  (B)").clicked() {
                    act_sel = true;
                }
            });
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut m.center[0]).speed(0.01).prefix("x "));
                ui.add(egui::DragValue::new(&mut m.center[1]).speed(0.01).prefix("y "));
                ui.add(egui::DragValue::new(&mut m.center[2]).speed(0.01).prefix("z "));
            });
            for (k, name) in ["half X", "half Y", "half Z"].iter().enumerate() {
                ui.add(egui::Slider::new(&mut m.ext[k], 0.0001..=100.0).logarithmic(true).text(*name));
            }
            ui.horizontal(|ui| {
                ui.label("scale all");
                for (lbl, k) in [("x0.5", 0.5f32), ("x0.8", 0.8), ("x1.25", 1.25), ("x2", 2.0)] {
                    if ui.small_button(lbl).clicked() {
                        for e in m.ext.iter_mut() {
                            *e = (*e * k).max(1e-5);
                        }
                    }
                }
                if ui.small_button("cube").clicked() {
                    let mx = m.ext[0].max(m.ext[1]).max(m.ext[2]);
                    m.ext = [mx; 3];
                }
            });
            ui.horizontal(|ui| {
                if ui.button("frame box").clicked() {
                    act_frame = true;
                }
                if ui.button("fractal default").clicked() {
                    let (c, h) = mesh::default_bounds(self.scene.fractal);
                    m.center = c;
                    m.half = h;
                    m.ext = [h; 3];
                }
            });
            m.half = m.ext[0].max(m.ext[1]).max(m.ext[2]);
            let mut res = m.resolution as f32;
            if ui.add(egui::Slider::new(&mut res, 32.0..=1536.0).text("export resolution").integer()).changed() {
                m.resolution = res as u32;
            }
            ui.checkbox(&mut self.light_view, "low-res view (export stays full)").on_hover_text("Eases the load on the GPU while you set up a heavy mesh: the live view is drawn at half size without path tracing, and the surface preview is built at the lower resolution below. The exported mesh is exactly the same. Same switch as the one by the timeline");
            ui.checkbox(&mut self.gpu_rest, "go easy on the GPU (slower)").on_hover_text(REST_TIP);
            if self.light_view {
                let mut pr = self.pv_res as f32;
                if ui.add(egui::Slider::new(&mut pr, 32.0..=384.0).text("surface preview resolution").integer()).changed() {
                    self.pv_res = pr as u32;
                }
            }
            let h = 2.0 * m.half / m.resolution as f32;
            let cells = [(2.0 * m.ext[0] / h).ceil() as u32, (2.0 * m.ext[1] / h).ceil() as u32, (2.0 * m.ext[2] / h).ceil() as u32];
            ui.label(RichText::new(format!("voxel size {:.3e}   (box {} x {} x {} voxels)", h, cells[0], cells[1], cells[2])).color(theme::TEXT_DIM).size(10.5));
            slider(ui, &mut m.iso, 0.0..=3.0, "surface offset (voxels)");
            ui.checkbox(&mut m.snap, "snap vertices to surface (GPU)");
            slider(ui, &mut m.cull_margin, 1.0..=3.0, "empty-space margin");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut m.format, MeshFormat::Obj, "OBJ + PBR maps");
                ui.selectable_value(&mut m.format, MeshFormat::Glb, "GLB (PBR embedded)");
                ui.selectable_value(&mut m.format, MeshFormat::Ply, "PLY colours");
            });
            if m.format != MeshFormat::Ply {
                ui.checkbox(&mut m.bake, "smart UVs + bake PBR maps");
                if m.bake {
                    ui.label(RichText::new("maps: basecolor, normal, roughness, metallic, AO, curvature, ORM").color(theme::TEXT_DIM).size(10.0));
                    sl(ui, &mut m.uv.angle, 15.0, 80.0, "island angle limit (deg)");
                    let mut pad = m.uv.pad as f32;
                    if ui.add(egui::Slider::new(&mut pad, 2.0..=16.0).integer().text("island gutter (px)")).changed() {
                        m.uv.pad = pad as u32;
                    }
                    let mut rel = m.uv.relax as f32;
                    if ui.add(egui::Slider::new(&mut rel, 0.0..=120.0).integer().text("density relaxation")).changed() {
                        m.uv.relax = rel as u32;
                    }
                    ui.checkbox(&mut m.uv_debug, "also write UV layout + checker images");
                    ui.label(RichText::new("lower angle = more islands, better density match").color(theme::TEXT_DIM).size(10.0));
                    egui::ComboBox::from_label("texture size").selected_text(format!("{} px", m.tex_size)).show_ui(ui, |ui| {
                        for s in [512u32, 1024, 2048, 4096, 8192] {
                            ui.selectable_value(&mut m.tex_size, s, format!("{s} px"));
                        }
                    });
                }
            }
            if let Some(j) = &self.mjob {
                let f = j.progress.frac();
                ui.add(egui::ProgressBar::new(f).text(j.progress.stage()).fill(theme::ORANGE));
                if ui.button(RichText::new("[ CANCEL EXPORT ]").color(theme::ORANGE)).clicked() {
                    j.progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            } else {
                ui.label(RichText::new(format!("saves to: {} (asks on export)", PathBuf::from(&self.mesh_dir).join(&self.mesh_name).display())).color(theme::TEXT_DIM).size(10.5));
                if ui.button(RichText::new("[ EXPORT MESH - current frame ]").color(theme::CYAN)).clicked() {
                    self.ask_mesh(false);
                }
                ui.separator();
                ui.label(RichText::new("frozen geometry per frame").color(theme::TEXT_DIM).size(11.0));
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.seq_start).range(0..=100000));
                    ui.label("to");
                    ui.add(egui::DragValue::new(&mut self.seq_end).range(0..=100000));
                    ui.checkbox(&mut self.seq_ply, "PLY");
                });
                if ui.button(RichText::new("[ EXPORT MESH SEQUENCE ]").color(theme::CYAN)).clicked() {
                    self.ask_mesh(true);
                }
            }
        });

        if act_sel {
            if let Some(p) = self.selected {
                self.box_place_at(p);
            } else {
                self.status = "Click a surface in the viewport first".into();
            }
        }
        if act_frame {
            self.box_frame();
        }
        if do_pv {
            self.start_preview();
        }

    }

    fn timeline_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let play_lbl = if self.playing { " || " } else { " > " };
            if ui.button(RichText::new(play_lbl).color(theme::CYAN)).clicked() {
                self.playing = !self.playing;
                if self.playing {
                    self.play_from = self.time;
                    self.play_started = Instant::now();
                }
            }
            if ui.button(" |< ").clicked() {
                self.time = 0.0;
                self.play_from = 0.0;
                self.play_started = Instant::now();
                self.scene.apply_animation(0.0);
            }
            ui.label(format!("{:6.2}s  f{:<5}", self.time, (self.time * self.scene.anim.fps as f32).round() as i32));
            ui.separator();
            if ui.button(RichText::new("+ CAM KEY").color(theme::CYAN)).on_hover_text("Store the current camera at this time").clicked() {
                self.add_cam_key();
            }
            if ui.button(RichText::new("+ PARAM KEY").color(theme::ORANGE)).on_hover_text("Store fractal parameters, transform, sun, colour, exposure at this time").clicked() {
                self.add_param_key();
            }
            if ui.button("clear keys").clicked() {
                self.scene.anim.cam_keys.clear();
                self.scene.anim.param_keys.clear();
            }
            ui.separator();
            ui.label("length");
            ui.add(egui::DragValue::new(&mut self.scene.anim.duration).range(0.5..=600.0).suffix("s"));
            ui.label("fps");
            ui.add(egui::DragValue::new(&mut self.scene.anim.fps).range(1..=120));
            ui.checkbox(&mut self.scene.anim.looping, "loop");
            ui.separator();
            ui.checkbox(&mut self.light_view, "low-res view").on_hover_text("Work and play animations in a fast half-size view without path tracing. Final renders and mesh exports keep their own full settings");
        });
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 62.0), Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, theme::BG);
        p.rect_stroke(rect, 0.0, Stroke::new(1.0, theme::CYAN_DIM), egui::StrokeKind::Inside);
        let dur = self.scene.anim.duration.max(0.1);
        let x_of = |t: f32| rect.left() + 8.0 + (t / dur) * (rect.width() - 16.0);
        let t_of = |x: f32| ((x - rect.left() - 8.0) / (rect.width() - 16.0) * dur).clamp(0.0, dur);
        // ruler
        let step = if dur > 120.0 { 10.0 } else if dur > 40.0 { 5.0 } else if dur > 12.0 { 2.0 } else { 1.0 };
        let mut t = 0.0;
        while t <= dur + 1e-3 {
            let x = x_of(t);
            p.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], Stroke::new(1.0, theme::CYAN_FAINT));
            p.text(egui::pos2(x + 3.0, rect.top() + 2.0), egui::Align2::LEFT_TOP, format!("{t:.0}"), egui::FontId::monospace(9.0), theme::TEXT_DIM);
            t += step;
        }
        // keys
        let mut del_cam: Option<usize> = None;
        let mut del_par: Option<usize> = None;
        let diamond = |p: &egui::Painter, c: egui::Pos2, col: Color32, r: f32| {
            let pts = vec![c + egui::vec2(0.0, -r), c + egui::vec2(r, 0.0), c + egui::vec2(0.0, r), c + egui::vec2(-r, 0.0)];
            p.add(egui::Shape::convex_polygon(pts, col, Stroke::new(1.0, Color32::WHITE)));
        };
        let ptr = resp.interact_pointer_pos().or(ui.ctx().pointer_hover_pos());
        for (i, k) in self.scene.anim.cam_keys.iter().enumerate() {
            let c = egui::pos2(x_of(k.t), rect.top() + 26.0);
            diamond(&p, c, theme::CYAN, 6.0);
            if resp.secondary_clicked() {
                if let Some(pp) = ptr {
                    if pp.distance(c) < 9.0 {
                        del_cam = Some(i);
                    }
                }
            }
        }
        for (i, k) in self.scene.anim.param_keys.iter().enumerate() {
            let c = egui::pos2(x_of(k.t), rect.top() + 46.0);
            diamond(&p, c, theme::ORANGE, 6.0);
            if resp.secondary_clicked() {
                if let Some(pp) = ptr {
                    if pp.distance(c) < 9.0 {
                        del_par = Some(i);
                    }
                }
            }
        }
        if let Some(i) = del_cam {
            self.scene.anim.cam_keys.remove(i);
        }
        if let Some(i) = del_par {
            self.scene.anim.param_keys.remove(i);
        }
        if (resp.dragged() || resp.clicked()) && !resp.secondary_clicked() {
            if let Some(pp) = resp.interact_pointer_pos() {
                self.time = t_of(pp.x);
                self.playing = false;
                self.scene.apply_animation(self.time);
            }
        }
        let cx = x_of(self.time);
        theme::glow_line(&p, egui::pos2(cx, rect.top()), egui::pos2(cx, rect.bottom()), theme::ORANGE);
        p.text(rect.right_bottom() - egui::vec2(6.0, 3.0), egui::Align2::RIGHT_BOTTOM, "cyan = camera keys | orange = parameter keys | right-click a key to delete", egui::FontId::monospace(9.0), theme::TEXT_DIM);
    }
}

#[cfg(test)]
mod tests {
    use super::dolly_step;

    /// zoom toward z = `wall` for `n` wheel notches; the orbit point starts at 3.86 like the stuck scene
    fn zoom(wall: Option<f32>, n: usize) -> f32 {
        let (mut z, mut coi) = (0.0f32, 3.86f32);
        for _ in 0..n {
            let hit = wall.map_or(-1.0, |w| w - z);
            let s = dolly_step(hit, coi, 0.075);
            z += s;
            if hit > 0.0 { coi = (hit - s).max(1e-7); }
        }
        z
    }

    #[test]
    fn zoom_is_not_stopped_by_the_orbit_point() {
        assert!(zoom(Some(5.82), 60) > 5.7, "must reach the real surface, past the old pivot");
        assert!(zoom(Some(5.82), 400) <= 5.82, "must not jump through a solid wall");
        assert!(zoom(None, 60) > 10.0, "must keep going through open space");
        assert!(dolly_step(1.0, 1.0, -0.075) < 0.0);
    }
}
