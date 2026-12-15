//! Environment lighting: procedural skies, HDRI loading, mips and SH irradiance.

use crate::gpu::EnvInfo;
use crate::scene::{Lighting, SkyKind};
use glam::Vec3;
use half::f16;
use rayon::prelude::*;
use std::f32::consts::PI;

#[derive(Clone)]
pub struct EnvMap {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 3]>,
}

pub struct EnvData {
    pub levels: Vec<(u32, u32, Vec<u16>)>, // rgba16f bits per level
    pub info: EnvInfo,
    pub sun: Option<SunEstimate>,
}

#[derive(Clone, Copy)]
pub struct SunEstimate {
    pub dir: Vec3,
    pub color: [f32; 3],
    pub intensity: f32,
}

pub fn dir_from_uv(u: f32, v: f32) -> Vec3 {
    let phi = (u - 0.5) * 2.0 * PI;
    let th = v * PI;
    Vec3::new(th.sin() * phi.sin(), th.cos(), -th.sin() * phi.cos())
}

// ---------------------------------------------------------------------------
//  Physical sky: single scattering Rayleigh + Mie
// ---------------------------------------------------------------------------
const R_E: f32 = 6360e3;
const R_A: f32 = 6420e3;
const H_R: f32 = 7994.0;
const H_M: f32 = 1200.0;

fn ray_sphere_far(o: Vec3, d: Vec3, r: f32) -> Option<f32> {
    let b = o.dot(d);
    let c = o.dot(o) - r * r;
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    Some(-b + disc.sqrt())
}

struct Atmo {
    beta_r: Vec3,
    beta_m: Vec3,
}

fn optical_depth_to_space(o: Vec3, d: Vec3, atmo: &Atmo, n: usize) -> Option<(f32, f32)> {
    let tmax = ray_sphere_far(o, d, R_A)?;
    let seg = tmax / n as f32;
    let (mut dr, mut dm) = (0.0, 0.0);
    for i in 0..n {
        let p = o + d * (seg * (i as f32 + 0.5));
        let h = p.length() - R_E;
        if h < 0.0 {
            return None;
        }
        dr += (-h / H_R).exp() * seg;
        dm += (-h / H_M).exp() * seg;
    }
    let _ = atmo;
    Some((dr, dm))
}

fn sky_radiance(dir: Vec3, sun: Vec3, atmo: &Atmo, intensity: f32) -> Vec3 {
    let o = Vec3::new(0.0, R_E + 10.0, 0.0);
    let tmax = match ray_sphere_far(o, dir, R_A) {
        Some(t) => t,
        None => return Vec3::ZERO,
    };
    let ns = 14;
    let seg = tmax / ns as f32;
    let (mut sum_r, mut sum_m) = (Vec3::ZERO, Vec3::ZERO);
    let (mut od_r, mut od_m) = (0.0f32, 0.0f32);
    let mu = dir.dot(sun);
    let g = 0.76f32;
    let phase_r = 3.0 / (16.0 * PI) * (1.0 + mu * mu);
    let phase_m = 3.0 / (8.0 * PI) * ((1.0 - g * g) * (1.0 + mu * mu)) / ((2.0 + g * g) * (1.0 + g * g - 2.0 * g * mu).max(1e-4).powf(1.5));
    for i in 0..ns {
        let p = o + dir * (seg * (i as f32 + 0.5));
        let h = p.length() - R_E;
        let hr = (-h / H_R).exp() * seg;
        let hm = (-h / H_M).exp() * seg;
        od_r += hr;
        od_m += hm;
        if let Some((lr, lm)) = optical_depth_to_space(p, sun, atmo, 6) {
            let tau = atmo.beta_r * (od_r + lr) + atmo.beta_m * 1.1 * (od_m + lm);
            let att = Vec3::new((-tau.x).exp(), (-tau.y).exp(), (-tau.z).exp());
            sum_r += att * hr;
            sum_m += att * hm;
        }
    }
    (sum_r * atmo.beta_r * phase_r + sum_m * atmo.beta_m * phase_m) * intensity
}

fn atmo_for(turbidity: f32) -> Atmo {
    Atmo {
        beta_r: Vec3::new(5.8e-6, 13.5e-6, 33.1e-6),
        beta_m: Vec3::splat(21e-6 * (turbidity.max(0.5) / 2.0)),
    }
}

/// returns (map, sun tint)
pub fn gen_physical(l: &Lighting) -> (EnvMap, [f32; 3]) {
    let (w, h) = (256usize, 128usize);
    let sun = l.sun_dir();
    let atmo = atmo_for(l.turbidity);
    let intensity = 20.0;
    let horizon_dir = Vec3::new(1.0, 0.0, 0.0);
    let _ = horizon_dir;
    // ground colour: lit by a fraction of horizon sky + sun
    let o = Vec3::new(0.0, R_E + 10.0, 0.0);
    let sun_t = match optical_depth_to_space(o, sun.normalize(), &atmo, 16) {
        Some((dr, dm)) => {
            let tau = atmo.beta_r * dr + atmo.beta_m * 1.1 * dm;
            Vec3::new((-tau.x).exp(), (-tau.y).exp(), (-tau.z).exp())
        }
        None => Vec3::ZERO,
    };
    let zen_t = {
        let (dr, dm) = optical_depth_to_space(o, Vec3::Y, &atmo, 16).unwrap_or((0.0, 0.0));
        let tau = atmo.beta_r * dr + atmo.beta_m * 1.1 * dm;
        Vec3::new((-tau.x).exp(), (-tau.y).exp(), (-tau.z).exp())
    };
    let tint = (sun_t / zen_t.max(Vec3::splat(1e-4))).min(Vec3::ONE);
    let sun_lin = tint * sun.y.max(0.0).powf(0.35);
    let ground = l.ground;
    let px: Vec<[f32; 3]> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let d = dir_from_uv((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            let above = Vec3::new(d.x, d.y.max(0.002), d.z).normalize();
            let sky = sky_radiance(above, sun, &atmo, intensity);
            let c = if d.y >= 0.0 {
                sky
            } else {
                let hz = sky_radiance(Vec3::new(d.x, 0.002, d.z).normalize(), sun, &atmo, intensity);
                let lum = hz.dot(Vec3::new(0.2126, 0.7152, 0.0722));
                let g = (Vec3::splat(lum * 0.45) + sun_lin * (0.35 * sun.y.max(0.0))) * Vec3::new(0.95, 0.9, 0.85) * ground;
                let t = (-d.y * 18.0).clamp(0.0, 1.0);
                hz * (1.0 - t) + g * t
            };
            [c.x.min(40.0), c.y.min(40.0), c.z.min(40.0)]
        })
        .collect();
    (EnvMap { w, h, px }, tint.to_array())
}

pub fn gen_studio(l: &Lighting) -> EnvMap {
    let (w, h) = (512usize, 256usize);
    let boxes: [(f32, f32, f32, f32, [f32; 3]); 4] = [
        (40.0, 38.0, 0.30, 9.0, [1.0, 0.97, 0.92]),
        (-70.0, 18.0, 0.35, 3.5, [0.75, 0.88, 1.0]),
        (180.0, 32.0, 0.22, 7.0, [1.0, 0.85, 0.7]),
        (110.0, 75.0, 0.55, 2.5, [1.0, 1.0, 1.0]),
    ];
    let _ = l;
    let px = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let d = dir_from_uv((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            let mut c = Vec3::splat(0.02) + Vec3::new(0.02, 0.025, 0.035) * (d.y * 0.5 + 0.5);
            if d.y < 0.0 {
                c = Vec3::splat(0.03) * (1.0 + d.y);
            }
            for (az, el, size, inten, col) in boxes {
                let (a, e) = (az.to_radians(), el.to_radians());
                let bd = Vec3::new(e.cos() * a.sin(), e.sin(), -e.cos() * a.cos());
                let ang = d.dot(bd).clamp(-1.0, 1.0).acos();
                let m = 1.0 - ((ang - size * 0.6) / (size * 0.5)).clamp(0.0, 1.0);
                c += Vec3::from(col) * inten * (m * m * (3.0 - 2.0 * m));
            }
            c.to_array()
        })
        .collect();
    EnvMap { w, h, px }
}

pub fn gen_neon(l: &Lighting) -> EnvMap {
    let (w, h) = (512usize, 256usize);
    let sun = l.sun_dir();
    let px = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let d = dir_from_uv((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            let mut c;
            if d.y >= 0.0 {
                let t = d.y.powf(0.45);
                let top = Vec3::new(0.01, 0.012, 0.06);
                let mid = Vec3::new(0.35, 0.03, 0.30);
                let hor = Vec3::new(1.2, 0.35, 0.05);
                c = if t < 0.25 { hor.lerp(mid, t / 0.25) } else { mid.lerp(top, ((t - 0.25) / 0.75).min(1.0)) };
                let glow = d.dot(sun).max(0.0).powf(64.0);
                c += Vec3::new(1.5, 0.7, 0.2) * glow * 2.0;
            } else {
                let tt = 1.0 / (-d.y).max(0.02);
                let gx = d.x * tt;
                let gz = d.z * tt;
                let fx = (gx * 0.5 - (gx * 0.5).round()).abs();
                let fz = (gz * 0.5 - (gz * 0.5).round()).abs();
                let line = ((0.03 * tt.sqrt()) - fx.min(fz)).max(0.0) / (0.03 * tt.sqrt());
                let fade = (-tt * 0.02).exp();
                c = Vec3::new(0.01, 0.015, 0.03) + Vec3::new(0.0, 2.2, 3.0) * line.powf(1.5) * fade;
                c += Vec3::new(1.0, 0.25, 0.05) * (1.0 - (-d.y * 8.0).clamp(0.0, 1.0)) * 0.6;
            }
            c.to_array()
        })
        .collect();
    EnvMap { w, h, px }
}

fn hash3(p: Vec3) -> f32 {
    let q = (p * 0.3183099 + Vec3::splat(0.1)).fract() * 17.0;
    (q.x * q.y * q.z * (q.x + q.y + q.z)).fract().abs()
}
fn vnoise3(p: Vec3) -> f32 {
    let i = p.floor();
    let f = p - i;
    let u = f * f * (Vec3::splat(3.0) - 2.0 * f);
    let h = |dx: f32, dy: f32, dz: f32| hash3(i + Vec3::new(dx, dy, dz));
    let x00 = h(0.0, 0.0, 0.0) + (h(1.0, 0.0, 0.0) - h(0.0, 0.0, 0.0)) * u.x;
    let x10 = h(0.0, 1.0, 0.0) + (h(1.0, 1.0, 0.0) - h(0.0, 1.0, 0.0)) * u.x;
    let x01 = h(0.0, 0.0, 1.0) + (h(1.0, 0.0, 1.0) - h(0.0, 0.0, 1.0)) * u.x;
    let x11 = h(0.0, 1.0, 1.0) + (h(1.0, 1.0, 1.0) - h(0.0, 1.0, 1.0)) * u.x;
    let y0 = x00 + (x10 - x00) * u.y;
    let y1 = x01 + (x11 - x01) * u.y;
    y0 + (y1 - y0) * u.z
}
fn fbm3(mut p: Vec3, oct: u32) -> f32 {
    let (mut a, mut s) = (0.5, 0.0);
    for _ in 0..oct {
        s += a * vnoise3(p);
        p = p * 2.03 + Vec3::splat(11.7);
        a *= 0.5;
    }
    s
}
fn stars(d: Vec3, density: f32) -> f32 {
    let p = d * 220.0;
    let c = hash3(p.floor());
    if c > density {
        let f = (p - p.floor() - Vec3::splat(0.5)).length();
        let b = ((c - density) / (1.0 - density)).powf(2.0);
        return (1.0 - f * 2.2).max(0.0) * b * 6.0;
    }
    0.0
}
fn smooth01(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn gen_proc(l: &Lighting, f: impl Fn(Vec3, Vec3) -> Vec3 + Sync) -> EnvMap {
    let (w, h) = (512usize, 256usize);
    let sun = l.sun_dir();
    let px = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let d = dir_from_uv((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            f(d, sun).max(Vec3::ZERO).to_array()
        })
        .collect();
    EnvMap { w, h, px }
}

pub fn gen_sunset(l: &Lighting) -> EnvMap {
    gen_proc(l, |d, sun| {
        let t = d.y.max(0.0);
        let hor = Vec3::new(1.5, 0.45, 0.12);
        let mid = Vec3::new(0.55, 0.18, 0.25);
        let top = Vec3::new(0.05, 0.08, 0.25);
        let mut c = if t < 0.2 { hor.lerp(mid, smooth01(0.0, 0.2, t)) } else { mid.lerp(top, smooth01(0.2, 0.9, t)) };
        let g = d.dot(sun).max(0.0);
        c += Vec3::new(1.6, 0.8, 0.3) * (g.powf(6.0) * 0.5 + g.powf(180.0) * 8.0);
        // distant canyon wall silhouette with a rim of light
        let wall = 0.03 + 0.07 * fbm3(Vec3::new(d.x * 6.0, 0.0, d.z * 6.0), 4);
        if d.y < wall {
            let rim = smooth01(wall - 0.02, wall, d.y);
            c = Vec3::new(0.05, 0.02, 0.02).lerp(Vec3::new(1.0, 0.35, 0.1), rim * 0.7) * (0.5 + 0.5 * d.dot(sun).max(0.0));
        }
        if d.y < 0.0 {
            c = Vec3::new(0.09, 0.04, 0.03) * (1.0 + 2.0 * (1.0 - (-d.y * 6.0).clamp(0.0, 1.0)));
        }
        c
    })
}

pub fn gen_overcast(l: &Lighting) -> EnvMap {
    gen_proc(l, |d, _| {
        let t = d.y.max(0.0);
        let sky = Vec3::new(0.62, 0.66, 0.72) * (0.7 + 0.9 * t.sqrt());
        let cl = 0.75 + 0.5 * fbm3(d * 4.0, 4);
        let mut c = sky * cl;
        if d.y < 0.0 {
            c = Vec3::new(0.22, 0.21, 0.2) * (1.0 + 1.5 * (1.0 - (-d.y * 5.0).clamp(0.0, 1.0)));
        }
        c
    })
}

pub fn gen_moonlit(l: &Lighting) -> EnvMap {
    gen_proc(l, |d, sun| {
        let t = d.y.max(0.0);
        let mut c = Vec3::new(0.05, 0.08, 0.2).lerp(Vec3::new(0.012, 0.02, 0.07), smooth01(0.0, 0.8, t));
        c += Vec3::new(0.12, 0.2, 0.38) * (1.0 - smooth01(0.0, 0.3, t));
        c += Vec3::splat(stars(d, 0.985)) * smooth01(0.02, 0.3, t) * Vec3::new(0.8, 0.9, 1.0);
        let m = d.dot(sun).max(0.0);
        c += Vec3::new(0.7, 0.8, 1.0) * (m.powf(900.0) * 40.0 + m.powf(30.0) * 0.5 + m.powf(4.0) * 0.04);
        let cl = (fbm3(d * 3.0 + Vec3::new(3.0, 0.0, 1.0), 4) - 0.55).max(0.0) * 3.0;
        c += Vec3::new(0.08, 0.1, 0.16) * cl * smooth01(0.0, 0.4, t);
        if d.y < 0.0 {
            c = Vec3::new(0.02, 0.03, 0.06) + Vec3::new(0.06, 0.09, 0.16) * (1.0 - (-d.y * 6.0).clamp(0.0, 1.0));
        }
        c
    })
}

pub fn gen_nebula(l: &Lighting) -> EnvMap {
    gen_proc(l, |d, sun| {
        let n1 = fbm3(d * 2.2, 5);
        let n2 = fbm3(d * 3.7 + Vec3::new(5.0, 1.0, 9.0), 5);
        let n3 = fbm3(d * 1.3 + Vec3::new(2.0, 8.0, 4.0), 4);
        let mut c = Vec3::new(0.004, 0.004, 0.012);
        c += Vec3::new(1.0, 0.2, 0.5) * (n1 - 0.4).max(0.0).powf(1.5) * 3.2;
        c += Vec3::new(0.1, 0.5, 1.0) * (n2 - 0.42).max(0.0).powf(1.5) * 3.0;
        c += Vec3::new(1.0, 0.6, 0.15) * (n3 * n1 - 0.3).max(0.0) * 2.0;
        c += Vec3::splat(stars(d, 0.972)) * Vec3::new(1.0, 0.92, 0.85);
        let g = d.dot(sun).max(0.0);
        c += Vec3::new(1.0, 0.9, 0.8) * g.powf(600.0) * 15.0;
        c
    })
}

/// dark cinema stage: big warm key softbox, cool rim strips behind, faint floor bounce
pub fn gen_cinema(l: &Lighting) -> EnvMap {
    gen_proc(l, |d, sun| {
        let mut c = Vec3::new(0.012, 0.016, 0.024) * (0.6 + 0.8 * d.y.max(0.0));
        let bx = |dir: Vec3, ang: f32, soft: f32| -> f32 { smooth01(ang.cos() - soft, ang.cos(), d.dot(dir.normalize())) };
        c += Vec3::new(1.0, 0.82, 0.62) * 1.8 * bx(sun, 0.2, 0.1);
        c += Vec3::new(0.25, 0.55, 1.0) * 6.0 * bx(Vec3::new(-sun.x, 0.35, -sun.z), 0.14, 0.1);
        c += Vec3::new(1.0, 0.25, 0.45) * 2.5 * bx(Vec3::new(sun.z, 0.1, -sun.x), 0.2, 0.15);
        c += Vec3::new(0.6, 0.7, 0.9) * 0.5 * bx(Vec3::new(0.0, 1.0, 0.0), 0.5, 0.4);
        if d.y < 0.0 {
            c = Vec3::new(0.01, 0.012, 0.016) + Vec3::new(0.05, 0.035, 0.03) * (1.0 - (-d.y * 5.0).clamp(0.0, 1.0));
        }
        c
    })
}

pub fn load_hdri(path: &str) -> Result<EnvMap, String> {
    let img = image::open(path).map_err(|e| format!("{e}"))?;
    let mut rgb = img.into_rgb32f();
    // keep GPU memory reasonable
    while rgb.width() > 4096 {
        let (nw, nh) = (rgb.width() / 2, rgb.height() / 2);
        rgb = image::imageops::resize(&rgb, nw, nh, image::imageops::FilterType::Triangle);
    }
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    let px = rgb.pixels().map(|p| [p[0], p[1], p[2]]).collect();
    Ok(EnvMap { w, h, px })
}

// ---------------------------------------------------------------------------
//  mips, SH, sun extraction
// ---------------------------------------------------------------------------
fn downsample(m: &EnvMap) -> EnvMap {
    let (nw, nh) = ((m.w / 2).max(1), (m.h / 2).max(1));
    let mut px = vec![[0.0; 3]; nw * nh];
    for y in 0..nh {
        for x in 0..nw {
            let mut acc = [0.0f32; 3];
            for dy in 0..2 {
                for dx in 0..2 {
                    let sx = (x * 2 + dx).min(m.w - 1);
                    let sy = (y * 2 + dy).min(m.h - 1);
                    let p = m.px[sy * m.w + sx];
                    for k in 0..3 {
                        acc[k] += p[k] * 0.25;
                    }
                }
            }
            px[y * nw + x] = acc;
        }
    }
    EnvMap { w: nw, h: nh, px }
}

fn compute_sh(m: &EnvMap) -> [[f32; 4]; 9] {
    // use a small version for speed
    let mut s = m.clone();
    while s.w > 128 {
        s = downsample(&s);
    }
    let mut c = [[0.0f64; 3]; 9];
    for y in 0..s.h {
        let v = (y as f32 + 0.5) / s.h as f32;
        let theta = v * PI;
        let dom = (theta.sin() * (PI / s.h as f32) * (2.0 * PI / s.w as f32)) as f64;
        for x in 0..s.w {
            let d = dir_from_uv((x as f32 + 0.5) / s.w as f32, v);
            let p = s.px[y * s.w + x];
            let (dx, dy, dz) = (d.x as f64, d.y as f64, d.z as f64);
            let basis = [
                0.282095,
                0.488603 * dy,
                0.488603 * dz,
                0.488603 * dx,
                1.092548 * dx * dy,
                1.092548 * dy * dz,
                0.315392 * (3.0 * dz * dz - 1.0),
                1.092548 * dx * dz,
                0.546274 * (dx * dx - dy * dy),
            ];
            for i in 0..9 {
                for k in 0..3 {
                    c[i][k] += p[k] as f64 * basis[i] * dom;
                }
            }
        }
    }
    // cosine lobe convolution / pi
    let band = [1.0, 2.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0, 0.25, 0.25, 0.25, 0.25, 0.25];
    let mut out = [[0.0f32; 4]; 9];
    for i in 0..9 {
        for k in 0..3 {
            out[i][k] = (c[i][k] * band[i]) as f32;
        }
    }
    out
}

fn estimate_sun(m: &EnvMap) -> Option<SunEstimate> {
    let mut s = m.clone();
    while s.w > 256 {
        s = downsample(&s);
    }
    let lum = |p: [f32; 3]| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    let (mut best, mut bi) = (0.0f32, 0usize);
    for (i, p) in s.px.iter().enumerate() {
        let y = i / s.w;
        let th = (y as f32 + 0.5) / s.h as f32 * PI;
        let l = lum(*p) * th.sin().max(0.05);
        if l > best {
            best = l;
            bi = i;
        }
    }
    if best <= 0.0 {
        return None;
    }
    let thresh = lum(s.px[bi]) * 0.5;
    let (mut esum, mut dsum, mut csum) = (0.0f32, Vec3::ZERO, Vec3::ZERO);
    for y in 0..s.h {
        let th = (y as f32 + 0.5) / s.h as f32 * PI;
        let dom = th.sin() * (PI / s.h as f32) * (2.0 * PI / s.w as f32);
        for x in 0..s.w {
            let p = s.px[y * s.w + x];
            let l = lum(p);
            if l >= thresh {
                let d = dir_from_uv((x as f32 + 0.5) / s.w as f32, (y as f32 + 0.5) / s.h as f32);
                esum += l * dom;
                dsum += d * l * dom;
                csum += Vec3::from(p) * dom;
            }
        }
    }
    if esum <= 0.0 {
        return None;
    }
    let dir = dsum.normalize_or_zero();
    let col = csum / csum.max_element().max(1e-6);
    Some(SunEstimate { dir, color: col.to_array(), intensity: esum / PI })
}

pub fn pack(m: &EnvMap, tint: [f32; 3], sun: Option<SunEstimate>) -> EnvData {
    let sh = compute_sh(m);
    let mut levels = Vec::new();
    let mut cur = m.clone();
    loop {
        let mut bits = Vec::with_capacity(cur.w * cur.h * 4);
        for p in &cur.px {
            bits.push(f16::from_f32(p[0].min(60000.0)).to_bits());
            bits.push(f16::from_f32(p[1].min(60000.0)).to_bits());
            bits.push(f16::from_f32(p[2].min(60000.0)).to_bits());
            bits.push(f16::from_f32(1.0).to_bits());
        }
        levels.push((cur.w as u32, cur.h as u32, bits));
        if cur.w <= 8 || cur.h <= 4 {
            break;
        }
        cur = downsample(&cur);
    }
    let mip_count = levels.len() as f32;
    EnvData { levels, info: EnvInfo { sh, mip_count, sun_tint: tint }, sun }
}

pub fn build_for(l: &Lighting, cache: &mut Option<(String, EnvMap)>) -> Result<EnvData, String> {
    match l.sky {
        SkyKind::Physical => {
            let (m, tint) = gen_physical(l);
            Ok(pack(&m, tint, None))
        }
        SkyKind::Studio => Ok(pack(&gen_studio(l), [1.0; 3], None)),
        SkyKind::Neon => Ok(pack(&gen_neon(l), [1.0; 3], None)),
        SkyKind::Sunset => Ok(pack(&gen_sunset(l), [1.0; 3], None)),
        SkyKind::Overcast => Ok(pack(&gen_overcast(l), [1.0; 3], None)),
        SkyKind::Moonlit => Ok(pack(&gen_moonlit(l), [1.0; 3], None)),
        SkyKind::Nebula => Ok(pack(&gen_nebula(l), [1.0; 3], None)),
        SkyKind::Cinema => Ok(pack(&gen_cinema(l), [1.0; 3], None)),
        SkyKind::Hdri => {
            if l.hdri_path.is_empty() {
                return Ok(pack(&gen_studio(l), [1.0; 3], None));
            }
            let fresh = match cache {
                Some((p, _)) => p != &l.hdri_path,
                None => true,
            };
            if fresh {
                let m = load_hdri(&l.hdri_path)?;
                *cache = Some((l.hdri_path.clone(), m));
            }
            let raw = &cache.as_ref().unwrap().1;
            let sun = if l.sun_from_sky { estimate_sun(raw) } else { None };
            let mut m = raw.clone();
            for p in m.px.iter_mut() {
                for k in 0..3 {
                    p[k] = p[k].min(l.hdri_clamp);
                }
            }
            Ok(pack(&m, [1.0; 3], sun))
        }
    }
}
