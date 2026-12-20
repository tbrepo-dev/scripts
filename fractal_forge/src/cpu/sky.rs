//! Importance sampling of the sky picture (PBRT 4th ed. 12.5), with MIS compensation: directions darker than the
//! average are left to the surface sampling, which handles them better.

use super::shader::{env_sample, Ctx, U};
use glam::DVec3;
use std::f64::consts::{PI, TAU};

pub struct Sky {
    w: usize,
    h: usize,
    pub lod: f64,
    /// running sums along each row, then down the rows
    cond: Vec<f64>,
    marg: Vec<f64>,
    val: Vec<f64>,
    total: f64,
    /// mean colour of the whole sky
    pub average: DVec3,
    rot: (f64, f64),
}

/// sky light from direction d, without the sun painted into it (the sun is a light of its own)
pub fn sky_light(c: &mut Ctx, d: DVec3, lod: f64) -> DVec3 {
    let le = env_sample(c, d, lod);
    let near_sun = c.u.sun_dir.w > 0.0 && d.dot(c.u.sun_dir.truncate()) > 0.985;
    if near_sun { le.min(DVec3::splat(if c.u.sky.x < 0.5 { 1.0 } else { 4.0 })) } else { le }
}

impl Sky {
    pub fn new(u: &U, tex: &super::shader::Textures) -> Sky {
        let lv = tex.env_tex.levels.iter().position(|l| l.0 <= 1024).unwrap_or(tex.env_tex.levels.len() - 1);
        let (w, h) = (tex.env_tex.levels[lv].0, tex.env_tex.levels[lv].1);
        let mut s = Sky { w, h, lod: lv as f64, cond: vec![], marg: vec![], val: vec![], total: 0.0, average: DVec3::ZERO, rot: (u.sky.z.cos(), u.sky.z.sin()) };
        let mut c = Ctx::new(u, tex);
        let mut l: Vec<f64> = (0..w * h).map(|i| super::bsdf::lum(sky_light(&mut c, s.dir((i % w) as f64 + 0.5, (i / w) as f64 + 0.5), lv as f64))).collect();
        let sin = |i: usize| (PI * ((i / w) as f64 + 0.5) / h as f64).sin();
        let area: f64 = (0..w * h).map(sin).sum();
        s.average = (0..w * h).map(|i| sky_light(&mut c, s.dir((i % w) as f64 + 0.5, (i / w) as f64 + 0.5), lv as f64) * sin(i)).sum::<DVec3>() / area;
        let avg = l.iter().enumerate().map(|(i, v)| v * sin(i)).sum::<f64>() / area;
        let cut: Vec<f64> = l.iter().map(|v| (v - avg).max(0.0)).collect();
        if cut.iter().sum::<f64>() > 1e-3 * l.iter().sum::<f64>() { l = cut; }
        for y in 0..h {
            let mut a = 0.0;
            for x in 0..w {
                a += l[y * w + x] * sin(y * w);
                s.cond.push(a);
            }
            s.total += a;
            s.marg.push(s.total);
        }
        s.val = l;
        s
    }
    fn dir(&self, x: f64, y: f64) -> DVec3 {
        let (th, ph) = (PI * y / self.h as f64, TAU * (x / self.w as f64 - 0.5));
        let r = DVec3::new(th.sin() * ph.sin(), th.cos(), -th.sin() * ph.cos());
        let (c, s) = self.rot;
        DVec3::new(c * r.x - s * r.z, r.y, s * r.x + c * r.z)
    }
    /// density per solid angle with which `sample` picks d
    pub fn pdf(&self, d: DVec3) -> f64 {
        if self.total <= 0.0 { return 0.0; }
        let (c, s) = self.rot;
        let r = DVec3::new(c * d.x + s * d.z, d.y, -s * d.x + c * d.z);
        let x = ((r.x.atan2(-r.z) / TAU + 0.5) * self.w as f64) as usize;
        let y = (r.y.clamp(-1.0, 1.0).acos() / PI * self.h as f64) as usize;
        self.density(x.min(self.w - 1), y.min(self.h - 1), (1.0 - r.y * r.y).max(0.0).sqrt())
    }
    fn density(&self, x: usize, y: usize, sin_theta: f64) -> f64 {
        let row = (PI * (y as f64 + 0.5) / self.h as f64).sin();
        self.val[y * self.w + x] * (self.w * self.h) as f64 / (self.total * TAU * PI) * row / sin_theta.max(1e-6)
    }
    pub fn sample(&self, u: (f64, f64)) -> Option<(DVec3, f64)> {
        if self.total <= 0.0 { return None; }
        let find = |a: &[f64], t: f64| {
            let i = a.partition_point(|&v| v <= t).min(a.len() - 1);
            let lo = if i == 0 { 0.0 } else { a[i - 1] };
            (i, ((t - lo) / (a[i] - lo).max(1e-300)).clamp(0.0, 0.999999))
        };
        let (y, fy) = find(&self.marg, u.0 * self.total);
        let row = &self.cond[y * self.w..(y + 1) * self.w];
        let (x, fx) = find(row, u.1 * row[self.w - 1]);
        let sin_theta = (PI * (y as f64 + fy) / self.h as f64).sin();
        Some((self.dir(x as f64 + fx, y as f64 + fy), self.density(x, y, sin_theta)))
    }
}
