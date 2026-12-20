//! Uniform buffer shared by every pipeline (must match `struct U` in fractal.wgsl).

use crate::scene::Scene;
use bytemuck::{Pod, Zeroable};
use glam::Vec3;

pub const SHADER_SRC: &str = include_str!("shaders/fractal.wgsl");

/// shader source; FF_WGSL=<file> overrides it (debugging compile-time problems without rebuilding)
pub fn shader_source() -> std::borrow::Cow<'static, str> {
    match std::env::var("FF_WGSL") {
        Ok(p) => std::borrow::Cow::Owned(std::fs::read_to_string(p).expect("FF_WGSL")),
        Err(_) => std::borrow::Cow::Borrowed(SHADER_SRC),
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Uniforms {
    pub cam_pos: [f32; 4],
    pub cam_right: [f32; 4],
    pub cam_up: [f32; 4],
    pub cam_fwd: [f32; 4],
    pub view: [f32; 4],
    pub setup: [f32; 4],
    pub march: [f32; 4],
    pub tm: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sun_col: [f32; 4],
    pub sky: [f32; 4],
    pub shade1: [f32; 4],
    pub shade2: [f32; 4],
    pub shade3: [f32; 4],
    pub color1: [f32; 4],
    pub pal_a: [f32; 4],
    pub pal_b: [f32; 4],
    pub pal_c: [f32; 4],
    pub pal_d: [f32; 4],
    pub tone: [f32; 4],
    pub dof: [f32; 4],
    pub fog_col: [f32; 4],
    pub glow_col: [f32; 4],
    pub clip: [f32; 4],
    pub flags: [f32; 4],
    pub xr0: [f32; 4],
    pub xr1: [f32; 4],
    pub xr2: [f32; 4],
    pub grid: [f32; 4],
    pub grid2: [f32; 4],
    pub probe: [f32; 4],
    pub sh: [[f32; 4]; 9],
    pub p: [[f32; 4]; 4],
    pub nz: [[f32; 4]; 4],
    pub ex: [[f32; 4]; 53],
    pub hy: [[f32; 4]; 32],
    pub gr: [[f32; 4]; 9],
    pub vx: [[f32; 4]; 5],
}

/// Information derived from the environment that the shader needs.
#[derive(Clone)]
pub struct EnvInfo {
    pub sh: [[f32; 4]; 9],
    pub mip_count: f32,
    /// colour multiplier for the sun light (atmospheric reddening)
    pub sun_tint: [f32; 3],
}
impl Default for EnvInfo {
    fn default() -> Self {
        EnvInfo { sh: [[0.0; 4]; 9], mip_count: 1.0, sun_tint: [1.0; 3] }
    }
}

fn v4(v: [f32; 3], w: f32) -> [f32; 4] {
    [v[0], v[1], v[2], w]
}

impl Uniforms {
    pub fn build(s: &Scene, env: &EnvInfo, w: u32, h: u32, jitter: [f32; 2], sample: u32, time: f32) -> Uniforms {
        let (right, up, fwd) = s.camera.basis();
        let tanf = (s.camera.fov.to_radians() * 0.5).tan();
        let pos = s.camera.position();
        let sd = s.light.sun_dir();
        let r = s.rot_matrix_rows();
        let sun_rgb = [
            s.light.sun_color[0] * env.sun_tint[0],
            s.light.sun_color[1] * env.sun_tint[1],
            s.light.sun_color[2] * env.sun_tint[2],
        ];
        let phys = s.light.sky == crate::scene::SkyKind::Physical;
        let clipn = s.clip.normal();
        let mut p = [[0.0f32; 4]; 4];
        for i in 0..16 {
            p[i / 4][i % 4] = s.params[i];
        }
        let mut u = Uniforms::zeroed();
        u.cam_pos = [pos.x, pos.y, pos.z, tanf];
        u.cam_right = v4(right.to_array(), 0.0);
        u.cam_up = v4(up.to_array(), 0.0);
        u.cam_fwd = v4(fwd.to_array(), 0.0);
        u.view = [w as f32, h as f32, jitter[0], jitter[1]];
        u.setup = [s.fractal as f32, s.variant as f32, s.iterations as f32, sample as f32];
        u.march = [s.march.max_steps as f32, s.march.detail, s.march.max_dist, s.march.step_mult];
        u.tm = [time, (s.march.max_dist * 0.25).min(30.0), 0.0, 0.0];
        // for the physical sky the sun is part of the sky, so the sky-intensity slider scales it too
        u.sun_dir = [sd.x, sd.y, sd.z, s.light.sun_intensity * if phys { s.light.env_intensity } else { 1.0 }];
        u.sun_col = [sun_rgb[0], sun_rgb[1], sun_rgb[2], s.light.sun_size.to_radians().max(0.0005)];
        u.sky = [
            if phys { 0.0 } else { 1.0 },
            s.light.env_intensity,
            s.light.env_rot.to_radians(),
            if s.light.show_bg { 1.0 } else { 0.0 },
        ];
        let sh = &s.shading;
        u.shade1 = [sh.roughness, sh.metallic, sh.ao_strength, sh.ao_radius];
        u.shade2 = [sh.fog_density, sh.glow, sh.reflect, sh.spec];
        u.shade3 = [
            sh.shadow_strength,
            sh.shadow_softness,
            if sh.shadows { 1.0 } else { 0.0 },
            if sh.reflect_bounce { 1.0 } else { 0.0 },
        ];
        u.color1 = [s.color.mode as f32, s.color.scale, s.color.offset, s.color.trap_mix];
        u.pal_a = v4(s.color.a, 0.0);
        u.pal_b = v4(s.color.b, 0.0);
        u.pal_c = v4(s.color.c, 0.0);
        u.pal_d = v4(s.color.d, 0.0);
        u.tone = [s.tone.exposure, s.tone.contrast, s.tone.saturation, s.tone.mode as f32];
        u.dof = [
            s.camera.focus.max(1e-3),
            s.camera.aperture,
            if s.light.transparent_bg { 1.0 } else { 0.0 },
            env.mip_count,
        ];
        u.fog_col = v4(sh.fog_col, if sh.fog_use_sky { 1.0 } else { 0.0 });
        u.glow_col = v4(sh.glow_col, sh.glow_falloff);
        u.clip = [clipn.x, clipn.y, clipn.z, s.clip.offset];
        u.flags = [if s.clip.on { 1.0 } else { 0.0 }, sh.step_ao, 0.0, 0.0];
        let sc = s.scale.max(1e-5);
        u.xr0 = [r[0][0], r[0][1], r[0][2], sc];
        u.xr1 = [r[1][0], r[1][1], r[1][2], 0.0];
        u.xr2 = [r[2][0], r[2][1], r[2][2], 0.0];
        u.grid2 = [0.0, 0.0, 0.0, 0.0];
        u.sh = env.sh;
        u.p = p;
        {
            let c = &s.color;
            let mut st: Vec<crate::scene::GradStop> = c.stops.iter().copied().take(crate::scene::MAX_STOPS).collect();
            st.sort_by(|a, b| a.pos.partial_cmp(&b.pos).unwrap_or(std::cmp::Ordering::Equal));
            let on = c.grad_on && !st.is_empty();
            u.gr[0] = [if on { st.len() as f32 } else { 0.0 }, c.grad_wrap as f32, 0.0, 0.0];
            for (i, t) in st.iter().enumerate() {
                u.gr[i + 1] = [t.col[0], t.col[1], t.col[2], t.pos.clamp(0.0, 1.0)];
            }
        }
        {
            let on: Vec<&crate::scene::Stage> = s.stages.iter().filter(|t| t.on).take(crate::scene::MAX_STAGES).collect();
            if s.fractal == 7 {
                u.p[3][0] = on.len() as f32;   // slot 12 is a normal parameter for every other fractal
            }
            for (i, t) in on.iter().enumerate() {
                let m = glam::Mat3::from_rotation_z(t.rot[2].to_radians()) * glam::Mat3::from_rotation_y(t.rot[1].to_radians()) * glam::Mat3::from_rotation_x(t.rot[0].to_radians());
                let tr = m.transpose();
                let has = (t.rot[0].abs() + t.rot[1].abs() + t.rot[2].abs() > 1e-4) as u32 as f32;
                u.hy[i * 4] = [t.kind as f32, t.a, t.b, t.c];
                u.hy[i * 4 + 1] = [tr.x_axis.x, tr.x_axis.y, tr.x_axis.z, has];
                u.hy[i * 4 + 2] = [tr.y_axis.x, tr.y_axis.y, tr.y_axis.z, 0.0];
                u.hy[i * 4 + 3] = [tr.z_axis.x, tr.z_axis.y, tr.z_axis.z, 0.0];
            }
        }
        {
            let (m, fr, gr) = (&s.material, &s.fresnel, &s.grunge);
            let ex = &mut u.ex;
            ex[0] = [m.kind as f32, m.wrap, m.sheen, m.sss];
            ex[1] = [m.tint[0], m.tint[1], m.tint[2], m.tint_amt];
            ex[2] = [m.ior, m.density, m.matcap_tint, 0.0];
            ex[3] = [m.glass_col[0], m.glass_col[1], m.glass_col[2], 0.0];
            ex[50] = [m.scatter_col[0], m.scatter_col[1], m.scatter_col[2], if m.kind == 0 { m.scatter } else { 0.0 }];
            ex[51] = [m.scatter_depth.max(1e-6), m.scatter_soft, s.shading.form_px.max(1.0), s.color.detail];
            ex[52] = [s.color.blur_px, 0.0, 0.0, s.shading.refl_soft];
            ex[4] = [fr.color[0], fr.color[1], fr.color[2], fr.amount];
            ex[5] = [fr.power, fr.dark, s.shading.sun_soft.to_radians(), 0.0];
            ex[6] = [sh.fog_mode as f32, sh.fog_start, sh.fog_end, sh.fog_scatter];
            ex[7] = [if sh.fog_sky { 1.0 } else { 0.0 }, sh.fog_bright, sh.fog_blur, sh.gi_bounces as f32];
            let (tx, nz) = (&s.texture, &s.noise);
            ex[14] = [tx.id as f32, tx.scale, tx.mix, tx.bump];
            ex[15] = [tx.rough, tx.contrast, tx.phase, tx.keep];
            ex[17] = [if tx.bump > 0.0 { 12.0 } else { 3.0 }, 0.0, 0.0, 0.0];
            let act: Vec<&crate::scene::Light> = s.lights.iter().filter(|l| l.on).take(crate::scene::MAX_LIGHTS).collect();
            for (i, lt) in act.iter().enumerate() {
                let b = 24 + 4 * i;
                let d = lt.dir();
                let half = (lt.cone.clamp(1.0, 175.0) * 0.5).to_radians();
                let inner = half * (1.0 - lt.soft.clamp(0.0, 1.0) * 0.95);
                ex[b] = [lt.pos[0], lt.pos[1], lt.pos[2], lt.radius.max(1e-6)];
                ex[b + 1] = [lt.color[0] * lt.intensity, lt.color[1] * lt.intensity, lt.color[2] * lt.intensity, lt.kind as f32];
                ex[b + 2] = [d.x, d.y, d.z, half.cos()];
                ex[b + 3] = [inner.cos(), lt.volume, (lt.radius * lt.vol_size).max(1e-6), 0.0];
            }
            ex[48] = [act.len() as f32, 1.0, 0.0, 0.0];
            let vx = &s.vortex;
            ex[23] = [if vx.on { 1.0 } else { 0.0 }, vx.cells.max(1) as f32, vx.arms as f32, vx.cell_size.max(1e-3)];
            u.vx[0] = [vx.offset[0], vx.offset[1], vx.offset[2], vx.blend.max(0.0)];
            let m = glam::Mat3::from_rotation_z(vx.cell_rot[2].to_radians()) * glam::Mat3::from_rotation_y(vx.cell_rot[1].to_radians()) * glam::Mat3::from_rotation_x(vx.cell_rot[0].to_radians());
            let t = m.transpose();
            u.vx[1] = [t.x_axis.x, t.x_axis.y, t.x_axis.z, vx.curl];
            u.vx[2] = [t.y_axis.x, t.y_axis.y, t.y_axis.z, 0.0];
            u.vx[3] = [t.z_axis.x, t.z_axis.y, t.z_axis.z, 0.0];
            u.vx[2][3] = vx.core_radius.max(1e-3);
            u.vx[4] = [vx.core_col[0], vx.core_col[1], vx.core_col[2], if vx.on { vx.core_glow.max(0.0) } else { 0.0 }];
            ex[49] = [sh.ao_tint[0].max(0.05), sh.ao_tint[1].max(0.05), sh.ao_tint[2].max(0.05), if sh.ao_bounce { 1.0 } else { 0.0 }];
            let po = &s.post;
            ex[18] = [po.bloom, po.bloom_radius, po.bloom_threshold, po.chroma];
            ex[19] = [po.vignette, po.vignette_soft, po.grain, po.letterbox];
            ex[20] = [po.warmth, po.tint, po.halation, 0.0];
            ex[21] = [po.shadow_col[0], po.shadow_col[1], po.shadow_col[2], po.shadow_amt];
            ex[22] = [po.high_col[0], po.high_col[1], po.high_col[2], po.high_amt];
            ex[16] = [if nz.invert { 1.0 } else { 0.0 }, nz.contrast, nz.bias, 0.0];
            ex[8] = [gr.kind as f32, gr.scale, gr.contrast, gr.octaves as f32];
            ex[9] = [gr.edge, gr.dirt, gr.rough, gr.bump];
            ex[10] = [gr.curv_px, gr.edge_gain, gr.dirt_gain, gr.albedo_var];
            ex[11] = [gr.edge_col[0], gr.edge_col[1], gr.edge_col[2], gr.edge_metal];
            ex[12] = [gr.dirt_col[0], gr.dirt_col[1], gr.dirt_col[2], gr.dirt_rough];
        }
        let n = &s.noise;
        u.nz = [
            [n.kind as f32, n.mode as f32, n.amp, n.freq],
            [n.octaves as f32, n.lacunarity, n.gain, n.warp],
            [n.threshold, n.blend, n.color_mix, n.freq * n.lipschitz_k()],
            [n.offset[0], n.offset[1], n.offset[2], 0.0],
        ];
        let _ = Vec3::ZERO;
        u
    }
}
