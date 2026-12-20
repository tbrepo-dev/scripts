// ============================================================================
//  FRACTAL FORGE  -  ray marched distance-estimated fractals
//  One module, used by: preview/final render (fs_main), probes and the
//  mesh-export compute passes (cs_*).  The same de() drives all of them.
// ============================================================================

struct U {
  cam_pos:   vec4<f32>,   // xyz, w = tan(fov/2)
  cam_right: vec4<f32>,
  cam_up:    vec4<f32>,
  cam_fwd:   vec4<f32>,
  view:      vec4<f32>,   // width, height, jitter x, jitter y
  setup:     vec4<f32>,   // fractal id, variant, iterations, sample index
  march:     vec4<f32>,   // max_steps, detail, max_dist, step_mult
  tm:        vec4<f32>,   // time, shadow max dist, 0, 0
  sun_dir:   vec4<f32>,   // xyz (towards sun), intensity
  sun_col:   vec4<f32>,   // rgb, sun disc size
  sky:       vec4<f32>,   // mode (0 phys / 1 env), env intensity, env rotation, show_bg
  shade1:    vec4<f32>,   // roughness, metallic, ao_strength, ao_radius
  shade2:    vec4<f32>,   // fog_density, glow, reflect, spec
  shade3:    vec4<f32>,   // shadow_strength, shadow_softness, shadows_on, reflect_bounce
  color1:    vec4<f32>,   // mode, scale, offset, trap_mix
  pal_a:     vec4<f32>,
  pal_b:     vec4<f32>,
  pal_c:     vec4<f32>,
  pal_d:     vec4<f32>,
  tone:      vec4<f32>,   // exposure, contrast, saturation, tonemap mode
  dof:       vec4<f32>,   // focus dist, aperture, bg transparent, env mip count
  fog_col:   vec4<f32>,   // rgb, use_sky
  glow_col:  vec4<f32>,   // rgb, falloff (pixels)
  clip:      vec4<f32>,   // normal xyz, offset
  flags:     vec4<f32>,   // clip_on, ao_steps_mix, 0, 0
  xr0:       vec4<f32>,   // rotation row 0, w = uniform scale
  xr1:       vec4<f32>,
  xr2:       vec4<f32>,
  grid:      vec4<f32>,   // grid origin xyz, cell size h
  grid2:     vec4<f32>,   // iso, item count, dispatch stride, refine flag
  probe:     vec4<f32>,   // ndc x, ndc y
  sh:        array<vec4<f32>, 9>,
  p:         array<vec4<f32>, 4>,
  nz:        array<vec4<f32>, 4>,
  ex:        array<vec4<f32>, 53>,  // [kind, mode, amp, freq] [octaves, lacunarity, gain, warp] [threshold, blend, colour mix, lipschitz] [offset xyz, -]
  hy:        array<vec4<f32>, 32>,  // hybrid chain: 4 vec4 per stage: [kind a b c] + 3 rotation rows (row0.w = has rotation)
  gr:        array<vec4<f32>, 9>,   // gradient: gr[0] = [stop count (0 = cosine palette), wrap 0 repeat / 1 mirror / 2 clamp], gr[1..8] = [rgb, pos] sorted
  vx:        array<vec4<f32>, 5>,   // vortex: [cell offset xyz, blend], cell rotation rows (w: curl, core radius, -), [core rgb, core glow]
};

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var env_tex: texture_2d<f32>;
@group(0) @binding(2) var env_smp: sampler;
@group(0) @binding(3) var matcap_tex: texture_2d<f32>;

@group(1) @binding(0) var<storage, read> in_buf: array<vec4<f32>>;
@group(1) @binding(1) var<storage, read_write> out_v4: array<vec4<f32>>;
@group(1) @binding(3) var<storage, read_write> out_f: array<f32>;
@group(1) @binding(4) var accum_tex: texture_2d<f32>;
@group(1) @binding(5) var bloom_tex: texture_2d<f32>;

const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;

var<private> g_trap: vec4<f32>;
// soft minimum for orbit traps: removes the hard colour seams where a different iteration becomes the minimum
fn tmin(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
  let k = 0.3;
  let h = max(vec4<f32>(k) - abs(a - b), vec4<f32>(0.0)) / k;
  return min(a, b) - h * h * k * 0.25;
}

var<private> g_noise: f32;
var<private> g_rng: u32 = 0u;
var<private> g_seed: vec2<f32>;    // per pixel + per sample random (render only; 0 elsewhere)
var<private> g_expo: f32 = 0.5;    // form exposure at the shaded point (colour mapping 7)

// ----------------------------------------------------------------------------
//  helpers
// ----------------------------------------------------------------------------
fn rot_x(a: f32) -> mat3x3<f32> { let c = cos(a); let s = sin(a); return mat3x3<f32>(vec3<f32>(1.0,0.0,0.0), vec3<f32>(0.0,c,s), vec3<f32>(0.0,-s,c)); }
fn rot_y(a: f32) -> mat3x3<f32> { let c = cos(a); let s = sin(a); return mat3x3<f32>(vec3<f32>(c,0.0,-s), vec3<f32>(0.0,1.0,0.0), vec3<f32>(s,0.0,c)); }
fn rot_z(a: f32) -> mat3x3<f32> { let c = cos(a); let s = sin(a); return mat3x3<f32>(vec3<f32>(c,s,0.0), vec3<f32>(-s,c,0.0), vec3<f32>(0.0,0.0,1.0)); }
fn rot_xyz(a: vec3<f32>) -> mat3x3<f32> { return rot_z(a.z) * rot_y(a.y) * rot_x(a.x); }

fn pcg(v: u32) -> u32 {
  let s = v * 747796405u + 2891336453u;
  let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
  return (w >> 22u) ^ w;
}
fn rand2(px: vec2<f32>, n: u32) -> vec2<f32> {
  let a = pcg(u32(px.x) + pcg(u32(px.y) + pcg(n * 9781u + 1u)));
  let b = pcg(a + 12345u);
  return vec2<f32>(f32(a) / 4294967295.0, f32(b) / 4294967295.0);
}

fn qmul(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
  return vec4<f32>(
    a.x*b.x - a.y*b.y - a.z*b.z - a.w*b.w,
    a.x*b.y + a.y*b.x + a.z*b.w - a.w*b.z,
    a.x*b.z - a.y*b.w + a.z*b.x + a.w*b.y,
    a.x*b.w + a.y*b.z - a.z*b.y + a.w*b.x);
}
fn qsqr(a: vec4<f32>) -> vec4<f32> {
  return vec4<f32>(a.x*a.x - dot(a.yzw, a.yzw), 2.0 * a.x * a.yzw);
}

// ----------------------------------------------------------------------------
//  FRACTAL 0 : MANDELBULB
//  p0: power, bailout, julia mix, julia x | p1: julia y, julia z, twist
//  variants: 0 classic, 1 burning (abs), 2 sideways axis
// ----------------------------------------------------------------------------
fn de_bulb(p0: vec3<f32>) -> f32 {
  let variant = i32(u.setup.y + 0.5);
  let power = u.p[0].x;
  let bail = max(u.p[0].y, 2.0);
  let jul = u.p[0].z;
  let jc = vec3<f32>(u.p[0].w, u.p[1].x, u.p[1].y);
  let twist = u.p[1].z;
  let c = mix(p0, jc, jul);
  let iters = i32(u.setup.z);
  var z = p0;
  var dr = 1.0;
  var r = length(z);
  var trap = vec4<f32>(1e10);
  var escaped = false;
  let tw = rot_y(twist);
  for (var i = 0; i < iters; i++) {
    r = length(z);
    if (r > bail) { escaped = true; break; }
    if (variant == 1) { z = abs(z); }
    var zz = z;
    if (variant == 2) { zz = vec3<f32>(z.z, z.x, z.y); }
    let th = acos(clamp(zz.z / max(r, 1e-9), -1.0, 1.0));
    let ph = atan2(zz.y, zz.x);
    dr = pow(r, power - 1.0) * power * dr + 1.0;
    let zr = pow(r, power);
    let th2 = th * power;
    let ph2 = ph * power;
    var nz = zr * vec3<f32>(sin(th2) * cos(ph2), sin(th2) * sin(ph2), cos(th2));
    if (variant == 2) { nz = vec3<f32>(nz.y, nz.z, nz.x); }
    z = nz + c;
    if (twist != 0.0) { z = tw * z; }
    trap = min(trap, vec4<f32>(abs(z), dot(z, z)));
  }
  g_trap = trap;
  if (!escaped) { return 0.0; }
  return 0.5 * log(r) * r / dr;
}

// ----------------------------------------------------------------------------
//  FRACTAL 1 : KLEINIAN
//  variant 0 : Maskit-slice limit set (Jos Leys / Knighty style)
//     p0: KleinR (a), KleinI (b), box Z period, fold wobble
//  variant 1 : box-fold + sphere inversion (Kali-style kleinian)
//     p1: min radius, csize x, csize y, csize z | p2: offset x,y,z, tube radius
// ----------------------------------------------------------------------------
fn de_klein(p_in: vec3<f32>) -> f32 {
  let variant = i32(u.setup.y + 0.5);
  let iters = i32(u.setup.z);
  var trap = vec4<f32>(1e10);
  // variant 2 = variant 0 seen through a sphere inversion (the Blender "seahorse" graph):
  // z0 = c + v R^2 / |v|^2, and distances shrink back by the local scale R^2 / |v|^2
  var p0 = p_in;
  var inv_d = 1.0;
  var inv_d2 = 1.0;
  var bx = 1.0;
  let inverted = variant == 2;
  if (inverted) {
    let c = vec3<f32>(0.0, u.p[3].z, u.p[3].w);
    let R2 = max(u.p[3].y, 1e-4);
    let v = p_in - c;
    inv_d2 = max(dot(v, v), 1e-12);
    inv_d = sqrt(inv_d2);
    p0 = c + v * (R2 / inv_d2);
    bx = max(u.p[3].x, 0.05);
  }
  if (variant == 0 || variant == 2) {
    let a = u.p[0].x;
    var b = u.p[0].y;
    if (abs(b) < 0.0005) { b = 0.0005; }
    let bz = max(u.p[0].z, 0.05);
    let wob = u.p[0].w;
    let f = sign(b) * wob;
    // outside the slab 0 < y < a nothing exists: distance to the slab is a safe bound
    if (!inverted) {
      if (p0.y > a) { g_trap = vec4<f32>(1.0); return p0.y - a + 1e-4; }
      if (p0.y < 0.0) { g_trap = vec4<f32>(1.0); return -p0.y + 1e-4; }
    }
    var z = p0;
    var dd = 1.0;
    // the estimate is only valid once the orbit settles into a cycle: stop there (Jos Leys / Knighty),
    // otherwise the scale keeps growing and every distance collapses toward 0
    var lz = z + vec3<f32>(1.0);
    var llz = z - vec3<f32>(1.0);
    for (var i = 0; i < iters; i++) {
      z.x = z.x + b / a * z.y;
      z.x = z.x - 2.0 * bx * floor((z.x + bx) / (2.0 * bx));
      z.z = z.z - 2.0 * bz * floor((z.z + bz) / (2.0 * bz));
      z.x = z.x - b / a * z.y;
      let xs = z.x + b * 0.5;
      let sep = a * 0.5 + f * (2.0 * a - 1.95) / 4.0 * sign(xs) * (1.0 - exp(-(7.2 - (1.95 - a) * 15.0) * abs(xs)));
      if (z.y >= sep) {
        z = vec3<f32>(-b, a, 0.0) - z;
      }
      let r2 = max(dot(z, z), 1e-9);
      let iR = 1.0 / r2;
      z = z * (-iR);
      z.x = -b - z.x;
      z.y = a + z.y;
      if (inverted) { dd = dd * iR; } else { dd = dd * max(1.0, iR); }
      trap = min(trap, vec4<f32>(abs(z), r2));
      let dz = z - llz;
      if (dot(dz, dz) < 1e-5) { break; }
      llz = lz;
      lz = z;
    }
    g_trap = trap;
    let y = min(z.y, a - z.y);
    var de = min(y, 0.3) / max(dd, 2.0);
    if (inverted) {
      // Knighty's correction back through the inversion
      de = de * inv_d2 / (sqrt(max(u.p[3].y, 1e-4)) + inv_d * de);
    }
    return de;
  }
  // variant 1 : Knighty's PseudoKleinian
  let size = u.p[1].x;
  let cs = vec3<f32>(u.p[1].y, u.p[1].z, u.p[1].w);
  let off = vec3<f32>(u.p[2].x, u.p[2].y, u.p[2].z);
  let thick = u.p[2].w;
  var z = p0;
  var scale = 1.0;
  for (var i = 0; i < iters; i++) {
    z = 2.0 * clamp(z, -cs, cs) - z;
    let r2 = max(dot(z, z), 1e-9);
    let k = max(size / r2, 1.0);
    z = z * k;
    scale = scale * k;
    z = z + off;
    trap = min(trap, vec4<f32>(abs(z), r2));
  }
  g_trap = trap;
  let rxy = length(z.xy);
  // the raw estimate overshoots by up to ~1.6x -> scale down
  return 0.6 * max(rxy - thick, abs(rxy * z.z) / max(length(z), 1e-9)) / scale;
}

// ----------------------------------------------------------------------------
//  FRACTAL 2 : APOLLONIAN
//  p0: shape (inversion strength), base thickness, fold rotation
//  variants: 0 plane, 1 sphere, 2 cylinder
// ----------------------------------------------------------------------------
fn de_apollo(p0: vec3<f32>) -> f32 {
  let variant = i32(u.setup.y + 0.5);
  let iters = i32(u.setup.z);
  let shape = u.p[0].x;
  let thick = u.p[0].y;
  let rot = rot_xyz(vec3<f32>(u.p[0].z, u.p[0].w, u.p[1].x));
  var p = p0;
  var s = 1.0;
  var trap = vec4<f32>(1e10);
  for (var i = 0; i < iters; i++) {
    p = -1.0 + 2.0 * fract(0.5 * p + 0.5);
    let r2 = max(dot(p, p), 1e-9);
    trap = min(trap, vec4<f32>(abs(p), r2));
    let k = shape / r2;
    p = p * k;
    s = s * k;
    p = rot * p;
  }
  g_trap = trap;
  var d = 0.0;
  if (variant == 0) { d = abs(p.y) - thick; }
  else if (variant == 1) { d = min(abs(p.x), min(abs(p.y), abs(p.z))) - thick; }
  else { d = length(p.xz) - 0.5 - thick; }
  return 0.25 * d / s;
}

// ----------------------------------------------------------------------------
//  FRACTAL 3 : QUATERNION JULIA
//  p0: c.x c.y c.z c.w | p1: slice w, bailout
//  variants: 0 z^2+c, 1 z^3+c
// ----------------------------------------------------------------------------
fn de_quat(p0: vec3<f32>) -> f32 {
  let variant = i32(u.setup.y + 0.5);
  let iters = i32(u.setup.z);
  let c = u.p[0];
  let bail = max(u.p[1].y, 4.0);
  var z = vec4<f32>(p0, u.p[1].x);
  var md2 = 1.0;
  var mz2 = dot(z, z);
  var trap = vec4<f32>(1e10);
  for (var i = 0; i < iters; i++) {
    if (variant == 0) {
      md2 = md2 * 4.0 * mz2;
      z = qsqr(z) + c;
    } else {
      md2 = md2 * 9.0 * mz2 * mz2;
      z = qmul(qsqr(z), z) + c;
    }
    mz2 = dot(z, z);
    trap = min(trap, vec4<f32>(abs(z.xyz), mz2));
    if (mz2 > bail) { break; }
  }
  g_trap = trap;
  return 0.25 * sqrt(mz2 / max(md2, 1e-30)) * log(max(mz2, 1.0001));
}

// ----------------------------------------------------------------------------
//  FRACTAL 4 : SIERPINSKI TETRAHEDRON (fold IFS)
//  p0: scale, offset x, y, z | p1: rot x, y, z (per iteration)
//  variants: end shape 0 tetra, 1 sphere, 2 octahedron
// ----------------------------------------------------------------------------
fn de_sierp(p0: vec3<f32>) -> f32 {
  let variant = i32(u.setup.y + 0.5);
  let iters = i32(u.setup.z);
  let S = u.p[0].x;
  let C = vec3<f32>(u.p[0].y, u.p[0].z, u.p[0].w);
  let ra = vec3<f32>(u.p[1].x, u.p[1].y, u.p[1].z);
  let rot = rot_xyz(ra);
  let use_rot = (abs(ra.x) + abs(ra.y) + abs(ra.z)) > 1e-6;
  var z = p0;
  var trap = vec4<f32>(1e10);
  for (var i = 0; i < iters; i++) {
    if (z.x + z.y < 0.0) { z = vec3<f32>(-z.y, -z.x, z.z); }
    if (z.x + z.z < 0.0) { z = vec3<f32>(-z.z, z.y, -z.x); }
    if (z.y + z.z < 0.0) { z = vec3<f32>(z.x, -z.z, -z.y); }
    z = z * S - C * (S - 1.0);
    if (use_rot) { z = rot * z; }
    trap = min(trap, vec4<f32>(abs(z), dot(z, z)));
  }
  g_trap = trap;
  var d = 0.0;
  if (variant == 0) {
    let m = max(max(-z.x - z.y - z.z, -z.x + z.y + z.z), max(z.x - z.y + z.z, z.x + z.y - z.z));
    d = (m - 1.0) * 0.57735027;
  } else if (variant == 1) {
    d = length(z) - 1.0;
  } else {
    d = (abs(z.x) + abs(z.y) + abs(z.z) - 1.0) * 0.57735027;
  }
  return d * pow(S, -f32(iters));
}

// ----------------------------------------------------------------------------
//  FRACTAL 5 : MENGER SPONGE (fold IFS)
//  p0: scale, offset x, y, z | p1: rot x, y, z (per iteration)
//  variants: end shape 0 box, 1 sphere
// ----------------------------------------------------------------------------
fn de_menger(p0: vec3<f32>) -> f32 {
  let variant = i32(u.setup.y + 0.5);
  let iters = i32(u.setup.z);
  let S = u.p[0].x;
  let C = vec3<f32>(u.p[0].y, u.p[0].z, u.p[0].w);
  let ra = vec3<f32>(u.p[1].x, u.p[1].y, u.p[1].z);
  let rot = rot_xyz(ra);
  let use_rot = (abs(ra.x) + abs(ra.y) + abs(ra.z)) > 1e-6;
  var z = p0;
  var trap = vec4<f32>(1e10);
  for (var i = 0; i < iters; i++) {
    z = abs(z);
    if (z.x < z.y) { z = vec3<f32>(z.y, z.x, z.z); }
    if (z.x < z.z) { z = vec3<f32>(z.z, z.y, z.x); }
    if (z.y < z.z) { z = vec3<f32>(z.x, z.z, z.y); }
    z = z * S - C * (S - 1.0);
    if (z.z < -0.5 * C.z * (S - 1.0)) { z.z = z.z + C.z * (S - 1.0); }
    if (use_rot) { z = rot * z; }
    trap = min(trap, vec4<f32>(abs(z), dot(z, z)));
  }
  g_trap = trap;
  var d = 0.0;
  if (variant == 0) {
    let q = abs(z) - vec3<f32>(1.0);
    d = length(max(q, vec3<f32>(0.0))) + min(max(q.x, max(q.y, q.z)), 0.0);
  } else {
    d = length(z) - 1.3;
  }
  return d * pow(S, -f32(iters));
}

// ----------------------------------------------------------------------------
//  FRACTAL 6 : MANDELBOX
//  p0: scale, fold limit, min radius, fixed radius | p1: julia mix, julia xyz
//  p2: rotation per iteration
//  variants: 0 classic, 1 abs-fold (surface variant)
// ----------------------------------------------------------------------------
fn de_mbox(p0: vec3<f32>) -> f32 {
  let variant = i32(u.setup.y + 0.5);
  let iters = i32(u.setup.z);
  let S = u.p[0].x;
  let fold = u.p[0].y;
  let minr2 = u.p[0].z * u.p[0].z;
  let fixr2 = u.p[0].w * u.p[0].w;
  let jul = u.p[1].x;
  let jc = vec3<f32>(u.p[1].y, u.p[1].z, u.p[1].w);
  let c = mix(p0, jc, jul);
  let rot = rot_xyz(vec3<f32>(u.p[2].x, u.p[2].y, u.p[2].z));
  let use_rot = (abs(u.p[2].x) + abs(u.p[2].y) + abs(u.p[2].z)) > 1e-6;
  var z = p0;
  var dr = 1.0;
  var trap = vec4<f32>(1e10);
  for (var i = 0; i < iters; i++) {
    if (variant == 1) {
      z = abs(z + vec3<f32>(fold)) - abs(z - vec3<f32>(fold)) - z;
    } else {
      z = clamp(z, vec3<f32>(-fold), vec3<f32>(fold)) * 2.0 - z;
    }
    let r2 = dot(z, z);
    if (r2 < minr2) {
      let k = fixr2 / minr2;
      z = z * k; dr = dr * k;
    } else if (r2 < fixr2) {
      let k = fixr2 / r2;
      z = z * k; dr = dr * k;
    }
    z = S * z + c;
    if (use_rot) { z = rot * z; }
    dr = dr * abs(S) + (1.0 - jul);
    trap = min(trap, vec4<f32>(abs(z), dot(z, z)));
    if (dot(z, z) > 1.0e6) { break; }
  }
  g_trap = trap;
  return length(z) / abs(dr);
}


// ----------------------------------------------------------------------------
//  FRACTAL 7 : HYBRID CHAIN
//  Every iteration runs the stage list (u.hy), then  z = S*z + c.
//  variants (distance shape): 0 point set / sphere, 1 escape-time (bulb),
//                             2 box, 3 cylinder (tubes along Z)
//  p0: scale, julia mix, jx, jy | p1: jz, thickness, bailout | p3.x = stage count
// ----------------------------------------------------------------------------
fn de_hybrid(p0: vec3<f32>) -> f32 {
  let mode = i32(u.setup.y + 0.5);
  let iters = i32(u.setup.z);
  let ns = i32(u.p[3].x + 0.5);
  let S = u.p[0].x;
  let jul = u.p[0].y;
  let jc = vec3<f32>(u.p[0].z, u.p[0].w, u.p[1].x);
  let thick = u.p[1].y;
  let bail = max(u.p[1].z, 2.0);
  let bail2 = bail * bail;
  let c = mix(p0, jc, jul);
  var z = p0;
  var dr = 1.0;
  var trap = vec4<f32>(1e10);
  var escaped = false;
  for (var i = 0; i < iters; i++) {
    for (var j = 0; j < ns; j++) {
      let b = j * 4;
      let st = u.hy[b];
      let k = i32(st.x + 0.5);
      if (k == 0) {
        z = clamp(z, vec3<f32>(-st.y), vec3<f32>(st.y)) * 2.0 - z;
      } else if (k == 1) {
        let r2 = dot(z, z);
        let mn = st.y * st.y;
        let fx = st.z * st.z;
        if (r2 < mn) { let q = fx / mn; z = z * q; dr = dr * q; }
        else if (r2 < fx) { let q = fx / r2; z = z * q; dr = dr * q; }
      } else if (k == 2) {
        z = abs(z) - vec3<f32>(st.y);
      } else if (k == 3) {
        if (z.x + z.y < 0.0) { z = vec3<f32>(-z.y, -z.x, z.z); }
        if (z.x + z.z < 0.0) { z = vec3<f32>(-z.z, z.y, -z.x); }
        if (z.y + z.z < 0.0) { z = vec3<f32>(z.x, -z.z, -z.y); }
      } else if (k == 4) {
        z = abs(z);
        if (z.x < z.y) { z = vec3<f32>(z.y, z.x, z.z); }
        if (z.x < z.z) { z = vec3<f32>(z.z, z.y, z.x); }
        if (z.y < z.z) { z = vec3<f32>(z.x, z.z, z.y); }
      } else if (k == 5) {
        let r2 = max(dot(z, z), st.z * st.z);
        let q = st.y * st.y / max(r2, 1e-9);
        z = z * q; dr = dr * q;
      } else if (k == 6) {
        let r = max(length(z), 1e-9);
        let th = acos(clamp(z.z / r, -1.0, 1.0)) * st.y;
        let ph = atan2(z.y, z.x) * st.y;
        dr = pow(r, st.y - 1.0) * st.y * dr;
        z = pow(r, st.y) * vec3<f32>(sin(th) * cos(ph), sin(th) * sin(ph), cos(th));
      } else if (k == 7) {
        z = z + vec3<f32>(st.y, st.z, st.w);
      } else if (k == 8) {
        let ang = st.y * z.y + st.z;
        let cs = cos(ang); let sn = sin(ang);
        dr = dr * sqrt(1.0 + st.y * st.y * dot(z.xz, z.xz));
        z = vec3<f32>(cs * z.x - sn * z.z, z.y, sn * z.x + cs * z.z);
      } else if (k == 9) {
        let w = TAU / max(round(st.y), 1.0);
        let r = length(z.xy);
        var t = atan2(z.y, z.x);
        t = t - w * floor(t / w);
        t = abs(t - 0.5 * w);
        z = vec3<f32>(r * cos(t), r * sin(t), z.z);
      } else if (k == 10) {
        let per = max(st.y, 1e-3);
        z = z - per * round(z / per);
      } else if (k == 11) {
        let nl = max(length(vec3<f32>(st.y, st.z, st.w)), 1e-6);
        let nn = vec3<f32>(st.y, st.z, st.w) / nl;
        z = z - 2.0 * min(0.0, dot(z, nn)) * nn;
      } else if (k == 12) {
        z = z * st.y;
        dr = dr * abs(st.y);
      }
      let r0 = u.hy[b + 1];
      if (r0.w > 0.5) {
        z = vec3<f32>(dot(r0.xyz, z), dot(u.hy[b + 2].xyz, z), dot(u.hy[b + 3].xyz, z));
      }
    }
    z = S * z + c;
    dr = dr * abs(S) + (1.0 - jul);
    trap = min(trap, vec4<f32>(abs(z), dot(z, z)));
    if (dot(z, z) > bail2) { escaped = true; break; }
  }
  g_trap = trap;
  let adr = max(abs(dr), 1e-9);
  if (mode == 1) {
    if (!escaped) { return 0.0; }
    let r = max(length(z), 1.0001);
    return 0.5 * log(r) * r / adr;
  }
  if (mode == 2) {
    let q = abs(z) - vec3<f32>(thick);
    return (length(max(q, vec3<f32>(0.0))) + min(max(q.x, max(q.y, q.z)), 0.0)) / adr;
  }
  if (mode == 3) { return (length(z.xy) - thick) / adr; }
  return (length(z) - thick) / adr;
}

// ----------------------------------------------------------------------------
//  FRACTAL 8 : JULIA RELIEF (2D set raised into a rounded 3D relief on the XZ plane)
//  variants: 0 Julia (z0 = point, c = const), 1 Mandelbrot (z0 = 0, c = point)
//  p0: zoom log10, centre x, centre y, c re | p1: c im, relief radius, relief height, mound width | p2.x mound height
//  Solid = points within `radius` of the filled set in (2D distance, y/height) space.
//  trap.x = smooth escape count * 0.05 (colour bands), y = min |z.x|, z = min |z|, w = min |z|^2
// ----------------------------------------------------------------------------
fn de_jrelief(p0: vec3<f32>) -> f32 {
  let variant = i32(u.setup.y + 0.5);
  let iters = i32(u.setup.z);
  let s = pow(10.0, -u.p[0].x);
  let ctr = vec2<f32>(u.p[0].y, u.p[0].z);
  let r = u.p[1].y;
  let hs = max(u.p[1].z, 0.05);
  let w = p0.xz * s + ctr;
  var z = w;
  var c = vec2<f32>(u.p[0].w, u.p[1].x);
  var dz = vec2<f32>(1.0, 0.0);
  if (variant == 1) { z = vec2<f32>(0.0); c = w; dz = vec2<f32>(0.0); }
  var trap = vec4<f32>(1e10);
  var esc = false;
  var n = 0.0;
  var m2 = dot(z, z);
  for (var i = 0; i < iters; i++) {
    dz = 2.0 * vec2<f32>(z.x * dz.x - z.y * dz.y, z.x * dz.y + z.y * dz.x);
    if (variant == 1) { dz.x += 1.0; }
    z = vec2<f32>(z.x * z.x - z.y * z.y, 2.0 * z.x * z.y) + c;
    m2 = dot(z, z);
    trap = min(trap, vec4<f32>(abs(z.x), abs(z.y), sqrt(m2), m2));
    if (m2 > 1.0e8) { esc = true; break; }
    n += 1.0;
  }
  var d = 0.0;
  if (esc) {
    let mz = sqrt(m2);
    let ldz = length(dz);
    if (ldz < 1.0e30) { d = min(0.5 * mz * log(mz) / max(ldz, 1e-20), 4.0) / s; }   // zero derivative (critical point) would give inf
    trap.x = max(n + 1.0 - log2(log2(m2) * 0.5), 0.0) * 0.05;
  } else {
    trap.x = 0.15 + trap.z * 0.6;   // filled interior: shade by how close the orbit came to 0
  }
  g_trap = trap;
  let q = vec2<f32>(d, p0.y / hs);
  var de = (length(q) - r) * min(hs, 1.0);
  // mounds: terrain y = H * exp(-d / W) that piles up where the set is dense; |grad| <= H / W
  let W = u.p[1].w;
  let H = u.p[2].x;
  if (W > 0.0 && H > 0.0) {
    let top = H * (exp(-d / W) - 0.2);   // offset: mounds end at a shoreline (d = W ln 5) instead of a zero-thickness plane
    // the vertical bound alone lets grazing rays crawl along the empty plane; the sideways distance to the
    // shoreline is a second lower bound, and the larger of the two is still safe
    let dm = max((abs(p0.y) - top) / sqrt(1.0 + (H / W) * (H / W)), d - W * 1.6094);
    de = min(de, dm);
  }
  // funnel terrain: ground height A * log(d / r), level with the set at d = r. The slope A / d is steep
  // near the set, so the bound uses the local gradient (step multiplier < 1 keeps it safe)
  let A = u.p[2].y;
  if (A != 0.0) {
    let dd = max(d, max(r, 1e-6));
    let g = A * log(dd / max(r, 1e-6));
    let k = abs(A) / dd;
    de = min(de, (p0.y - g) / sqrt(1.0 + k * k));
  }
  return de;
}

// ----------------------------------------------------------------------------
//  3D noise library (combined with any fractal inside de())
// ----------------------------------------------------------------------------
fn grad_at(i: vec3<i32>) -> vec3<f32> {
  let h = pcg(bitcast<u32>(i.x) ^ pcg(bitcast<u32>(i.y) ^ pcg(bitcast<u32>(i.z) + 0x9e3779b9u)));
  let a = f32(h & 1023u) / 1023.0;
  let b = f32((h >> 10u) & 1023u) / 1023.0;
  let z = a * 2.0 - 1.0;
  let r = sqrt(max(0.0, 1.0 - z * z));
  let ph = b * TAU;
  return vec3<f32>(r * cos(ph), r * sin(ph), z);
}
fn hash01(i: vec3<i32>) -> vec3<f32> {
  let h1 = pcg(bitcast<u32>(i.x) ^ pcg(bitcast<u32>(i.y) ^ pcg(bitcast<u32>(i.z) + 1234567u)));
  let h2 = pcg(h1 + 77u);
  let h3 = pcg(h2 + 991u);
  return vec3<f32>(f32(h1 & 65535u), f32(h2 & 65535u), f32(h3 & 65535u)) / 65535.0;
}
// gradient (Perlin-style) noise, roughly -1..1
fn gnoise(p: vec3<f32>) -> f32 {
  let fl = floor(p);
  let i = vec3<i32>(fl);
  let f = p - fl;
  let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  var n: array<f32, 8>;
  for (var k = 0; k < 8 + i32(u.ex[17].y); k++) {
    let c = vec3<i32>(k & 1, (k >> 1) & 1, (k >> 2) & 1);
    n[k] = dot(grad_at(i + c), f - vec3<f32>(c));
  }
  let x00 = mix(n[0], n[1], w.x);
  let x10 = mix(n[2], n[3], w.x);
  let x01 = mix(n[4], n[5], w.x);
  let x11 = mix(n[6], n[7], w.x);
  return mix(mix(x00, x10, w.y), mix(x01, x11, w.y), w.z) * 1.6;
}
fn worley(p: vec3<f32>) -> f32 {
  let fl = floor(p);
  let i = vec3<i32>(fl);
  let f = p - fl;
  var best = 9.0;
  for (var k = 0; k < 27; k++) {
    let c = vec3<i32>(k % 3 - 1, (k / 3) % 3 - 1, k / 9 - 1);
    let fp = vec3<f32>(c) + hash01(i + c);
    best = min(best, length(fp - f));
  }
  return best;
}
fn worley2(p: vec3<f32>) -> vec2<f32> {
  let fl = floor(p);
  let i = vec3<i32>(fl);
  let f = p - fl;
  var f1 = 9.0;
  var f2 = 9.0;
  for (var k = 0; k < 27 + i32(u.ex[17].y); k++) {
    let c = vec3<i32>(k % 3 - 1, (k / 3) % 3 - 1, k / 9 - 1);
    let d = length(vec3<f32>(c) + hash01(i + c) - f);
    if (d < f1) { f2 = f1; f1 = d; } else if (d < f2) { f2 = d; }
  }
  return vec2<f32>(f1, f2);
}
fn vnoise(p: vec3<f32>) -> f32 {
  let fl = floor(p);
  let f = p - fl;
  let s = f * f * (3.0 - 2.0 * f);
  let i = vec3<i32>(fl);
  var acc = 0.0;
  for (var k = 0; k < 8 + i32(u.ex[17].y); k++) {
    let c = vec3<i32>(k & 1, (k >> 1) & 1, (k >> 2) & 1);
    let wgt = mix(1.0 - s.x, s.x, f32(c.x)) * mix(1.0 - s.y, s.y, f32(c.y)) * mix(1.0 - s.z, s.z, f32(c.z));
    acc += wgt * (hash01(i + c).x * 2.0 - 1.0);
  }
  return acc;
}
fn octave_noise(p: vec3<f32>, kind: i32) -> f32 {
  let oct = i32(u.nz[1].x + 0.5);
  let lac = u.nz[1].y;
  let gain = u.nz[1].z;
  var a = 1.0;
  var fq = 1.0;
  var sum = 0.0;
  var norm = 0.0;
  for (var o = 0; o < oct; o++) {
    let q = p * fq + vec3<f32>(f32(o) * 17.13);
    // a single gradient-noise call site: kind 11 (curly) uses it 4x (3 warp samples + the final lookup)
    var wv = vec3<f32>(0.0);
    var nfin = 0.0;
    let cnt = select(1, 4, kind == 11);
    for (var j = 0; j < cnt; j++) {
      var qq = q;
      if (kind == 11) {
        if (j < 3) { qq = q * 0.7 + vec3<f32>(3.1, 7.7, 1.3) + f32(j) * vec3<f32>(3.1, -5.1, 4.2); }
        else { qq = (q + 0.7 * wv) * 1.3; }
      }
      let g = gnoise(qq);
      if (kind == 11 && j < 3) { wv[j] = g; } else { nfin = g; }
    }
    var n = nfin;
    if (kind == 10) { n = vnoise(q); }
    if (kind == 1) { n = 1.0 - abs(n); n = n * n * 2.0 - 1.0; }        // ridged
    else if (kind == 2) { n = abs(n) * 2.0 - 1.0; }                    // billow
    else if (kind == 9) { n = 1.0 - abs(n); n = pow(n, 4.0) * 2.0 - 1.0; }   // creased turbulence
    sum += n * a;
    norm += a;
    a *= gain;
    fq *= lac;
  }
  return sum / max(norm, 1e-6);
}
// noise value in roughly -1..1 at world position p
fn noise_val(pw: vec3<f32>) -> f32 {
  let kind = i32(u.nz[0].x + 0.5);
  let p = (pw + u.nz[3].xyz) * u.nz[0].w;
  var v = 0.0;
  var ok = -1;
  if (kind <= 2 || kind == 9 || kind == 10 || kind == 11) { ok = kind; }
  if (kind == 13) { ok = 0; }
  if (ok >= 0) {
    v = octave_noise(p, ok);
    if (kind == 13) {                                                                            // terraced strata
      let f = (v * 0.5 + 0.5) * 5.0;
      v = ((floor(f) + smoothstep(0.75, 1.0, fract(f))) / 5.0) * 2.0 - 1.0;
    }
  } else if (kind == 3 || kind == 6 || kind == 7 || kind == 8 || kind == 12) {
    let w2 = worley2(p);                       // one cellular evaluation shared by every cellular kind
    if (kind == 3) { v = 1.0 - 2.0 * w2.x; }
    else if (kind == 6) { v = 1.0 - 2.0 * smoothstep(0.0, 0.18, w2.y - w2.x); }                  // voronoi cracks
    else if (kind == 7) { v = 1.0 - 2.0 * clamp(w2.y / 1.1, 0.0, 1.0); }                          // worley F2 membranes
    else if (kind == 8) { v = 2.0 * smoothstep(0.0, 0.5, w2.y - w2.x) - 1.0 + 0.3 * sin(dot(p, vec3<f32>(3.1, 2.3, 4.7)) + 2.0 * sin(dot(p, vec3<f32>(1.7, 3.9, 2.1)))); }  // alligator
    else { v = 1.0 - 2.0 * smoothstep(0.12, 0.38, w2.x); }                                         // sparse pits
  } else {
    // analytic triply-periodic surfaces
    let c = cos(p);
    if (kind == 4) { v = dot(sin(p), cos(p.zxy)) / 1.5; }                                         // gyroid
    else if (kind == 14) { v = (3.0 * (c.x + c.y + c.z) + 4.0 * c.x * c.y * c.z) / 10.0; }          // Neovius
    else if (kind == 15) { v = (2.0 * (c.x * c.y + c.y * c.z + c.z * c.x) - (cos(2.0 * p.x) + cos(2.0 * p.y) + cos(2.0 * p.z))) / 3.0; } // I-WP
    else { v = (c.x + c.y + c.z) / 3.0; }                                                          // Schwarz P
  }
  v = clamp(v, -1.0, 1.0);
  if (u.ex[16].x > 0.5) { v = -v; }
  return clamp((v + u.ex[16].z) * u.ex[16].y, -1.5, 1.5);
}
fn smin(a: f32, b: f32, k: f32) -> f32 {
  let kk = max(k, 1e-6);
  let h = clamp(0.5 + 0.5 * (b - a) / kk, 0.0, 1.0);
  return mix(b, a, h) - kk * h * (1.0 - h);
}

// ----------------------------------------------------------------------------
//  FRACTAL 9 : LATTICE SHELL - a warped gyroid wall punched with rounded holes at several sizes
//  p0: shell frequency, wall half thickness, warp, hole radius (of a cell) | p1: hole levels, level ratio, lip rounding, shell offset
//  p2: rust patches, seed, world radius, hole cell size
// ----------------------------------------------------------------------------
fn de_shell(p0: vec3<f32>) -> f32 {
  let f = u.p[0].x;
  let th = u.p[0].y;
  let warp = u.p[0].z;
  let seed = u.p[2].y;
  let q = p0 + warp * sin(p0.yzx * 1.3 + vec3<f32>(seed, seed * 1.7 + 2.0, seed * 2.3 + 4.0));
  let x = q * f;
  let s = sin(x);
  let c = cos(x);
  let g = dot(s, c.zxy) - u.p[1].w;
  let gr = vec3<f32>(c.x * c.z - s.y * s.x, c.y * c.x - s.z * s.y, c.z * c.y - s.x * s.z);
  let mid = abs(g) / max(length(gr), 0.7) / f;        // distance to the wall's mid surface
  var d = mid - th;
  var cell = max(u.p[2].w, 0.01);
  let levels = clamp(i32(u.p[1].x + 0.5), 0, min(i32(u.setup.z + 0.5), 5));
  for (var l = 0; l < levels; l++) {
    // every cell holds one jittered sphere; subtracting them punches the holes
    let cp = q / cell + vec3<f32>(f32(l) * 0.37);
    let base = vec3<i32>(floor(cp - 0.5));
    var best = 0.35;                                   // cells outside the 2x2x2 block are at least this far
    for (var k = 0; k < 8; k++) {
      let id = base + vec3<i32>(k & 1, (k >> 1) & 1, (k >> 2) & 1);
      let h = hash01(id + vec3<i32>(l * 101 + i32(seed) * 13));
      let ctr = vec3<f32>(id) + 0.5 + (h - 0.5) * 0.3;
      let rr = u.p[0].w * (0.72 + 0.5 * fract(h.x * 7.13 + h.y * 3.71));
      best = min(best, length(cp - ctr) - rr);
    }
    let cut = -best * cell;
    let k = max(u.p[1].z * cell * 0.12, 1e-5);         // rounded lip around each hole
    let hh = clamp(0.5 - 0.5 * (cut - d) / k, 0.0, 1.0);
    d = mix(cut, d, hh) + k * hh * (1.0 - hh);
    cell *= u.p[1].y;
  }
  // colour coordinate for orbit mapping: 1 on the faces, falling towards 0 deep inside a hole wall; rust patches pull it down
  let face = smoothstep(0.1, 0.98, mid / max(th, 1e-4));
  let patchy = smoothstep(-0.05, 0.45, gnoise(q * 1.15 + vec3<f32>(seed * 3.1))) * u.p[2].x;
  let v = clamp(face * (1.0 - 0.5 * patchy) + 0.08 * gnoise(q * 7.0), 0.0, 1.0);
  g_trap = vec4<f32>(v, v, v, v * v);
  d = max(d, length(p0) - u.p[2].z);
  return d / (1.0 + abs(warp) * 1.3);
}

fn de_raw(p: vec3<f32>) -> f32 {
  let id = i32(u.setup.x + 0.5);
  if (id == 0) { return de_bulb(p); }
  if (id == 1) { return de_klein(p); }
  if (id == 2) { return de_apollo(p); }
  if (id == 3) { return de_quat(p); }
  if (id == 4) { return de_sierp(p); }
  if (id == 5) { return de_menger(p); }
  if (id == 7) { return de_hybrid(p); }
  if (id == 8) { return de_jrelief(p); }
  if (id == 9) { return de_shell(p); }
  return de_mbox(p);
}

// log-polar spiral wrap (Droste): ex[23] = [on, cells per turn, spiral arms, cell size]
// (r, theta, z) -> (log r, theta, z / r), sheared so one turn advances `arms` cells, folded into one square cell.
// Returns the cell-space point in xyz and the factor that converts a cell-space distance back to world (w).
fn vortex_map(p: vec3<f32>) -> vec4<f32> {
  let n = max(u.ex[23].y, 1.0);
  let m = u.ex[23].z;
  let S = u.ex[23].w;
  let wc = TAU / n;                    // angular width of a cell = its radial width in log space (square cells)
  let K = S / wc;                      // log-space -> cell units
  let r = max(length(p.xy), 1e-7);
  let th = atan2(p.y, p.x);
  let shear = m * wc / TAU;
  let us = log(r) + th * shear;
  let cu = us - wc * round(us / wc);
  let cv = th - wc * round(th / wc);
  let zr = p.z / r;
  // local stretch of the map: 1/r from the log, sqrt(1+shear^2) from the shear, sqrt(1+zr^2) from z/r
  let k = K / r * sqrt(1.0 + shear * shear) * sqrt(1.0 + zr * zr);
  return vec4<f32>(vec3<f32>(cu, cv, zr) * K, 1.0 / k);
}

// shape inside a vortex cell: curl (twist about the cell's radial axis, varying along the spiral direction),
// then the cell rotation and offset. Returns the point and the curl's Lipschitz factor.
fn vortex_cell_shape(cp: vec3<f32>) -> vec4<f32> {
  var q = cp;
  var lip = 1.0;
  let curl = u.vx[1].w;
  if (curl != 0.0) {
    let ang = curl * q.y;
    let c = cos(ang); let s = sin(ang);
    q = vec3<f32>(c * cp.x - s * cp.z, cp.y, s * cp.x + c * cp.z);
    lip = sqrt(1.0 + curl * curl * (cp.x * cp.x + cp.z * cp.z));
  }
  let rp = vec3<f32>(dot(u.vx[1].xyz, q), dot(u.vx[2].xyz, q), dot(u.vx[3].xyz, q));
  return vec4<f32>(rp + u.vx[0].xyz, lip);
}

fn de_fractal(pin: vec3<f32>) -> f32 {
  let s = u.xr0.w;
  let q = vec3<f32>(dot(u.xr0.xyz, pin), dot(u.xr1.xyz, pin), dot(u.xr2.xyz, pin)) / s;
  if (u.ex[23].x > 0.5) {
    let vm = vortex_map(q);
    // this cell plus (when blending) its 4 neighbours, smooth-min'd; ONE rolled loop = one copy of de_raw
    let S = u.ex[23].w;
    let kb = u.vx[0].w;
    let nn = select(1, 5, kb > 0.0);
    var dc = 1e10;
    var best_trap = vec4<f32>(1e10);
    for (var j = 0; j < nn; j++) {
      var o = vec3<f32>(0.0);
      if (j == 1) { o = vec3<f32>(S, 0.0, 0.0); } else if (j == 2) { o = vec3<f32>(-S, 0.0, 0.0); }
      else if (j == 3) { o = vec3<f32>(0.0, S, 0.0); } else if (j == 4) { o = vec3<f32>(0.0, -S, 0.0); }
      let cs = vortex_cell_shape(vm.xyz + o);
      let dj = de_raw(cs.xyz) / cs.w;
      if (dj < dc) { best_trap = g_trap; }
      if (j == 0) { dc = dj; } else { dc = smin(dc, dj, kb); }
    }
    g_trap = best_trap;
    var dv = dc * vm.w * 0.9;
    // every copy sits inside the double cone |z| < Z0 r (cell height capped at 2 cell sizes). Near the axis the
    // copies shrink to nothing and the mapped estimate collapses to ~0, so rays crawl along the empty axis;
    // the distance to the cone is a second safe bound that lets them through (and crops runaway lattices)
    let Z0 = 2.0 * TAU / max(u.ex[23].y, 1.0);
    let cone = (abs(q.z) - Z0 * length(q.xy)) / sqrt(1.0 + Z0 * Z0);
    dv = max(dv, cone);
    return dv * s;
  }
  return de_raw(q) * s;
}

// modes: 0 off, 1 displace, 2 domain warp, 3 smooth union, 4 intersect, 5 subtract, 6 warp + displace
fn de(pin: vec3<f32>) -> f32 {
  let mode = i32(u.nz[0].y + 0.5);
  g_noise = 0.0;
  if (mode == 0) { return de_fractal(pin); }
  let lip = max(u.nz[2].w, 1e-4);
  let amp = u.nz[0].z;
  var pw = pin;
  var corr = 1.0;
  // ONE rolled loop = ONE copy of noise_val in the compiled shader (1 sample, or 3 when warping)
  let warping = mode == 2 || mode == 6;
  let n_samples = select(1, 3, warping);
  var nv = vec3<f32>(0.0);
  for (var k = 0; k < n_samples; k++) {
    var o = vec3<f32>(0.0);
    if (k == 1) { o = vec3<f32>(31.4, 17.2, 9.1); } else if (k == 2) { o = vec3<f32>(-11.7, 47.3, 23.9); }
    let v = noise_val(pin + o);
    if (k == 0) { nv.x = v; } else if (k == 1) { nv.y = v; } else { nv.z = v; }
  }
  if (warping) {
    let wv = u.nz[1].w;
    pw = pin + wv * nv;
    corr = 1.0 + wv * lip * 1.7;
  }
  let d = de_fractal(pw) / corr;
  let n = nv.x;
  g_noise = n;
  if (mode == 2) { return d; }
  if (mode == 1 || mode == 6) { return (d - amp * n) / (1.0 + amp * lip); }
  // noise as a solid: inside where n > threshold
  let ns = (u.nz[2].x - n) / lip;
  if (mode == 3) { return smin(d, ns, u.nz[2].y); }
  if (mode == 4) { return max(d, ns); }
  if (mode == 8) {
    // carve: remove a band around the noise iso-level -> cracks, veins, tunnels
    let band = (max(u.nz[2].y, 0.005) - abs(n - u.nz[2].x)) / lip;
    return max(d, -band);
  }
  if (mode == 7) {
    // erode: push the surface inward wherever the noise exceeds the threshold
    let e = clamp((n - u.nz[2].x) / max(1.0 - u.nz[2].x, 0.05), 0.0, 1.0);
    return (d + amp * e) / (1.0 + amp * lip / max(1.0 - u.nz[2].x, 0.05));
  }
  return max(d, -ns);
}

fn scene(p: vec3<f32>) -> f32 {
  var d = de(p);
  if (u.flags.x > 0.5) { d = max(d, dot(p, u.clip.xyz) - u.clip.w); }
  return d;
}

fn field(p: vec3<f32>) -> f32 { return scene(p) - u.grid2.x; }

// tetrahedron directions; evaluated in ONE rolled loop so the (large) distance estimator is compiled once per call site
fn tetra_dir(i: i32) -> vec3<f32> {
  if (i == 0) { return vec3<f32>(1.0, -1.0, -1.0); }
  if (i == 1) { return vec3<f32>(-1.0, -1.0, 1.0); }
  if (i == 2) { return vec3<f32>(-1.0, 1.0, -1.0); }
  return vec3<f32>(1.0, 1.0, 1.0);
}
fn calc_normal(p: vec3<f32>, e: f32) -> vec3<f32> {
  return calc_normal_m(p, e, mat3x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0)));
}
fn calc_normal_m(p: vec3<f32>, e: f32, m: mat3x3<f32>) -> vec3<f32> {
  var n = vec3<f32>(0.0);
  for (var i = 0; i < 4 + i32(u.ex[17].y); i++) {
    let k = m * tetra_dir(i);
    n += k * scene(p + k * e);
  }
  return n / max(length(n), 1e-20);
}
// 'form smoothing': the normal measured over a patch of the form size instead of one pixel. A fixed wide
// stencil just aliases (ripples), so every sample turns and resizes it at random and the accumulation
// averages them into a genuinely blurred normal.
fn calc_normal_form(p: vec3<f32>, e: f32) -> vec3<f32> {
  let fs = e * u.ex[51].z;          // e ~ one pixel footprint at p; ex[51].z = filter width in pixels
  if (u.ex[51].z <= 1.0) { return calc_normal(p, e); }
  let r = g_seed;
  let ax = normalize(vec3<f32>(cos(r.x * TAU), sin(r.x * TAU), r.y * 2.0 - 1.0) + vec3<f32>(1e-4));
  let ang = fract(r.x * 7.31 + r.y * 3.17) * TAU;
  let c = cos(ang); let s = sin(ang); let t = 1.0 - c;
  let m = mat3x3<f32>(
    vec3<f32>(t * ax.x * ax.x + c, t * ax.x * ax.y + s * ax.z, t * ax.x * ax.z - s * ax.y),
    vec3<f32>(t * ax.x * ax.y - s * ax.z, t * ax.y * ax.y + c, t * ax.y * ax.z + s * ax.x),
    vec3<f32>(t * ax.x * ax.z + s * ax.y, t * ax.y * ax.z - s * ax.x, t * ax.z * ax.z + c));
  let size = mix(e, fs, 0.35 + 0.65 * fract(r.y * 5.71 + r.x * 1.93));
  return calc_normal_m(p, size, m);
}

fn calc_grad_field(p: vec3<f32>, e: f32) -> vec3<f32> {
  var n = vec3<f32>(0.0);
  for (var i = 0; i < 4 + i32(u.ex[17].y); i++) {
    let k = tetra_dir(i);
    n += k * field(p + k * e);
  }
  return n / max(length(n), 1e-20);
}

// ----------------------------------------------------------------------------
//  colour
// ----------------------------------------------------------------------------
fn palette(t: f32) -> vec3<f32> {
  let n = i32(u.gr[0].x + 0.5);
  if (n == 0) {
    return u.pal_a.rgb + u.pal_b.rgb * cos(TAU * (u.pal_c.rgb * t + u.pal_d.rgb));
  }
  // hand-made gradient: wrap t, then blend between the two surrounding stops (smooth, not linear, so no visible bands)
  let wrap = i32(u.gr[0].y + 0.5);
  var x = t;
  if (wrap == 0) { x = fract(t); }
  else if (wrap == 1) { x = 1.0 - abs(fract(t * 0.5) * 2.0 - 1.0); }
  else { x = clamp(t, 0.0, 1.0); }
  var col = u.gr[1].rgb;
  if (x <= u.gr[1].w) { return col; }
  for (var i = 1; i < 8; i++) {
    if (i >= n) { break; }
    let a = u.gr[i];
    let b = u.gr[i + 1];
    if (x <= b.w) {
      let f = smoothstep(0.0, 1.0, (x - a.w) / max(b.w - a.w, 1e-5));
      return mix(a.rgb, b.rgb, f);
    }
    col = b.rgb;
  }
  return col;
}

// call after de()/scene() so g_trap is valid for this point
fn albedo_from_trap(p: vec3<f32>) -> vec3<f32> {
  let tr = g_trap;
  let mode = i32(u.color1.x + 0.5);
  var v = 0.0;
  if (mode == 0) { v = sqrt(min(tr.w, 1e6)); }
  else if (mode == 1) { v = min(tr.x, 4.0); }
  else if (mode == 2) { v = min(tr.y, 4.0); }
  else if (mode == 3) { v = min(tr.z, 4.0); }
  else if (mode == 4) { v = p.y * 0.5; }
  else if (mode == 5) { v = length(p) * 0.5; }
  else if (mode == 7) { v = g_expo + u.ex[51].w * (sqrt(min(tr.w, 16.0)) - 0.5); }
  else { v = (tr.x + tr.y + tr.z) * 0.33; }
  let t = v * u.color1.y + u.color1.z;
  var pc = palette(t);
  if (u.nz[2].z > 0.0) { pc = mix(pc, palette(g_noise * 0.5 + 0.5 + u.color1.z), u.nz[2].z); }
  let rgb = clamp(vec3<f32>(sqrt(tr.x), sqrt(tr.y), sqrt(tr.z)), vec3<f32>(0.0), vec3<f32>(1.0));
  return mix(pc, rgb, u.color1.w);
}

// ----------------------------------------------------------------------------
//  environment
// ----------------------------------------------------------------------------
fn env_dir_uv(d: vec3<f32>) -> vec2<f32> {
  let c = cos(u.sky.z);
  let s = sin(u.sky.z);
  let r = vec3<f32>(c * d.x + s * d.z, d.y, -s * d.x + c * d.z);
  return vec2<f32>(atan2(r.x, -r.z) / TAU + 0.5, acos(clamp(r.y, -1.0, 1.0)) / PI);
}
fn env_sample(d: vec3<f32>, lod: f32) -> vec3<f32> {
  return textureSampleLevel(env_tex, env_smp, env_dir_uv(d), lod).rgb * u.sky.y;
}
fn sh_irradiance(n: vec3<f32>) -> vec3<f32> {
  let c = cos(u.sky.z);
  let s = sin(u.sky.z);
  let r = vec3<f32>(c * n.x + s * n.z, n.y, -s * n.x + c * n.z);
  var e = u.sh[0].rgb * 0.282095;
  e += u.sh[1].rgb * (0.488603 * r.y);
  e += u.sh[2].rgb * (0.488603 * r.z);
  e += u.sh[3].rgb * (0.488603 * r.x);
  e += u.sh[4].rgb * (1.092548 * r.x * r.y);
  e += u.sh[5].rgb * (1.092548 * r.y * r.z);
  e += u.sh[6].rgb * (0.315392 * (3.0 * r.z * r.z - 1.0));
  e += u.sh[7].rgb * (1.092548 * r.x * r.z);
  e += u.sh[8].rgb * (0.546274 * (r.x * r.x - r.y * r.y));
  return max(e, vec3<f32>(0.0)) * u.sky.y;
}

fn background(rd: vec3<f32>) -> vec3<f32> {
  var c = env_sample(rd, 0.0);
  if (u.sky.x < 0.5) {
    let cs = dot(rd, u.sun_dir.xyz);
    let cr = cos(u.sun_col.w);
    let disc = smoothstep(cr, mix(cr, 1.0, 0.35), cs);
    c += u.sun_col.rgb * u.sun_dir.w * disc * 40.0;
  }
  return c;
}

// ----------------------------------------------------------------------------
//  marching
// ----------------------------------------------------------------------------
struct Hit {
  t: f32,
  hit: bool,
  steps: f32,
  glow: f32,
};

fn march(ro: vec3<f32>, rd: vec3<f32>, max_steps: i32) -> Hit {
  var t = 0.0;
  var glow = 0.0;
  var h: Hit;
  h.hit = false;
  h.steps = 0.0;
  let pix = 2.0 * u.cam_pos.w / u.view.y;
  let maxd = u.march.z;
  let gfall = max(u.glow_col.w, 0.5);
  var i = 0;
  for (; i < max_steps; i++) {
    let d = scene(ro + rd * t);
    let eps = max(pix * t * u.march.y, 1e-7);
    glow += exp(-d / (max(t, 1e-4) * pix * gfall)) * 0.02;
    if (d < eps) { h.hit = true; break; }
    t += d * u.march.w;
    if (t > maxd) { break; }
  }
  h.t = t;
  h.steps = f32(i) / f32(max_steps);
  h.glow = glow;
  return h;
}

// Monte Carlo soft shadow (PBRT 3rd ed. ch. 13): each sample sends ONE ray to a random point of the light's disc and
// asks only "blocked or not"; accumulation averages them into the penumbra. The old one-ray shortcut sized the penumbra
// from the distance estimate, whose jumps on Kleinians painted jagged ridges and bands that more samples never removed.
// 'shadow sharpness' k = 1 / angular radius of the light.
fn soft_shadow(p: vec3<f32>, l: vec3<f32>, n: vec3<f32>, eps: f32, tmax: f32) -> f32 {
  let k = max(u.shade3.y, 0.5);
  var axis = vec3<f32>(1.0, 0.0, 0.0);
  if (abs(l.x) > 0.9) { axis = vec3<f32>(0.0, 1.0, 0.0); }
  let tx = normalize(cross(axis, l));
  let ty = cross(l, tx);
  let r = sqrt(g_seed.x) / k;                 // uniform over the disc
  let phi = TAU * g_seed.y;
  let dir = normalize(l + (tx * cos(phi) + ty * sin(phi)) * r);
  if (dot(n, dir) <= 0.0) { return 0.0; }
  let o = p + n * eps * 3.0;
  var t = eps * 2.0;
  for (var i = 0; i < 200; i++) {
    let h = scene(o + dir * t);
    if (h < eps * 0.5) { return 0.0; }
    // late in a long ray the minimum step grows, so cautious estimates cannot use up every step in open air
    t += max(h * u.march.w, max(eps * 0.5, select(0.0, t * 0.02, i > 90)));
    if (t > tmax) { return 1.0; }
  }
  return 0.0;                                 // out of steps: stuck in a crevice
}

fn ao_geo(p: vec3<f32>, n: vec3<f32>) -> f32 { return ao_geo_r(p, n, u.shade1.w); }
fn ao_geo_r(p: vec3<f32>, n: vec3<f32>, radius: f32) -> f32 {
  let rad = max(radius, 1e-6);
  // self-calibration: very close to the surface the true distance equals the step, so d/h there measures how
  // much this fractal's estimate undershoots locally (Kleinians: often 5-10x). Without it smooth open surfaces
  // read as deep crevices and go black in blotches.
  let h0 = rad * 0.04;
  let c = clamp(scene(p + n * h0) / h0, 0.1, 1.0);
  var occ = 0.0;
  var w = 1.0;
  for (var i = 1; i <= 5; i++) {
    let h = rad * f32(i) / 5.0;
    let d = scene(p + n * h) / c;
    occ += (h - d) * w / rad;
    w *= 0.7;
  }
  return clamp(1.0 - u.shade1.z * occ * 0.35, 0.0, 1.0);
}

// ----------------------------------------------------------------------------
//  grunge (substance-painter-like masks driven by curvature / AO + 3D noise)
// ----------------------------------------------------------------------------
fn fbm_k(p: vec3<f32>, kind: i32, oct: i32) -> f32 {
  var a = 1.0; var f = 1.0; var s = 0.0; var nrm = 0.0;
  for (var o = 0; o < oct; o++) {
    var n = gnoise(p * f + vec3<f32>(f32(o) * 17.13));
    if (kind == 1) { n = 1.0 - abs(n); n = n * n * 2.0 - 1.0; }
    else if (kind == 2) { n = abs(n) * 2.0 - 1.0; }
    s += n * a; nrm += a; a *= 0.5; f *= 2.0;
  }
  return s / max(nrm, 1e-6);
}
// 0..1
fn grunge_noise(p: vec3<f32>) -> f32 {
  let kind = i32(u.ex[8].x + 0.5);
  let q = p * u.ex[8].y;
  var g = 0.5;
  if (kind <= 2) { g = fbm_k(q, kind, i32(u.ex[8].w + 0.5)) * 0.5 + 0.5; }
  else if (kind == 3) { g = clamp(1.0 - worley(q) * 1.1, 0.0, 1.0); }
  else if (kind == 4) { let w2 = worley2(q); g = 1.0 - smoothstep(0.0, 0.12, w2.y - w2.x); }
  else { g = smoothstep(0.55, 0.8, fbm_k(q * 3.0, 0, 2) * 0.5 + 0.5); }
  return clamp(g, 0.0, 1.0);
}

// mean curvature (dimensionless, +convex / -concave) measured on the outside of the surface
fn curvature(p: vec3<f32>, n: vec3<f32>, e: f32) -> f32 {
  var helper = vec3<f32>(0.0, 1.0, 0.0);
  if (abs(n.y) > 0.9) { helper = vec3<f32>(1.0, 0.0, 0.0); }
  let t1 = normalize(cross(n, helper));
  let t2 = cross(n, t1);
  let c = p + n * e * 1.5;
  var dc = 0.0;
  var s4 = 0.0;
  for (var i = 0; i < 5 + i32(u.ex[17].y); i++) {
    var q = c;
    if (i == 1) { q = c + t1 * e; } else if (i == 2) { q = c - t1 * e; } else if (i == 3) { q = c + t2 * e; } else if (i == 4) { q = c - t2 * e; }
    let s = scene(q);
    if (i == 0) { dc = max(s, 1e-9); } else { s4 += s; }
  }
  return 1.5 * (s4 - 4.0 * dc) / dc;
}


// ----------------------------------------------------------------------------
//  tiling surface textures (procedural, triplanar). .rgb colour, .a height 0..1
// ----------------------------------------------------------------------------
fn n2(p: vec2<f32>, s: f32) -> f32 { return gnoise(vec3<f32>(p, s)); }
fn fbm2(p: vec2<f32>, s: f32, oct: i32) -> f32 {
  var a = 0.5; var f = 1.0; var r = 0.0;
  let oct_d = oct + i32(u.ex[17].y);   // runtime value: keeps the loop rolled (compile time)
  for (var o = 0; o < oct_d; o++) { r += a * n2(p * f, s + f32(o) * 3.7); a *= 0.5; f *= 2.03; }
  // the raw sum only spans ~0.3..0.7; stretch it so pattern colour reads as strongly as its relief
  return clamp(0.5 + r * 1.2, 0.0, 1.0);
}
fn cell_rand(c: vec2<f32>, s: i32) -> f32 { return hash01(vec3<i32>(i32(c.x), i32(c.y), s)).x; }
fn pal_cos(t: f32, ph: f32) -> vec3<f32> {
  return 0.5 + 0.5 * cos(6.28318 * (vec3<f32>(1.0, 1.0, 1.0) * t + vec3<f32>(0.0, 0.33, 0.67) + ph));
}
fn tex2d(id: i32, uv: vec2<f32>) -> vec4<f32> {
  let ph = u.ex[15].z;
  // one shared cellular evaluation (concrete / plaster / cobblestone / organic cells)
  var w2 = vec2<f32>(1.0, 1.0);
  if (id == 1 || id == 2 || id == 6 || id == 8) {
    var ws = 9.0;
    if (id == 2) { ws = 4.0; }
    if (id == 6) { ws = 3.0; }
    if (id == 8) { ws = 3.5; }
    w2 = worley2(vec3<f32>(uv * ws, 2.0 + f32(id)));
  }
  if (id == 1) {            // concrete
    let h = fbm2(uv * 2.0, 1.0, 5);
    let pits = 1.0 - smoothstep(0.04, 0.34, w2.x);
    let g = clamp(0.16 + 0.3 * h - 0.1 * pits, 0.0, 1.0);
    return vec4<f32>(vec3<f32>(g * 1.02, g, g * 0.96), clamp(h * 0.8 - pits * 0.5 + 0.3, 0.0, 1.0));
  }
  if (id == 2) {            // rough concrete / plaster with stains
    let h = fbm2(uv * 1.3, 4.0, 6);
    let st = fbm2(uv * 0.5 + 9.0, 7.0, 4);
    let pits = 1.0 - smoothstep(0.05, 0.4, w2.x);
    let g = clamp(0.12 + 0.32 * h - 0.12 * pits - 0.15 * smoothstep(0.5, 0.8, st), 0.0, 1.0);
    return vec4<f32>(vec3<f32>(g, g * 0.97, g * 0.9), clamp(h - pits * 0.6, 0.0, 1.0));
  }
  if (id == 3) {            // grunge: streaky dirt with drips
    let s = fbm2(vec2<f32>(uv.x * 1.6, uv.y * 0.25), 3.0, 5);
    let b = fbm2(uv * 3.0, 11.0, 4);
    let m = clamp((s * 1.4 + b * 0.6 - 0.8) * 2.2, 0.0, 1.0);
    let c = mix(vec3<f32>(0.72, 0.7, 0.66), vec3<f32>(0.07, 0.055, 0.04), m);
    return vec4<f32>(c, 1.0 - m * 0.8);
  }
  if (id == 4) {            // scratched brushed metal
    let br = n2(vec2<f32>(uv.x * 0.3, uv.y * 90.0), 1.0) * 0.5 + 0.5;
    let sc = smoothstep(0.78, 0.95, n2(vec2<f32>(uv.x * 4.0 + 3.0, uv.y * 40.0), 5.0) * 0.5 + 0.5)
           + smoothstep(0.82, 0.98, n2(vec2<f32>(uv.x * 25.0, uv.y * 2.0) + vec2<f32>(0.6 * uv.y, 0.0), 9.0) * 0.5 + 0.5);
    let g = clamp(0.55 + 0.18 * br + 0.3 * sc, 0.0, 1.0);
    return vec4<f32>(vec3<f32>(g * 0.95, g * 0.97, g), clamp(0.5 + 0.3 * br - 0.5 * sc, 0.0, 1.0));
  }
  if (id == 5) {            // brick
    let rows = 3.0;
    let r = floor(uv.y * rows);
    var q = vec2<f32>(uv.x * 1.6 + select(0.0, 0.5, (i32(r) & 1) == 1), uv.y * rows);
    let cid = floor(q);
    let f = fract(q);
    let e = min(min(f.x, 1.0 - f.x) * 0.62, min(f.y, 1.0 - f.y) * 0.42);
    let brick = smoothstep(0.02, 0.06, e);
    let rnd = cell_rand(cid, 21);
    let nz = fbm2(uv * 14.0, 4.0, 3);
    let bc = mix(vec3<f32>(0.46, 0.17, 0.1), vec3<f32>(0.66, 0.31, 0.18), rnd) * (0.8 + 0.4 * nz);
    let c = mix(vec3<f32>(0.5, 0.48, 0.44) * (0.7 + 0.5 * nz), bc, brick);
    return vec4<f32>(c, brick * (0.75 + 0.2 * nz) + 0.05);
  }
  if (id == 6) {            // cobblestone
    let e = smoothstep(0.0, 0.2, w2.y - w2.x);
    let cid = floor(uv * 3.0);
    let rnd = cell_rand(cid, 4);
    let nz = fbm2(uv * 12.0, 8.0, 3);
    let c = mix(vec3<f32>(0.08, 0.075, 0.07), mix(vec3<f32>(0.3, 0.29, 0.28), vec3<f32>(0.52, 0.5, 0.47), rnd) * (0.8 + 0.4 * nz), e);
    return vec4<f32>(c, e * (0.85 + 0.15 * nz));
  }
  if (id == 7) {            // rust
    let h = fbm2(uv * 2.2, 2.0, 6);
    let r = smoothstep(0.42, 0.68, fbm2(uv * 1.2 + 4.0, 6.0, 4) + 0.15 * h);
    let metal = vec3<f32>(0.32, 0.31, 0.3) * (0.8 + 0.4 * h);
    let rust = mix(vec3<f32>(0.34, 0.12, 0.04), vec3<f32>(0.62, 0.28, 0.08), h);
    return vec4<f32>(mix(metal, rust, r), mix(0.65, h, r));
  }
  if (id == 8) {            // organic cells
    let core = 1.0 - smoothstep(0.0, 0.6, w2.x);
    let m = smoothstep(0.0, 0.12, w2.y - w2.x);
    let c = mix(vec3<f32>(0.35, 0.05, 0.08), mix(vec3<f32>(0.85, 0.5, 0.42), vec3<f32>(0.95, 0.8, 0.6), core), m);
    return vec4<f32>(c, m * (0.4 + 0.6 * core));
  }
  if (id == 9) {            // veins / coral
    let q = uv * 2.0 + 0.4 * vec2<f32>(n2(uv * 1.5, 3.0), n2(uv * 1.5 + 7.0, 3.0));
    let v = 1.0 - abs(n2(q * 2.0, 5.0));
    let v2 = 1.0 - abs(n2(q * 4.5, 9.0));
    let h = pow(v, 4.0) * 0.7 + pow(v2, 6.0) * 0.4;
    let c = mix(vec3<f32>(0.5, 0.2, 0.2), vec3<f32>(0.95, 0.82, 0.74), clamp(h, 0.0, 1.0));
    return vec4<f32>(c, clamp(h, 0.0, 1.0));
  }
  if (id == 10) {           // bark
    let q = vec2<f32>(uv.x * 3.0, uv.y * 0.35);
    let r = 1.0 - abs(n2(q + 0.3 * vec2<f32>(n2(uv * 2.0, 1.0), 0.0), 2.0));
    let h = pow(r, 2.5) * 0.8 + 0.2 * fbm2(uv * 8.0, 3.0, 3);
    let c = mix(vec3<f32>(0.08, 0.05, 0.03), vec3<f32>(0.4, 0.28, 0.17), clamp(h, 0.0, 1.0));
    return vec4<f32>(c, clamp(h, 0.0, 1.0));
  }
  if (id == 11) {           // scales
    var q = uv * vec2<f32>(5.0, 6.0);
    let r = floor(q.y);
    q.x += select(0.0, 0.5, (i32(r) & 1) == 1);
    let f = fract(q) - vec2<f32>(0.5, 0.0);
    let d = length(vec2<f32>(f.x, f.y - 0.1) * vec2<f32>(1.0, 0.85));
    let s = 1.0 - smoothstep(0.35, 0.55, d);
    let rnd = cell_rand(floor(q), 12);
    let c = pal_cos(0.5 + 0.25 * rnd + 0.3 * d, ph * 0.2) * vec3<f32>(0.25, 0.7, 0.45) * (0.4 + 0.8 * s);
    return vec4<f32>(c, s * (1.0 - d));
  }
  if (id == 12) {           // psychedelic swirl
    var q = uv * 1.5;
    for (var i = 0; i < 4; i++) {
      q += 0.55 * vec2<f32>(sin(q.y * 2.3 + f32(i) * 1.7 + ph * 6.28), cos(q.x * 2.1 + f32(i) * 2.9 - ph * 6.28));
    }
    let t = 0.5 + 0.5 * sin(q.x * 3.0 + q.y * 2.0);
    return vec4<f32>(pal_cos(t + length(q) * 0.15, ph), t);
  }
  if (id == 13) {           // psychedelic rings
    let w = vec2<f32>(n2(uv * 0.8, 3.0), n2(uv * 0.8 + 5.0, 3.0));
    let d = length(fract(uv * 0.5 + 0.2 * w) - 0.5);
    let t = 0.5 + 0.5 * sin(d * 40.0 + ph * 6.28 + 3.0 * n2(uv, 1.0));
    return vec4<f32>(pal_cos(d * 2.0 + t * 0.5, ph), t);
  }
  if (id == 14) {           // tron circuit lines
    let g = uv * 3.0;
    let cid = floor(g);
    let f = fract(g);
    let rnd = cell_rand(cid, 31);
    let horiz = rnd > 0.5;
    let lw = 0.05;
    let line = select(1.0 - smoothstep(lw, lw * 2.0, abs(f.x - 0.5)), 1.0 - smoothstep(lw, lw * 2.0, abs(f.y - 0.5)), horiz);
    let node = 1.0 - smoothstep(0.1, 0.16, length(f - 0.5));
    let on = clamp(line * step(0.25, cell_rand(cid, 33)) + node * 0.8, 0.0, 1.0);
    let c = mix(vec3<f32>(0.01, 0.025, 0.04), vec3<f32>(0.05, 0.85, 1.0), on);
    return vec4<f32>(c, on);
  }
  // 15: marble
  let t = uv.x * 1.4 + 3.2 * fbm2(uv * 1.1, 5.0, 6);
  let v = pow(abs(sin(t * 3.14159)), 0.35);
  let c = mix(vec3<f32>(0.18, 0.2, 0.24), vec3<f32>(0.94, 0.93, 0.9), v);
  return vec4<f32>(c, 0.5 + 0.2 * v);
}
// samples the triplanar texture at p and (for bump) at three offset points, all from ONE call site of tex2d
struct TexOut { c: vec4<f32>, grad: vec3<f32>, };
fn tex_eval(p: vec3<f32>, w: vec3<f32>, e: f32) -> TexOut {
  let id = i32(u.ex[14].x + 0.5);
  let sc = u.ex[14].y;
  let n_samples = i32(u.ex[17].x + 0.5);          // 3 (no bump) or 12 (bump): runtime -> loop stays rolled
  var s0 = vec4<f32>(0.0);
  var s1 = 0.0;
  var s2 = 0.0;
  var s3 = 0.0;
  for (var k = 0; k < n_samples; k++) {
    let si = k / 3;
    let pl = k % 3;
    var off = vec3<f32>(0.0);
    if (si == 1) { off.x = e; } else if (si == 2) { off.y = e; } else if (si == 3) { off.z = e; }
    let q = (p + off) * sc;
    var uv = vec2<f32>(q.x + 29.0, q.y);
    var wt = w.z;
    if (pl == 0) { uv = vec2<f32>(q.z + 13.0, q.y); wt = w.x; }
    else if (pl == 1) { uv = vec2<f32>(q.x, q.z + 7.0); wt = w.y; }
    let r = tex2d(id, uv) * wt;
    if (si == 0) { s0 += r; } else if (si == 1) { s1 += r.a; } else if (si == 2) { s2 += r.a; } else { s3 += r.a; }
  }
  var o: TexOut;
  o.c = s0;
  o.grad = vec3<f32>(s1 - s0.a, s2 - s0.a, s3 - s0.a);
  return o;
}

struct MatOut {
  alb: vec3<f32>,
  rough: f32,
  metal: f32,
  spec_k: f32,
  ao: f32,
  occl: f32,
  n: vec3<f32>,
  cur: f32,
};

// Everything that defines the surface *material* at a point (palette, tint, grunge, wear, dirt, bump).
// Used by the renderer and by the PBR texture bake.
fn eval_material(p: vec3<f32>, n_in: vec3<f32>, steps: f32, eps: f32, e_curv: f32, ao_rad: f32, full: bool, force_cur: bool, probes: bool, cur_in: f32) -> MatOut {
  var m: MatOut;
  var n = n_in;
  var alb = albedo_from_trap(p);          // g_trap from the last scene() call near p
  alb = mix(alb, u.ex[1].rgb, u.ex[1].w);
  var rough = clamp(u.shade1.x, 0.03, 1.0);
  var metal = u.shade1.y;
  var spec_k = u.shade2.w;
  var ao = 1.0;
  if (full && probes) { ao = ao_geo_r(p, n_in, ao_rad); }   // the path tracer finds occlusion with real rays instead
  let step_ao = 1.0 - clamp(steps * 1.3, 0.0, 1.0) * u.flags.y;
  let occl = ao * step_ao;
  var cur = cur_in;
  var slope = vec3<f32>(0.0);   // accumulated bump slope (texture + grunge), applied last so coatings can cover it
  var cover = 0.0;              // how much dirt / worn edge buries the base texture's relief

  // ---- LAYER 1 (base): tiling texture (colour, roughness, bump) -------------------------------
  let tid = i32(u.ex[14].x + 0.5);
  if (full && tid > 0) {
    var tw = pow(abs(n_in), vec3<f32>(4.0));
    tw = tw / max(tw.x + tw.y + tw.z, 1e-6);
    let te = tex_eval(p, tw, 0.01 / max(u.ex[14].y, 1e-3));
    let t0 = te.c;
    let contrast = u.ex[15].y;
    let hh = clamp((t0.a - 0.5) * contrast + 0.5, 0.0, 1.0);
    let tcol = clamp((t0.rgb - 0.5) * contrast + 0.5, vec3<f32>(0.0), vec3<f32>(1.0));
    alb = mix(alb, tcol * mix(vec3<f32>(1.0), alb * 1.7, u.ex[15].w), u.ex[14].z);
    // the pattern only ever roughens the surface (low areas = rougher); polishing it makes pinpoint sun glints
    rough = clamp(mix(rough, 1.0, clamp((1.0 - hh) * u.ex[15].x, 0.0, 1.0)), 0.03, 1.0);
    if (u.ex[14].w > 0.0) {
      var gr = te.grad / 0.01 * contrast;
      let gl = length(gr);
      if (gl > 1.2) { gr = gr * (1.2 / gl); }   // cap the slope: razor-sharp pits otherwise flip normals into sparkles
      slope += u.ex[14].w * (gr - n_in * dot(gr, n_in));
    }
  }

  // ---- LAYER 2 (on top): grunge noise, curvature edge wear, AO / cavity dirt
  let want_mask = u.ex[9].x > 0.0 || u.ex[9].y > 0.0;
  if (full && (want_mask || force_cur || u.ex[9].z != 0.0 || u.ex[9].w > 0.0 || u.ex[10].w > 0.0)) {
    let g = grunge_noise(p);
    let gc = clamp((g - 0.5) * u.ex[8].z + 0.5, 0.0, 1.0);
    if (u.ex[9].w > 0.0) {
      let h = 0.05 / max(u.ex[8].y, 1e-3);
      let gx = (grunge_noise(p + vec3<f32>(h, 0.0, 0.0)) - g) / 0.05;
      let gy = (grunge_noise(p + vec3<f32>(0.0, h, 0.0)) - g) / 0.05;
      let gz = (grunge_noise(p + vec3<f32>(0.0, 0.0, h)) - g) / 0.05;
      let gr = vec3<f32>(gx, gy, gz);
      slope += u.ex[9].w * (gr - n_in * dot(gr, n_in));
    }
    alb = alb * mix(1.0, 0.55 + 0.9 * g, u.ex[10].w);
    rough = clamp(rough + (g - 0.5) * u.ex[9].z * 1.4, 0.03, 1.0);
    if ((want_mask || force_cur) && probes) {
      cur = curvature(p, n_in, e_curv);
    }
    if (want_mask) {
      let edge_mask = clamp(cur * u.ex[10].y, 0.0, 1.0);
      let cav_mask = clamp(-cur * u.ex[10].z + (1.0 - occl) * 0.8, 0.0, 1.0);
      let w_e = smoothstep(0.25, 0.55, edge_mask * u.ex[9].x * (0.5 + gc));
      let w_d = smoothstep(0.2, 0.6, cav_mask * u.ex[9].y * (0.5 + (1.0 - gc)));
      alb = mix(alb, u.ex[11].rgb, w_e);
      metal = mix(metal, u.ex[11].w, w_e);
      rough = mix(rough, rough * 0.6, w_e);
      alb = mix(alb, u.ex[12].rgb, w_d);
      rough = mix(rough, max(rough, u.ex[12].w), w_d);
      metal = metal * (1.0 - w_d);
      spec_k = spec_k * (1.0 - 0.7 * w_d);
      cover = max(w_d, 0.6 * w_e);
    }
  }
  // relief is applied last: dirt fills the base texture's pits, worn edges are smoother
  n = normalize(n_in - slope * (1.0 - 0.75 * cover));
  m.alb = alb; m.rough = rough; m.metal = metal; m.spec_k = spec_k;
  m.ao = ao; m.occl = occl; m.n = n; m.cur = cur;
  return m;
}

// cheap material for secondary rays (reflections / seen through glass): palette colour + global PBR values only
fn basic_material(p: vec3<f32>, n: vec3<f32>) -> MatOut {
  var m: MatOut;
  m.alb = mix(albedo_from_trap(p), u.ex[1].rgb, u.ex[1].w);
  m.rough = clamp(u.shade1.x, 0.03, 1.0);
  m.metal = u.shade1.y;
  m.spec_k = u.shade2.w;
  m.ao = 1.0; m.occl = 1.0; m.n = n; m.cur = 0.0;
  return m;
}

fn shade(p: vec3<f32>, n_in: vec3<f32>, rd: vec3<f32>, steps: f32, eps: f32, t: f32, refl: vec3<f32>) -> vec3<f32> {
  let pix = 2.0 * u.cam_pos.w / u.view.y;
  let mo = eval_material(p, n_in, steps, eps, max(pix * t * u.ex[10].x, eps), u.shade1.w, true, false, true, 0.0);
  return shade_mat(p, rd, eps, refl, mo);
}

// ---- subsurface: how thin is the object behind p?  Probe inward along -n at growing depths.
// A probe that has come out the far side reads a positive distance close to its depth (thin -> 1);
// one still inside reads <= 0 (thick -> 0). Works for signed and for "0 inside" fractal DEs.
// ONE rolled loop so scene() is compiled once here.
fn sss_thin(p: vec3<f32>, n: vec3<f32>, depth: f32) -> f32 {
  var acc = 0.0;
  var wsum = 0.0;
  for (var k = 0; k < 4; k++) {
    let h = depth * exp2(f32(k) - 2.0);   // 0.25, 0.5, 1, 2 x depth
    let d = scene(p - n * h);
    let w = 1.0 / (1.0 + f32(k));
    acc += w * clamp(d / h, 0.0, 1.0);
    wsum += w;
  }
  return acc / wsum;
}

fn shade_mat(p: vec3<f32>, rd: vec3<f32>, eps: f32, refl: vec3<f32>, mo: MatOut) -> vec3<f32> {
  let n = mo.n;
  let alb = mo.alb;
  let rough = mo.rough;
  let metal = mo.metal;
  let spec_k = mo.spec_k;
  let occl = mo.occl;
  // tinted occlusion: per-channel exponent so cavities fall off into a colour (warm grime) instead of grey
  var ao_exp = u.ex[49].xyz;
  if (ao_exp.x <= 0.0) { ao_exp = vec3<f32>(1.0); }   // secondary/legacy uniforms: plain grey AO
  var occl3 = pow(vec3<f32>(clamp(occl, 1e-4, 1.0)), ao_exp);
  if (u.ex[49].w > 0.5) {
    // multi-bounce AO (Jimenez et al. 2016, GTAO): bright albedo gets light back from inter-reflection,
    // so cavities keep (and saturate) the surface colour instead of going grey
    let A = 2.0404 * alb - 0.3324;
    let B = -4.7951 * alb + 0.6417;
    let C = 2.7552 * alb + 0.6903;
    occl3 = max(occl3, ((occl3 * A + B) * occl3 + C) * occl3);
  }

  let l = normalize(u.sun_dir.xyz);
  let v = -rd;
  let ndv = max(dot(n, v), 1e-4);
  let fterm = pow(clamp(1.0 - ndv, 0.0, 1.0), max(u.ex[5].x, 0.1));
  var col = vec3<f32>(0.0);

  if (i32(u.ex[0].x + 0.5) == 1) {
    // ---- matcap ----------------------------------------------------------
    let uv = vec2<f32>(dot(n, u.cam_right.xyz) * 0.5 + 0.5, 0.5 - dot(n, u.cam_up.xyz) * 0.5);
    var mc = textureSampleLevel(matcap_tex, env_smp, uv, 0.0).rgb;
    mc = mc * mix(vec3<f32>(1.0), alb * 1.6, u.ex[2].z) * mix(1.0, occl, 0.8);
    col = mc;
  } else {
    let ndl_raw = dot(n, l);
    let wrap = u.ex[0].y;
    let ndl = max((ndl_raw + wrap) / (1.0 + wrap), 0.0);
    // shadows for the sun (slot 0) and every dropped light share ONE shadow-ray call site
    let nl = min(i32(u.ex[48].x + 0.5), 6);
    var shs = array<f32, 7>(1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0);
    if (u.shade3.z > 0.5) {
      for (var i = 0; i < 7; i++) {
        if (i > nl) { break; }
        var ldir = l;
        var tmx = u.tm.y;
        if (i > 0) {
          let dv = u.ex[20 + 4 * i].xyz - p;
          let dl = max(length(dv), 1e-6);
          ldir = dv / dl;
          tmx = dl;
        }
        if (dot(n, ldir) > 0.0 || (i == 0 && ndl > 0.0)) {
          let s = soft_shadow(p, ldir, n, eps, tmx);
          shs[i] = select(s, mix(1.0, s, u.shade3.x), i == 0);
        }
      }
    }
    let sh = shs[0];
    let hv = normalize(l + v);
    let f0 = mix(vec3<f32>(0.04 * spec_k * 2.0), alb, metal);
    let fres = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - ndv, 5.0) * (1.0 - rough * 0.7);
    let sun = u.sun_col.rgb * u.sun_dir.w;
    var diff = alb * (1.0 - metal) * (sun * ndl * sh + sh_irradiance(n) * occl3);
    if (u.ex[0].w > 0.0) {
      let bl = pow(clamp(dot(v, -(l + n * 0.4)), 0.0, 1.0), 3.0);
      diff += pow(alb, vec3<f32>(0.5)) * u.ex[0].w * (sun * bl * 1.5 * sh + sh_irradiance(-n) * 0.25 * occl);
    }
    if (u.ex[0].z > 0.0) {
      diff += alb * u.ex[0].z * fterm * (sh_irradiance(n) + sun * 0.15 * sh) * occl3;
    }
    // ---- subsurface scattering -------------------------------------------------------
    let sss_amt = u.ex[50].w;
    var sss_thin_v = 0.0;
    let sss_c = u.ex[50].rgb * mix(vec3<f32>(1.0), sqrt(max(alb, vec3<f32>(0.0))), 0.5);
    if (sss_amt > 0.0) {
      sss_thin_v = sss_thin(p, n, u.ex[51].x);
      // 1) transmission: light from behind comes through thin parts (diffuse back-light + forward-scatter lobe)
      let fwd = pow(clamp(dot(v, -normalize(l + n * 0.3)), 0.0, 1.0), 4.0);
      let back = max(-ndl_raw, 0.0) * 0.4 + fwd * 0.9;
      diff += sss_c * sss_amt * sss_thin_v * (sun * back + sh_irradiance(-n) * 0.6);
      // 2) shadow bleed: light diffusing under the surface spills past the terminator, tinted
      let soft = u.ex[51].y;
      let ndl_s = max((ndl_raw + soft) / (1.0 + soft), 0.0);
      let bleed = max(ndl_s - max(ndl_raw, 0.0) * sh, 0.0) * mix(0.35, 1.0, sh);
      diff += alb * sss_c * sss_amt * 0.6 * sun * bleed;
      // ambient light reaching into cavities through the material
      diff += alb * sss_c * sss_amt * 0.25 * sh_irradiance(n) * (1.0 - occl) * soft;
    }
    let shin = 2.0 / max(rough * rough * rough * rough, 1e-3) - 2.0;
    let spec_sun = min(sun * sh * ndl * pow(max(dot(n, hv), 0.0), shin) * (shin + 8.0) / (8.0 * PI) * fres, vec3<f32>(6.0));
    // the baked sun disc is ~40x brighter than the sky: cap it so bumpy low-roughness spots don't glint white
    let spec_env = min(refl, vec3<f32>(3.0)) * fres * mix(vec3<f32>(1.0), occl3, 0.7) * (0.3 + 0.7 * u.shade2.z);
    col = diff + (spec_sun + spec_env) * spec_k;
    // dropped point lights: soft distance falloff, diffuse + GGX-ish spec, shadowed by the shared ray above
    for (var i = 1; i <= 6; i++) {
      if (i > nl) { break; }
      let lp = u.ex[20 + 4 * i];
      let lcw = u.ex[21 + 4 * i];
      let lc = lcw.rgb;
      let ldr = u.ex[22 + 4 * i];
      let lin = u.ex[23 + 4 * i].x;
      let dv = lp.xyz - p;
      let d2 = dot(dv, dv);
      let ld = dv * inverseSqrt(max(d2, 1e-12));
      var att = 1.0 / (1.0 + d2 / (lp.w * lp.w));
      if (lcw.w > 0.5) { att = att * smoothstep(ldr.w, max(lin, ldr.w + 1e-4), dot(-ld, ldr.xyz)); }
      let ndl2 = max((dot(n, ld) + wrap) / (1.0 + wrap), 0.0);
      let li = lc * att * shs[i];
      let h2 = normalize(ld + v);
      col += alb * (1.0 - metal) * li * ndl2;
      if (sss_amt > 0.0) {
        let fwd2 = pow(clamp(dot(v, -normalize(ld + n * 0.3)), 0.0, 1.0), 4.0);
        col += sss_c * sss_amt * sss_thin_v * lc * att * (max(-dot(n, ld), 0.0) * 0.4 + fwd2 * 0.9);
      }
      col += min(li * ndl2 * pow(max(dot(n, h2), 0.0), shin) * (shin + 8.0) / (8.0 * PI) * fres, vec3<f32>(6.0)) * spec_k;
    }
  }

  col = col * (1.0 - u.ex[5].y * (1.0 - fterm));
  col += u.ex[4].rgb * u.ex[4].w * fterm * mix(1.0, occl, 0.5);
  return col;
}

// glass / ice: refract into the volume, march to the exit, refract out
fn glass_shade(p: vec3<f32>, n: vec3<f32>, rd: vec3<f32>, eps: f32, t: f32) -> vec3<f32> {
  let ior = max(u.ex[2].x, 1.01);
  let ndv = clamp(dot(n, -rd), 0.0, 1.0);
  let f0 = pow((ior - 1.0) / (ior + 1.0), 2.0);
  let F = f0 + (1.0 - f0) * pow(1.0 - ndv, 5.0);
  let rough = clamp(u.shade1.x, 0.0, 1.0);
  let rr = reflect(rd, n);
  var refl_c = env_sample(rr, rough * u.dof.w * 0.9);
  let inside_eps = eps * 2.0;
  var trans = vec3<f32>(0.0);
  var thick = 0.0;
  let rdr = refract(rd, n, 1.0 / ior);
  if (dot(rdr, rdr) < 1e-6) {
    trans = refl_c;
  } else {
    var q = p - n * eps * 3.0;
    var s = max(eps * 6.0, 1e-6);
    var prev = q;
    var exited = false;
    var nq = q;
    for (var i = 0; i < 80; i++) {
      nq = q + rdr * s;
      if (scene(nq) >= inside_eps) { exited = true; break; }
      prev = nq;
      q = nq;
      s *= 1.12;
    }
    if (exited) {
      var a = prev;
      var b = nq;
      for (var k = 0; k < 8; k++) {
        let m = (a + b) * 0.5;
        if (scene(m) >= inside_eps) { b = m; } else { a = m; }
      }
      let pe = b;
      thick = length(pe - p);
      let ne = calc_normal(pe, eps);
      var rdo = refract(rdr, -ne, ior);
      if (dot(rdo, rdo) < 1e-6) {
        trans = env_sample(reflect(rdr, -ne), rough * u.dof.w * 0.5);
      } else {
        let ro2 = pe + ne * eps * 4.0;
        let h2 = march(ro2, rdo, max(i32(u.march.x) / 3, 24));
        if (h2.hit) {
          let pix = 2.0 * u.cam_pos.w / u.view.y;
          let p2 = ro2 + rdo * h2.t;
          let eps2 = max(pix * (t + h2.t) * u.march.y, 1e-7);
          let n2 = calc_normal(p2, eps2 * 0.7);
          let _d2 = scene(p2);
          trans = shade_mat(p2, rdo, eps2, env_sample(reflect(rdo, n2), 2.0), basic_material(p2, n2));
        } else {
          trans = env_sample(rdo, rough * u.dof.w * 0.5);
        }
      }
    } else {
      thick = 1.0e3;
    }
    let gcol = max(u.ex[3].rgb, vec3<f32>(0.002));
    trans = trans * exp(log(gcol) * u.ex[2].y * thick * 4.0);
  }
  var col = mix(trans, refl_c, F);
  let l = normalize(u.sun_dir.xyz);
  let hv = normalize(l - rd);
  let shin = 2.0 / max(rough * rough * rough * rough, 1e-3) - 2.0;
  col += u.sun_col.rgb * u.sun_dir.w * pow(max(dot(n, hv), 0.0), shin) * (shin + 8.0) / (8.0 * PI) * F * u.shade2.w;
  let fterm = pow(clamp(1.0 - ndv, 0.0, 1.0), max(u.ex[5].x, 0.1));
  col += u.ex[4].rgb * u.ex[4].w * fterm;
  return col;
}

// ----------------------------------------------------------------------------
//  z-depth fog
// ----------------------------------------------------------------------------
fn fog_apply_zd(col: vec3<f32>, rd: vec3<f32>, zd: f32) -> vec3<f32> {
  let mode = i32(u.ex[6].x + 0.5);
  let dens = u.shade2.x;
  var f = 0.0;
  if (mode == 0) { f = 1.0 - exp(-dens * zd); }
  else if (mode == 1) { let x = dens * zd; f = 1.0 - exp(-x * x); }
  else { f = clamp((zd - u.ex[6].y) / max(u.ex[6].z - u.ex[6].y, 1e-6), 0.0, 1.0); }
  if (f <= 0.0) { return col; }
  var fc = u.fog_col.rgb;
  if (u.fog_col.w > 0.5) { fc = env_sample(rd, clamp(u.ex[7].z, 0.0, max(u.dof.w - 1.0, 0.0))); }
  fc = fc * u.ex[7].y;
  fc += u.sun_col.rgb * u.sun_dir.w * 0.1 * pow(max(dot(rd, normalize(u.sun_dir.xyz)), 0.0), 8.0) * u.ex[6].w;
  return mix(col, fc, f);
}
// visible glow around dropped lights: analytic integral of a 1/(1+r^2/s^2) falloff along the ray up to the hit
fn light_volumes(ro: vec3<f32>, rd: vec3<f32>, tmax: f32) -> vec3<f32> {
  var acc = vec3<f32>(0.0);
  let nl = min(i32(u.ex[48].x + 0.5), 6);
  for (var i = 1; i <= 6; i++) {
    if (i > nl) { break; }
    let vol = u.ex[23 + 4 * i].y;
    if (vol <= 0.0) { continue; }
    let lp = u.ex[20 + 4 * i].xyz;
    let s = u.ex[23 + 4 * i].z;
    let w0 = lp - ro;
    let t0 = dot(w0, rd);
    let b2 = max(dot(w0, w0) - t0 * t0, 0.0);
    let a = 1.0 + b2 / (s * s);
    let sa = sqrt(a);
    let x1 = (tmax - t0) / s;
    let x0 = (0.0 - t0) / s;
    // integral of 1/(a+x^2)^2 : steep falloff so the glow hugs the light instead of flooding the frame
    let f1 = x1 / (2.0 * a * (a + x1 * x1)) + atan(x1 / sa) / (2.0 * a * sa);
    let f0 = x0 / (2.0 * a * (a + x0 * x0)) + atan(x0 / sa) / (2.0 * a * sa);
    var k = max(f1 - f0, 0.0);
    let lcw = u.ex[21 + 4 * i];
    if (lcw.w > 0.5) {
      // spot: glow follows the cone, evaluated where the ray passes closest to the light
      let cp = ro + rd * clamp(t0, 0.0, tmax);
      let cd = normalize(cp - lp + vec3<f32>(1e-9));
      let ldr = u.ex[22 + 4 * i];
      k = k * (0.15 + 0.85 * smoothstep(ldr.w, max(u.ex[23 + 4 * i].x, ldr.w + 1e-4), dot(cd, ldr.xyz)));
    }
    acc += lcw.rgb * vol * k * 0.12;
  }
  return acc;
}
fn fog_active() -> bool {
  let mode = i32(u.ex[6].x + 0.5);
  return (mode < 2 && u.shade2.x > 0.0) || (mode == 2 && u.ex[6].z > u.ex[6].y);
}
fn fog_apply(col: vec3<f32>, rd: vec3<f32>, t: f32) -> vec3<f32> {
  if (!fog_active()) { return col; }
  return fog_apply_zd(col, rd, t * dot(rd, u.cam_fwd.xyz));
}

struct Rad { c: vec3<f32>, a: f32, };

fn radiance(ro: vec3<f32>, rd: vec3<f32>) -> Rad {
  let max_steps = i32(u.march.x);
  let h = march(ro, rd, max_steps);
  let glow = u.glow_col.rgb * h.glow * u.shade2.y;
  var out: Rad;
  if (!h.hit) {
    var bg = background(rd) * u.sky.w;
    if (u.sky.w < 0.5 && u.dof.z < 0.5) { bg = u.fog_col.rgb; }
    if (u.ex[7].x > 0.5 && fog_active()) {
      var zsky = 3.0 / max(u.shade2.x, 1e-3);
      if (i32(u.ex[6].x + 0.5) == 2) { zsky = u.ex[6].z; }
      bg = fog_apply_zd(bg, rd, zsky);
    }
    if (u.ex[48].x > 0.5) { bg += light_volumes(ro, rd, 1e4); }
    out.c = bg + glow;
    out.a = 0.0;
    if (u.dof.z < 0.5) { out.a = 1.0; }
    return out;
  }
  let pix = 2.0 * u.cam_pos.w / u.view.y;
  let eps = max(pix * h.t * u.march.y, 1e-7);
  let p = ro + rd * h.t;
  let n = calc_normal_form(p, eps * 0.7);
  g_expo = 0.5;
  if (i32(u.color1.x + 0.5) == 7) {
    // how open the surface is at the scale of the forms: ridges/frills ~1, recesses ~0 -> smooth colour zones
    // jittered reach (the accumulation averages it) and calibrated against a tiny step, where the estimate is
    // honest, so fractals whose distance estimate undershoots don't come out blotchy
    let s_e = eps * max(u.ex[51].z, 8.0) * 4.0 * (0.5 + g_seed.x);
    let h0 = max(eps * 4.0, s_e * 0.04);
    let cal = clamp(scene(p + n * h0) / h0, 0.1, 1.0);
    g_expo = clamp(scene(p + n * s_e) / (s_e * cal), 0.0, 1.0);
  }
  // refresh g_trap at the hit point; 'colour blur' samples it at a random nearby spot on the surface so the
  // accumulation turns the hard seams of the orbit colouring into soft gradients
  var pc = p;
  if (u.ex[52].x > 0.0) {
    let ca = g_seed.x * TAU;
    let cd = vec3<f32>(cos(ca), sin(ca), g_seed.y * 2.0 - 1.0);
    let ct = cd - n * dot(cd, n);
    pc = p + ct * eps * u.ex[52].x * (0.3 + g_seed.y);
  }
  let _d = scene(pc);
  var col = vec3<f32>(0.0);
  if (i32(u.ex[0].x + 0.5) == 2) {
    col = glass_shade(p, n, rd, eps, h.t);
  } else {
    let r = reflect(rd, n);
    let rough = clamp(u.shade1.x, 0.03, 1.0);
    // 'reflection softness': glossy non-metals blur the environment at least this much, so a sky/ground horizon
    // never draws a hard band across a smooth sphere
    let rrough = max(rough, u.ex[52].w * (1.0 - clamp(u.shade1.y, 0.0, 1.0)));
    var refl = env_sample(r, rrough * u.dof.w * 0.9);
    if (u.shade3.w > 0.5 && u.shade2.z > 0.0) {
      let ro2 = p + n * eps * 3.0;
      let h2 = march(ro2, r, max(i32(u.march.x) / 2, 16));
      if (h2.hit) {
        let p2 = ro2 + r * h2.t;
        let eps2 = max(pix * (h.t + h2.t) * u.march.y, 1e-7);
        let n2 = calc_normal(p2, eps2 * 0.7);
        let _d2 = scene(p2);
        refl = shade_mat(p2, r, eps2, env_sample(reflect(r, n2), 2.0), basic_material(p2, n2));
      }
    }
    let _d3 = scene(p);   // restore trap for the primary point
    col = shade(p, n, rd, h.steps, eps, h.t, refl);
  }
  col = min(col, vec3<f32>(10.0));   // firefly guard: one hot sample must not wreck the accumulation
  if (u.vx[4].w > 0.0) {
    // vortex core glow: surfaces near the axis tint warm and emit, fading out with distance from the axis
    let s = u.xr0.w;
    let q = vec3<f32>(dot(u.xr0.xyz, p), dot(u.xr1.xyz, p), dot(u.xr2.xyz, p)) / s;
    let f = exp(-length(q.xy) / u.vx[2].w);
    let warm = u.vx[4].rgb;
    col = mix(col, col * warm * 1.6, f) + warm * (u.vx[4].w * f);
  }
  col = fog_apply(col, rd, h.t);
  if (u.ex[48].x > 0.5) { col += light_volumes(ro, rd, h.t); }
  col += glow;
  out.c = col;
  out.a = 1.0;
  return out;
}

// ----------------------------------------------------------------------------
//  path tracer (ex[7].w = bounces, ex[5].z = angular radius of the sun): soft sun / light shadows, sky light and
//  colour bleeding from real rays, no ambient-occlusion estimate (so none of its seams on uneven distance fields)
// ----------------------------------------------------------------------------
fn frand() -> f32 {
  g_rng = pcg(g_rng);
  return f32(g_rng) / 4294967295.0;
}
fn rand_unit() -> vec3<f32> {
  let z = frand() * 2.0 - 1.0;
  let a = frand() * TAU;
  let r = sqrt(max(0.0, 1.0 - z * z));
  return vec3<f32>(r * cos(a), r * sin(a), z);
}
// ---- microfacet BSDF (PBRT 3rd ed. ch. 8 and 14: Trowbridge-Reitz / GGX, Smith masking, visible-normal sampling)
struct Surf { n: vec3<f32>, v: vec3<f32>, diff: vec3<f32>, f0: vec3<f32>, a: f32, ps: f32 };
fn schlick(f0: vec3<f32>, c: f32) -> vec3<f32> {
  return f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - c, 0.0, 1.0), 5.0);
}
fn smith_lambda(c: f32, a: f32) -> f32 {
  let c2 = max(c * c, 1e-6);
  return 0.5 * (sqrt(1.0 + a * a * (1.0 - c2) / c2) - 1.0);
}
// rgb = f * cos(theta_l), w = the pdf with which this file samples direction l
fn bsdf_eval(s: Surf, l: vec3<f32>) -> vec4<f32> {
  let ndl = dot(s.n, l);
  if (ndl <= 0.0) { return vec4<f32>(0.0); }
  let ndv = max(dot(s.n, s.v), 1e-4);
  let h = normalize(s.v + l);
  let ndh = max(dot(s.n, h), 0.0);
  let a2 = s.a * s.a;
  let k = ndh * ndh * (a2 - 1.0) + 1.0;
  let dd = a2 / max(PI * k * k, 1e-9);
  let lv = smith_lambda(ndv, s.a);
  let g = 1.0 / (1.0 + lv + smith_lambda(ndl, s.a));
  let spec = schlick(s.f0, dot(s.v, h)) * (dd * g / (4.0 * ndv * ndl));
  let diff = s.diff * (vec3<f32>(1.0) - schlick(s.f0, ndv)) / PI;
  let pdf = s.ps * dd / ((1.0 + lv) * 4.0 * ndv) + (1.0 - s.ps) * ndl / PI;
  return vec4<f32>((diff + spec) * ndl, pdf);
}
// a direction: from the visible microfacet normals (Heitz 2018) with probability ps, else cosine-weighted
fn bsdf_sample(s: Surf) -> vec3<f32> {
  if (frand() >= s.ps) { return normalize(s.n + rand_unit() * 0.999); }
  var axis = vec3<f32>(1.0, 0.0, 0.0);
  if (abs(s.n.x) > 0.9) { axis = vec3<f32>(0.0, 1.0, 0.0); }
  let tx = normalize(cross(axis, s.n));
  let ty = cross(s.n, tx);
  let ve = vec3<f32>(dot(s.v, tx), dot(s.v, ty), max(dot(s.v, s.n), 1e-4));
  let vh = normalize(vec3<f32>(s.a * ve.x, s.a * ve.y, ve.z));
  let len2 = vh.x * vh.x + vh.y * vh.y;
  var t1 = vec3<f32>(1.0, 0.0, 0.0);
  if (len2 > 1e-7) { t1 = vec3<f32>(-vh.y, vh.x, 0.0) / sqrt(len2); }
  let t2 = cross(vh, t1);
  let r = sqrt(frand());
  let phi = TAU * frand();
  let p1 = r * cos(phi);
  let p2 = mix(sqrt(max(0.0, 1.0 - p1 * p1)), r * sin(phi), 0.5 * (1.0 + vh.z));
  let nh = p1 * t1 + p2 * t2 + sqrt(max(0.0, 1.0 - p1 * p1 - p2 * p2)) * vh;
  let m = normalize(vec3<f32>(s.a * nh.x, s.a * nh.y, max(nh.z, 1e-6)));
  return reflect(-s.v, m.x * tx + m.y * ty + m.z * s.n);
}
// multiple importance sampling weight (power heuristic)
fn mis(a: f32, b: f32) -> f32 { return a * a / max(a * a + b * b, 1e-12); }

// Written as a state machine with ONE scene() call: every call site inlines a full copy of every fractal, and
// separate march / normal / shadow functions made the shader take many minutes to compile.
// phases: 0 march a camera / bounce ray, 1 normal (4 taps + the point itself), 2 march a shadow ray
fn path_trace(ro: vec3<f32>, rd: vec3<f32>) -> Rad {
  let bounces = i32(u.ex[7].w + 0.5);
  let pix = 2.0 * u.cam_pos.w / u.view.y;
  let max_steps = i32(u.march.x);
  let nl = min(i32(u.ex[48].x + 0.5), 6);
  let gfall = max(u.glow_col.w, 0.5);
  var o = ro;
  var d = rd;
  var thr = vec3<f32>(1.0);
  var sum = vec3<f32>(0.0);
  var travelled = 0.0;
  var t0 = 0.0;
  var p_first = ro;
  var march_glow = 0.0;
  var out: Rad;
  out.a = 1.0;

  var phase = 0;
  var b = 0;          // bounce number
  var t = 0.0;        // distance along the current ray
  var i = 0;          // step on the current ray / tap of the normal
  var eps = 1e-6;
  var p = ro;
  var n = vec3<f32>(0.0);
  var nsum = vec3<f32>(0.0);
  var frame = mat3x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));
  var size = 1e-6;
  var mo: MatOut;
  var sf: Surf;
  var v = -rd;
  var cur = 0.0;    // curvature at the hit, measured like curvature() but through the one scene() call
  var ce = 1e-6;
  var dc = 1.0;
  var s4 = 0.0;
  var pb = 1.0;       // pdf of the last sampled bounce direction
  // the sun is a cone of light: next-event sampling and bounce rays that hit it are combined by MIS
  let sun_cos = cos(max(u.ex[5].z, 0.01));
  let sun_pdf = 1.0 / (TAU * (1.0 - sun_cos));
  let sun_axis = normalize(u.sun_dir.xyz);
  let sun_e = u.sun_col.rgb * u.sun_dir.w * PI;    // irradiance in the units of f * cos
  var direct = vec3<f32>(0.0);
  var light = 0;      // next light to sample
  var ldir = vec3<f32>(0.0, 1.0, 0.0);
  var ltmax = 0.0;
  var contrib = vec3<f32>(0.0);
  var lit = false;    // the shadow ray just finished unblocked

  for (var it = 0; it < 40000; it++) {
    var q = p;
    if (phase == 0) { q = o + d * t; }
    else if (phase == 1) {
      if (i < 4) { q = p + frame * tetra_dir(i) * size; }
      else if (i < 9) {
        var helper = vec3<f32>(0.0, 1.0, 0.0);
        if (abs(n.y) > 0.9) { helper = vec3<f32>(1.0, 0.0, 0.0); }
        let t1 = normalize(cross(n, helper));
        let t2 = cross(n, t1);
        q = p + n * ce * 1.5;
        if (i == 5) { q += t1 * ce; } else if (i == 6) { q -= t1 * ce; } else if (i == 7) { q += t2 * ce; } else if (i == 8) { q -= t2 * ce; }
      }
    }
    else { q = p + n * eps * 8.0 + ldir * t; }

    let dist = scene(q);

    var next_light = false;
    if (phase == 0) {
      let e = max(pix * (travelled + t) * u.march.y, 1e-7) * select(0.25, 1.0, b == 0);
      if (b == 0) { march_glow += exp(-dist / (max(t, 1e-4) * pix * gfall)) * 0.02; }
      if (dist < e) {
        travelled += t;
        eps = e;
        p = q;
        phase = 1; i = 0; nsum = vec3<f32>(0.0);
        // normal stencil, randomly turned and resized for 'form smoothing' (see calc_normal_form)
        size = eps * 0.7;
        frame = mat3x3<f32>(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));
        if (u.ex[51].z > 1.0) {
          let ax = rand_unit();
          let ang = frand() * TAU;
          let c = cos(ang); let s = sin(ang); let k = 1.0 - c;
          frame = mat3x3<f32>(
            vec3<f32>(k * ax.x * ax.x + c, k * ax.x * ax.y + s * ax.z, k * ax.x * ax.z - s * ax.y),
            vec3<f32>(k * ax.x * ax.y - s * ax.z, k * ax.y * ax.y + c, k * ax.y * ax.z + s * ax.x),
            vec3<f32>(k * ax.x * ax.z + s * ax.y, k * ax.y * ax.z - s * ax.x, k * ax.z * ax.z + c));
          size = mix(size, size * u.ex[51].z, 0.35 + 0.65 * frand());
        }
        continue;
      }
      // secondary rays take growing minimum steps: cautious estimates (Kleinians) would otherwise use up every
      // step in open air and read as blocked
      t += max(dist * u.march.w, select(0.0, t * 0.02, b > 0 && i > 90));
      i++;
      var limit = max_steps;
      if (b > 0) { limit = max(max_steps / 2, 96); }
      if (t <= u.march.z && i < limit) { continue; }
      // ---- the ray left the scene
      if (b == 0) {
        var bg = background(d) * u.sky.w;
        if (u.sky.w < 0.5 && u.dof.z < 0.5) { bg = u.fog_col.rgb; }
        if (u.ex[7].x > 0.5 && fog_active()) {
          var zsky = 3.0 / max(u.shade2.x, 1e-3);
          if (i32(u.ex[6].x + 0.5) == 2) { zsky = u.ex[6].z; }
          bg = fog_apply_zd(bg, d, zsky);
        }
        if (nl > 0) { bg += light_volumes(o, d, 1e4); }
        out.c = bg + u.glow_col.rgb * march_glow * u.shade2.y;
        if (u.dof.z > 0.5) { out.a = 0.0; }
        return out;
      }
      if (b > 0 && t <= u.march.z) { break; }   // out of steps: stuck in a crevice, no sky
      // sky light; a bounce ray inside the sun cone also collects the sun, weighted against the shadow ray
      var le = min(env_sample(d, 3.0), vec3<f32>(4.0));
      // the physical sky map has the sun baked in: keep it out here, or the sun is counted twice
      if (u.sky.x < 0.5 && dot(d, sun_axis) > 0.985) { le = min(le, vec3<f32>(1.0)); }
      if (dot(d, sun_axis) > sun_cos) { le += sun_e * sun_pdf * mis(pb, sun_pdf); }
      sum += min(thr * le, vec3<f32>(8.0));
      break;
    } else if (phase == 1) {
      if (i < 4) {
        nsum += frame * tetra_dir(i) * dist;
        i++;
        if (i == 4) {
          n = nsum / max(length(nsum), 1e-20);
          if (dot(nsum, nsum) < 1e-30) { n = -d; }   // all taps inside the set: no slope to read (was NaN -> white dots)
          if (dot(n, d) > 0.0) { n = -n; }
          cur = 0.0;
          s4 = 0.0;
          ce = max(pix * travelled * u.ex[10].x, eps);
          if (b > 0 || (u.ex[9].x <= 0.0 && u.ex[9].y <= 0.0)) { i = 9; }    // no curvature-driven masks
        }
        continue;
      }
      if (i < 9) {
        if (i == 4) { dc = max(dist, 1e-9); } else { s4 += dist; }
        i++;
        if (i == 9) { cur = 1.5 * (s4 - 4.0 * dc) / dc; }
        continue;
      }
      // ---- the last sample sat on the point itself: the orbit trap now belongs to it
      mo = eval_material(p, n, 0.0, eps, eps, u.shade1.w, b == 0, false, false, cur);
      n = mo.n;
      v = -d;
      sf.n = n;
      sf.v = v;
      sf.diff = mo.alb * (1.0 - mo.metal);
      sf.f0 = mix(vec3<f32>(0.04 * mo.spec_k * 2.0), mo.alb, mo.metal);
      sf.a = max(mo.rough * mo.rough, 0.002);
      let fv = schlick(sf.f0, max(dot(n, v), 0.0));
      let lum = vec3<f32>(0.2126, 0.7152, 0.0722);
      sf.ps = clamp(dot(fv, lum) / max(dot(fv, lum) + dot(sf.diff, lum), 1e-4), 0.1, 0.9);
      direct = vec3<f32>(0.0);
      light = 0;
      lit = false;
      next_light = true;
    } else {
      let blocked = dist < eps * 0.5;
      if (!blocked) {
        t += max(dist * u.march.w, max(eps * 0.5, select(0.0, t * 0.02, i > 90)));
        i++;
        if (t <= ltmax && i < 200) { continue; }
        lit = t > ltmax;
      }
      next_light = true;
    }

    if (!next_light) { continue; }
    // ---- direct light: sun (slot 0) and the dropped lights, one shadow ray each
    if (lit) { direct += contrib; lit = false; }
    var casting = false;
    loop {
      if (light > nl) { break; }
      var li = vec3<f32>(0.0);
      ltmax = u.tm.y;
      if (light == 0) {
        // uniform direction inside the sun cone
        var axis = vec3<f32>(1.0, 0.0, 0.0);
        if (abs(sun_axis.x) > 0.9) { axis = vec3<f32>(0.0, 1.0, 0.0); }
        let tx = normalize(cross(axis, sun_axis));
        let ty = cross(sun_axis, tx);
        let ct = 1.0 - frand() * (1.0 - sun_cos);
        let st = sqrt(max(0.0, 1.0 - ct * ct));
        let phi = TAU * frand();
        ldir = sun_axis * ct + (tx * cos(phi) + ty * sin(phi)) * st;
        li = sun_e;
      } else {
        let lp = u.ex[20 + 4 * light];
        let lcw = u.ex[21 + 4 * light];
        let dv = lp.xyz + rand_unit() * lp.w * 0.08 - p;      // a small ball of a light: soft shadow edges
        let dl = max(length(dv), 1e-6);
        ldir = dv / dl;
        ltmax = dl;
        var att = 1.0 / (1.0 + dl * dl / (lp.w * lp.w));
        if (lcw.w > 0.5) {
          let ldr = u.ex[22 + 4 * light];
          att = att * smoothstep(ldr.w, max(u.ex[23 + 4 * light].x, ldr.w + 1e-4), dot(-ldir, ldr.xyz));
        }
        li = lcw.rgb * att * PI;
      }
      let is_sun = light == 0;
      light++;
      let fc = bsdf_eval(sf, ldir);
      if (max(fc.x, max(fc.y, fc.z)) <= 0.0 || max(li.x, max(li.y, li.z)) <= 0.0) { continue; }
      var w = 1.0;
      if (is_sun && b < bounces) { w = mis(sun_pdf, fc.w); }   // no bounce ray follows the last vertex
      contrib = min(fc.rgb * li * w, vec3<f32>(10.0));
      if (u.shade3.z > 0.5) { casting = true; break; }
      direct += contrib;
    }
    if (casting) { phase = 2; t = eps * 2.0; i = 0; continue; }

    // ---- every light done: add this surface and pick the next ray
    var here = thr * direct;
    if (b == 0) {
      t0 = travelled;
      p_first = p;
      let fterm = pow(clamp(1.0 - max(dot(n, v), 0.0), 0.0, 1.0), max(u.ex[5].x, 0.1));
      here = here * (1.0 - u.ex[5].y * (1.0 - fterm)) + u.ex[4].rgb * u.ex[4].w * fterm;
    } else {
      here = min(here, vec3<f32>(4.0));      // fireflies
    }
    sum += here;
    if (b >= bounces) { break; }
    let start = p + n * eps * 8.0;
    let next = bsdf_sample(sf);
    let fc = bsdf_eval(sf, next);
    if (fc.w <= 1e-6) { break; }
    thr = thr * fc.rgb / fc.w;
    pb = fc.w;
    d = next;
    // Russian roulette (PBRT 13.7): end weak paths early without darkening the average
    if (b >= 2) {
      let q = max(0.05, 1.0 - max(thr.x, max(thr.y, thr.z)));
      if (frand() < q) { break; }
      thr = thr / (1.0 - q);
    }
    o = start;
    b++;
    phase = 0; t = 0.0; i = 0;
  }

  var col = min(sum, vec3<f32>(10.0));
  if (u.vx[4].w > 0.0) {
    let s = u.xr0.w;
    let q = vec3<f32>(dot(u.xr0.xyz, p_first), dot(u.xr1.xyz, p_first), dot(u.xr2.xyz, p_first)) / s;
    let f = exp(-length(q.xy) / u.vx[2].w);
    col = mix(col, col * u.vx[4].rgb * 1.6, f) + u.vx[4].rgb * (u.vx[4].w * f);
  }
  col = fog_apply(col, rd, t0);
  if (nl > 0) { col += light_volumes(ro, rd, t0); }
  out.c = col + u.glow_col.rgb * march_glow * u.shade2.y;
  return out;
}

// ----------------------------------------------------------------------------
//  render entry points
// ----------------------------------------------------------------------------
@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
  let x = f32((vi << 1u) & 2u);
  let y = f32(vi & 2u);
  return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
  let px = frag.xy;
  let sidx = u32(u.setup.w);
  let rnd = rand2(px, sidx);
  g_seed = rand2(px, sidx * 3u + 7919u);
  let uv = (px + vec2<f32>(u.view.z, u.view.w)) / u.view.xy;
  var ndc = uv * 2.0 - 1.0;
  ndc.y = -ndc.y;
  let aspect = u.view.x / u.view.y;
  let tf = u.cam_pos.w;
  let dir = normalize(u.cam_fwd.xyz + u.cam_right.xyz * (ndc.x * aspect * tf) + u.cam_up.xyz * (ndc.y * tf));
  var ro = u.cam_pos.xyz;
  var rd = dir;
  if (u.dof.y > 0.0) {
    let fp = ro + dir * (u.dof.x / max(dot(dir, u.cam_fwd.xyz), 1e-3));
    let a = rnd.x * TAU;
    let r = sqrt(rnd.y) * u.dof.y;
    ro = ro + u.cam_right.xyz * (cos(a) * r) + u.cam_up.xyz * (sin(a) * r);
    rd = normalize(fp - ro);
  }
  var rr: Rad;
  rr = radiance(ro, rd);
  var c = rr.c;
  // clamp fireflies / NaN
  if (!(c.x == c.x) || !(c.y == c.y) || !(c.z == c.z)) { c = env_sample(rd, 6.0); }   // a bad sample must not leave a black speck
  c = min(c, vec3<f32>(60.0));
  // premultiplied alpha
  return vec4<f32>(c * select(1.0, rr.a, u.dof.z > 0.5), rr.a);
}

// the path tracer has its own entry point (and pipeline): one shader holding both renderers took many minutes to compile
@fragment
fn fs_path(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
  let px = frag.xy;
  let sidx = u32(u.setup.w);
  let rnd = rand2(px, sidx);
  g_seed = rand2(px, sidx * 3u + 7919u);
  let uv = (px + vec2<f32>(u.view.z, u.view.w)) / u.view.xy;
  var ndc = uv * 2.0 - 1.0;
  ndc.y = -ndc.y;
  let aspect = u.view.x / u.view.y;
  let tf = u.cam_pos.w;
  let dir = normalize(u.cam_fwd.xyz + u.cam_right.xyz * (ndc.x * aspect * tf) + u.cam_up.xyz * (ndc.y * tf));
  var ro = u.cam_pos.xyz;
  var rd = dir;
  if (u.dof.y > 0.0) {
    let fp = ro + dir * (u.dof.x / max(dot(dir, u.cam_fwd.xyz), 1e-3));
    let a = rnd.x * TAU;
    let r = sqrt(rnd.y) * u.dof.y;
    ro = ro + u.cam_right.xyz * (cos(a) * r) + u.cam_up.xyz * (sin(a) * r);
    rd = normalize(fp - ro);
  }
  var rr: Rad;
  g_rng = pcg(u32(px.x) + pcg(u32(px.y) + pcg(sidx * 7919u + 1u)));
  rr = path_trace(ro, rd);
  var c = rr.c;
  // clamp fireflies / NaN
  if (!(c.x == c.x) || !(c.y == c.y) || !(c.z == c.z)) { c = env_sample(rd, 6.0); }   // a bad sample must not leave a black speck
  c = min(c, vec3<f32>(60.0));
  // premultiplied alpha
  return vec4<f32>(c * select(1.0, rr.a, u.dof.z > 0.5), rr.a);
}

// ----------------------------------------------------------------------------
//  tonemap / display
// ----------------------------------------------------------------------------
fn aces(x: vec3<f32>) -> vec3<f32> {
  let a = 2.51; let b = 0.03; let c = 2.43; let d = 0.59; let e = 0.14;
  return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}
fn hable(x: vec3<f32>) -> vec3<f32> {
  let A = 0.15; let B = 0.50; let C = 0.10; let D = 0.20; let E = 0.02; let F = 0.30;
  return ((x * (A * x + C * B) + D * E) / (x * (A * x + B) + D * F)) - E / F;
}

@vertex
fn vs_tm(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
  let x = f32((vi << 1u) & 2u);
  let y = f32(vi & 2u);
  return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

// ---- bloom: bright-pass + 4x downsample, then separable gaussian (all at quarter resolution) ----
@fragment
fn fs_bloom_down(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
  let dims = vec2<i32>(textureDimensions(accum_tex));
  let base = vec2<i32>(frag.xy) * 4;
  let th = max(u.ex[18].z, 0.0);
  let knee = th * 0.5 + 0.05;
  var acc = vec3<f32>(0.0);
  for (var j = 0; j < 4; j++) {
    for (var i = 0; i < 4; i++) {
      let c = textureLoad(accum_tex, clamp(base + vec2<i32>(i, j), vec2<i32>(0), dims - vec2<i32>(1)), 0).rgb * u.tone.x;
      let l = max(c.r, max(c.g, c.b));
      let soft = clamp(l - th + knee, 0.0, 2.0 * knee);
      let soft2 = soft * soft / (4.0 * knee + 1e-4);
      let k = max(soft2, l - th) / max(l, 1e-4);
      acc += c * k;
    }
  }
  return vec4<f32>(min(acc / 16.0, vec3<f32>(60.0)), 1.0);
}

fn bloom_blur(frag: vec4<f32>, dir: vec2<i32>) -> vec4<f32> {
  let dims = vec2<i32>(textureDimensions(accum_tex));
  let sigma = max(u.ex[18].y * f32(dims.y), 0.8);
  let stp = max(sigma / 7.0, 1.0);
  let c0 = vec2<i32>(frag.xy);
  var acc = vec3<f32>(0.0);
  var wsum = 0.0;
  for (var k = -14; k <= 14; k++) {
    let x = f32(k) * stp;
    let wgt = exp(-(x * x) / (2.0 * sigma * sigma));
    let q = clamp(c0 + dir * i32(round(x)), vec2<i32>(0), dims - vec2<i32>(1));
    acc += textureLoad(accum_tex, q, 0).rgb * wgt;
    wsum += wgt;
  }
  return vec4<f32>(acc / wsum, 1.0);
}
@fragment
fn fs_bloom_h(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> { return bloom_blur(frag, vec2<i32>(1, 0)); }
@fragment
fn fs_bloom_v(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> { return bloom_blur(frag, vec2<i32>(0, 1)); }

@fragment
fn fs_tm(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
  let dimsf = vec2<f32>(textureDimensions(accum_tex));
  let uv = frag.xy / dimsf;
  let px = vec2<i32>(frag.xy);
  var s = textureLoad(accum_tex, px, 0);
  // lateral chromatic aberration (grows towards the corners)
  if (u.ex[18].w > 0.0) {
    let sh = (uv - vec2<f32>(0.5)) * u.ex[18].w * 0.03 * dimsf;
    let idims = vec2<i32>(dimsf) - vec2<i32>(1);
    s.r = textureLoad(accum_tex, clamp(vec2<i32>(frag.xy + sh), vec2<i32>(0), idims), 0).r;
    s.b = textureLoad(accum_tex, clamp(vec2<i32>(frag.xy - sh), vec2<i32>(0), idims), 0).b;
  }
  var c = s.rgb * u.tone.x;
  // bloom + warm halation (light bleeding through the lens / film)
  if (u.ex[18].x > 0.0 || u.ex[20].z > 0.0) {
    let bl = textureSampleLevel(bloom_tex, env_smp, uv, 0.0).rgb;
    c += bl * u.ex[18].x + bl * vec3<f32>(1.0, 0.32, 0.12) * u.ex[20].z * 1.5;
  }
  // white balance (linear light)
  c = c * vec3<f32>(1.0 + 0.3 * u.ex[20].x, 1.0 - 0.18 * u.ex[20].y, 1.0 - 0.3 * u.ex[20].x);
  let Ls = max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0);   // scene luminance, for the HDR highlight extension
  let mode = i32(u.tone.w + 0.5);
  if (mode == 0) { c = aces(c); }
  else if (mode == 1) { c = c / (vec3<f32>(1.0) + c); }
  else if (mode == 2) { c = clamp(hable(c * 2.0) / hable(vec3<f32>(11.2)), vec3<f32>(0.0), vec3<f32>(1.0)); }
  else { c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)); }
  // contrast / saturation
  c = clamp((c - vec3<f32>(0.5)) * u.tone.y + vec3<f32>(0.5), vec3<f32>(0.0), vec3<f32>(1.0));
  let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
  c = mix(vec3<f32>(l), c, u.tone.z);
  // split toning: tint the shadows and the highlights separately
  let wsh = (1.0 - smoothstep(0.0, 0.55, l)) * u.ex[21].w;
  let whi = smoothstep(0.45, 1.0, l) * u.ex[22].w;
  c = c * mix(vec3<f32>(1.0), u.ex[21].rgb * 2.0, wsh) * mix(vec3<f32>(1.0), u.ex[22].rgb * 2.0, whi);
  c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
  // vignette
  if (u.ex[19].x > 0.0) {
    let q = (uv - vec2<f32>(0.5)) * vec2<f32>(dimsf.x / dimsf.y, 1.0);
    let v = smoothstep(0.25, 0.25 + 0.95 * max(u.ex[19].y, 0.05), length(q));
    c = c * (1.0 - u.ex[19].x * v);
  }
  if (u.ex[52].y > 0.5) {
    // ---- HDR10 output: identical grade up to the highlight shoulder, then bright areas climb above paper white
    // (1.0 = 203 nits) towards the display peak instead of clipping. Output is Rec.2020 primaries + PQ curve.
    let peak = max(u.ex[52].z, 1.5);
    let ysdr = max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-4);
    let over = max(Ls - 0.8, 0.0);
    let extra = (peak - 1.0) * (1.0 - exp(-over * 0.6 / (peak - 1.0)));
    let g = (ysdr + extra) / ysdr;
    var hdr = c * g;
    // Rec.709 -> Rec.2020 primaries
    let m = mat3x3<f32>(
      vec3<f32>(0.6274039, 0.0690973, 0.0163914),
      vec3<f32>(0.3292830, 0.9195404, 0.0880133),
      vec3<f32>(0.0433131, 0.0113623, 0.8955953));
    hdr = max(m * hdr, vec3<f32>(0.0));
    // PQ (SMPTE ST 2084): 1.0 here = 203 nits
    let Y = clamp(hdr * (203.0 / 10000.0), vec3<f32>(0.0), vec3<f32>(1.0));
    let m1 = 0.1593017578125; let m2 = 78.84375; let c1 = 0.8359375; let c2 = 18.8515625; let c3 = 18.6875;
    let yp = pow(Y, vec3<f32>(m1));
    let pq = pow((c1 + c2 * yp) / (vec3<f32>(1.0) + c3 * yp), vec3<f32>(m2));
    var alpha_h = clamp(s.a, 0.0, 1.0);
    if (u.ex[19].w > 0.0) {
      let fa = dimsf.x / dimsf.y;
      if (u.ex[19].w > fa) {
        let bar = 0.5 * (1.0 - fa / u.ex[19].w);
        if (uv.y < bar || uv.y > 1.0 - bar) { return vec4<f32>(0.0, 0.0, 0.0, 1.0); }
      }
    }
    return vec4<f32>(pq, alpha_h);
  }
  // sRGB encode
  let lo = c * 12.92;
  let hi = 1.055 * pow(max(c, vec3<f32>(1e-6)), vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
  c = select(hi, lo, c <= vec3<f32>(0.0031308));
  // film grain (strongest in the mid-tones) + dither
  let n = rand2(frag.xy, 77u).x - 0.5;
  let gr = (rand2(frag.xy, 191u).x + rand2(frag.xy, 313u).x - 1.0) * u.ex[19].z * 0.16 * (1.0 - abs(l - 0.45));
  c += vec3<f32>(n / 255.0 + gr);
  // letterbox bars for a widescreen frame
  var alpha = clamp(s.a, 0.0, 1.0);
  if (u.ex[19].w > 0.0) {
    let frame_aspect = dimsf.x / dimsf.y;
    if (u.ex[19].w > frame_aspect) {
      let bar = 0.5 * (1.0 - frame_aspect / u.ex[19].w);
      if (uv.y < bar || uv.y > 1.0 - bar) { c = vec3<f32>(0.0); alpha = 1.0; }
    }
  }
  return vec4<f32>(c, alpha);
}

// ----------------------------------------------------------------------------
//  compute: probe (distance at camera + ray hit distance)
// ----------------------------------------------------------------------------
@compute @workgroup_size(1)
fn cs_probe() {
  let ro = u.cam_pos.xyz;
  let aspect = u.view.x / u.view.y;
  let tf = u.cam_pos.w;
  let dir = normalize(u.cam_fwd.xyz + u.cam_right.xyz * (u.probe.x * aspect * tf) + u.cam_up.xyz * (u.probe.y * tf));
  let h = march(ro, dir, 160);
  var t = h.t;
  if (!h.hit) { t = -1.0; }
  out_v4[0] = vec4<f32>(scene(ro), t, 0.0, 0.0);
}

// ----------------------------------------------------------------------------
//  compute: field over sparse bricks (10^3 samples each, 1 sample halo)
// ----------------------------------------------------------------------------
fn lin_idx(gid: vec3<u32>) -> u32 { return gid.x + gid.y * u32(u.grid2.z); }

@compute @workgroup_size(64)
fn cs_field(@builtin(global_invocation_id) gid: vec3<u32>) {
  let idx = lin_idx(gid);
  if (idx >= u32(u.grid2.y)) { return; }
  let brick = idx / 1000u;
  let l = idx % 1000u;
  let lx = l % 10u;
  let ly = (l / 10u) % 10u;
  let lz = l / 100u;
  let b = in_buf[brick].xyz;
  let gi = b + vec3<f32>(f32(lx) - 1.0, f32(ly) - 1.0, f32(lz) - 1.0);
  let p = u.grid.xyz + gi * u.grid.w;
  out_f[idx] = field(p);
}

// evaluate field at arbitrary points
@compute @workgroup_size(64)
fn cs_eval(@builtin(global_invocation_id) gid: vec3<u32>) {
  let idx = lin_idx(gid);
  if (idx >= u32(u.grid2.y)) { return; }
  out_f[idx] = field(in_buf[idx].xyz);
}

// refine + material-evaluate points.
// out (4 x vec4 per point): [pos, curvature] [geom normal, ao] [albedo, roughness] [bumped normal, metallic]
@compute @workgroup_size(64)
fn cs_points(@builtin(global_invocation_id) gid: vec3<u32>) {
  let idx = lin_idx(gid);
  if (idx >= u32(u.grid2.y)) { return; }
  var p = in_buf[idx].xyz;
  let h = u.grid.w;
  if (u.grid2.w > 0.5) {
    for (var k = 0; k < 3; k++) {
      let f = field(p);
      let g = calc_grad_field(p, h * 0.35);
      p = p - g * clamp(f, -h, h);
    }
  }
  let n0 = calc_grad_field(p, h * 0.35);
  let _d = scene(p);
  let ao_rad = max(u.shade1.w, h * 4.0);
  let e_curv = max(h * 0.5 * u.ex[10].x, h * 0.25);
  let mo = eval_material(p, n0, 0.0, h * 0.1, e_curv, ao_rad, true, u.ex[13].x > 0.5, true, 0.0);
  out_v4[idx * 4u] = vec4<f32>(p, mo.cur);
  out_v4[idx * 4u + 1u] = vec4<f32>(n0, mo.ao);
  out_v4[idx * 4u + 2u] = vec4<f32>(mo.alb, mo.rough);
  out_v4[idx * 4u + 3u] = vec4<f32>(mo.n, mo.metal);
}
