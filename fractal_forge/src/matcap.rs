//! Procedural matcaps (256x256 sRGB RGBA8) + loading a user matcap image.

pub const SIZE: usize = 256;
pub const NAMES: &[&str] = &["Clay", "Chrome", "Studio gold", "Jade", "Red wax", "Cyan rim (Tron)", "Pearl"];

type V3 = [f32; 3];
fn dot(a: V3, b: V3) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn norm(a: V3) -> V3 { let l = dot(a, a).sqrt().max(1e-9); [a[0] / l, a[1] / l, a[2] / l] }
fn sat(x: f32) -> f32 { x.clamp(0.0, 1.0) }
fn mix(a: V3, b: V3, t: f32) -> V3 { [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t] }
fn mul(a: V3, s: f32) -> V3 { [a[0] * s, a[1] * s, a[2] * s] }
fn add(a: V3, b: V3) -> V3 { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] }
fn smooth(a: f32, b: f32, x: f32) -> f32 { let t = sat((x - a) / (b - a)); t * t * (3.0 - 2.0 * t) }

/// studio environment radiance in direction d (y up, z towards viewer)
fn studio(d: V3) -> V3 {
    let mut c = mix([0.05, 0.06, 0.08], [0.55, 0.6, 0.7], smooth(-0.3, 1.0, d[1]));
    if d[1] < 0.0 { c = mul(c, 0.4); }
    for (dir, size, inten, col) in [
        (norm([-0.5, 0.7, 0.6]), 0.35f32, 6.0f32, [1.0, 0.97, 0.92]),
        (norm([0.8, 0.2, 0.3]), 0.3, 2.5, [0.7, 0.85, 1.0]),
        (norm([0.0, 0.3, -0.9]), 0.4, 4.0, [1.0, 0.85, 0.7]),
        (norm([0.0, 1.0, 0.2]), 0.5, 2.0, [1.0, 1.0, 1.0]),
    ] {
        let a = dot(d, dir).clamp(-1.0, 1.0).acos();
        let m = 1.0 - smooth(size * 0.6, size, a);
        c = add(c, mul(col, inten * m));
    }
    c
}

fn shade_pixel(kind: usize, n: V3) -> V3 {
    let v = [0.0, 0.0, 1.0];
    let ndv = sat(dot(n, v));
    let fres = (1.0 - ndv).powi(4);
    let key = norm([-0.5, 0.6, 0.65]);
    let fill = norm([0.7, -0.1, 0.5]);
    let diffuse = |wrap: f32| -> f32 {
        let k = sat((dot(n, key) + wrap) / (1.0 + wrap));
        let f = sat((dot(n, fill) + wrap) / (1.0 + wrap)) * 0.25;
        k + f + 0.12
    };
    let refl = [2.0 * n[2] * n[0], 2.0 * n[2] * n[1], 2.0 * n[2] * n[2] - 1.0];
    let spec = |p: f32| sat(dot(n, norm(add(key, v)))).powf(p);
    match kind {
        0 => add(mul([0.82, 0.74, 0.64], diffuse(0.25)), mul([1.0; 3], 0.04 * spec(20.0))),
        1 => mul(studio(refl), 0.95),
        2 => { let s = studio(refl); mul([s[0] * 1.0, s[1] * 0.78, s[2] * 0.36], 1.05) }
        3 => {
            let base = mul([0.18, 0.62, 0.40], diffuse(0.6));
            add(add(base, mul([0.1, 0.35, 0.2], fres * 2.0)), mul([1.0; 3], 0.5 * spec(60.0)))
        }
        4 => {
            let base = mul([0.75, 0.08, 0.06], diffuse(0.7));
            add(add(base, mul([0.5, 0.1, 0.05], fres * 1.5)), mul([1.0, 0.9, 0.9], 0.7 * spec(80.0)))
        }
        5 => {
            let base = mul([0.01, 0.025, 0.035], 1.0 + 0.5 * diffuse(0.0));
            add(add(base, mul([0.1, 0.9, 1.0], (1.0 - ndv).powf(2.2) * 1.4)), mul([0.6, 1.0, 1.0], 0.5 * spec(120.0)))
        }
        _ => {
            let base = mul([0.9, 0.86, 0.88], diffuse(0.5));
            let hue = [0.5 + 0.5 * (6.28 * (fres * 1.5 + 0.0)).cos(), 0.5 + 0.5 * (6.28 * (fres * 1.5 + 0.33)).cos(), 0.5 + 0.5 * (6.28 * (fres * 1.5 + 0.67)).cos()];
            add(mix(base, hue, sat(fres * 2.2)), mul(studio(refl), 0.12))
        }
    }
}

fn encode(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5) as u8
}

pub fn generate(kind: usize) -> Vec<u8> {
    let mut out = vec![255u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let nx = (x as f32 + 0.5) / (SIZE as f32 * 0.5) - 1.0;
            let ny = 1.0 - (y as f32 + 0.5) / (SIZE as f32 * 0.5);
            let r2 = nx * nx + ny * ny;
            let (nx, ny, nz) = if r2 >= 0.999 {
                let l = r2.sqrt().max(1e-6);
                (nx / l * 0.9995, ny / l * 0.9995, 0.03)
            } else {
                (nx, ny, (1.0 - r2).sqrt())
            };
            let c = shade_pixel(kind, norm([nx, ny, nz]));
            let i = (y * SIZE + x) * 4;
            out[i] = encode(c[0]);
            out[i + 1] = encode(c[1]);
            out[i + 2] = encode(c[2]);
        }
    }
    out
}

pub fn load_file(path: &str) -> Result<Vec<u8>, String> {
    let img = image::open(path).map_err(|e| e.to_string())?.into_rgba8();
    let img = image::imageops::resize(&img, SIZE as u32, SIZE as u32, image::imageops::FilterType::Triangle);
    Ok(img.into_raw())
}
