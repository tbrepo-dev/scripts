//! CPU z-buffer preview of the extracted mesh, drawn over the viewport so the
//! export surface can be judged (clay / colour+AO / normals / wireframe) before writing files.

use crate::mesh::Mesh;
use crate::scene::Camera;
use glam::Vec3;
use rayon::prelude::*;

pub const MODES: &[&str] = &["Clay", "Colour + AO", "Normals"];

pub fn render(mesh: &Mesh, cam: &Camera, w: usize, h: usize, mode: u8, wire: bool, ghost: bool) -> Vec<u8> {
    let (r, u, f) = cam.basis();
    let cp = cam.position();
    let tf = (cam.fov.to_radians() * 0.5).tan();
    let aspect = w as f32 / h as f32;
    let n = mesh.pos.len();
    // screen-space vertices: x, y (pixels), view depth
    let sv: Vec<[f32; 3]> = mesh
        .pos
        .par_iter()
        .map(|p| {
            let v = Vec3::from_array(*p) - cp;
            let z = v.dot(f);
            if z <= 1e-7 {
                return [0.0, 0.0, -1.0];
            }
            let nx = v.dot(r) / (z * tf * aspect);
            let ny = v.dot(u) / (z * tf);
            [(nx * 0.5 + 0.5) * w as f32, (0.5 - ny * 0.5) * h as f32, z]
        })
        .collect();
    let _ = n;

    let mut zb = vec![f32::INFINITY; w * h];
    let mut id = vec![u32::MAX; w * h];
    let mut bu = vec![0f32; w * h];
    let mut bv = vec![0f32; w * h];
    for (ti, t) in mesh.tris.iter().enumerate() {
        let (a, b, c) = (sv[t[0] as usize], sv[t[1] as usize], sv[t[2] as usize]);
        if a[2] <= 0.0 || b[2] <= 0.0 || c[2] <= 0.0 {
            continue;
        }
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-9 {
            continue;
        }
        let minx = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i32;
        let maxx = a[0].max(b[0]).max(c[0]).ceil().min(w as f32 - 1.0) as i32;
        let miny = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i32;
        let maxy = a[1].max(b[1]).max(c[1]).ceil().min(h as f32 - 1.0) as i32;
        if minx > maxx || miny > maxy {
            continue;
        }
        let inv = 1.0 / area;
        let (ia, ib, ic) = (1.0 / a[2], 1.0 / b[2], 1.0 / c[2]);
        for y in miny..=maxy {
            let py = y as f32 + 0.5;
            for x in minx..=maxx {
                let px = x as f32 + 0.5;
                let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) * inv;
                let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) * inv;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                // perspective-correct weights
                let (p0, p1, p2) = (w0 * ia, w1 * ib, w2 * ic);
                let s = p0 + p1 + p2;
                let z = 1.0 / s;
                let k = y as usize * w + x as usize;
                if z < zb[k] {
                    zb[k] = z;
                    id[k] = ti as u32;
                    bu[k] = p1 * z;
                    bv[k] = p2 * z;
                }
            }
        }
    }

    let light = (f * -1.0 + u * 0.7 - r * 0.45).normalize();
    let mut out = vec![0u8; w * h * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let k = y * w + x;
            let o = x * 4;
            if id[k] == u32::MAX {
                if !ghost {
                    row[o..o + 4].copy_from_slice(&[10, 14, 20, 255]);
                }
                continue;
            }
            let t = mesh.tris[id[k] as usize];
            let (b1, b2) = (bu[k], bv[k]);
            let b0 = 1.0 - b1 - b2;
            let (i0, i1, i2) = (t[0] as usize, t[1] as usize, t[2] as usize);
            let mix3 = |q: &Vec<[f32; 3]>| Vec3::from_array(q[i0]) * b0 + Vec3::from_array(q[i1]) * b1 + Vec3::from_array(q[i2]) * b2;
            let mut nn = mix3(&mesh.nrm).normalize_or_zero();
            if nn.dot(f) > 0.0 {
                nn = -nn;
            }
            let ao = (mesh.ao[i0] * b0 + mesh.ao[i1] * b1 + mesh.ao[i2] * b2).clamp(0.0, 1.0);
            let hemi = 0.5 + 0.5 * nn.y.max(-1.0);
            let diff = nn.dot(light).max(0.0);
            let rim = (1.0 - nn.dot(-f).max(0.0)).powi(3) * 0.15;
            let lit = (0.22 * hemi + 0.85 * diff + rim) * (0.35 + 0.65 * ao);
            let mut c = match mode {
                1 => mix3(&mesh.col) * lit * 1.15,
                2 => nn * 0.5 + Vec3::splat(0.5),
                _ => Vec3::new(0.74, 0.72, 0.69) * lit * 1.1,
            };
            if wire {
                let (a, b, cc) = (sv[i0], sv[i1], sv[i2]);
                let area = ((b[0] - a[0]) * (cc[1] - a[1]) - (b[1] - a[1]) * (cc[0] - a[0])).abs();
                let el = |p: [f32; 3], q: [f32; 3]| ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt().max(1e-6);
                // pixel distance to each edge ~ bary * height; here approximate using the screen bary of this pixel
                let d0 = b0.abs() * area / el(b, cc);
                let d1 = b1.abs() * area / el(cc, a);
                let d2 = b2.abs() * area / el(a, b);
                let d = d0.min(d1).min(d2);
                let e = (1.0 - d / 0.9).clamp(0.0, 1.0);
                c = c * (1.0 - 0.8 * e) + Vec3::new(0.1, 0.9, 1.0) * 0.8 * e;
            }
            let c = c.clamp(Vec3::ZERO, Vec3::ONE).powf(1.0 / 2.2);
            row[o] = (c.x * 255.0) as u8;
            row[o + 1] = (c.y * 255.0) as u8;
            row[o + 2] = (c.z * 255.0) as u8;
            row[o + 3] = 255;
        }
    });
    out
}
