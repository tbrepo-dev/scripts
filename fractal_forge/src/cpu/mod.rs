//! Monte Carlo path tracer on the CPU, in double precision. Follows PBRT 4th ed.: light and surface sampling joined
//! by multiple importance sampling (2.2.3, 13.4), importance-sampled sky (12.5), GGX surfaces and rough glass (9.6,
//! 9.7), Russian roulette (2.2.4), padded Sobol' points (8.7), filter importance sampling (8.8) and, like production
//! renderers, adaptive sampling: pixels stop once their noise is below a threshold.

mod bsdf;
mod sampler;
mod shader;
mod sky;

use crate::env::EnvData;
use crate::gpu::Uniforms;
use bsdf::{basis, lum, mis, sample_glass, Surf};
use glam::{DVec2, DVec3, DVec4};
use rayon::prelude::*;
use sampler::Sampler;
use shader::{Ctx, Tex, Textures, U};
use sky::{sky_light, Sky};
use std::f64::consts::{PI, TAU};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy)]
pub struct Settings {
    /// most samples a pixel can get
    pub samples: u32,
    /// stop a pixel when its noise is below this (0 = always take every sample)
    pub noise: f32,
    pub bounces: u32,
    /// brightest value a bounced path may bring back: stops single white dots
    pub max_ray: f32,
    /// light that fills closed rooms no sky reaches (0 = physically strict, sealed caves are black)
    pub fill: f32,
    /// 0 = all but two
    pub threads: usize,
    pub frame: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Settings { samples: 256, noise: 0.01, bounces: 4, max_ray: 20.0, fill: 0.0, threads: 0, frame: 0 }
    }
}

pub fn cores() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
}

/// Everything a frame needs, copied out of the app so the render can run on its own threads
pub struct Job {
    u: U,
    tex: Textures,
    sky: Sky,
    set: Settings,
    w: usize,
    h: usize,
    /// debugging: run the translated GPU path tracer instead, to tell lighting differences from precision ones
    reference: bool,
}

pub struct Progress<'a> {
    pub cancel: &'a AtomicBool,
    /// (picture so far, 0..1)
    pub pass: &'a (dyn Fn(Vec<[f32; 4]>, f32) + Sync),
}

struct Hit {
    p: DVec3,
    eps: f64,
    dist: f64,
}

struct Tracer<'a> {
    c: Ctx<'a>,
    j: &'a Job,
    /// footprint of a pixel at distance 1
    pix: f64,
    sun: DVec3,
    sun_cos: f64,
    sun_e: DVec3,
    lights: usize,
    fill: DVec3,
}

const FLOOR: f64 = 1e-9;

impl<'a> Tracer<'a> {
    fn new(j: &'a Job) -> Self {
        let u = &j.u;
        Tracer {
            c: Ctx::new(u, &j.tex),
            j,
            pix: 2.0 * u.cam_pos.w / u.view.y,
            sun: u.sun_dir.truncate().normalize(),
            sun_cos: u.ex[5].z.max(0.01).cos(),
            sun_e: u.sun_col.truncate() * u.sun_dir.w * PI,
            lights: (u.ex[48].x + 0.5) as usize,
            fill: j.sky.average * j.set.fill as f64,
        }
    }
    fn scene(&mut self, p: DVec3) -> f64 {
        shader::scene(&mut self.c, p)
    }

    /// First surface along the ray. `travelled` = path length so far (sets how fine a detail is resolved).
    /// Ok(None) = flew out of the scene, Err = lost in a crevice
    fn march(&mut self, o: DVec3, d: DVec3, travelled: f64, first: bool, glow: &mut f64) -> Result<Option<Hit>, ()> {
        let u = &self.j.u;
        let m = u.march;
        let gfall = u.glow_col.w.max(0.5);
        let want_glow = first && u.shade2.y > 0.0;
        let fine = if first { m.y } else { m.y * 0.25 };
        let limit = if first { (m.x as u32 * 4).max(4000) } else { (m.x as u32).max(400) };
        let mut t = 0.0;
        for i in 0..limit {
            let p = o + d * t;
            let s = self.scene(p);
            let e = (self.pix * (travelled + t) * fine).max(FLOOR);
            if want_glow && i < m.x as u32 {
                *glow += (-s / (t.max(1e-4) * self.pix * gfall)).exp() * 0.02;
            }
            if s < e {
                return Ok(Some(Hit { p, eps: e, dist: t }));
            }
            // cautious distance estimates would otherwise use up every step in open air
            t += (s * m.w).max(if !first && i > 90 { t * 0.02 } else { 0.0 });
            if t > m.z {
                return Ok(None);
            }
        }
        Err(())
    }

    /// is the straight line from o free for `tmax`?
    fn visible(&mut self, o: DVec3, d: DVec3, eps: f64, tmax: f64) -> bool {
        if self.j.u.shade3.z < 0.5 {
            return true;
        }
        let mult = self.j.u.march.w;
        let mut t = eps * 2.0;
        for i in 0..600 {
            let s = self.scene(o + d * t);
            if s < eps * 0.5 {
                return false;
            }
            t += (s * mult).max(eps * 0.5).max(if i > 90 { t * 0.02 } else { 0.0 });
            if t > tmax {
                return true;
            }
        }
        false
    }

    fn normal(&mut self, p: DVec3, eps: f64, d: DVec3, u: (f64, f64)) -> DVec3 {
        let mut size = eps * 0.7;
        let (mut x, mut y, mut z) = (DVec3::X, DVec3::Y, DVec3::Z);
        let px = self.j.u.ex[51].z;
        if px > 1.0 {
            // 'de-crumple': a randomly turned, wider stencil that the samples average
            let c = u.0 * 2.0 - 1.0;
            let r = (1.0 - c * c).max(0.0).sqrt();
            z = DVec3::new(r * (TAU * u.1).cos(), r * (TAU * u.1).sin(), c);
            (x, y) = basis(z);
            size *= 1.0 + (px - 1.0) * (0.35 + 0.65 * (u.0 * 5.71 + u.1 * 3.17).fract());
        }
        let mut n = DVec3::ZERO;
        for k in [x - y - z, -x - y + z, -x + y - z, x + y + z] {
            n += k * self.scene(p + k * size);
        }
        let n = n.normalize_or(-d);
        if n.dot(d) > 0.0 { -n } else { n }
    }

    /// light arriving from outside along d after a bounce. pb = density of that bounce; nee = chance with which each
    /// light was also sampled directly (None after a mirror-like bounce)
    fn escaped(&mut self, d: DVec3, pb: f64, nee: Option<f64>, sharp: bool) -> DVec3 {
        let mut le = sky_light(&mut self.c, d, if sharp { 0.0 } else { self.j.sky.lod });
        if let Some(q) = nee {
            le *= mis(pb, self.j.sky.pdf(d) * q);
        }
        if d.dot(self.sun) > self.sun_cos {
            let ps = 1.0 / (TAU * (1.0 - self.sun_cos));
            le += self.sun_e * ps * nee.map_or(1.0, |q| mis(pb, ps * q));
        }
        le
    }

    /// light that reaches the point straight from one light: 0 sun, 1 sky, 2.. dropped lights
    fn direct(&mut self, s: &Surf, p: DVec3, eps: f64, light: usize, u: (f64, f64), q: f64, last: bool) -> DVec3 {
        let (l, li, tmax, pdf);
        match light {
            0 => {
                if self.sun_e.max_element() <= 0.0 {
                    return DVec3::ZERO;
                }
                let (x, y) = basis(self.sun);
                let c = 1.0 - u.0 * (1.0 - self.sun_cos);
                let r = (1.0 - c * c).max(0.0).sqrt();
                l = self.sun * c + (x * (TAU * u.1).cos() + y * (TAU * u.1).sin()) * r;
                pdf = 1.0 / (TAU * (1.0 - self.sun_cos));
                li = self.sun_e * pdf;
                tmax = self.j.u.tm.y;
            }
            1 => {
                let Some((d, pd)) = self.j.sky.sample(u) else { return DVec3::ZERO };
                if pd <= 0.0 {
                    return DVec3::ZERO;
                }
                l = d;
                pdf = pd;
                li = sky_light(&mut self.c, d, self.j.sky.lod);
                tmax = self.j.u.march.z;
            }
            k => {
                let e = |i: usize| self.j.u.ex[20 + 4 * (k - 1) + i];
                let (lp, lc, dir, inner) = (e(0), e(1), e(2), e(3).x);
                let c = u.0 * 2.0 - 1.0;
                let r = (1.0 - c * c).max(0.0).sqrt();
                let dv = lp.truncate() + DVec3::new(r * (TAU * u.1).cos(), r * (TAU * u.1).sin(), c) * (lp.w * 0.08) - p;
                let dl = dv.length().max(1e-9);
                l = dv / dl;
                let mut att = 1.0 / (1.0 + dl * dl / (lp.w * lp.w));
                if lc.w > 0.5 {
                    let t = ((-l.dot(dir.truncate()) - dir.w) / (inner - dir.w).max(1e-4)).clamp(0.0, 1.0);
                    att *= t * t * (3.0 - 2.0 * t);
                }
                li = lc.truncate() * att * PI;
                pdf = 0.0; // a bounce ray cannot meet it: no MIS
                tmax = dl;
            }
        }
        let (f, pb) = s.eval(l);
        let mut c = f * li;
        if pdf > 0.0 {
            c *= (if last { 1.0 } else { mis(pdf * q, pb) }) / pdf;
        }
        // a black contribution needs no shadow ray
        if !(c.max_element() > 0.0) || !self.visible(p + s.n * eps * 8.0, l, eps, tmax) {
            return DVec3::ZERO;
        }
        c
    }

    /// through the inside of glass: distance to the far side
    fn inside(&mut self, o: DVec3, d: DVec3, eps: f64) -> Option<f64> {
        let lim = eps * 2.0;
        let (mut a, mut s) = (0.0f64, eps * 2.0);
        for _ in 0..400 {
            let t = a + s;
            let v = self.scene(o + d * t);
            if v >= lim {
                let (mut lo, mut hi) = (a, t);
                for _ in 0..24 {
                    let m = 0.5 * (lo + hi);
                    if self.scene(o + d * m) >= lim { hi = m } else { lo = m }
                }
                return Some(hi);
            }
            a = t;
            // signed estimates allow big safe steps; for the others the step grows slowly
            s = (s * 1.06).max(-v * 0.9);
            if a > self.j.u.march.z {
                return None;
            }
        }
        None
    }

    fn pixel(&mut self, x: usize, y: usize, index: u32) -> Option<DVec4> {
        let j = self.j;
        let u = &j.u;
        let mut s = Sampler::new(x as u32, y as u32, j.set.frame, index);
        // a narrow Gaussian sampled directly, so every sample counts the same
        let (a, b) = s.two();
        let r = 0.4 * (-2.0 * (1.0 - a * 0.95).ln()).sqrt();
        let px = DVec2::new(x as f64 + 0.5 + r * (TAU * b).cos(), y as f64 + 0.5 + r * (TAU * b).sin());
        let ndc = DVec2::new(px.x / u.view.x * 2.0 - 1.0, 1.0 - px.y / u.view.y * 2.0);
        let (right, up, fwd) = (u.cam_right.truncate(), u.cam_up.truncate(), u.cam_fwd.truncate());
        let tf = u.cam_pos.w;
        let mut d = (fwd + right * (ndc.x * u.view.x / u.view.y * tf) + up * (ndc.y * tf)).normalize();
        let mut o = u.cam_pos.truncate();
        let lens = s.two();
        if u.dof.y > 0.0 {
            let f = o + d * (u.dof.x / d.dot(fwd).max(1e-3));
            let r = lens.0.sqrt() * u.dof.y;
            o += right * (r * (TAU * lens.1).cos()) + up * (r * (TAU * lens.1).sin());
            d = (f - o).normalize();
        }
        let g = s.two();
        self.c.g_seed = DVec2::new(g.0, g.1);
        self.c.g_rng = sampler::hash(((x as u64) << 40) ^ ((y as u64) << 16) ^ index as u64);
        let (c, al) = if u.ex[0].x > 0.5 && u.ex[0].x < 1.5 {
            // matcaps are a painted look without light: same picture as the GPU
            let r = shader::radiance(&mut self.c, o, d);
            (r.c, r.a)
        } else if j.reference {
            let r = shader::path_trace(&mut self.c, o, d);
            (r.c, r.a)
        } else {
            self.path(o, d, &mut s)
        };
        if !c.is_finite() {
            return None;
        }
        let c = c.max(DVec3::ZERO).min(DVec3::splat(60.0));
        Some((if u.dof.z > 0.5 { c * al } else { c }).extend(al))
    }

    fn path(&mut self, ro: DVec3, rd: DVec3, s: &mut Sampler) -> (DVec3, f64) {
        let j = self.j;
        let u = &j.u;
        let set = j.set;
        let glass = u.ex[0].x > 1.5;
        let max_b = if glass { set.bounces.max(1) + 12 } else { set.bounces };
        let (mut o, mut d) = (ro, rd);
        let mut thr = DVec3::ONE;
        let mut sum = DVec3::ZERO;
        let (mut travelled, mut glow) = (0.0, 0.0);
        let mut first: Option<(DVec3, f64)> = None;
        let (mut pb, mut nee) = (0.0, None);
        let mut sharp = true;
        let mut blurred = false;
        let mut within = false;
        let mut eta2 = 1.0;
        // light brought back by a bounce, held below the limit without changing its colour
        let lim = set.max_ray as f64;
        let cap = |c: DVec3, b: u32| {
            let m = c.max_element();
            if b > 0 && m > lim { c * (lim / m) } else { c }
        };

        for b in 0..=max_b {
            s.bounce(b);
            let hit = if within {
                match self.inside(o, d, (self.pix * travelled * u.march.y).max(FLOOR)) {
                    Some(t) => {
                        let tint = u.ex[3].truncate().max(DVec3::splat(0.002));
                        thr *= (tint.map(f64::ln) * (u.ex[2].y * t * 4.0)).map(f64::exp);
                        Hit { p: o + d * t, eps: (self.pix * (travelled + t) * u.march.y).max(FLOOR), dist: t }
                    }
                    None => break,
                }
            } else {
                match self.march(o, d, travelled, b == 0, &mut glow) {
                    Ok(Some(h)) => h,
                    _ if b == 0 => return self.miss(ro, rd, glow),
                    Ok(None) => {
                        let le = self.escaped(d, pb, nee, sharp);
                        sum += cap(thr * le, b);
                        break;
                    }
                    Err(()) => {
                        // wandering deep in a cave: no light of its own, but the fill light reaches it
                        if b == 1 && nee.is_some() { sum += thr * self.fill; }
                        break;
                    }
                }
            };
            // fill light: what a bounce ray meets further away counts as faintly lit, close things as dark. That is
            // ambient occlusion made of real rays, so corners and contacts keep their shape
            if b == 1 && nee.is_some() {
                let far = 1.0 - (-hit.dist / (travelled * 0.08).max(1e-9)).exp();
                sum += thr * self.fill * far;
            }
            travelled += hit.dist;
            let (mut p, eps) = (hit.p, hit.eps);
            if first.is_none() {
                first = Some((p, travelled));
            }

            let turn = s.two();
            let mut ng = self.normal(p, eps, d, turn);
            let v = -d;
            if glass {
                if u.ex[9].w > 0.0 || u.ex[14].w > 0.0 {
                    // surface relief, seen from this side
                    let m = shader::eval_material(&mut self.c, p, ng, 0.0, eps, eps, u.shade1.w, true, false, false, 0.0);
                    if m.n.dot(v) > 0.02 { ng = m.n; }
                }
                let ior = u.ex[2].x.max(1.01);
                let (pick, q) = (s.one(), s.two());
                let rough = u.shade1.x.clamp(0.0, 1.0);
                let eta = if within { 1.0 / ior } else { ior };
                let Some((l, w, through)) = sample_glass(ng, v, rough * rough, eta, pick, q) else { break };
                if b == 0 {
                    let rim = (1.0 - ng.dot(v).max(0.0)).clamp(0.0, 1.0).powf(u.ex[5].x.max(0.1));
                    sum += u.ex[4].truncate() * (u.ex[4].w * rim);
                }
                thr *= w;
                if through {
                    within = !within;
                    eta2 *= eta * eta;
                }
                // start on the side the ray continues on
                o = p + ng * (if through { -eps * 4.0 } else { eps * 4.0 });
                d = l;
                pb = 0.0;
                nee = None;
                sharp = rough < 0.2;
            } else {
                // the material: same code as the GPU. Curvature first (worn edges), then the orbit trap of the point
                let masks = u.ex[9].x > 0.0 || u.ex[9].y > 0.0;
                let cur = if masks { shader::curvature(&mut self.c, p, ng, (self.pix * travelled * u.ex[10].x).max(eps)) } else { 0.0 };
                self.c.g_expo = 0.5;
                if (u.color1.x + 0.5) as i32 == 7 {
                    let se = eps * u.ex[51].z.max(8.0) * 4.0 * (0.5 + turn.0);
                    let h0 = (eps * 4.0).max(se * 0.04);
                    let cal = (self.scene(p + ng * h0) / h0).clamp(0.1, 1.0);
                    self.c.g_expo = (self.scene(p + ng * se) / (se * cal)).clamp(0.0, 1.0);
                }
                let mut pc = p;
                if u.ex[52].x > 0.0 && b == 0 {
                    let (x, y) = basis(ng);
                    pc += (x * (TAU * turn.0).cos() + y * (TAU * turn.0).sin()) * (eps * u.ex[52].x * turn.1.sqrt());
                }
                self.scene(pc);
                let m = shader::eval_material(&mut self.c, p, ng, 0.0, eps, eps, u.shade1.w, true, false, false, cur);
                let mut n = m.n;
                if n.dot(v) < 0.02 {
                    n = (n + v * (0.02 - n.dot(v))).normalize();
                }
                let mut diff = m.alb.max(DVec3::ZERO) * (1.0 - m.metal);
                let mut f0 = DVec3::splat(0.08 * m.spec_k).lerp(m.alb, m.metal).clamp(DVec3::ZERO, DVec3::ONE);
                let mut a = (m.rough * m.rough).max(0.002);
                // after a blurry bounce sharp highlights can only be found by luck: soften them (PBRT 13.4.1)
                if blurred && a < 0.3 {
                    a = (2.0 * a).clamp(0.1, 0.3);
                }
                let mut vs = v;

                // subsurface scattering: half the paths dive in and come out nearby, spread by the diffusion profile
                let sss = u.ex[50].w.clamp(0.0, 1.0) * (1.0 - m.metal);
                if sss > 0.0 {
                    let (pick, q) = (s.one(), s.two());
                    if pick < 0.5 {
                        // Burley's normalized profile: 1/4 exp(-r/w), 3/4 exp(-r/3w)
                        let w = u.ex[51].x / 3.0;
                        let e = q.0.min(0.9999);
                        let r = if e < 0.25 { -w * (1.0 - e * 4.0).ln() } else { -3.0 * w * (1.0 - (e - 0.25) / 0.75).ln() };
                        let (x, y) = basis(ng);
                        let reach = r.max(eps * 4.0) + w;
                        let from = p + (x * (TAU * q.1).cos() + y * (TAU * q.1).sin()) * r + ng * reach;
                        // look straight down for the surface next to the entry point
                        let mut t = 0.0;
                        let mut out = None;
                        for _ in 0..200 {
                            let z = from - ng * t;
                            let h = self.scene(z);
                            if h < eps {
                                if t > 0.0 {
                                    out = Some(z);
                                }
                                break;
                            }
                            t += h * u.march.w;
                            if t > reach * 2.0 {
                                break;
                            }
                        }
                        let tint = u.ex[50].truncate() * DVec3::ONE.lerp(m.alb.max(DVec3::ZERO).map(f64::sqrt), 0.5);
                        if let Some(z) = out {
                            ng = self.normal(z, eps, -ng, turn);
                            p = z;
                            n = ng;
                        }
                        vs = n;
                        thr *= 2.0 * sss;
                        diff = tint.clamp(DVec3::ZERO, DVec3::ONE);
                        f0 = DVec3::ZERO;
                    } else {
                        thr *= 2.0;
                        diff *= 1.0 - sss;
                    }
                }

                let sf = Surf::new(n, vs, diff, f0, a);
                let last = b >= max_b;
                let mut here = DVec3::ZERO;
                let count = 2 + self.lights;
                // every light at the visible surface; one of them, picked at random, after bounces
                let q = if b == 0 { 1.0 } else { 1.0 / count as f64 };
                if b == 0 {
                    for k in 0..count {
                        let r = s.two();
                        here += self.direct(&sf, p, eps, k, r, q, last);
                    }
                } else {
                    let k = ((s.one() * count as f64) as usize).min(count - 1);
                    let r = s.two();
                    here = self.direct(&sf, p, eps, k, r, q, last) / q;
                }
                let mut c = thr * here;
                if b == 0 {
                    let rim = (1.0 - n.dot(v).max(0.0)).clamp(0.0, 1.0).powf(u.ex[5].x.max(0.1));
                    let dark = 1.0 - u.ex[5].y * (1.0 - rim);
                    c = c * dark + u.ex[4].truncate() * (u.ex[4].w * rim);
                    thr *= dark;
                }
                sum += cap(c, b);
                if last {
                    break;
                }

                let pick = s.one();
                let l = sf.sample(pick, s.two());
                let (f, pdf) = sf.eval(l);
                if pdf <= 1e-9 || !(f.max_element() > 0.0) {
                    break;
                }
                thr *= f / pdf;
                o = p + n * eps * 8.0;
                d = l;
                pb = pdf;
                nee = Some(q);
                sharp = a < 0.04;
                blurred |= a > 0.1 || sf.is_diffuse(pick);
            }
            // Russian roulette: end weak paths early without darkening the average
            if b >= 2 {
                let k = (thr.max_element() * eta2).min(0.98);
                if s.one() >= k {
                    break;
                }
                thr /= k;
            }
        }

        // ---- things that sit between the eye and the surface, as on the GPU
        let mut col = sum;
        let (p, t) = first.unwrap_or((ro, 0.0));
        if u.vx[4].w > 0.0 {
            let q = DVec2::new(u.xr0.truncate().dot(p), u.xr1.truncate().dot(p)) / u.xr0.w;
            let f = (-q.length() / u.vx[2].w).exp();
            let warm = u.vx[4].truncate();
            col = col.lerp(col * warm * 1.6, f) + warm * (u.vx[4].w * f);
        }
        col = shader::fog_apply(&mut self.c, col, rd, t);
        if self.lights > 0 {
            col += shader::light_volumes(&mut self.c, ro, rd, t);
        }
        (col + u.glow_col.truncate() * glow * u.shade2.y, 1.0)
    }

    /// nothing in the way: the background
    fn miss(&mut self, ro: DVec3, rd: DVec3, glow: f64) -> (DVec3, f64) {
        let j = self.j;
        let u = &j.u;
        let mut bg = shader::background(&mut self.c, rd) * u.sky.w;
        if u.sky.w < 0.5 && u.dof.z < 0.5 {
            bg = u.fog_col.truncate();
        }
        if u.ex[7].x > 0.5 && shader::fog_active(&mut self.c) {
            let z = if (u.ex[6].x + 0.5) as i32 == 2 { u.ex[6].z } else { 3.0 / u.shade2.x.max(1e-3) };
            bg = shader::fog_apply_zd(&mut self.c, bg, rd, z);
        }
        if self.lights > 0 {
            bg += shader::light_volumes(&mut self.c, ro, rd, 1e4);
        }
        (bg + u.glow_col.truncate() * glow * u.shade2.y, if u.dof.z > 0.5 { 0.0 } else { 1.0 })
    }
}

/// running average of one pixel
#[derive(Clone, Copy)]
struct Px {
    c: DVec4,
    /// brightness as the eye sees it: mean and squared spread (Welford)
    m: f64,
    v: f64,
    n: u32,
    done: bool,
}

impl Job {
    /// `matcap` = sRGB RGBA bytes
    pub fn new(un: &Uniforms, env: &EnvData, matcap: &[u8], set: Settings) -> Job {
        let u = U::from_vec4s(bytemuck::cast_slice(bytemuck::bytes_of(un)));
        let levels = env
            .levels
            .iter()
            .map(|(w, h, b)| (*w as usize, *h as usize, b.chunks_exact(4).map(|p| [0, 1, 2].map(|k| half::f16::from_bits(p[k]).to_f32())).collect()))
            .collect();
        let lin = |b: u8| {
            let x = b as f32 / 255.0;
            if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
        };
        let side = ((matcap.len() / 4) as f64).sqrt() as usize;
        let mc = matcap.chunks_exact(4).map(|p| [lin(p[0]), lin(p[1]), lin(p[2])]).collect();
        let tex = Textures { env_tex: Tex { levels }, matcap_tex: Tex { levels: vec![(side, side, mc)] } };
        let sky = Sky::new(&u, &tex);
        let (w, h) = (u.view.x as usize, u.view.y as usize);
        Job { u, tex, sky, set, w, h, reference: std::env::var("FF_CPU_REF").is_ok() }
    }

    /// None = cancelled. Result is linear, premultiplied RGBA
    pub fn render(&self, pr: &Progress) -> Option<Vec<[f32; 4]>> {
        let threads = if self.set.threads == 0 { cores().saturating_sub(2).max(1) } else { self.set.threads };
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().ok()?;
        pool.install(|| self.run(pr))
    }

    fn run(&self, pr: &Progress) -> Option<Vec<[f32; 4]>> {
        const B: usize = 16;
        let (w, h, set) = (self.w, self.h, self.set);
        let mut px = vec![Px { c: DVec4::ZERO, m: 0.0, v: 0.0, n: 0, done: false }; w * h];
        let buckets: Vec<(usize, usize)> = (0..h).step_by(B).flat_map(|y| (0..w).step_by(B).map(move |x| (x, y))).collect();
        let expo = self.u.tone.x;
        let max = set.samples.max(1);
        let mut taken = 0;
        let mut step = 4;
        loop {
            let todo = step.min(max - taken);
            let out: Vec<Vec<(usize, Px)>> = buckets
                .par_iter()
                .map(|&(bx, by)| {
                    let mut tr = Tracer::new(self);
                    let mut v = Vec::new();
                    for y in by..(by + B).min(h) {
                        for x in bx..(bx + B).min(w) {
                            let mut p = px[y * w + x];
                            if p.done {
                                continue;
                            }
                            if pr.cancel.load(Ordering::Relaxed) {
                                return v;
                            }
                            for i in taken..taken + todo {
                                let Some(c) = tr.pixel(x, y, i) else { continue };
                                p.n += 1;
                                p.c += c;
                                let l = lum(c.truncate()) * expo;
                                let e = (l / (1.0 + l)).sqrt();
                                let k = e - p.m;
                                p.m += k / p.n as f64;
                                p.v += k * (e - p.m);
                            }
                            v.push((y * w + x, p));
                        }
                    }
                    v
                })
                .collect();
            if pr.cancel.load(Ordering::Relaxed) {
                return None;
            }
            for (i, p) in out.into_iter().flatten() {
                px[i] = p;
            }
            taken += todo;
            // ---- which pixels are clean? A pixel stops only when its neighbours are calm too: a lucky pixel next to
            // noisy ones has simply not met the hard light yet
            if set.noise > 0.0 && taken >= 16 {
                let err: Vec<f64> = px.iter().map(|p| if p.n < 2 { 1.0 } else { (p.v / (p.n - 1) as f64 / p.n as f64).sqrt() }).collect();
                let lim = set.noise as f64;
                let done: Vec<bool> = (0..w * h)
                    .into_par_iter()
                    .map(|i| {
                        let (x, y) = (i % w, i / w);
                        let (mut s, mut k) = (0.0, 0.0);
                        for b in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                            for a in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                                s += err[b * w + a].powi(2);
                                k += 1.0;
                            }
                        }
                        (s / k).sqrt().max(err[i]) < lim
                    })
                    .collect();
                // stopping is final: a pixel that skipped samples cannot rejoin the sequence
                for (p, d) in px.iter_mut().zip(done) {
                    p.done |= d;
                }
            }
            let img: Vec<[f32; 4]> = px.par_iter().map(|p| if p.n == 0 { [0.0, 0.0, 0.0, 1.0] } else { (p.c / p.n as f64).as_vec4().to_array() }).collect();
            let open = px.iter().filter(|p| !p.done).count();
            if taken >= max || open == 0 {
                if std::env::var("FF_MEAN").is_ok() {
                    eprintln!("cpu: {:.1} samples per pixel on average", px.iter().map(|p| p.n as f64).sum::<f64>() / px.len() as f64);
                }
                return Some(img);
            }
            let open = open as f32 / px.len() as f32;
            (pr.pass)(img, 1.0 - open * (1.0 - taken as f32 / max as f32));
            // doubling keeps the Sobol' points in complete, well spread blocks; small steps once it gets long
            step = taken.min(32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// the GPU path tracer's surface code, run here: it must not create light either
    #[test]
    fn gpu_surface_conserves_energy() {
        let u = U::from_vec4s(&[[0.0; 4]; 400]);
        let t = || Tex { levels: vec![(1, 1, vec![[0.0; 3]])] };
        let tex = Textures { env_tex: t(), matcap_tex: t() };
        let mut c = Ctx::new(&u, &tex);
        let mut bad = String::new();
        for a in [0.002, 0.02, 0.15, 0.5, 1.0] {
            for nv in [0.9, 0.5, 0.1, 0.01] {
                let (n, v) = (DVec3::Z, DVec3::new((1.0f64 - nv * nv).sqrt(), 0.0, nv));
                let own = Surf::new(n, v, DVec3::splat(0.7), DVec3::splat(0.04), a);
                let s = shader::Surf { n, v, diff: own.diff, f0: own.f0, a, ps: own.is_diffuse_chance() };
                let (mut e, mut top, mut f2) = (0.0, 0.0f64, 0.0);
                let k = 1 << 16;
                for i in 0..k {
                    c.g_rng = sampler::hash(i);
                    let l = shader::bsdf_sample(&mut c, s);
                    let f = shader::bsdf_eval(&mut c, s, l);
                    if f.w > 1e-6 {
                        e += f.x / f.w;
                        top = top.max(f.x / f.w);
                    }
                    let g = own.eval(l);
                    if g.1 > 0.0 { f2 += g.0.x / g.1; }
                }
                let (e, f2) = (e / k as f64, f2 / k as f64);
                println!("a {a} nv {nv}: {e:.4} (own {f2:.4}) top {top:.2}");
                if e > 1.01 { bad += &format!("a {a} nv {nv}: {e}; "); }
            }
        }
        assert!(bad.is_empty(), "{bad}");
    }

    fn frame(preset: usize, set: Settings, reference: bool, cancel: bool) -> Option<Vec<[f32; 4]>> {
        let mut sc = crate::scene::Scene::default();
        sc.apply_preset(&crate::scene::PRESETS[preset]);
        sc.shading.gi_bounces = set.bounces;
        let env = crate::env::build_for(&sc.light, &mut None).unwrap();
        let u = Uniforms::build(&sc, &env.info, 48, 28, [0.0; 2], 0, 0.0);
        let mut j = Job::new(&u, &env, &crate::matcap::generate(0), set);
        j.reference = reference;
        j.render(&Progress { cancel: &AtomicBool::new(cancel), pass: &|_, _| {} })
    }
    fn mean(v: &[[f32; 4]]) -> f32 { v.iter().map(|p| p[0] + p[1] + p[2]).sum::<f32>() / v.len() as f32 }

    /// both path tracers (this one and the GPU's, translated) must see the same light
    #[test]
    fn agrees_with_gpu_tracer() {
        let set = Settings { samples: 64, noise: 0.0, bounces: 3, ..Default::default() };
        for p in [0, 12, 15] {
            let (a, b) = (mean(&frame(p, set, false, false).unwrap()), mean(&frame(p, set, true, false).unwrap()));
            println!("preset {p}: {a:.4} vs {b:.4}");
            assert!((a / b - 1.0).abs() < 0.04, "preset {p}: {a} vs {b}");
        }
    }
    /// stopping clean pixels early must not shift the brightness
    #[test]
    fn noise_limit_keeps_brightness() {
        let full = Settings { samples: 256, noise: 0.0, bounces: 2, ..Default::default() };
        let a = mean(&frame(15, full, false, false).unwrap());
        let b = mean(&frame(15, Settings { noise: 0.02, ..full }, false, false).unwrap());
        assert!((a / b - 1.0).abs() < 0.01, "{a} vs {b}");
    }
    #[test]
    fn cancels() {
        assert!(frame(0, Settings::default(), false, true).is_none());
    }
}
