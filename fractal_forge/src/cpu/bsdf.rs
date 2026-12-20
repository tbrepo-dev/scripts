//! Surface scattering (PBRT 4th ed. ch. 9): diffuse + GGX, and rough glass. Directions point away from the surface.

use super::shader::{reflect, refract};
use glam::DVec3;
use std::f64::consts::{PI, TAU};

pub fn basis(n: DVec3) -> (DVec3, DVec3) {
    let s = if n.z >= 0.0 { 1.0 } else { -1.0 };
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    (DVec3::new(1.0 + s * n.x * n.x * a, s * b, -s * n.x), DVec3::new(b, s + n.y * n.y * a, -n.y))
}
pub fn lum(c: DVec3) -> f64 { c.dot(DVec3::new(0.2126, 0.7152, 0.0722)) }
/// power heuristic
pub fn mis(a: f64, b: f64) -> f64 { if a <= 0.0 { 0.0 } else { let r = b / a; 1.0 / (1.0 + r * r) } }

fn schlick(f0: DVec3, c: f64) -> DVec3 { f0 + (DVec3::ONE - f0) * (1.0 - c).clamp(0.0, 1.0).powi(5) }
fn ggx_d(nh: f64, a: f64) -> f64 {
    let a2 = a * a;
    let k = nh * nh * (a2 - 1.0) + 1.0;
    a2 / (PI * k * k).max(1e-30)
}
fn lambda(c: f64, a: f64) -> f64 {
    let c2 = (c * c).max(1e-12);
    0.5 * ((1.0 + a * a * (1.0 - c2) / c2).sqrt() - 1.0)
}
/// microfacet normal visible from v (Heitz 2018)
fn sample_vndf(n: DVec3, v: DVec3, a: f64, u: (f64, f64)) -> DVec3 {
    let (tx, ty) = basis(n);
    let vh = DVec3::new(a * v.dot(tx), a * v.dot(ty), v.dot(n).max(1e-6)).normalize();
    let l2 = vh.x * vh.x + vh.y * vh.y;
    let t1 = if l2 > 1e-12 { DVec3::new(-vh.y, vh.x, 0.0) / l2.sqrt() } else { DVec3::X };
    let t2 = vh.cross(t1);
    let (r, phi) = (u.0.sqrt(), TAU * u.1);
    let p1 = r * phi.cos();
    let s = 0.5 * (1.0 + vh.z);
    let p2 = (1.0 - s) * (1.0 - p1 * p1).max(0.0).sqrt() + s * r * phi.sin();
    let nh = t1 * p1 + t2 * p2 + vh * (1.0 - p1 * p1 - p2 * p2).max(0.0).sqrt();
    (tx * (a * nh.x) + ty * (a * nh.y) + n * nh.z.max(1e-9)).normalize()
}

/// diffuse base under a GGX coat / metal
#[derive(Clone, Copy)]
pub struct Surf {
    pub n: DVec3,
    pub v: DVec3,
    pub diff: DVec3,
    pub f0: DVec3,
    pub a: f64,
    ps: f64,
}
impl Surf {
    pub fn new(n: DVec3, v: DVec3, diff: DVec3, f0: DVec3, a: f64) -> Surf {
        let f = lum(schlick(f0, n.dot(v).max(0.0)));
        let d = lum(diff);
        let ps = if f <= 0.0 { 0.0 } else if d <= 0.0 { 1.0 } else { (f / (f + d)).clamp(0.1, 0.9) };
        Surf { n, v, diff, f0, a, ps }
    }
    /// (f * cos, pdf of `sample` picking l)
    pub fn eval(&self, l: DVec3) -> (DVec3, f64) {
        let nl = self.n.dot(l);
        if nl <= 0.0 { return (DVec3::ZERO, 0.0); }
        let nv = self.n.dot(self.v).max(1e-4);
        let diff = self.diff * (DVec3::ONE - schlick(self.f0, nv)) / PI;
        let (mut f, mut pdf) = (diff, (1.0 - self.ps) * nl / PI);
        if self.ps > 0.0 {
            let h = (self.v + l).normalize_or_zero();
            let d = ggx_d(self.n.dot(h).max(0.0), self.a);
            let lv = lambda(nv, self.a);
            f += schlick(self.f0, self.v.dot(h)) * (d / (1.0 + lv + lambda(nl, self.a)) / (4.0 * nv * nl));
            pdf += self.ps * d / ((1.0 + lv) * 4.0 * nv);
        }
        (f * nl, pdf)
    }
    #[cfg(test)]
    pub fn is_diffuse_chance(&self) -> f64 { self.ps }
    pub fn is_diffuse(&self, pick: f64) -> bool { pick >= self.ps }
    pub fn sample(&self, pick: f64, u: (f64, f64)) -> DVec3 {
        if pick < self.ps {
            return reflect(-self.v, sample_vndf(self.n, self.v, self.a, u));
        }
        let (tx, ty) = basis(self.n);
        let (r, phi) = (u.0.sqrt(), TAU * u.1);
        tx * (r * phi.cos()) + ty * (r * phi.sin()) + self.n * (1.0 - u.0).max(0.0).sqrt()
    }
}

/// exact Fresnel reflectance of a dielectric; `eta` = index on the far side / index on this side
pub fn fresnel(cos_i: f64, eta: f64) -> f64 {
    let c = cos_i.clamp(0.0, 1.0);
    let s2 = (1.0 - c * c) / (eta * eta);
    if s2 >= 1.0 { return 1.0; }
    let ct = (1.0 - s2).sqrt();
    let a = (eta * c - ct) / (eta * c + ct);
    let b = (c - eta * ct) / (c + eta * ct);
    0.5 * (a * a + b * b)
}
/// rough glass. n faces v. Returns (direction, weight = f cos / pdf, went through)
pub fn sample_glass(n: DVec3, v: DVec3, a: f64, eta: f64, pick: f64, u: (f64, f64)) -> Option<(DVec3, f64, bool)> {
    let m = if a < 1e-4 { n } else { sample_vndf(n, v, a, u) };
    let vm = v.dot(m);
    let r = fresnel(vm, eta);
    let through = pick >= r;
    let l = if through { refract(-v, m, 1.0 / eta) } else { reflect(-v, m) };
    let nl = n.dot(l);
    if l == DVec3::ZERO || (nl < 0.0) != through { return None; }
    // visible-normal sampling cancels everything but the shadowing of the outgoing side
    let lv = lambda(n.dot(v).max(1e-6), a);
    Some((l.normalize(), if a < 1e-4 { 1.0 } else { (1.0 + lv) / (1.0 + lv + lambda(nl.abs(), a)) }, through))
}

#[cfg(test)]
mod tests {
    use super::super::sampler::Sampler;
    use super::*;

    /// white furnace: what comes back under a uniform white sky, once by sampling the surface and once by a uniform
    /// sphere of directions. Both must agree (the pdf is right) and never exceed 1 (no energy from nothing).
    #[test]
    fn surface_conserves_energy() {
        for &a in &[0.02, 0.15, 0.6, 1.0] {
            for &c in &[0.95, 0.4, 0.1] {
                let v = DVec3::new((1.0f64 - c * c).sqrt(), 0.0, c);
                let s = Surf::new(DVec3::Z, v, DVec3::splat(0.7), DVec3::splat(0.04), a);
                let m = Surf::new(DVec3::Z, v, DVec3::ZERO, DVec3::ONE, a);
                let n = 1 << 16;
                let (mut x, mut y, mut p, mut g) = (0.0, 0.0, 0.0, 0.0);
                for i in 0..n {
                    let mut q = Sampler::new(1, 2, 0, i);
                    let l = s.sample(q.one(), q.two());
                    let (f, pdf) = s.eval(l);
                    if pdf > 0.0 { x += f.x / pdf; }
                    let l = m.sample(q.one(), q.two());
                    let (f, pdf) = m.eval(l);
                    if pdf > 0.0 { g += f.x / pdf; }
                    let (u, w) = q.two();
                    let l = DVec3::new((1.0 - u * u).sqrt() * (TAU * w).cos(), (1.0 - u * u).sqrt() * (TAU * w).sin(), u);
                    let (f, pdf) = s.eval(l);
                    y += f.x * TAU;
                    p += pdf * TAU;
                }
                let k = 1.0 / n as f64;
                assert!(x * k <= 1.01 && g * k <= 1.001, "gains energy: {} {}", x * k, g * k);
                if a > 0.1 {
                    assert!((x - y).abs() * k < 0.02, "a {a} c {c}: sampled {} vs uniform {}", x * k, y * k);
                    assert!(p * k < 1.02, "pdf integrates to {}", p * k);
                }
            }
        }
    }
    #[test]
    fn glass_conserves_energy_and_bends_light() {
        let v = DVec3::new(0.6, 0.0, 0.8);
        let (l, w, t) = sample_glass(DVec3::Z, v, 0.0, 1.5, 0.999, (0.3, 0.4)).unwrap();
        assert!(t && w == 1.0 && (l.x + 0.4).abs() < 1e-9, "Snell: sin 0.6 -> 0.4 at ior 1.5, got {l:?}");
        assert!((fresnel(1.0, 1.5) - 0.04).abs() < 1e-9 && fresnel(0.1, 1.0 / 1.5) == 1.0);
        let n = 1 << 14;
        let e: f64 = (0..n).filter_map(|i| { let mut q = Sampler::new(5, 5, 0, i); sample_glass(DVec3::Z, v, 0.3, 1.5, q.one(), q.two()) }).map(|r| r.1).sum();
        assert!(e / n as f64 > 0.9 && e / n as f64 <= 1.0, "{}", e / n as f64);
    }
}
