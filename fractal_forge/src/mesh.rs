//! Geometry export.
//!
//! 1. Sparse brick culling (a VDB-like narrow band: only 8^3-cell bricks near the
//!    surface are ever sampled).
//! 2. The WGSL distance estimator is evaluated on the GPU for every kept brick.
//! 3. Surface Nets builds a welded mesh from those samples.
//! 4. A second GPU pass snaps vertices to the surface and bakes normals / colour / AO.
//! 5. Optional UV atlas + albedo / AO texture bake, then OBJ / PLY writers.

use crate::compute::{ComputeCtx, Kernel};
use crate::gpu::{EnvInfo, Uniforms};
use crate::scene::Scene;
use rayon::prelude::*;
use std::collections::HashMap;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

pub struct Progress {
    pub stage: Mutex<String>,
    pub frac: AtomicU32,
    pub cancel: AtomicBool,
}
impl Progress {
    pub fn new() -> Self {
        Progress { stage: Mutex::new(String::new()), frac: AtomicU32::new(0), cancel: AtomicBool::new(false) }
    }
    pub fn set(&self, stage: &str, f: f32) {
        *self.stage.lock().unwrap() = stage.to_string();
        self.frac.store(f.to_bits(), Ordering::Relaxed);
    }
    pub fn frac(&self) -> f32 {
        f32::from_bits(self.frac.load(Ordering::Relaxed))
    }
    pub fn stage(&self) -> String {
        self.stage.lock().unwrap().clone()
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MeshFormat {
    Obj,
    Glb,
    Ply,
}

#[derive(Clone)]
pub struct MeshSettings {
    pub center: [f32; 3],
    /// grid half-extent = largest box half-extent (kept in sync by `export`)
    pub half: f32,
    /// capture box half-extents per axis
    pub ext: [f32; 3],
    pub resolution: u32,
    /// surface offset in voxels (iso level of the distance field)
    pub iso: f32,
    pub snap: bool,
    pub cull_margin: f32,
    pub bake: bool,
    pub tex_size: u32,
    pub format: MeshFormat,
    pub uv: crate::uv::UvSettings,
    pub uv_debug: bool,
}
impl Default for MeshSettings {
    fn default() -> Self {
        MeshSettings { center: [0.0; 3], half: 1.3, ext: [1.3; 3], resolution: 256, iso: 0.5, snap: true, cull_margin: 1.5, bake: true, tex_size: 2048, format: MeshFormat::Obj, uv: Default::default(), uv_debug: true }
    }
}

pub fn default_bounds(fractal: usize) -> ([f32; 3], f32) {
    match fractal {
        0 => ([0.0; 3], 1.25),
        1 => ([0.0, 0.9, 0.0], 1.0),
        2 => ([0.0; 3], 1.0),
        3 => ([0.0; 3], 1.3),
        4 => ([0.0; 3], 1.3),
        5 => ([0.0; 3], 1.05),
        7 => ([0.0; 3], 2.5),
        8 => ([0.0; 3], 1.6),
        9 => ([0.0; 3], 3.0),
        _ => ([0.0; 3], 4.0),
    }
}

pub struct Mesh {
    pub pos: Vec<[f32; 3]>,
    pub nrm: Vec<[f32; 3]>,
    pub col: Vec<[f32; 3]>,
    pub ao: Vec<f32>,
    pub tris: Vec<[u32; 3]>,
}

// ---------------------------------------------------------------------------
//  surface nets on one brick
// ---------------------------------------------------------------------------
type BrickVerts = Vec<(u64, [f32; 3])>;

fn cell_key(x: i32, y: i32, z: i32) -> u64 {
    ((x + 1) as u64) | (((y + 1) as u64) << 21) | (((z + 1) as u64) << 42)
}

fn brick_surface(f: &[f32], base: [i32; 3]) -> (BrickVerts, Vec<[u32; 4]>) {
    let mut vid = [u32::MAX; 729];
    let mut verts: BrickVerts = Vec::new();
    let mut quads: Vec<[u32; 4]> = Vec::new();
    let o = [base[0] * 8 - 1, base[1] * 8 - 1, base[2] * 8 - 1];
    let fi = |x: usize, y: usize, z: usize| f[x + 10 * (y + 10 * z)];

    let mut get = |cx: usize, cy: usize, cz: usize, verts: &mut BrickVerts| -> u32 {
        let slot = cx + 9 * (cy + 9 * cz);
        if vid[slot] != u32::MAX {
            return vid[slot];
        }
        let mut c = [0.0f32; 8];
        for i in 0..8 {
            c[i] = fi(cx + (i & 1), cy + ((i >> 1) & 1), cz + ((i >> 2) & 1));
        }
        const EDGES: [(usize, usize); 12] = [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)];
        let (mut sum, mut cnt) = ([0.0f32; 3], 0.0f32);
        for (a, b) in EDGES {
            if (c[a] < 0.0) != (c[b] < 0.0) {
                let t = (c[a] / (c[a] - c[b])).clamp(0.0, 1.0);
                let pa = [(a & 1) as f32, ((a >> 1) & 1) as f32, ((a >> 2) & 1) as f32];
                let pb = [(b & 1) as f32, ((b >> 1) & 1) as f32, ((b >> 2) & 1) as f32];
                for k in 0..3 {
                    sum[k] += pa[k] + (pb[k] - pa[k]) * t;
                }
                cnt += 1.0;
            }
        }
        if cnt == 0.0 {
            // should not happen, fall back to cell centre
            sum = [0.5; 3];
            cnt = 1.0;
        }
        let p = [
            (o[0] + cx as i32) as f32 + sum[0] / cnt,
            (o[1] + cy as i32) as f32 + sum[1] / cnt,
            (o[2] + cz as i32) as f32 + sum[2] / cnt,
        ];
        let key = cell_key(o[0] + cx as i32, o[1] + cy as i32, o[2] + cz as i32);
        let id = verts.len() as u32;
        verts.push((key, p));
        vid[slot] = id;
        id
    };

    for z in 1..=8usize {
        for y in 1..=8usize {
            for x in 1..=8usize {
                let s0 = fi(x, y, z) < 0.0;
                if (fi(x + 1, y, z) < 0.0) != s0 {
                    let q = [get(x, y - 1, z - 1, &mut verts), get(x, y - 1, z, &mut verts), get(x, y, z, &mut verts), get(x, y, z - 1, &mut verts)];
                    quads.push(if s0 { q } else { [q[3], q[2], q[1], q[0]] });
                }
                if (fi(x, y + 1, z) < 0.0) != s0 {
                    let q = [get(x - 1, y, z - 1, &mut verts), get(x, y, z - 1, &mut verts), get(x, y, z, &mut verts), get(x - 1, y, z, &mut verts)];
                    quads.push(if s0 { q } else { [q[3], q[2], q[1], q[0]] });
                }
                if (fi(x, y, z + 1) < 0.0) != s0 {
                    let q = [get(x - 1, y - 1, z, &mut verts), get(x, y - 1, z, &mut verts), get(x, y, z, &mut verts), get(x - 1, y, z, &mut verts)];
                    quads.push(if s0 { q } else { [q[3], q[2], q[1], q[0]] });
                }
            }
        }
    }
    (verts, quads)
}

// ---------------------------------------------------------------------------
//  extraction
// ---------------------------------------------------------------------------
pub fn extract(ctx: &ComputeCtx, scene: &Scene, env: &EnvInfo, s: &MeshSettings, pr: &Progress) -> Result<Mesh, String> {
    let res = s.resolution.max(16) as i32;
    let h = 2.0 * s.half / res as f32;
    let origin = [s.center[0] - s.half, s.center[1] - s.half, s.center[2] - s.half];
    let nb = ((res + 7) / 8) as i32;

    let mut u = Uniforms::build(scene, env, 64, 64, [0.0, 0.0], 0, 0.0);
    u.grid = [origin[0], origin[1], origin[2], h];
    u.grid2 = [s.iso * h, 0.0, 0.0, 0.0];

    // ---- 1. coarse culling -------------------------------------------------
    pr.set("Culling empty space", 0.0);
    let total_bricks = (nb as usize).pow(3);
    let cull = 0.5 * 3.0f32.sqrt() * 8.0 * h * s.cull_margin;
    let iso_abs = s.iso * h;
    let per_chunk = 30_000usize;
    let mut kept: Vec<[i32; 3]> = Vec::new();
    let mut idx = 0usize;
    while idx < total_bricks {
        if pr.cancelled() {
            return Err("cancelled".into());
        }
        let end = (idx + per_chunk).min(total_bricks);
        let inputs: Vec<[f32; 4]> = (idx..end)
            .into_par_iter()
            .flat_map_iter(|i| {
                let bx = (i % nb as usize) as i32;
                let by = ((i / nb as usize) % nb as usize) as i32;
                let bz = (i / (nb as usize * nb as usize)) as i32;
                let mut v = Vec::with_capacity(27);
                for k in 0..27 {
                    let (ox, oy, oz) = ((k % 3) as i32 * 4, ((k / 3) % 3) as i32 * 4, (k / 9) as i32 * 4);
                    v.push([
                        origin[0] + (bx * 8 + ox) as f32 * h,
                        origin[1] + (by * 8 + oy) as f32 * h,
                        origin[2] + (bz * 8 + oz) as f32 * h,
                        0.0,
                    ]);
                }
                v.into_iter()
            })
            .collect();
        let (_, f) = ctx.run(Kernel::Eval, &u, &inputs, inputs.len(), 0, inputs.len());
        for (j, i) in (idx..end).enumerate() {
            let fs = &f[j * 27..j * 27 + 27];
            let mut any_neg = false;
            let mut any_pos = false;
            let mut near = false;
            for &v in fs {
                if v < 0.0 {
                    any_neg = true;
                    // exact -iso marks "inside the set" for escape-time fractals
                    if (v + iso_abs).abs() > iso_abs * 1e-3 + 1e-9 && -v < cull {
                        near = true;
                    }
                } else {
                    any_pos = true;
                    if v < cull {
                        near = true;
                    }
                }
            }
            let (bxi, byi, bzi) = ((i % nb as usize) as i32, ((i / nb as usize) % nb as usize) as i32, (i / (nb as usize * nb as usize)) as i32);
            let bmin = [origin[0] + (bxi * 8) as f32 * h, origin[1] + (byi * 8) as f32 * h, origin[2] + (bzi * 8) as f32 * h];
            let in_box = (0..3).all(|k| bmin[k] < s.center[k] + s.ext[k] + 2.0 * h && bmin[k] + 8.0 * h > s.center[k] - s.ext[k] - 2.0 * h);
            if in_box && ((any_neg && any_pos) || near) {
                kept.push([
                    (i % nb as usize) as i32,
                    ((i / nb as usize) % nb as usize) as i32,
                    (i / (nb as usize * nb as usize)) as i32,
                ]);
            }
        }
        idx = end;
        pr.set("Culling empty space", idx as f32 / total_bricks as f32 * 0.15);
    }
    if kept.is_empty() {
        return Err("No surface found inside the bounds. Move / enlarge the export box.".into());
    }

    // ---- 2/3. sample + surface nets ---------------------------------------
    let mut pos_grid: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<[u32; 3]> = Vec::new();
    let mut map: HashMap<u64, u32> = HashMap::with_capacity(kept.len() * 64);
    let chunk = 3000usize;
    let mut done = 0usize;
    for c in kept.chunks(chunk) {
        if pr.cancelled() {
            return Err("cancelled".into());
        }
        let inputs: Vec<[f32; 4]> = c.iter().map(|b| [(b[0] * 8) as f32, (b[1] * 8) as f32, (b[2] * 8) as f32, 0.0]).collect();
        let (_, f) = ctx.run(Kernel::Field, &u, &inputs, c.len() * 1000, 0, c.len() * 1000);
        let results: Vec<(BrickVerts, Vec<[u32; 4]>)> =
            c.par_iter().enumerate().map(|(j, b)| brick_surface(&f[j * 1000..(j + 1) * 1000], *b)).collect();
        for (verts, quads) in results {
            let mut remap = Vec::with_capacity(verts.len());
            for (key, p) in &verts {
                let id = *map.entry(*key).or_insert_with(|| {
                    pos_grid.push(*p);
                    (pos_grid.len() - 1) as u32
                });
                remap.push(id);
            }
            for q in quads {
                let (a, b, cc, d) = (remap[q[0] as usize], remap[q[1] as usize], remap[q[2] as usize], remap[q[3] as usize]);
                let dist = |i: u32, j: u32| {
                    let (p, r) = (pos_grid[i as usize], pos_grid[j as usize]);
                    (p[0] - r[0]).powi(2) + (p[1] - r[1]).powi(2) + (p[2] - r[2]).powi(2)
                };
                if dist(a, cc) <= dist(b, d) {
                    tris.push([a, b, cc]);
                    tris.push([a, cc, d]);
                } else {
                    tris.push([a, b, d]);
                    tris.push([b, cc, d]);
                }
            }
        }
        done += c.len();
        pr.set("Sampling distance field + surface nets", 0.15 + 0.5 * done as f32 / kept.len() as f32);
    }
    drop(map);
    // grid coords -> world
    let mut pos: Vec<[f32; 3]> = pos_grid
        .iter()
        .map(|p| [origin[0] + p[0] * h, origin[1] + p[1] * h, origin[2] + p[2] * h])
        .collect();
    drop(pos_grid);

    // ---- 4. refine + attributes -------------------------------------------
    let n = pos.len();
    let mut nrm = vec![[0.0f32; 3]; n];
    let mut col = vec![[0.5f32; 3]; n];
    let mut ao = vec![1.0f32; n];
    let mut ur = u;
    ur.grid2[3] = if s.snap { 1.0 } else { 0.0 };
    let pchunk = 600_000usize;
    let mut i0 = 0usize;
    while i0 < n {
        if pr.cancelled() {
            return Err("cancelled".into());
        }
        let i1 = (i0 + pchunk).min(n);
        let inputs: Vec<[f32; 4]> = pos[i0..i1].iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
        let (v4, _) = ctx.run(Kernel::Points, &ur, &inputs, inputs.len(), inputs.len() * 4, 0);
        for j in 0..(i1 - i0) {
            let p = v4[j * 4];
            let nn = v4[j * 4 + 1];
            let cc = v4[j * 4 + 2];
            let old = pos[i0 + j];
            let np = [p[0], p[1], p[2]];
            let d2 = (np[0] - old[0]).powi(2) + (np[1] - old[1]).powi(2) + (np[2] - old[2]).powi(2);
            if s.snap && np.iter().all(|v| v.is_finite()) && d2 <= (1.3 * h) * (1.3 * h) {
                pos[i0 + j] = np;
            }
            if nn[0].is_finite() && nn[1].is_finite() && nn[2].is_finite() {
                nrm[i0 + j] = [nn[0], nn[1], nn[2]];
            }
            if nn[3].is_finite() {
                ao[i0 + j] = nn[3];
            }
            if cc[0].is_finite() && cc[1].is_finite() && cc[2].is_finite() {
                col[i0 + j] = [cc[0], cc[1], cc[2]];
            }
        }
        i0 = i1;
        pr.set("Snapping vertices + baking colour", 0.65 + 0.2 * i0 as f32 / n as f32);
    }

    // orient triangles using the gradient, drop degenerate ones
    let mut keep: Vec<[u32; 3]> = Vec::with_capacity(tris.len());
    for t in &tris {
        let (a, b, c) = (pos[t[0] as usize], pos[t[1] as usize], pos[t[2] as usize]);
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let fnrm = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let len2 = fnrm[0] * fnrm[0] + fnrm[1] * fnrm[1] + fnrm[2] * fnrm[2];
        if !(len2 > 1e-14 * h * h * h * h) {
            continue;
        }
        let mut vn = [0.0f32; 3];
        for &i in t {
            let nn = nrm[i as usize];
            for k in 0..3 {
                vn[k] += nn[k];
            }
        }
        let d = fnrm[0] * vn[0] + fnrm[1] * vn[1] + fnrm[2] * vn[2];
        if d < 0.0 {
            keep.push([t[0], t[2], t[1]]);
        } else {
            keep.push(*t);
        }
    }
    // trim to the capture box (open boundary), then drop vertices nothing uses any more
    let tol = 0.25 * h;
    keep.retain(|t| {
        let c = [
            (pos[t[0] as usize][0] + pos[t[1] as usize][0] + pos[t[2] as usize][0]) / 3.0,
            (pos[t[0] as usize][1] + pos[t[1] as usize][1] + pos[t[2] as usize][1]) / 3.0,
            (pos[t[0] as usize][2] + pos[t[1] as usize][2] + pos[t[2] as usize][2]) / 3.0,
        ];
        (0..3).all(|k| (c[k] - s.center[k]).abs() <= s.ext[k] + tol)
    });
    if keep.is_empty() {
        return Err("No surface inside the capture box. Move or enlarge the box.".into());
    }
    let mut remap = vec![u32::MAX; pos.len()];
    let (mut npos, mut nnrm, mut ncol, mut nao) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for t in keep.iter_mut() {
        for v in t.iter_mut() {
            let o = *v as usize;
            if remap[o] == u32::MAX {
                remap[o] = npos.len() as u32;
                npos.push(pos[o]);
                nnrm.push(nrm[o]);
                ncol.push(col[o]);
                nao.push(ao[o]);
            }
            *v = remap[o];
        }
    }
    pr.set("Mesh built", 0.9);
    Ok(Mesh { pos: npos, nrm: nnrm, col: ncol, ao: nao, tris: keep })
}

// ---------------------------------------------------------------------------
//  UV frames / split mesh (vertices duplicated along UV seams)
// ---------------------------------------------------------------------------
pub use crate::uv::{UvLayout, UvSettings};

/// tangent frame of triangle i for texture coordinates u = px/tex (right), v = 1 - py/tex (up).
/// returns (T, B) in world space (unnormalised dP/du, dP/dv)
fn tri_frame(mesh: &Mesh, uv: &UvLayout, i: usize) -> ([f32; 3], [f32; 3]) {
    let tri = mesh.tris[i];
    let (p0, p1, p2) = (mesh.pos[tri[0] as usize], mesh.pos[tri[1] as usize], mesh.pos[tri[2] as usize]);
    let c = uv.corner_px[i];
    let t = uv.tex as f32;
    let (u0, v0) = (c[0][0] / t, 1.0 - c[0][1] / t);
    let (du1, dv1) = (c[1][0] / t - u0, (1.0 - c[1][1] / t) - v0);
    let (du2, dv2) = (c[2][0] / t - u0, (1.0 - c[2][1] / t) - v0);
    let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let det = du1 * dv2 - du2 * dv1;
    if det.abs() < 1e-20 {
        return ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    }
    let r = 1.0 / det;
    let tt = [(e1[0] * dv2 - e2[0] * dv1) * r, (e1[1] * dv2 - e2[1] * dv1) * r, (e1[2] * dv2 - e2[2] * dv1) * r];
    let bb = [(e2[0] * du1 - e1[0] * du2) * r, (e2[1] * du1 - e1[1] * du2) * r, (e2[2] * du1 - e1[2] * du2) * r];
    (tt, bb)
}

fn v3norm(a: [f32; 3]) -> [f32; 3] {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    if l < 1e-30 { [1.0, 0.0, 0.0] } else { [a[0] / l, a[1] / l, a[2] / l] }
}
fn v3dot(a: [f32; 3], b: [f32; 3]) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn v3cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }

pub struct Split {
    pub pos: Vec<[f32; 3]>,
    pub nrm: Vec<[f32; 3]>,
    pub col: Vec<[f32; 3]>,
    /// (u, v) with v up
    pub uv: Vec<[f32; 2]>,
    pub tan: Vec<[f32; 4]>,
    pub idx: Vec<u32>,
}

pub fn split_mesh(mesh: &Mesh, uv: &UvLayout) -> Split {
    let t = uv.tex as f32;
    let mut map: HashMap<u64, u32> = HashMap::with_capacity(mesh.pos.len() * 2);
    let mut s = Split { pos: vec![], nrm: vec![], col: vec![], uv: vec![], tan: vec![], idx: Vec::with_capacity(mesh.tris.len() * 3) };
    let mut tacc: Vec<([f32; 3], [f32; 3])> = Vec::new();
    for (i, tri) in mesh.tris.iter().enumerate() {
        let (tt, bb) = tri_frame(mesh, uv, i);
        for k in 0..3 {
            let key = ((tri[k] as u64) << 32) | uv.chart[i] as u64;
            let id = *map.entry(key).or_insert_with(|| {
                let c = uv.corner_px[i][k];
                let v = tri[k] as usize;
                s.pos.push(mesh.pos[v]);
                s.nrm.push(mesh.nrm[v]);
                s.col.push(mesh.col[v]);
                s.uv.push([c[0] / t, 1.0 - c[1] / t]);
                tacc.push(([0.0; 3], [0.0; 3]));
                (s.pos.len() - 1) as u32
            });
            let a = &mut tacc[id as usize];
            for q in 0..3 {
                a.0[q] += tt[q];
                a.1[q] += bb[q];
            }
            s.idx.push(id);
        }
    }
    for (i, (tt, bb)) in tacc.iter().enumerate() {
        let n = s.nrm[i];
        let d = v3dot(*tt, n);
        let tp = v3norm([tt[0] - n[0] * d, tt[1] - n[1] * d, tt[2] - n[2] * d]);
        let w = if v3dot(v3cross(n, tp), *bb) < 0.0 { -1.0 } else { 1.0 };
        s.tan.push([tp[0], tp[1], tp[2], w]);
    }
    s
}

// ---------------------------------------------------------------------------
//  PBR bake
// ---------------------------------------------------------------------------
pub struct Maps {
    pub tex: u32,
    pub base: Vec<u8>,
    pub normal: Vec<u8>,
    pub rough: Vec<u8>,
    pub metal: Vec<u8>,
    pub ao: Vec<u8>,
    pub curv: Vec<u8>,
    /// glTF packing: R = AO, G = roughness, B = metallic
    pub orm: Vec<u8>,
}

#[derive(Clone, Copy)]
struct TexelData {
    base: [u8; 3],
    nrm: [u8; 3],
    rough: u8,
    metal: u8,
    ao: u8,
    curv: u8,
}

fn enc_srgb(v: f32) -> u8 {
    let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let s = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}
fn enc_lin(v: f32) -> u8 {
    (if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 } * 255.0 + 0.5) as u8
}

/// rasterise the atlas, evaluate the full material (albedo, roughness, metal, AO, curvature, bumped normal) on the GPU.
pub fn bake(ctx: &ComputeCtx, scene: &Scene, env: &EnvInfo, s: &MeshSettings, mesh: &Mesh, uv: &UvLayout, pr: &Progress) -> Result<Maps, String> {
    let t = uv.tex as usize;
    let res = s.resolution.max(16) as f32;
    let h = 2.0 * s.half / res;
    let origin = [s.center[0] - s.half, s.center[1] - s.half, s.center[2] - s.half];
    let mut u = Uniforms::build(scene, env, 64, 64, [0.0, 0.0], 0, 0.0);
    u.grid = [origin[0], origin[1], origin[2], h];
    u.grid2 = [s.iso * h, 0.0, 0.0, if s.snap { 1.0 } else { 0.0 }];
    u.ex[13] = [1.0, 0.0, 0.0, 0.0]; // ask the shader for curvature

    let mut cover = vec![u32::MAX; t * t];
    let mut list: Vec<[f32; 4]> = Vec::new();
    let mut texel: Vec<u32> = Vec::new();
    let mut nmesh: Vec<[f32; 3]> = Vec::new();
    let mut tang: Vec<[f32; 4]> = Vec::new();
    pr.set("Rasterising UV atlas", 0.97);
    for (i, tri) in mesh.tris.iter().enumerate() {
        let c = uv.corner_px[i];
        let p = [mesh.pos[tri[0] as usize], mesh.pos[tri[1] as usize], mesh.pos[tri[2] as usize]];
        let n = [mesh.nrm[tri[0] as usize], mesh.nrm[tri[1] as usize], mesh.nrm[tri[2] as usize]];
        let (tt, bb) = tri_frame(mesh, uv, i);
        let tt = v3norm(tt);
        let minx = c.iter().map(|q| q[0]).fold(f32::MAX, f32::min).floor().max(0.0) as i32;
        let maxx = (c.iter().map(|q| q[0]).fold(f32::MIN, f32::max).ceil() as i32).min(t as i32 - 1);
        let miny = c.iter().map(|q| q[1]).fold(f32::MAX, f32::min).floor().max(0.0) as i32;
        let maxy = (c.iter().map(|q| q[1]).fold(f32::MIN, f32::max).ceil() as i32).min(t as i32 - 1);
        let det = (c[1][1] - c[2][1]) * (c[0][0] - c[2][0]) + (c[2][0] - c[1][0]) * (c[0][1] - c[2][1]);
        let mut emit = |ti: usize, l: [f32; 3], cover: &mut Vec<u32>| {
            let pos = [
                p[0][0] * l[0] + p[1][0] * l[1] + p[2][0] * l[2],
                p[0][1] * l[0] + p[1][1] * l[1] + p[2][1] * l[2],
                p[0][2] * l[0] + p[1][2] * l[1] + p[2][2] * l[2],
            ];
            let nn = v3norm([
                n[0][0] * l[0] + n[1][0] * l[1] + n[2][0] * l[2],
                n[0][1] * l[0] + n[1][1] * l[1] + n[2][1] * l[2],
                n[0][2] * l[0] + n[1][2] * l[1] + n[2][2] * l[2],
            ]);
            let d = v3dot(tt, nn);
            let tp = v3norm([tt[0] - nn[0] * d, tt[1] - nn[1] * d, tt[2] - nn[2] * d]);
            let w = if v3dot(v3cross(nn, tp), bb) < 0.0 { -1.0 } else { 1.0 };
            let rec = [tp[0], tp[1], tp[2], w];
            if cover[ti] == u32::MAX {
                cover[ti] = list.len() as u32;
                list.push([pos[0], pos[1], pos[2], 0.0]);
                texel.push(ti as u32);
                nmesh.push(nn);
                tang.push(rec);
            } else {
                let k = cover[ti] as usize;
                list[k] = [pos[0], pos[1], pos[2], 0.0];
                nmesh[k] = nn;
                tang[k] = rec;
            }
        };
        let mut wrote = false;
        if det.abs() > 1e-12 {
            for y in miny..=maxy {
                for x in minx..=maxx {
                    let (qx, qy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let l0 = ((c[1][1] - c[2][1]) * (qx - c[2][0]) + (c[2][0] - c[1][0]) * (qy - c[2][1])) / det;
                    let l1 = ((c[2][1] - c[0][1]) * (qx - c[2][0]) + (c[0][0] - c[2][0]) * (qy - c[2][1])) / det;
                    let l2 = 1.0 - l0 - l1;
                    if l0 >= -0.02 && l1 >= -0.02 && l2 >= -0.02 {
                        emit(y as usize * t + x as usize, [l0, l1, l2], &mut cover);
                        wrote = true;
                    }
                }
            }
        }
        if !wrote {
            let cx = ((c[0][0] + c[1][0] + c[2][0]) / 3.0).floor().clamp(0.0, t as f32 - 1.0) as usize;
            let cy = ((c[0][1] + c[1][1] + c[2][1]) / 3.0).floor().clamp(0.0, t as f32 - 1.0) as usize;
            let ti = cy * t + cx;
            if cover[ti] == u32::MAX {
                emit(ti, [1.0 / 3.0; 3], &mut cover);
            }
        }
    }

    let mut data: Vec<TexelData> = Vec::with_capacity(list.len());
    let chunk = 500_000usize;
    let mut i0 = 0;
    while i0 < list.len() {
        if pr.cancelled() {
            return Err("cancelled".into());
        }
        let i1 = (i0 + chunk).min(list.len());
        let (v4, _) = ctx.run(Kernel::Points, &u, &list[i0..i1], i1 - i0, (i1 - i0) * 4, 0);
        for j in 0..(i1 - i0) {
            let (v0, v1, v2, v3) = (v4[j * 4], v4[j * 4 + 1], v4[j * 4 + 2], v4[j * 4 + 3]);
            let nm = nmesh[i0 + j];
            let tg = tang[i0 + j];
            let bn = v3cross(nm, [tg[0], tg[1], tg[2]]);
            let bn = [bn[0] * tg[3], bn[1] * tg[3], bn[2] * tg[3]];
            let mut wn = [v3[0], v3[1], v3[2]];
            if !(wn[0].is_finite() && wn[1].is_finite() && wn[2].is_finite()) {
                wn = nm;
            }
            let wn = v3norm(wn);
            let mut ts = [v3dot(wn, [tg[0], tg[1], tg[2]]), v3dot(wn, bn), v3dot(wn, nm)];
            if ts[2] < 0.05 {
                ts[2] = 0.05;
            }
            let ts = v3norm(ts);
            let cur = if v0[3].is_finite() { v0[3] } else { 0.0 };
            data.push(TexelData {
                base: [enc_srgb(v2[0]), enc_srgb(v2[1]), enc_srgb(v2[2])],
                nrm: [enc_lin(ts[0] * 0.5 + 0.5), enc_lin(ts[1] * 0.5 + 0.5), enc_lin(ts[2] * 0.5 + 0.5)],
                rough: enc_lin(v2[3]),
                metal: enc_lin(v3[3]),
                ao: enc_lin(v1[3]),
                curv: enc_lin(0.5 + 0.5 * (cur * 0.4).tanh()),
            });
        }
        i0 = i1;
        pr.set("Baking PBR maps on GPU", 0.97 + 0.02 * i0 as f32 / list.len() as f32);
    }

    // dilate by index (gutter = pad px)
    let mut idx = cover;
    for _ in 0..s_pad(s) {
        let src = idx.clone();
        idx.par_chunks_mut(t).enumerate().for_each(|(y, row)| {
            for x in 0..t {
                if row[x] != u32::MAX {
                    continue;
                }
                'n: for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        if nx < 0 || ny < 0 || nx >= t as i32 || ny >= t as i32 {
                            continue;
                        }
                        let v = src[ny as usize * t + nx as usize];
                        if v != u32::MAX {
                            row[x] = v;
                            break 'n;
                        }
                    }
                }
            }
        });
    }
    let empty = TexelData { base: [96, 96, 96], nrm: [128, 128, 255], rough: 200, metal: 0, ao: 255, curv: 128 };
    let mut m = Maps {
        tex: uv.tex,
        base: vec![255; t * t * 4],
        normal: vec![255; t * t * 4],
        rough: vec![255; t * t * 4],
        metal: vec![255; t * t * 4],
        ao: vec![255; t * t * 4],
        curv: vec![255; t * t * 4],
        orm: vec![255; t * t * 4],
    };
    for k in 0..t * t {
        let d = if idx[k] == u32::MAX { empty } else { data[idx[k] as usize] };
        m.base[k * 4..k * 4 + 3].copy_from_slice(&d.base);
        m.normal[k * 4..k * 4 + 3].copy_from_slice(&d.nrm);
        m.rough[k * 4..k * 4 + 3].copy_from_slice(&[d.rough; 3]);
        m.metal[k * 4..k * 4 + 3].copy_from_slice(&[d.metal; 3]);
        m.ao[k * 4..k * 4 + 3].copy_from_slice(&[d.ao; 3]);
        m.curv[k * 4..k * 4 + 3].copy_from_slice(&[d.curv; 3]);
        m.orm[k * 4..k * 4 + 3].copy_from_slice(&[d.ao, d.rough, d.metal]);
    }
    Ok(m)
}

fn s_pad(s: &MeshSettings) -> u32 {
    s.uv.pad.max(2)
}

// ---------------------------------------------------------------------------
//  writers
// ---------------------------------------------------------------------------
pub fn write_obj(path: &Path, mesh: &Mesh, uv: Option<&UvLayout>) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    let f = std::fs::File::create(path).map_err(e)?;
    let mut w = BufWriter::with_capacity(1 << 22, f);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("fractal").to_string();
    writeln!(w, "# Fractal Forge export").map_err(e)?;
    if uv.is_some() {
        writeln!(w, "mtllib {stem}.mtl\nusemtl fractal_mat").map_err(e)?;
    }
    for (p, c) in mesh.pos.iter().zip(mesh.col.iter()) {
        writeln!(w, "v {} {} {} {:.4} {:.4} {:.4}", p[0], p[1], p[2], c[0], c[1], c[2]).map_err(e)?;
    }
    for n in &mesh.nrm {
        writeln!(w, "vn {} {} {}", n[0], n[1], n[2]).map_err(e)?;
    }
    if let Some(uv) = uv {
        let t = uv.tex as f32;
        let mut vt_map: HashMap<u64, u32> = HashMap::new();
        let mut vts: Vec<[f32; 2]> = Vec::new();
        let mut faces: Vec<[u32; 3]> = Vec::with_capacity(mesh.tris.len());
        for (i, tri) in mesh.tris.iter().enumerate() {
            let mut ids = [0u32; 3];
            for k in 0..3 {
                let key = ((tri[k] as u64) << 32) | uv.chart[i] as u64;
                let id = *vt_map.entry(key).or_insert_with(|| {
                    let c = uv.corner_px[i][k];
                    vts.push([c[0] / t, 1.0 - c[1] / t]);
                    vts.len() as u32
                });
                ids[k] = id;
            }
            faces.push(ids);
        }
        for v in &vts {
            writeln!(w, "vt {:.6} {:.6}", v[0], v[1]).map_err(e)?;
        }
        for (tri, f) in mesh.tris.iter().zip(faces.iter()) {
            writeln!(w, "f {}/{}/{} {}/{}/{} {}/{}/{}", tri[0] + 1, f[0], tri[0] + 1, tri[1] + 1, f[1], tri[1] + 1, tri[2] + 1, f[2], tri[2] + 1).map_err(e)?;
        }
    } else {
        for tri in &mesh.tris {
            writeln!(w, "f {}//{} {}//{} {}//{}", tri[0] + 1, tri[0] + 1, tri[1] + 1, tri[1] + 1, tri[2] + 1, tri[2] + 1).map_err(e)?;
        }
    }
    w.flush().map_err(e)
}

pub fn write_ply(path: &Path, mesh: &Mesh) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    let f = std::fs::File::create(path).map_err(e)?;
    let mut w = BufWriter::with_capacity(1 << 22, f);
    write!(
        w,
        "ply\nformat binary_little_endian 1.0\ncomment Fractal Forge\nelement vertex {}\nproperty float x\nproperty float y\nproperty float z\nproperty float nx\nproperty float ny\nproperty float nz\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nelement face {}\nproperty list uchar int vertex_indices\nend_header\n",
        mesh.pos.len(),
        mesh.tris.len()
    )
    .map_err(e)?;
    for i in 0..mesh.pos.len() {
        for v in mesh.pos[i] {
            w.write_all(&v.to_le_bytes()).map_err(e)?;
        }
        for v in mesh.nrm[i] {
            w.write_all(&v.to_le_bytes()).map_err(e)?;
        }
        w.write_all(&[enc_srgb(mesh.col[i][0]), enc_srgb(mesh.col[i][1]), enc_srgb(mesh.col[i][2])]).map_err(e)?;
    }
    for t in &mesh.tris {
        w.write_all(&[3u8]).map_err(e)?;
        for k in 0..3 {
            w.write_all(&(t[k] as i32).to_le_bytes()).map_err(e)?;
        }
    }
    w.flush().map_err(e)
}

fn png_bytes(rgba: &[u8], n: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        use image::ImageEncoder;
        image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Sub)
            .write_image(rgba, n, n, image::ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// single-file glTF binary with the PBR maps embedded
pub fn write_glb(path: &Path, mesh: &Mesh, uv: &UvLayout, maps: &Maps, glass_ior: Option<f32>) -> Result<(), String> {
    let sp = split_mesh(mesh, uv);
    let mut bin: Vec<u8> = Vec::new();
    let mut views: Vec<serde_json::Value> = Vec::new();
    let mut accs: Vec<serde_json::Value> = Vec::new();
    let pad4 = |b: &mut Vec<u8>| {
        while b.len() % 4 != 0 {
            b.push(0);
        }
    };
    let mut add_view = |bin: &mut Vec<u8>, bytes: &[u8], target: Option<u32>| -> usize {
        pad4(bin);
        let off = bin.len();
        bin.extend_from_slice(bytes);
        let mut v = serde_json::json!({"buffer": 0, "byteOffset": off, "byteLength": bytes.len()});
        if let Some(t) = target {
            v["target"] = t.into();
        }
        views.push(v);
        views.len() - 1
    };
    let f32b = |d: &[f32]| -> Vec<u8> { d.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let n = sp.pos.len();
    let flat3 = |v: &Vec<[f32; 3]>| -> Vec<f32> { v.iter().flat_map(|a| a.iter().copied()).collect() };
    let (mut mn, mut mx) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in &sp.pos {
        for k in 0..3 {
            mn[k] = mn[k].min(p[k]);
            mx[k] = mx[k].max(p[k]);
        }
    }
    let v_pos = add_view(&mut bin, &f32b(&flat3(&sp.pos)), Some(34962));
    let v_nrm = add_view(&mut bin, &f32b(&flat3(&sp.nrm)), Some(34962));
    let tanf: Vec<f32> = sp.tan.iter().flat_map(|a| a.iter().copied()).collect();
    let v_tan = add_view(&mut bin, &f32b(&tanf), Some(34962));
    // glTF texture origin is top-left: v_gltf = 1 - v
    let uvf: Vec<f32> = sp.uv.iter().flat_map(|a| [a[0], 1.0 - a[1]]).collect();
    let v_uv = add_view(&mut bin, &f32b(&uvf), Some(34962));
    let idxb: Vec<u8> = sp.idx.iter().flat_map(|v| v.to_le_bytes()).collect();
    let v_idx = add_view(&mut bin, &idxb, Some(34963));
    accs.push(serde_json::json!({"bufferView": v_pos, "componentType": 5126, "count": n, "type": "VEC3", "min": mn, "max": mx}));
    accs.push(serde_json::json!({"bufferView": v_nrm, "componentType": 5126, "count": n, "type": "VEC3"}));
    accs.push(serde_json::json!({"bufferView": v_tan, "componentType": 5126, "count": n, "type": "VEC4"}));
    accs.push(serde_json::json!({"bufferView": v_uv, "componentType": 5126, "count": n, "type": "VEC2"}));
    accs.push(serde_json::json!({"bufferView": v_idx, "componentType": 5125, "count": sp.idx.len(), "type": "SCALAR"}));

    let mut images = Vec::new();
    for m in [&maps.base, &maps.normal, &maps.orm] {
        let png = png_bytes(m, maps.tex)?;
        let v = add_view(&mut bin, &png, None);
        images.push(serde_json::json!({"bufferView": v, "mimeType": "image/png"}));
    }
    pad4(&mut bin);
    let mut material = serde_json::json!({
        "name": "fractal_pbr",
        "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicRoughnessTexture": {"index": 2}, "metallicFactor": 1.0, "roughnessFactor": 1.0},
        "normalTexture": {"index": 1},
        "occlusionTexture": {"index": 2}
    });
    let mut root = serde_json::json!({
        "asset": {"version": "2.0", "generator": "Fractal Forge"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0, "name": "fractal"}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1, "TANGENT": 2, "TEXCOORD_0": 3}, "indices": 4, "material": 0}]}],
        "textures": [{"source": 0}, {"source": 1}, {"source": 2}],
        "images": images,
        "bufferViews": views,
        "accessors": accs,
    });
    if let Some(ior) = glass_ior {
        material["extensions"] = serde_json::json!({"KHR_materials_transmission": {"transmissionFactor": 1.0}, "KHR_materials_ior": {"ior": ior}});
        root["extensionsUsed"] = serde_json::json!(["KHR_materials_transmission", "KHR_materials_ior"]);
    }
    root["materials"] = serde_json::json!([material]);
    root["buffers"] = serde_json::json!([{"byteLength": bin.len()}]);
    let mut json = serde_json::to_vec(&root).map_err(|e| e.to_string())?;
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let e = |e: std::io::Error| e.to_string();
    let mut w = BufWriter::with_capacity(1 << 22, std::fs::File::create(path).map_err(e)?);
    w.write_all(b"glTF").map_err(e)?;
    w.write_all(&2u32.to_le_bytes()).map_err(e)?;
    w.write_all(&(total as u32).to_le_bytes()).map_err(e)?;
    w.write_all(&(json.len() as u32).to_le_bytes()).map_err(e)?;
    w.write_all(b"JSON").map_err(e)?;
    w.write_all(&json).map_err(e)?;
    w.write_all(&(bin.len() as u32).to_le_bytes()).map_err(e)?;
    w.write_all(b"BIN\0").map_err(e)?;
    w.write_all(&bin).map_err(e)?;
    w.flush().map_err(e)
}

/// Complete export of one frame. Returns a human readable summary.
pub fn export(ctx: &ComputeCtx, scene: &Scene, env: &EnvInfo, s_in: &MeshSettings, path: &Path, pr: &Progress) -> Result<String, String> {
    let mut s_own = s_in.clone();
    s_own.half = s_own.ext[0].max(s_own.ext[1]).max(s_own.ext[2]).max(1e-6);
    let s = &s_own;
    let mesh = extract(ctx, scene, env, s, pr)?;
    let (nv, nt) = (mesh.pos.len(), mesh.tris.len());
    if s.format == MeshFormat::Ply || !s.bake {
        pr.set("Writing file", 0.97);
        match s.format {
            MeshFormat::Ply => write_ply(path, &mesh)?,
            _ => write_obj(path, &mesh, None)?,
        }
        return Ok(format!("{} verts, {} tris", nv, nt));
    }
    let mut uvs = s.uv.clone();
    if let Ok(a) = std::env::var("FF_UVANG") {
        uvs.angle = a.parse().unwrap_or(uvs.angle);
    }
    let uv = crate::uv::build(&mesh, s.tex_size, &uvs, pr);
    let maps = bake(ctx, scene, env, s, &mesh, &uv, pr)?;
    pr.set("Writing files", 0.995);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("fractal");
    let save = |name: String, data: &[u8]| -> Result<(), String> {
        image::save_buffer(dir.join(name), data, uv.tex, uv.tex, image::ColorType::Rgba8).map_err(|e| e.to_string())
    };
    let glass = if scene.material.kind == 2 { Some(scene.material.ior) } else { None };
    if s.format == MeshFormat::Glb {
        write_glb(path, &mesh, &uv, &maps, glass)?;
    } else {
        save(format!("{stem}_basecolor.png"), &maps.base)?;
        save(format!("{stem}_normal.png"), &maps.normal)?;
        save(format!("{stem}_roughness.png"), &maps.rough)?;
        save(format!("{stem}_metallic.png"), &maps.metal)?;
        save(format!("{stem}_ao.png"), &maps.ao)?;
        save(format!("{stem}_curvature.png"), &maps.curv)?;
        save(format!("{stem}_orm.png"), &maps.orm)?;
        std::fs::write(
            dir.join(format!("{stem}.mtl")),
            format!(
                "# PBR material (Wavefront PBR extension). For engines: {stem}_orm.png packs R=AO G=roughness B=metallic.\nnewmtl fractal_mat\nKa 1 1 1\nKd 1 1 1\nKs 0 0 0\nPr 1.0\nPm 1.0\nmap_Kd {stem}_basecolor.png\nmap_Pr {stem}_roughness.png\nmap_Pm {stem}_metallic.png\nmap_Ka {stem}_ao.png\nnorm {stem}_normal.png\n"
            ),
        )
        .map_err(|e| e.to_string())?;
        write_obj(path, &mesh, Some(&uv))?;
        // also keep the engine-ready packed map for the GLB-less route (already written above)
    }
    if s.uv_debug {
        save(format!("{stem}_uvlayout.png"), &crate::uv::layout_image(&uv))?;
        save(format!("{stem}_checker.png"), &crate::uv::checker_image(uv.tex))?;
    }
    Ok(format!(
        "{} verts, {} tris | UV: {} islands, {:.1} px/unit shared, {:.0}% atlas used, {:.0}% of surface within +-15% density ({:.0}% within +-30%){}",
        nv,
        nt,
        uv.n_charts,
        uv.px_per_unit,
        uv.utilization * 100.0,
        uv.within15 * 100.0,
        uv.within30 * 100.0,
        if uv.fallback_charts > 0 { format!(", {} islands kept planar", uv.fallback_charts) } else { String::new() }
    ))
}
