//! Runtime for the Rust version of fractal.wgsl that build.rs writes: vector helpers and texture lookups.
#![allow(unused, non_snake_case, clippy::all)]

use glam::*;

pub trait Vf: Copy {
    fn vmap(self, f: impl Fn(f64) -> f64) -> Self;
    fn vzip(self, o: Self, f: impl Fn(f64, f64) -> f64) -> Self;
}
impl Vf for f64 {
    #[inline(always)]
    fn vmap(self, f: impl Fn(f64) -> f64) -> f64 { f(self) }
    #[inline(always)]
    fn vzip(self, o: f64, f: impl Fn(f64, f64) -> f64) -> f64 { f(self, o) }
}
macro_rules! vf {
    ($t:ident, $($c:ident)+) => {
        impl Vf for $t {
            #[inline(always)]
            fn vmap(self, f: impl Fn(f64) -> f64) -> $t { $t::new($(f(self.$c)),+) }
            #[inline(always)]
            fn vzip(self, o: $t, f: impl Fn(f64, f64) -> f64) -> $t { $t::new($(f(self.$c, o.$c)),+) }
        }
    };
}
vf!(DVec2, x y);
vf!(DVec3, x y z);
vf!(DVec4, x y z w);

#[inline(always)]
fn powr(a: f64, b: f64) -> f64 {
    if b == 2.0 { a * a } else { a.powf(b) }
}
#[inline(always)]
fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).max(0.0).min(1.0);
    t * t * (3.0 - 2.0 * t)
}
#[inline(always)]
pub fn reflect(i: DVec3, n: DVec3) -> DVec3 { i - n * (2.0 * n.dot(i)) }
#[inline(always)]
pub fn refract(i: DVec3, n: DVec3, eta: f64) -> DVec3 {
    let c = n.dot(i);
    let k = 1.0 - eta * eta * (1.0 - c * c);
    if k < 0.0 { DVec3::ZERO } else { i * eta - n * (eta * c + k.sqrt()) }
}

/// bilinear + mip texture, wrapping horizontally like the GPU sampler
pub struct Tex {
    pub levels: Vec<(usize, usize, Vec<[f32; 3]>)>,
}
impl Tex {
    fn level(&self, l: usize, uv: DVec2) -> DVec3 {
        let (w, h, px) = &self.levels[l];
        let x = uv.x * *w as f64 - 0.5;
        let y = uv.y * *h as f64 - 0.5;
        let (fx, fy) = (x - x.floor(), y - y.floor());
        let at = |i: i64, j: i64| {
            let p = px[(j.clamp(0, *h as i64 - 1) as usize) * w + i.rem_euclid(*w as i64) as usize];
            DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64)
        };
        let (i, j) = (x.floor() as i64, y.floor() as i64);
        at(i, j).lerp(at(i + 1, j), fx).lerp(at(i, j + 1).lerp(at(i + 1, j + 1), fx), fy)
    }
    pub fn sample(&self, uv: DVec2, lod: f64) -> DVec4 {
        let l = lod.clamp(0.0, (self.levels.len() - 1) as f64);
        let a = l.floor() as usize;
        let f = l - a as f64;
        let mut c = self.level(a, uv);
        if f > 1e-6 { c = c.lerp(self.level(a + 1, uv), f); }
        c.extend(1.0)
    }
}
pub struct Textures {
    pub env_tex: Tex,
    pub matcap_tex: Tex,
}

include!(concat!(env!("OUT_DIR"), "/shader_cpu.rs"));
