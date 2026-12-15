//! Smart UV unwrap with uniform texel density.
//!
//! 1. grow charts across triangle adjacency while normals stay within an angle limit
//! 2. merge tiny charts into the neighbour they fit best
//! 3. project each chart onto its average plane, then relax the UVs toward the true 3D edge lengths
//!    (this is what makes the density match even on strongly curved charts)
//! 4. rotate each chart to its tightest bounding box
//! 5. pack every chart with ONE shared px-per-unit scale (bisected to fill the atlas)

use crate::mesh::{Mesh, Progress};
use rayon::prelude::*;
use std::collections::VecDeque;

#[derive(Clone)]
pub struct UvSettings {
    /// maximum angle between a triangle and the chart's average normal (degrees)
    pub angle: f32,
    /// gutter between islands, in pixels (also the texture dilation radius)
    pub pad: u32,
    /// stretch-relaxation iterations
    pub relax: u32,
    /// charts smaller than this many triangles are merged into a neighbour when possible
    pub min_tris: u32,
}
impl Default for UvSettings {
    fn default() -> Self {
        UvSettings { angle: 45.0, pad: 4, relax: 40, min_tris: 24 }
    }
}

pub struct UvLayout {
    pub tex: u32,
    /// per-triangle corner positions in atlas pixels (x right, y down, v = 1 - y/tex)
    pub corner_px: Vec<[[f32; 2]; 3]>,
    pub chart: Vec<u32>,
    pub n_charts: usize,
    /// shared texel density: atlas pixels per world unit
    pub px_per_unit: f32,
    /// fraction of the atlas covered by triangles
    pub utilization: f32,
    /// area-weighted fraction of the surface whose texel density is within +-15% / +-30% of px_per_unit
    pub within15: f32,
    pub within30: f32,
    pub fallback_charts: usize,
}

type V3 = [f32; 3];
fn sub(a: V3, b: V3) -> V3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn dot(a: V3, b: V3) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cross(a: V3, b: V3) -> V3 { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }
fn len(a: V3) -> f32 { dot(a, a).sqrt() }
fn norm(a: V3) -> V3 {
    let l = len(a);
    if l < 1e-30 { [0.0, 0.0, 1.0] } else { [a[0] / l, a[1] / l, a[2] / l] }
}

fn find(rep: &mut [u32], mut x: u32) -> u32 {
    while rep[x as usize] != x {
        rep[x as usize] = rep[rep[x as usize] as usize];
        x = rep[x as usize];
    }
    x
}

/// first-fit shelf packing; rects are (w,h) in px already including padding, sorted by height descending.
fn shelf_pack(rects: &[(f32, f32)], tsz: f32) -> Option<Vec<(f32, f32)>> {
    let mut shelves: Vec<(f32, f32, f32)> = Vec::new(); // y, h, x cursor
    let mut ycur = 0.0f32;
    let mut out = Vec::with_capacity(rects.len());
    for &(w, h) in rects {
        if w > tsz || h > tsz {
            return None;
        }
        let mut placed = None;
        for s in shelves.iter_mut() {
            if s.1 >= h && s.2 + w <= tsz {
                placed = Some((s.2, s.0));
                s.2 += w;
                break;
            }
        }
        if placed.is_none() {
            if ycur + h > tsz {
                return None;
            }
            shelves.push((ycur, h, w));
            placed = Some((0.0, ycur));
            ycur += h;
        }
        out.push(placed.unwrap());
    }
    Some(out)
}

// ---------------------------------------------------------------------------
//  outline ("profile") packing: islands may nest into each other's concave outlines
// ---------------------------------------------------------------------------
const NONE_L: i32 = i32::MAX / 2;
const NONE_R: i32 = i32::MIN / 2;

struct Profile {
    left: Vec<i32>,
    right: Vec<i32>,
    max_right: i32,
}

/// per-pixel-row extents of one island (local px, gutter included)
fn island_profile(tris: &[u32], lv: &[u32], uv: &[[f32; 2]], dim_h: f32, scale: f32, pad: i32) -> Profile {
    let h = (dim_h * scale).ceil() as i32 + 2 * pad + 2;
    let mut left = vec![NONE_L; h as usize];
    let mut right = vec![NONE_R; h as usize];
    let pt = |v: u32| -> (f32, f32) {
        let q = uv[v as usize];
        (q[0] * scale + pad as f32, (dim_h - q[1]) * scale + pad as f32)
    };
    let mut upd = |row: i32, x0: f32, x1: f32, left: &mut Vec<i32>, right: &mut Vec<i32>| {
        if row < 0 || row >= h {
            return;
        }
        let r = row as usize;
        left[r] = left[r].min(x0.floor() as i32);
        right[r] = right[r].max(x1.ceil() as i32);
    };
    for &t in tris {
        let p = [pt(lv[t as usize * 3]), pt(lv[t as usize * 3 + 1]), pt(lv[t as usize * 3 + 2])];
        let ymin = p.iter().map(|q| q.1).fold(f32::MAX, f32::min);
        let ymax = p.iter().map(|q| q.1).fold(f32::MIN, f32::max);
        // vertices (covers triangles smaller than a row)
        for q in &p {
            upd(q.1.floor() as i32, q.0, q.0, &mut left, &mut right);
        }
        let y_first = ymin.ceil() as i32;
        let y_last = ymax.floor() as i32;
        for y in y_first..=y_last {
            let yf = y as f32;
            let (mut x0, mut x1) = (f32::MAX, f32::MIN);
            for e in 0..3 {
                let (a, b) = (p[e], p[(e + 1) % 3]);
                if (a.1 <= yf && b.1 >= yf) || (b.1 <= yf && a.1 >= yf) {
                    let x = if (b.1 - a.1).abs() < 1e-9 {
                        // horizontal edge: both ends
                        x0 = x0.min(a.0.min(b.0));
                        x1 = x1.max(a.0.max(b.0));
                        continue;
                    } else {
                        a.0 + (b.0 - a.0) * (yf - a.1) / (b.1 - a.1)
                    };
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                }
            }
            if x0 <= x1 {
                upd(y - 1, x0, x1, &mut left, &mut right);
                upd(y, x0, x1, &mut left, &mut right);
            }
        }
    }
    // gutter: grow by pad in every direction
    let src_l = left.clone();
    let src_r = right.clone();
    for r in 0..h as usize {
        let (mut l, mut rr) = (NONE_L, NONE_R);
        for k in (r as i32 - pad).max(0)..=(r as i32 + pad).min(h - 1) {
            l = l.min(src_l[k as usize]);
            rr = rr.max(src_r[k as usize]);
        }
        left[r] = if l == NONE_L { NONE_L } else { l - pad };
        right[r] = if rr == NONE_R { NONE_R } else { rr + pad };
    }
    let max_right = right.iter().copied().max().unwrap_or(0).max(0);
    Profile { left, right, max_right }
}

fn profile_pack(profiles: &[Profile], order: &[usize], tsz: i32) -> Option<Vec<(f32, f32)>> {
    let mut edge = vec![0i32; tsz as usize];
    let mut out = vec![(0.0f32, 0.0f32); profiles.len()];
    for &c in order {
        let p = &profiles[c];
        let h = p.left.len() as i32;
        if h > tsz || p.max_right > tsz {
            return None;
        }
        let best = (0..=((tsz - h) / 2))
            .into_par_iter()
            .filter_map(|k| {
                let y0 = k * 2;
                let mut x = 0i32;
                for r in 0..h as usize {
                    if p.left[r] != NONE_L {
                        x = x.max(edge[y0 as usize + r] - p.left[r]);
                    }
                }
                if x + p.max_right <= tsz { Some((x, y0)) } else { None }
            })
            .min_by_key(|&(x, y0)| (x, y0));
        let (x, y0) = best?;
        for r in 0..h as usize {
            if p.right[r] != NONE_R {
                let e = &mut edge[y0 as usize + r];
                *e = (*e).max(x + p.right[r] + 1);
            }
        }
        out[c] = (x as f32, y0 as f32);
    }
    Some(out)
}

pub fn build(mesh: &Mesh, tex: u32, st: &UvSettings, pr: &Progress) -> UvLayout {
    let nt = mesh.tris.len();
    let pos = &mesh.pos;
    pr.set("UV: face normals", 0.90);

    // ---- face normals + areas --------------------------------------------------
    let fa: Vec<(V3, f32)> = mesh
        .tris
        .par_iter()
        .map(|t| {
            let n = cross(sub(pos[t[1] as usize], pos[t[0] as usize]), sub(pos[t[2] as usize], pos[t[0] as usize]));
            let l = len(n);
            if l < 1e-30 {
                return ([0.0, 0.0, 1.0], 0.0);
            }
            // growth uses the smooth (distance-field) vertex normals: far less noisy than facet normals
            let (a, b, c) = (mesh.nrm[t[0] as usize], mesh.nrm[t[1] as usize], mesh.nrm[t[2] as usize]);
            let sn = [a[0] + b[0] + c[0], a[1] + b[1] + c[1], a[2] + b[2] + c[2]];
            let sl = len(sn);
            if sl < 1e-6 {
                ([n[0] / l, n[1] / l, n[2] / l], 0.5 * l)
            } else {
                ([sn[0] / sl, sn[1] / sl, sn[2] / sl], 0.5 * l)
            }
        })
        .collect();

    // ---- adjacency --------------------------------------------------------------
    let mut ek: Vec<(u64, u32)> = Vec::with_capacity(nt * 3);
    for (i, t) in mesh.tris.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let (lo, hi) = if a < b { (a, b) } else { (b, a) };
            ek.push((((lo as u64) << 32) | hi as u64, i as u32 * 3 + k as u32));
        }
    }
    ek.par_sort_unstable();
    let mut nb = vec![[u32::MAX; 3]; nt];
    let mut i = 0;
    while i + 1 < ek.len() {
        if ek[i].0 == ek[i + 1].0 {
            let (ta, ka) = ((ek[i].1 / 3) as usize, (ek[i].1 % 3) as usize);
            let (tb, kb) = ((ek[i + 1].1 / 3) as usize, (ek[i + 1].1 % 3) as usize);
            if ta != tb {
                nb[ta][ka] = tb as u32;
                nb[tb][kb] = ta as u32;
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    drop(ek);

    // ---- chart growing ----------------------------------------------------------
    pr.set("UV: growing charts", 0.905);
    let cos_run = st.angle.to_radians().cos();
    let cos_seed = (st.angle * 1.3).min(75.0).to_radians().cos();
    let mut chart = vec![u32::MAX; nt];
    let mut n_charts = 0u32;
    let mut queue: VecDeque<u32> = VecDeque::new();
    for s in 0..nt {
        if chart[s] != u32::MAX {
            continue;
        }
        let id = n_charts;
        n_charts += 1;
        chart[s] = id;
        let seed_n = fa[s].0;
        let mut acc = [fa[s].0[0] * fa[s].1.max(1e-20), fa[s].0[1] * fa[s].1.max(1e-20), fa[s].0[2] * fa[s].1.max(1e-20)];
        let mut cn = seed_n;
        queue.clear();
        queue.push_back(s as u32);
        while let Some(t) = queue.pop_front() {
            for k in 0..3 {
                let o = nb[t as usize][k];
                if o == u32::MAX || chart[o as usize] != u32::MAX {
                    continue;
                }
                let (on, oa) = fa[o as usize];
                if dot(on, cn) >= cos_run && dot(on, seed_n) >= cos_seed {
                    chart[o as usize] = id;
                    let w = oa.max(1e-20);
                    acc = [acc[0] + on[0] * w, acc[1] + on[1] * w, acc[2] + on[2] * w];
                    cn = norm(acc);
                    queue.push_back(o);
                }
            }
        }
    }

    // ---- merge tiny charts --------------------------------------------------------
    pr.set("UV: merging small charts", 0.915);
    for _pass in 0..3 {
        let nc = n_charts as usize;
        let mut count = vec![0u32; nc];
        let mut nsum = vec![[0.0f32; 3]; nc];
        for i in 0..nt {
            let c = chart[i] as usize;
            count[c] += 1;
            let w = fa[i].1.max(1e-20);
            for k in 0..3 {
                nsum[c][k] += fa[i].0[k] * w;
            }
        }
        let cnorm: Vec<V3> = nsum.iter().map(|n| norm(*n)).collect();
        // csr of triangles by chart
        let mut start = vec![0u32; nc + 1];
        for c in 0..nc {
            start[c + 1] = start[c] + count[c];
        }
        let mut fill = start.clone();
        let mut order = vec![0u32; nt];
        for i in 0..nt {
            let c = chart[i] as usize;
            order[fill[c] as usize] = i as u32;
            fill[c] += 1;
        }
        let small: Vec<u32> = (0..nc as u32).filter(|&c| count[c as usize] < st.min_tris).collect();
        if small.is_empty() {
            break;
        }
        let decisions: Vec<(u32, u32)> = small
            .par_iter()
            .filter_map(|&c| {
                let tris = &order[start[c as usize] as usize..start[c as usize + 1] as usize];
                let mut cand: Vec<(u32, u32)> = Vec::new();
                for &t in tris {
                    for k in 0..3 {
                        let o = nb[t as usize][k];
                        if o == u32::MAX {
                            continue;
                        }
                        let d = chart[o as usize];
                        if d == c {
                            continue;
                        }
                        if let Some(e) = cand.iter_mut().find(|e| e.0 == d) {
                            e.1 += 1;
                        } else {
                            cand.push((d, 1));
                        }
                    }
                }
                cand.sort_by(|a, b| b.1.cmp(&a.1));
                for (d, _) in cand {
                    // never merge into something not larger (keeps the merge graph acyclic)
                    let (cc, cd) = (count[c as usize], count[d as usize]);
                    if cd < cc || (cd == cc && d < c) {
                        continue;
                    }
                    let nd = cnorm[d as usize];
                    let ok = tris.iter().all(|&t| dot(fa[t as usize].0, nd) >= 0.2);
                    if ok {
                        return Some((c, d));
                    }
                }
                None
            })
            .collect();
        if decisions.is_empty() {
            break;
        }
        let mut rep: Vec<u32> = (0..n_charts).collect();
        for (c, d) in &decisions {
            rep[*c as usize] = *d;
        }
        let mut rep2 = rep.clone();
        for c in 0..nc as u32 {
            rep2[c as usize] = find(&mut rep, c);
        }
        for c in chart.iter_mut() {
            *c = rep2[*c as usize];
        }
        // compact
        let mut remap = vec![u32::MAX; nc];
        let mut next = 0u32;
        for c in chart.iter_mut() {
            if remap[*c as usize] == u32::MAX {
                remap[*c as usize] = next;
                next += 1;
            }
            *c = remap[*c as usize];
        }
        n_charts = next;
    }
    let nc = n_charts as usize;

    // ---- chart frames -------------------------------------------------------------
    let mut nsum = vec![[0.0f32; 3]; nc];
    for i in 0..nt {
        let c = chart[i] as usize;
        let w = fa[i].1.max(1e-20);
        for k in 0..3 {
            nsum[c][k] += fa[i].0[k] * w;
        }
    }
    let frames: Vec<(V3, V3)> = nsum
        .iter()
        .map(|n| {
            let n = norm(*n);
            let helper = if n[1].abs() < 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
            let t = norm(cross(n, helper));
            let b = cross(n, t);
            (t, b)
        })
        .collect();

    // ---- local (chart, vertex) indexing ---------------------------------------------
    pr.set("UV: projecting + relaxing", 0.92);
    let mut keys: Vec<u64> = Vec::with_capacity(nt * 3);
    for i in 0..nt {
        for k in 0..3 {
            keys.push(((chart[i] as u64) << 32) | mesh.tris[i][k] as u64);
        }
    }
    keys.par_sort_unstable();
    keys.dedup();
    let nv = keys.len();
    let lv: Vec<u32> = (0..nt * 3)
        .into_par_iter()
        .map(|c| {
            let (i, k) = (c / 3, c % 3);
            let key = ((chart[i] as u64) << 32) | mesh.tris[i][k] as u64;
            keys.binary_search(&key).unwrap() as u32
        })
        .collect();
    // vertex range of each chart
    let mut vstart = vec![0usize; nc + 1];
    {
        let mut c = 0usize;
        for (vi, k) in keys.iter().enumerate() {
            let kc = (*k >> 32) as usize;
            while c < kc {
                c += 1;
                vstart[c] = vi;
            }
        }
        while c < nc {
            c += 1;
            vstart[c] = nv;
        }
    }
    let uv0: Vec<[f32; 2]> = keys
        .par_iter()
        .map(|k| {
            let c = (*k >> 32) as usize;
            let p = pos[(*k & 0xffff_ffff) as usize];
            [dot(p, frames[c].0), dot(p, frames[c].1)]
        })
        .collect();

    // corners grouped by local vertex
    let mut cstart = vec![0u32; nv + 1];
    for &v in &lv {
        cstart[v as usize + 1] += 1;
    }
    for v in 0..nv {
        cstart[v + 1] += cstart[v];
    }
    let mut cfill = cstart.clone();
    let mut corners = vec![0u32; nt * 3];
    for (c, &v) in lv.iter().enumerate() {
        corners[cfill[v as usize] as usize] = c as u32;
        cfill[v as usize] += 1;
    }
    drop(cfill);

    // ---- stretch relaxation ----------------------------------------------------------
    let iters = if nt > 3_000_000 { st.relax.min(15) } else { st.relax };
    let mut uv = uv0.clone();
    let mut nuv = uv.clone();
    for _ in 0..iters {
        nuv.par_iter_mut().enumerate().for_each(|(i, out)| {
            let ui = uv[i];
            let (mut sx, mut sy, mut cnt) = (0.0f32, 0.0f32, 0.0f32);
            for &c in &corners[cstart[i] as usize..cstart[i + 1] as usize] {
                let (t, k) = ((c / 3) as usize, (c % 3) as usize);
                let tri = mesh.tris[t];
                for m in [(k + 1) % 3, (k + 2) % 3] {
                    let j = lv[t * 3 + m] as usize;
                    let l = len(sub(pos[tri[k] as usize], pos[tri[m] as usize]));
                    let (dx, dy) = (ui[0] - uv[j][0], ui[1] - uv[j][1]);
                    let d = (dx * dx + dy * dy).sqrt();
                    if d > 1e-20 {
                        sx += uv[j][0] + dx / d * l;
                        sy += uv[j][1] + dy / d * l;
                        cnt += 1.0;
                    }
                }
            }
            *out = if cnt > 0.0 { [ui[0] + 0.6 * (sx / cnt - ui[0]), ui[1] + 0.6 * (sy / cnt - ui[1])] } else { ui };
        });
        std::mem::swap(&mut uv, &mut nuv);
    }
    drop(nuv);

    // fold-over guard: a chart whose relaxed UVs flip is blended back toward its planar projection
    // (full -> 60% -> 30% -> plain planar)
    let mut fallback = 0usize;
    if iters > 0 {
        let relaxed = uv.clone();
        let mut pending: Vec<bool> = vec![true; nc];
        for (step, lam) in [1.0f32, 0.6, 0.3, 0.0].iter().enumerate() {
            for c in 0..nc {
                if pending[c] {
                    for v in vstart[c]..vstart[c + 1] {
                        uv[v] = [uv0[v][0] + lam * (relaxed[v][0] - uv0[v][0]), uv0[v][1] + lam * (relaxed[v][1] - uv0[v][1])];
                    }
                }
            }
            if step == 3 {
                fallback = pending.iter().filter(|p| **p).count();
                break;
            }
            let mut bad = vec![false; nc];
            for i in 0..nt {
                let c = chart[i] as usize;
                if !pending[c] || bad[c] {
                    continue;
                }
                let (a, b, cc) = (uv[lv[i * 3] as usize], uv[lv[i * 3 + 1] as usize], uv[lv[i * 3 + 2] as usize]);
                let sa = 0.5 * ((b[0] - a[0]) * (cc[1] - a[1]) - (cc[0] - a[0]) * (b[1] - a[1]));
                if sa < 0.02 * fa[i].1 {
                    bad[c] = true;
                }
            }
            for c in 0..nc {
                if pending[c] && !bad[c] {
                    pending[c] = false;
                }
            }
            if !pending.iter().any(|p| *p) {
                break;
            }
        }
    }

    // ---- per-chart rotation to minimum bounding box ------------------------------------
    pr.set("UV: fitting islands", 0.95);
    let mut dims = vec![(0.0f32, 0.0f32); nc];
    {
        let ranges: Vec<(usize, usize)> = (0..nc).map(|c| (vstart[c], vstart[c + 1])).collect();
        let mut chunks: Vec<&mut [[f32; 2]]> = Vec::with_capacity(nc);
        let mut rest: &mut [[f32; 2]] = &mut uv[..];
        for (a, b) in &ranges {
            let (head, tail) = rest.split_at_mut(b - a);
            chunks.push(head);
            rest = tail;
        }
        let res: Vec<(f32, f32)> = chunks
            .par_iter_mut()
            .map(|pts| {
                let mut best = (f32::MAX, 0.0f32);
                for a in 0..30 {
                    let th = (a as f32 * 3.0).to_radians();
                    let (s, c) = th.sin_cos();
                    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                    for p in pts.iter() {
                        let x = p[0] * c + p[1] * s;
                        let y = -p[0] * s + p[1] * c;
                        x0 = x0.min(x);
                        y0 = y0.min(y);
                        x1 = x1.max(x);
                        y1 = y1.max(y);
                    }
                    let area = (x1 - x0) * (y1 - y0);
                    if area < best.0 {
                        best = (area, th);
                    }
                }
                let (s, c) = best.1.sin_cos();
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for p in pts.iter_mut() {
                    let x = p[0] * c + p[1] * s;
                    let y = -p[0] * s + p[1] * c;
                    *p = [x, y];
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                }
                for p in pts.iter_mut() {
                    p[0] -= x0;
                    p[1] -= y0;
                }
                ((x1 - x0).max(1e-9), (y1 - y0).max(1e-9))
            })
            .collect();
        dims.copy_from_slice(&res);
    }

    // ---- uniform-density packing ---------------------------------------------------------
    pr.set("UV: packing", 0.96);
    let tsz = tex as f32;
    let pad = st.pad as f32;
    let mut order: Vec<usize> = (0..nc).collect();
    order.sort_by(|&a, &b| dims[b].1.partial_cmp(&dims[a].1).unwrap());
    let bbox_area: f64 = dims.iter().map(|d| (d.0 * d.1) as f64).sum();
    let mut lo = 0.0f32;
    let mut hi = ((tsz as f64 * tsz as f64 / bbox_area.max(1e-30)).sqrt() as f32) * 1.2;
    let mut best: Option<(f32, Vec<(f32, f32)>)> = None;
    for _ in 0..28 {
        let mid = 0.5 * (lo + hi);
        let rects: Vec<(f32, f32)> = order.iter().map(|&c| ((dims[c].0 * mid).ceil() + 2.0 * pad, (dims[c].1 * mid).ceil() + 2.0 * pad)).collect();
        match shelf_pack(&rects, tsz) {
            Some(p) => {
                best = Some((mid, p));
                lo = mid;
            }
            None => hi = mid,
        }
    }
    let (mut scale, placed) = best.unwrap_or_else(|| (1e-6, vec![(0.0, 0.0); nc]));
    let mut origin = vec![(0.0f32, 0.0f32); nc];
    for (k, &c) in order.iter().enumerate() {
        origin[c] = placed[k];
    }

    // try the outline packer at larger scales (islands nest into each other)
    {
        pr.set("UV: nesting islands", 0.965);
        // triangles grouped by chart
        let mut cstart_t = vec![0u32; nc + 1];
        for &c in &chart {
            cstart_t[c as usize + 1] += 1;
        }
        for c in 0..nc {
            cstart_t[c + 1] += cstart_t[c];
        }
        let mut fillp = cstart_t.clone();
        let mut tri_by_chart = vec![0u32; nt];
        for (i, &c) in chart.iter().enumerate() {
            tri_by_chart[fillp[c as usize] as usize] = i as u32;
            fillp[c as usize] += 1;
        }
        let mut area_order: Vec<usize> = (0..nc).collect();
        area_order.sort_by(|&a, &b| (dims[b].0 * dims[b].1).partial_cmp(&(dims[a].0 * dims[a].1)).unwrap());
        let padi = st.pad as i32;
        let make = |sc: f32| -> Vec<Profile> {
            (0..nc)
                .into_par_iter()
                .map(|c| island_profile(&tri_by_chart[cstart_t[c] as usize..cstart_t[c + 1] as usize], &lv, &uv, dims[c].1, sc, padi))
                .collect()
        };
        let (mut lo2, mut hi2) = (scale, scale * 2.2);
        let mut found: Option<(f32, Vec<(f32, f32)>)> = None;
        for _ in 0..11 {
            if pr.cancelled() {
                break;
            }
            let mid = 0.5 * (lo2 + hi2);
            let profs = make(mid);
            match profile_pack(&profs, &area_order, tex as i32) {
                Some(p) => {
                    found = Some((mid, p));
                    lo2 = mid;
                }
                None => hi2 = mid,
            }
        }
        if let Some((sc, p)) = found {
            scale = sc;
            origin = p;
        }
    }
    if std::env::var("FF_UVDBG").is_ok() {
        let packed: f64 = dims.iter().map(|d| ((d.0 * scale + 2.0 * pad) * (d.1 * scale + 2.0 * pad)) as f64).sum();
        eprintln!("uv dbg: charts {} bbox-with-pad fill of atlas {:.1}%", nc, 100.0 * packed / (tsz as f64 * tsz as f64));
    }
    let corner_px: Vec<[[f32; 2]; 3]> = (0..nt)
        .into_par_iter()
        .map(|i| {
            let c = chart[i] as usize;
            let mut out = [[0.0f32; 2]; 3];
            for k in 0..3 {
                let q = uv[lv[i * 3 + k] as usize];
                out[k] = [origin[c].0 + pad + q[0] * scale, origin[c].1 + pad + (dims[c].1 - q[1]) * scale];
            }
            out
        })
        .collect();

    // ---- statistics -------------------------------------------------------------------------
    let (mut a_tot, mut a15, mut a30, mut uv_area) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for i in 0..nt {
        let c = corner_px[i];
        let sa = 0.5 * ((c[1][0] - c[0][0]) * (c[2][1] - c[0][1]) - (c[2][0] - c[0][0]) * (c[1][1] - c[0][1])).abs();
        uv_area += sa as f64;
        let a3 = fa[i].1;
        if a3 <= 0.0 {
            continue;
        }
        let r = (sa / a3).sqrt() / scale;
        a_tot += a3 as f64;
        if (r - 1.0).abs() <= 0.15 {
            a15 += a3 as f64;
        }
        if (r - 1.0).abs() <= 0.30 {
            a30 += a3 as f64;
        }
    }
    UvLayout {
        tex,
        corner_px,
        chart,
        n_charts: nc,
        px_per_unit: scale,
        utilization: (uv_area / (tsz as f64 * tsz as f64)) as f32,
        within15: (a15 / a_tot.max(1e-30)) as f32,
        within30: (a30 / a_tot.max(1e-30)) as f32,
        fallback_charts: fallback,
    }
}

/// island layout picture: filled charts in distinct hues with wire edges (RGBA8, tex x tex)
pub fn layout_image(uv: &UvLayout) -> Vec<u8> {
    let t = uv.tex as usize;
    let mut img = vec![0u8; t * t * 4];
    for p in img.chunks_mut(4) {
        p.copy_from_slice(&[14, 18, 24, 255]);
    }
    let hue = |c: u32| -> [f32; 3] {
        let h = ((c as f32) * 0.618034).fract();
        let k = |n: f32| ((h * 6.0 + n) % 6.0 - 3.0).abs() - 1.0;
        [k(0.0).clamp(0.0, 1.0), k(4.0).clamp(0.0, 1.0), k(2.0).clamp(0.0, 1.0)]
    };
    for (i, c) in uv.corner_px.iter().enumerate() {
        let col = hue(uv.chart[i]);
        let minx = c.iter().map(|q| q[0]).fold(f32::MAX, f32::min).floor().max(0.0) as i32;
        let maxx = (c.iter().map(|q| q[0]).fold(f32::MIN, f32::max).ceil() as i32).min(t as i32 - 1);
        let miny = c.iter().map(|q| q[1]).fold(f32::MAX, f32::min).floor().max(0.0) as i32;
        let maxy = (c.iter().map(|q| q[1]).fold(f32::MIN, f32::max).ceil() as i32).min(t as i32 - 1);
        let det = (c[1][1] - c[2][1]) * (c[0][0] - c[2][0]) + (c[2][0] - c[1][0]) * (c[0][1] - c[2][1]);
        if det.abs() < 1e-12 {
            continue;
        }
        let e_len = |a: [f32; 2], b: [f32; 2]| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt().max(1e-9);
        let (l0e, l1e, l2e) = (e_len(c[1], c[2]), e_len(c[2], c[0]), e_len(c[0], c[1]));
        for y in miny..=maxy {
            for x in minx..=maxx {
                let (qx, qy) = (x as f32 + 0.5, y as f32 + 0.5);
                let l0 = ((c[1][1] - c[2][1]) * (qx - c[2][0]) + (c[2][0] - c[1][0]) * (qy - c[2][1])) / det;
                let l1 = ((c[2][1] - c[0][1]) * (qx - c[2][0]) + (c[0][0] - c[2][0]) * (qy - c[2][1])) / det;
                let l2 = 1.0 - l0 - l1;
                if l0 < 0.0 || l1 < 0.0 || l2 < 0.0 {
                    continue;
                }
                let dmin = (l0 * det.abs() / l0e).min(l1 * det.abs() / l1e).min(l2 * det.abs() / l2e);
                let f = if dmin < 0.7 { 1.0 } else { 0.38 };
                let o = (y as usize * t + x as usize) * 4;
                img[o] = (col[0] * 255.0 * f) as u8;
                img[o + 1] = (col[1] * 255.0 * f) as u8;
                img[o + 2] = (col[2] * 255.0 * f) as u8;
            }
        }
    }
    img
}

/// plain checker texture (assign it to the exported mesh to inspect texel density)
pub fn checker_image(tex: u32) -> Vec<u8> {
    let t = tex as usize;
    let sq = (t / 32).max(4);
    let mut img = vec![255u8; t * t * 4];
    for y in 0..t {
        for x in 0..t {
            let on = ((x / sq) + (y / sq)) % 2 == 0;
            let (r, g, b) = if on { (235, 235, 235) } else { (70, 90, 110) };
            let o = (y * t + x) * 4;
            img[o] = r;
            img[o + 1] = g;
            img[o + 2] = b;
        }
    }
    img
}
