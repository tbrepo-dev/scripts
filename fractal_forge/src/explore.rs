//! 'Go inside': find an enclosed room beyond the surface the camera is looking at.

use crate::compute::{ComputeCtx, Kernel};
use crate::gpu::{EnvInfo, Uniforms};
use crate::scene::Scene;
use glam::Vec3;

pub struct Room {
    pub pos: Vec3,
    /// the furthest visible wall that closes the room: what to look at
    pub look: Vec3,
    pub clearance: f32,
}

fn dists(ctx: &ComputeCtx, u: &Uniforms, pts: &[Vec3]) -> Vec<f32> {
    let v: Vec<[f32; 4]> = pts.iter().map(|p| [p.x, p.y, p.z, 0.0]).collect();
    ctx.run(Kernel::Eval, u, &v, v.len(), 0, v.len()).1
}

fn sphere_dirs(n: usize) -> Vec<Vec3> {
    (0..n)
        .map(|i| {
            let y = 1.0 - 2.0 * (i as f32 + 0.5) / n as f32;
            let a = i as f32 * 2.399_963_2;
            let r = (1.0 - y * y).max(0.0).sqrt();
            Vec3::new(r * a.cos(), y, r * a.sin())
        })
        .collect()
}

/// `hit` = distance to the surface ahead, `size` = half-size of the whole fractal.
/// Searches a cone behind that surface, nearby first, then wider.
pub fn find_room(ctx: &ComputeCtx, scene: &Scene, hit: f32, size: f32) -> Option<Room> {
    let u = Uniforms::build(scene, &EnvInfo::default(), 64, 64, [0.0; 2], 0, 0.0);
    let (r, up, f) = scene.camera.basis();
    let cam = scene.camera.position();
    let hit = hit.max(1e-6);
    // zoomed far in: stay at that scale. Otherwise look for rooms you would notice at normal size
    let mut range = if hit < size * 1e-3 { hit * 4.0 } else { hit.max(size * 0.25) };
    let dirs = sphere_dirs(32);
    for _ in 0..4 {
        let pts: Vec<Vec3> = (1..=40_000u32)
            .map(|i| {
                let t = hit + range * crate::app::halton(i, 2);
                let a = std::f32::consts::TAU * crate::app::halton(i, 3);
                let w = 0.4 * t * crate::app::halton(i, 5).sqrt();
                cam + f * t + (r * a.cos() + up * a.sin()) * w
            })
            .collect();
        let d = dists(ctx, &u, &pts);
        let mut order: Vec<usize> = (0..pts.len()).filter(|&i| d[i].is_finite() && d[i] > range * 2e-3).collect();
        order.sort_by(|&a, &b| d[b].total_cmp(&d[a]));
        // spread the candidates out by their clearance, or they all land in the open air around the shape
        let mut cand: Vec<(Vec3, f32)> = Vec::new();
        for i in order {
            if cand.iter().all(|c| (c.0 - pts[i]).length() > (c.1 * 0.8).max(range * 0.03)) {
                cand.push((pts[i], d[i]));
                if cand.len() == 1200 { break; }
            }
        }
        if !cand.is_empty() {
            // march 32 rays out of every candidate: a room is closed in (nearly) all directions
            let far = size * 3.0;
            let n = dirs.len();
            let mut t: Vec<f32> = cand.iter().flat_map(|c| std::iter::repeat(c.1 * 0.8).take(n)).collect();
            let mut state = vec![0u8; t.len()]; // 0 flying, 1 blocked, 2 escaped
            for _ in 0..90 {
                let live: Vec<usize> = (0..t.len()).filter(|&i| state[i] == 0).collect();
                if live.is_empty() { break; }
                let p: Vec<Vec3> = live.iter().map(|&i| cand[i / n].0 + dirs[i % n] * t[i]).collect();
                for (&i, &h) in live.iter().zip(dists(ctx, &u, &p).iter()) {
                    if !(h > t[i] * 2e-3) { state[i] = 1; } else { t[i] += h * 0.9; if t[i] > far { state[i] = 2; } }
                }
            }
            let mut best: Option<(f32, Room)> = None;
            for (c, &(pos, clearance)) in cand.iter().enumerate() {
                // still flying after 90 steps = squeezing through fine detail, which looks closed too
                let closed = (0..n).filter(|k| state[c * n + k] != 2).count() as f32 / n as f32;
                if closed < 0.75 { continue; }
                let view = |k: usize| t[c * n + k] * (1.0 + 0.3 * dirs[k].dot(f) - 0.4 * dirs[k].y.abs());
                let Some(k) = (0..n).filter(|k| state[c * n + k] != 2).max_by(|&a, &b| view(a).total_cmp(&view(b))) else { continue };
                // roomy, with something to see (a long sightline does not make up for a thin crack), and not too far behind the wall
                let score = closed.powi(4) * (clearance * t[c * n + k].min(clearance * 15.0)).sqrt() / (1.0 + (pos - cam).length() / (hit + range));
                if best.as_ref().map_or(true, |b| score > b.0) {
                    best = Some((score, Room { pos, look: pos + dirs[k] * t[c * n + k], clearance }));
                }
            }
            if let Some((_, room)) = best {
                return Some(room);
            }
        }
        range *= 2.0;
        if range > size * 4.0 { break; }
    }
    None
}
