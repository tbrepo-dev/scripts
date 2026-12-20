//! Scene description: everything needed to render / mesh / animate a fractal.

use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
//  Fractal definitions (UI metadata; maths lives in the WGSL)
// ---------------------------------------------------------------------------

pub struct ParamDef {
    pub name: &'static str,
    pub idx: usize,
    pub min: f32,
    pub max: f32,
    /// bitmask of variants this parameter applies to (bit n => variant n)
    pub variants: u32,
    pub tip: &'static str,
}

pub struct FractalDef {
    pub name: &'static str,
    pub variants: &'static [&'static str],
    pub params: &'static [ParamDef],
    pub max_iters: u32,
}

const ALL: u32 = 0xFFFF;

macro_rules! pd {
    ($n:expr, $i:expr, $lo:expr, $hi:expr, $v:expr, $t:expr) => {
        ParamDef { name: $n, idx: $i, min: $lo, max: $hi, variants: $v, tip: $t }
    };
}

pub const FRACTALS: &[FractalDef] = &[
    FractalDef {
        name: "Mandelbulb",
        variants: &["Classic", "Burning (abs)", "Sideways axis"],
        max_iters: 40,
        params: &[
            pd!("Power", 0, 1.0, 16.0, ALL, "Exponent of the triplex power. 8 = classic bulb"),
            pd!("Bailout", 1, 2.0, 32.0, ALL, "Escape radius"),
            pd!("Julia mix", 2, 0.0, 1.0, ALL, "0 = Mandelbulb, 1 = Juliabulb"),
            pd!("Julia X", 3, -2.0, 2.0, ALL, ""),
            pd!("Julia Y", 4, -2.0, 2.0, ALL, ""),
            pd!("Julia Z", 5, -2.0, 2.0, ALL, ""),
            pd!("Twist", 6, -1.0, 1.0, ALL, "Rotation about Y applied each iteration (radians)"),
        ],
    },
    FractalDef {
        name: "Kleinian",
        variants: &["Maskit limit set", "Box-inversion", "Inverted (coral)"],
        max_iters: 120,
        params: &[
            pd!("Klein R (a)", 0, 0.5, 3.0, 5, "Real part of the Maskit parameter"),
            pd!("Klein I (b)", 1, -1.0, 1.0, 5, "Imaginary part - small values give the classic look"),
            pd!("Z period", 2, 0.05, 4.0, 5, "Repeat period along Z"),
            pd!("Separation curve", 3, 0.0, 2.0, 5, "Strength of the separation-line bend (1 = Jos Leys)"),
            pd!("X period", 12, 0.2, 2.0, 4, "Half-width of the X wrap (1 = classic, 0.8089 = the Blender seahorse)"),
            pd!("Inversion radius^2", 13, 0.05, 4.0, 4, "Sphere the infinite limit set is inverted through: folds it into one bounded coral shell"),
            pd!("Inversion centre Y", 14, -1.0, 3.0, 4, "Where the sphere sits in the limit set (Blender: 1)"),
            pd!("Inversion centre Z", 15, -1.0, 3.0, 4, "(Blender: 1)"),
            pd!("Inversion size", 4, 0.2, 2.0, 2, "Sphere inversion radius squared (1.0 = classic)"),
            pd!("Box X", 5, 0.2, 2.0, 2, "Box fold half-size (0.92436 classic)"),
            pd!("Box Y", 6, 0.2, 2.0, 2, "0.90756 classic"),
            pd!("Box Z", 7, 0.2, 2.0, 2, "0.92436 classic"),
            pd!("Offset X", 8, -1.0, 1.0, 2, "Translation added each iteration"),
            pd!("Offset Y", 9, -1.0, 1.0, 2, ""),
            pd!("Offset Z", 10, -1.0, 1.0, 2, ""),
            pd!("Thickness", 11, 0.0, 0.2, 2, "Thickness of the limit tubes"),
        ],
    },
    FractalDef {
        name: "Apollonian",
        variants: &["Spheres (plane base)", "Lattice (3-plane base)", "Tubes (cylinder base)"],
        max_iters: 24,
        params: &[
            pd!("Shape", 0, 0.9, 1.8, ALL, "Inversion strength; 1.0 is the pure gasket"),
            pd!("Thickness", 1, -0.5, 1.0, ALL, "Offsets the base primitive"),
            pd!("Rot X", 2, -1.0, 1.0, ALL, "Per-iteration rotation (radians)"),
            pd!("Rot Y", 3, -1.0, 1.0, ALL, ""),
            pd!("Rot Z", 4, -1.0, 1.0, ALL, ""),
        ],
    },
    FractalDef {
        name: "Quaternion Julia",
        variants: &["z^2 + c", "z^3 + c"],
        max_iters: 40,
        params: &[
            pd!("c.x", 0, -1.5, 1.5, ALL, "Real part of the Julia constant"),
            pd!("c.y", 1, -1.5, 1.5, ALL, "i"),
            pd!("c.z", 2, -1.5, 1.5, ALL, "j"),
            pd!("c.w", 3, -1.5, 1.5, ALL, "k"),
            pd!("Slice W", 4, -1.5, 1.5, ALL, "Position of the 3D slice through the 4D set"),
            pd!("Bailout", 5, 4.0, 64.0, ALL, ""),
        ],
    },
    FractalDef {
        name: "Sierpinski Tetrahedron",
        variants: &["Tetrahedra", "Spheres", "Octahedra"],
        max_iters: 24,
        params: &[
            pd!("Scale", 0, 1.2, 3.5, ALL, "2.0 = classic"),
            pd!("Offset X", 1, 0.2, 2.0, ALL, ""),
            pd!("Offset Y", 2, 0.2, 2.0, ALL, ""),
            pd!("Offset Z", 3, 0.2, 2.0, ALL, ""),
            pd!("Rot X", 4, -1.0, 1.0, ALL, "Per-iteration rotation (radians)"),
            pd!("Rot Y", 5, -1.0, 1.0, ALL, ""),
            pd!("Rot Z", 6, -1.0, 1.0, ALL, ""),
        ],
    },
    FractalDef {
        name: "Menger Sponge",
        variants: &["Cube", "Sphere"],
        max_iters: 20,
        params: &[
            pd!("Scale", 0, 1.5, 4.0, ALL, "3.0 = classic"),
            pd!("Offset X", 1, 0.2, 2.0, ALL, ""),
            pd!("Offset Y", 2, 0.2, 2.0, ALL, ""),
            pd!("Offset Z", 3, 0.2, 2.0, ALL, ""),
            pd!("Rot X", 4, -1.0, 1.0, ALL, "Per-iteration rotation (radians)"),
            pd!("Rot Y", 5, -1.0, 1.0, ALL, ""),
            pd!("Rot Z", 6, -1.0, 1.0, ALL, ""),
        ],
    },
    FractalDef {
        name: "Mandelbox",
        variants: &["Classic", "Abs fold"],
        max_iters: 32,
        params: &[
            pd!("Scale", 0, -4.0, 4.0, ALL, "Negative values give the 'inside-out' boxes"),
            pd!("Fold limit", 1, 0.2, 2.0, ALL, ""),
            pd!("Min radius", 2, 0.05, 1.5, ALL, ""),
            pd!("Fixed radius", 3, 0.2, 3.0, ALL, ""),
            pd!("Julia mix", 4, 0.0, 1.0, ALL, "Mandelbox -> Juliabox"),
            pd!("Julia X", 5, -2.0, 2.0, ALL, ""),
            pd!("Julia Y", 6, -2.0, 2.0, ALL, ""),
            pd!("Julia Z", 7, -2.0, 2.0, ALL, ""),
            pd!("Rot X", 8, -1.0, 1.0, ALL, "Per-iteration rotation (radians)"),
            pd!("Rot Y", 9, -1.0, 1.0, ALL, ""),
            pd!("Rot Z", 10, -1.0, 1.0, ALL, ""),
        ],
    },
    FractalDef {
        name: "Hybrid Chain",
        variants: &["Point set (tube)", "Escape (bulb)", "Box", "Cylinder"],
        max_iters: 32,
        params: &[
            pd!("Scale", 0, -4.0, 4.0, ALL, "Scale applied after the chain each iteration (Mandelbox style); negative = inside-out"),
            pd!("Julia mix", 1, 0.0, 1.0, ALL, "0 = add the sample point each iteration, 1 = add the Julia constant"),
            pd!("Julia X", 2, -2.0, 2.0, ALL, ""),
            pd!("Julia Y", 3, -2.0, 2.0, ALL, ""),
            pd!("Julia Z", 4, -2.0, 2.0, ALL, ""),
            pd!("Thickness", 5, 0.0, 2.0, ALL, "Radius of the distance shape that is repeated (surface thickness)"),
            pd!("Bailout", 6, 2.0, 64.0, ALL, ""),
        ],
    },
    FractalDef {
        name: "Julia Relief (2D)",
        variants: &["Julia", "Mandelbrot"],
        max_iters: 400,
        params: &[
            pd!("Zoom (log10)", 0, -1.0, 4.0, ALL, "Each +1 = 10x closer. f32 precision runs out around 4-5"),
            pd!("Centre X", 1, -2.0, 2.0, ALL, "Point of the 2D set under the origin"),
            pd!("Centre Y", 2, -2.0, 2.0, ALL, ""),
            pd!("c real", 3, -2.0, 1.0, 1, "Julia constant. Near -0.75 + 0.11i (seahorse valley) gives spirals"),
            pd!("c imag", 4, -1.5, 1.5, 1, ""),
            pd!("Relief radius", 5, 0.0005, 0.1, ALL, "Thickness of the raised set (world units): rounds the beads and arms"),
            pd!("Relief height", 6, 0.1, 4.0, ALL, "Vertical stretch of the rounded profile"),
            pd!("Mound width", 7, 0.0, 0.5, ALL, "0 = off. Smooth terrain that piles up where the set is dense (layered, sculpted look)"),
            pd!("Mound height", 8, 0.0, 0.5, ALL, "Peak height of the mounds"),
            pd!("Funnel depth", 9, -0.3, 0.3, ALL, "0 = off. Terrain that slopes with distance from the set: negative = the space around it sinks away in swirling bands (funnels), positive = the set sits in canyons"),
        ],
    },
    FractalDef {
        name: "Lattice Shell",
        variants: &["Gyroid wall"],
        max_iters: 5,
        params: &[
            pd!("Shell frequency", 0, 0.3, 5.0, ALL, "Size of the big curved walls (higher = tighter)"),
            pd!("Wall thickness", 1, 0.01, 0.4, ALL, ""),
            pd!("Warp", 2, 0.0, 0.6, ALL, "Organic bending of the walls"),
            pd!("Hole size", 3, 0.0, 0.6, ALL, "Hole radius as a fraction of its cell"),
            pd!("Hole levels", 4, 0.0, 5.0, ALL, "How many sizes of holes (iterations also caps this)"),
            pd!("Level ratio", 5, 0.2, 0.7, ALL, "Each hole size relative to the one before"),
            pd!("Lip rounding", 6, 0.0, 2.0, ALL, ""),
            pd!("Shell offset", 7, -1.0, 1.0, ALL, "Slides the wall: opens one side of the structure, closes the other"),
            pd!("Rust patches", 8, 0.0, 1.5, ALL, "Pushes areas down the gradient (use orbit colouring)"),
            pd!("Seed", 9, 0.0, 50.0, ALL, ""),
            pd!("World radius", 10, 1.0, 20.0, ALL, "The structure ends here: sky shows beyond"),
            pd!("Hole cell size", 11, 0.1, 2.0, ALL, "Spacing of the biggest holes"),
        ],
    },
];

// ---------------------------------------------------------------------------
//  Hybrid chain: a list of fold / transform stages run every iteration
// ---------------------------------------------------------------------------
pub const MAX_STAGES: usize = 8;

pub struct StageKind {
    pub name: &'static str,
    /// (label, min, max, default) for a, b, c; empty label = unused
    pub args: [(&'static str, f32, f32, f32); 3],
    pub tip: &'static str,
}
const NA: (&str, f32, f32, f32) = ("", 0.0, 1.0, 0.0);
pub const STAGE_KINDS: &[StageKind] = &[
    StageKind { name: "Box fold", args: [("limit", 0.2, 2.0, 1.0), NA, NA], tip: "Reflect space back into a cube (Mandelbox)" },
    StageKind { name: "Sphere fold", args: [("min radius", 0.05, 1.5, 0.5), ("fixed radius", 0.2, 3.0, 1.0), NA], tip: "Inversion in a sphere (Mandelbox)" },
    StageKind { name: "Abs fold", args: [("offset", -1.0, 1.0, 0.0), NA, NA], tip: "Mirror into one octant, then shift" },
    StageKind { name: "Tetra fold", args: [NA, NA, NA], tip: "Sierpinski tetrahedron symmetry fold" },
    StageKind { name: "Menger fold", args: [NA, NA, NA], tip: "Sort axes (Menger sponge symmetry)" },
    StageKind { name: "Sphere inversion", args: [("radius", 0.2, 2.0, 1.0), ("min radius", 0.0, 1.0, 0.1), NA], tip: "Kleinian inversion; small min radius keeps it stable" },
    StageKind { name: "Bulb power", args: [("power", 1.0, 12.0, 8.0), NA, NA], tip: "Triplex power (Mandelbulb). Use with variant 'Escape (bulb)'" },
    StageKind { name: "Translate", args: [("x", -2.0, 2.0, 0.0), ("y", -2.0, 2.0, 0.0), ("z", -2.0, 2.0, 0.0)], tip: "Shift space" },
    StageKind { name: "Twist (spiral)", args: [("rate", -2.0, 2.0, 0.5), ("phase", -3.14, 3.14, 0.0), NA], tip: "Rotate around Y by an angle that depends on height: spirals" },
    StageKind { name: "Kaleidoscope", args: [("segments", 2.0, 16.0, 6.0), NA, NA], tip: "Fold around Z into a wedge: radial mirror symmetry" },
    StageKind { name: "Repeat (tile)", args: [("period", 0.2, 4.0, 1.0), NA, NA], tip: "Infinite tiling of space" },
    StageKind { name: "Plane fold", args: [("nx", -1.0, 1.0, 1.0), ("ny", -1.0, 1.0, 0.0), ("nz", -1.0, 1.0, 0.0)], tip: "Mirror across a plane through the origin" },
    StageKind { name: "Scale", args: [("factor", -3.0, 3.0, 1.5), NA, NA], tip: "Extra scaling" },
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Stage {
    pub kind: u32,
    pub on: bool,
    pub a: f32,
    pub b: f32,
    pub c: f32,
    /// rotation applied after the stage (degrees)
    pub rot: [f32; 3],
}
impl Default for Stage {
    fn default() -> Self {
        Stage { kind: 0, on: true, a: 1.0, b: 0.0, c: 0.0, rot: [0.0; 3] }
    }
}
impl Stage {
    pub fn new(kind: u32) -> Stage {
        let k = &STAGE_KINDS[(kind as usize).min(STAGE_KINDS.len() - 1)];
        Stage { kind, on: true, a: k.args[0].3, b: k.args[1].3, c: k.args[2].3, rot: [0.0; 3] }
    }
    pub fn with(kind: u32, a: f32, b: f32, c: f32) -> Stage {
        Stage { kind, on: true, a, b, c, rot: [0.0; 3] }
    }
    pub fn rotated(mut self, rot: [f32; 3]) -> Stage {
        self.rot = rot;
        self
    }
}

pub fn default_stages() -> Vec<Stage> {
    vec![Stage::with(0, 1.0, 0.0, 0.0), Stage::with(1, 0.5, 1.0, 0.0)]
}

/// tiny deterministic RNG for the randomizer
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32) / 16777216.0
    }
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
    pub fn chance(&mut self, p: f32) -> bool {
        self.next() < p
    }
    pub fn pick<T: Copy>(&mut self, v: &[T]) -> T {
        v[((self.next() * v.len() as f32) as usize).min(v.len() - 1)]
    }
    pub fn signed(&mut self, lo: f32, hi: f32) -> f32 {
        let v = self.range(lo, hi);
        if self.chance(0.5) { -v } else { v }
    }
}

/// Neutral starting values for a fractal (index = fractal id)
pub fn default_params(f: usize) -> [f32; 16] {
    let mut p = [0.0f32; 16];
    match f {
        0 => {
            p[0] = 8.0;
            p[1] = 6.0;
            p[3] = -0.4;
            p[4] = 0.3;
            p[5] = 0.2;
        }
        1 => {
            p[0] = 1.9;
            p[1] = 0.04;
            p[2] = 1.0;
            p[3] = 1.0;
            p[4] = 1.0;
            p[5] = 0.92436;
            p[6] = 0.90756;
            p[7] = 0.92436;
            p[11] = 0.01;
            // inverted (coral) variant: the Blender seahorse graph
            p[12] = 1.0;
            p[13] = 0.64;
            p[14] = 1.0;
            p[15] = 1.0;
        }
        2 => {
            p[0] = 1.1;
        }
        3 => {
            p[0] = -0.0909;
            p[1] = 0.2727;
            p[2] = 0.6818;
            p[3] = -0.2727;
            p[5] = 16.0;
        }
        4 => {
            p[0] = 2.0;
            p[1] = 1.0;
            p[2] = 1.0;
            p[3] = 1.0;
        }
        5 => {
            p[0] = 3.0;
            p[1] = 1.0;
            p[2] = 1.0;
            p[3] = 1.0;
        }
        8 => {
            p[0] = 0.0;
            p[3] = -0.75;
            p[4] = 0.18;
            p[5] = 0.01;
            p[6] = 1.0;
            p[7] = 0.01;
            p[8] = 0.04;
        }
        9 => {
            p[..12].copy_from_slice(&[1.5, 0.085, 0.16, 0.45, 4.0, 0.42, 1.0, 0.25, 1.0, 3.0, 14.0, 0.62]);
        }
        7 => {
            p[0] = 2.0;
            p[5] = 0.0;
            p[6] = 1.0e3;
        }
        _ => {
            p[0] = 2.0;
            p[1] = 1.0;
            p[2] = 0.5;
            p[3] = 1.0;
            p[5] = 0.5;
            p[6] = 0.3;
            p[7] = 0.2;
        }
    }
    p
}

pub fn default_iters(f: usize) -> u32 {
    [12, 14, 8, 12, 10, 6, 14, 14, 160, 4][f.min(9)]
}

// ---------------------------------------------------------------------------
//  Palettes (cosine gradients, iq style)
// ---------------------------------------------------------------------------
pub struct PaletteDef {
    pub name: &'static str,
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub c: [f32; 3],
    pub d: [f32; 3],
}

pub const PALETTES: &[PaletteDef] = &[
    PaletteDef { name: "Tron Cyan", a: [0.05, 0.45, 0.55], b: [0.05, 0.55, 0.55], c: [1.0, 1.0, 1.0], d: [0.55, 0.60, 0.65] },
    PaletteDef { name: "Ember", a: [0.5, 0.5, 0.5], b: [0.5, 0.5, 0.5], c: [1.0, 0.7, 0.4], d: [0.0, 0.15, 0.20] },
    PaletteDef { name: "Aurora", a: [0.5, 0.5, 0.5], b: [0.5, 0.5, 0.5], c: [1.0, 1.0, 1.0], d: [0.00, 0.33, 0.67] },
    PaletteDef { name: "Gold & Teal", a: [0.5, 0.5, 0.4], b: [0.5, 0.4, 0.4], c: [1.0, 1.0, 0.5], d: [0.8, 0.9, 0.3] },
    PaletteDef { name: "Magma", a: [0.5, 0.2, 0.2], b: [0.5, 0.3, 0.3], c: [1.0, 1.0, 1.0], d: [0.0, 0.1, 0.2] },
    PaletteDef { name: "Ice", a: [0.6, 0.7, 0.8], b: [0.3, 0.3, 0.3], c: [1.0, 1.0, 1.0], d: [0.5, 0.6, 0.7] },
    PaletteDef { name: "Bone", a: [0.7, 0.65, 0.6], b: [0.25, 0.2, 0.15], c: [1.0, 1.0, 1.0], d: [0.0, 0.1, 0.2] },
    PaletteDef { name: "Neon Pink", a: [0.5, 0.3, 0.5], b: [0.5, 0.4, 0.5], c: [1.0, 1.0, 1.0], d: [0.8, 0.0, 0.5] },
    PaletteDef { name: "Coral Bloom", a: [0.55, 0.3, 0.5], b: [0.45, 0.3, 0.3], c: [1.0, 1.0, 1.0], d: [0.0, 0.25, 0.75] },
];

/// Blender seahorse coral coiled into a log-polar vortex, lit from a warm core
fn setup_seahorse_vortex(s: &mut Scene) {
    s.vortex = Vortex { on: true, cells: 12, arms: 1, cell_size: 1.8, offset: [0.0, 1.0, 1.0], cell_rot: [0.0; 3], blend: 0.3, curl: 0.35, core_glow: 2.0, core_col: [1.0, 0.62, 0.32], core_radius: 0.25 };
    s.light.sun_az = 30.0;
    s.light.sun_el = 40.0;
    s.light.sun_intensity *= 0.6;
    // warm core comes from the vortex core glow (a point light down the throat barely registers)
    s.camera.focus = 1.6;
}

/// Moody deep-space look for the curated hybrids: teal shadows, warm highlights, soft glow, depth fog
fn setup_deep_look(s: &mut Scene) {
    s.set_palette(3);
    s.color.scale = 0.25;
    s.color.offset = 0.1;
    s.apply_cinematic(4.0);
    s.tone.exposure = 0.9;
    s.tone.contrast = 1.15;
    s.tone.saturation = 1.0;
}

/// Lattice shell: the walls shadow the sun from each other, so the near surfaces get their own warm key, a cool
/// fill from the other side and a light deeper in that separates the background layer
fn setup_amber_lattice(s: &mut Scene) {
    // many short steps: at the default 600 x 0.8 rays run out among the small holes and leave dark mush
    s.march.max_steps = 1400;
    s.march.step_mult = 0.55;
    amber_lattice_lights(s);
}

fn amber_lattice_lights(s: &mut Scene) {
    let light = |pos, color, intensity, radius| Light { pos, color, intensity, radius, ..Default::default() };
    s.set_look_lights(vec![
        light([0.8, 1.05, 0.15], [1.0, 0.82, 0.55], 3.5, 0.95),
        light([0.2, 0.0, 0.3], [0.55, 0.6, 0.55], 0.7, 1.2),
        light([0.35, 0.2, 0.95], [0.3, 0.7, 0.8], 1.5, 0.7),
        light([3.2, 1.2, 2.6], [1.0, 0.85, 0.55], 12.0, 1.3),
        light([2.8, -0.4, 1.2], [0.35, 0.75, 0.8], 5.0, 0.9),
    ]);
}

/// Curated hybrid seeds: a seed + tweaks reproduces a look found with the randomizer.
pub struct Recipe {
    pub seed: u64,
    pub variant: Option<u32>,
    pub iters: Option<u32>,
    pub params: &'static [(usize, f32)],
    /// camera (position, target) overriding the family default
    pub cam: Option<([f32; 3], [f32; 3])>,
}
/// Curated from a seed sweep (2026-12-15). Index = Preset.recipe.
pub const RECIPES: &[Recipe] = &[
    Recipe { seed: 23, variant: None, iters: None, params: &[], cam: None },
    Recipe { seed: 20, variant: None, iters: None, params: &[], cam: Some(([3.0, 2.2, -4.0], [0.0, 0.0, 0.0])) },
    Recipe { seed: 5, variant: None, iters: None, params: &[], cam: Some(([3.0, 2.2, -4.0], [0.0, 0.0, 0.0])) },
    Recipe { seed: 25, variant: None, iters: None, params: &[], cam: Some(([3.0, 2.2, -4.0], [0.0, 0.0, 0.0])) },
    Recipe { seed: 40, variant: None, iters: None, params: &[], cam: Some(([3.0, 2.2, -4.0], [0.0, 0.0, 0.0])) },
];

// ---------------------------------------------------------------------------
//  Presets
// ---------------------------------------------------------------------------
pub struct Preset {
    /// extra setup run after everything else (vortex, lights...)
    pub extra: Option<fn(&mut Scene)>,
    pub style: i32,
    pub recipe: i32,
    pub name: &'static str,
    pub fractal: usize,
    pub variant: u32,
    pub iters: u32,
    pub params: &'static [(usize, f32)],
    pub cam_pos: [f32; 3],
    pub cam_target: [f32; 3],
    pub palette: usize,
    pub color_scale: f32,
    pub color_offset: f32,
    pub color_mode: u32,
    pub scale: f32,
    pub rot: [f32; 3],
}

pub const PRESETS: &[Preset] = &[
    Preset { extra: None, style: -1, recipe: -1, name: "Mandelbulb - Classic p8", fractal: 0, variant: 0, iters: 12, params: &[], cam_pos: [1.5, 1.1, -2.2], cam_target: [0.0, 0.0, 0.0], palette: 6, color_scale: 1.4, color_offset: 0.1, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Mandelbulb - Power 3", fractal: 0, variant: 0, iters: 12, params: &[(0, 3.0)], cam_pos: [0.0, 0.0, -3.4], cam_target: [0.0, 0.0, 0.0], palette: 1, color_scale: 1.2, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Mandelbulb - Power 12", fractal: 0, variant: 0, iters: 14, params: &[(0, 12.0)], cam_pos: [1.6, 0.9, -2.0], cam_target: [0.0, 0.0, 0.0], palette: 2, color_scale: 1.0, color_offset: 0.3, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Burning Bulb", fractal: 0, variant: 1, iters: 12, params: &[(0, 8.0)], cam_pos: [1.4, 1.3, -2.3], cam_target: [0.0, -0.1, 0.0], palette: 4, color_scale: 1.6, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Juliabulb", fractal: 0, variant: 0, iters: 14, params: &[(0, 8.0), (2, 1.0), (3, -0.5), (4, 0.4), (5, 0.1)], cam_pos: [1.9, 1.0, -1.6], cam_target: [0.0, 0.0, 0.0], palette: 5, color_scale: 1.3, color_offset: 0.2, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Kleinian - Maskit limit set", fractal: 1, variant: 0, iters: 14, params: &[], cam_pos: [0.0, 0.95, -0.9], cam_target: [0.0, 0.5, 1.0], palette: 3, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Pseudo-Kleinian (Knighty)", fractal: 1, variant: 1, iters: 12, params: &[], cam_pos: [0.92, 0.91, -0.6], cam_target: [0.9, 0.82, 1.0], palette: 3, color_scale: 0.7, color_offset: 0.0, color_mode: 1, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Apollonian - Gasket", fractal: 2, variant: 0, iters: 8, params: &[], cam_pos: [2.8, 0.6, 0.3], cam_target: [0.0, 0.0, 0.0], palette: 1, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Apollonian - Lattice", fractal: 2, variant: 1, iters: 8, params: &[(0, 1.05)], cam_pos: [2.8, 0.6, 0.3], cam_target: [0.0, 0.0, 0.0], palette: 7, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Quaternion Julia", fractal: 3, variant: 0, iters: 12, params: &[], cam_pos: [0.9, 1.1, -2.0], cam_target: [0.0, 0.0, 0.0], palette: 2, color_scale: 1.2, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Quaternion Julia - Cubic", fractal: 3, variant: 1, iters: 12, params: &[(0, -0.2), (1, 0.4), (2, 0.1), (3, 0.1)], cam_pos: [0.8, 1.0, -2.0], cam_target: [0.0, 0.0, 0.0], palette: 5, color_scale: 1.0, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Sierpinski Tetrahedron", fractal: 4, variant: 0, iters: 9, params: &[], cam_pos: [3.2, 0.9, 0.6], cam_target: [0.0, 0.0, 0.0], palette: 0, color_scale: 0.9, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Sierpinski - Spheres", fractal: 4, variant: 1, iters: 8, params: &[], cam_pos: [3.2, 0.9, 0.6], cam_target: [0.0, 0.0, 0.0], palette: 4, color_scale: 0.9, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Menger Sponge", fractal: 5, variant: 0, iters: 5, params: &[], cam_pos: [2.1, 1.6, -2.6], cam_target: [0.0, 0.0, 0.0], palette: 3, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Menger - Twisted", fractal: 5, variant: 0, iters: 6, params: &[(4, 0.1), (5, 0.15)], cam_pos: [2.1, 1.6, -2.6], cam_target: [0.0, 0.0, 0.0], palette: 7, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Mandelbox - Scale 2", fractal: 6, variant: 0, iters: 14, params: &[], cam_pos: [9.0, 7.0, -12.0], cam_target: [0.0, 0.0, 0.0], palette: 1, color_scale: 0.4, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Mandelbox - Scale -1.5", fractal: 6, variant: 0, iters: 14, params: &[(0, -1.5)], cam_pos: [3.5, 2.5, -5.0], cam_target: [0.0, 0.0, 0.0], palette: 2, color_scale: 0.4, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Hybrid Chain (editable)", fractal: 7, variant: 0, iters: 14, params: &[], cam_pos: [9.0, 7.0, -12.0], cam_target: [0.0, 0.0, 0.0], palette: 1, color_scale: 0.4, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: 0, recipe: -1, name: "Kleinian - Weathered Cave", fractal: 1, variant: 1, iters: 12, params: &[], cam_pos: [0.62, 0.76, 0.15], cam_target: [0.2, 0.4, 1.0], palette: 6, color_scale: 0.7, color_offset: 0.0, color_mode: 1, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Kleinian - Seahorse coral (Blender)", fractal: 1, variant: 2, iters: 80, params: &[(0, 1.89), (1, 0.1), (2, 0.68), (3, 0.45), (12, 0.8089), (13, 0.64), (14, 1.0), (15, 1.0)], cam_pos: [2.4, 1.6, -1.6], cam_target: [0.0, 1.0, 1.0], palette: 6, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: Some(setup_seahorse_vortex), style: 2, recipe: -1, name: "Kleinian - Seahorse vortex", fractal: 1, variant: 2, iters: 80, params: &[(0, 1.89), (1, 0.1), (2, 0.68), (3, 0.45), (12, 0.8089), (13, 0.64), (14, 1.0), (15, 1.0)], cam_pos: [0.3, 0.2, -2.2], cam_target: [0.0, 0.0, 0.0], palette: 5, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: -1, recipe: -1, name: "Julia Relief - Seahorse spirals", fractal: 8, variant: 0, iters: 160, params: &[], cam_pos: [0.0, 1.1, -1.3], cam_target: [0.0, 0.0, 0.0], palette: 7, color_scale: 1.0, color_offset: 0.0, color_mode: 1, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: 1, recipe: -1, name: "Julia Relief - Coral bloom", fractal: 8, variant: 0, iters: 200, params: &[(0, 0.6), (1, 0.505), (2, -0.086), (9, 0.06)], cam_pos: [0.15, 0.32, -0.9], cam_target: [0.0, -0.05, 0.0], palette: 8, color_scale: 2.0, color_offset: 0.0, color_mode: 1, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: Some(setup_deep_look), style: -1, recipe: 0, name: "Hybrid - Bulb coral (seed 23)", fractal: 7, variant: 0, iters: 14, params: &[], cam_pos: [3.0, 2.2, -4.0], cam_target: [0.0, 0.0, 0.0], palette: 6, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: Some(setup_deep_look), style: -1, recipe: 1, name: "Hybrid - Hollow vault (seed 20)", fractal: 7, variant: 0, iters: 14, params: &[], cam_pos: [3.0, 2.2, -4.0], cam_target: [0.0, 0.0, 0.0], palette: 6, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: Some(setup_deep_look), style: -1, recipe: 2, name: "Hybrid - Fractured slab (seed 5)", fractal: 7, variant: 0, iters: 14, params: &[], cam_pos: [3.0, 2.2, -4.0], cam_target: [0.0, 0.0, 0.0], palette: 6, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: Some(setup_deep_look), style: -1, recipe: 3, name: "Hybrid - Shattered rock (seed 25)", fractal: 7, variant: 0, iters: 14, params: &[], cam_pos: [3.0, 2.2, -4.0], cam_target: [0.0, 0.0, 0.0], palette: 6, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: Some(setup_deep_look), style: -1, recipe: 4, name: "Hybrid - Lattice cube (seed 40)", fractal: 7, variant: 0, iters: 14, params: &[], cam_pos: [3.0, 2.2, -4.0], cam_target: [0.0, 0.0, 0.0], palette: 6, color_scale: 0.8, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: 3, recipe: -1, name: "Midnight rim - Kleinian caverns", fractal: 1, variant: 1, iters: 12, params: &[], cam_pos: [0.62, 0.76, 0.15], cam_target: [0.2, 0.4, 1.0], palette: 5, color_scale: 0.5, color_offset: 0.0, color_mode: 1, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: 3, recipe: 2, name: "Midnight rim - Fractured slab", fractal: 7, variant: 0, iters: 14, params: &[], cam_pos: [3.0, 2.2, -4.0], cam_target: [0.0, 0.0, 0.0], palette: 5, color_scale: 0.5, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: 4, recipe: -1, name: "Ember forge - Kleinian caverns", fractal: 1, variant: 1, iters: 12, params: &[], cam_pos: [0.62, 0.76, 0.15], cam_target: [0.2, 0.4, 1.0], palette: 1, color_scale: 0.6, color_offset: 0.0, color_mode: 1, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: 4, recipe: 1, name: "Ember forge - Hollow vault", fractal: 7, variant: 0, iters: 14, params: &[], cam_pos: [3.0, 2.2, -4.0], cam_target: [0.0, 0.0, 0.0], palette: 1, color_scale: 0.6, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: 5, recipe: 4, name: "HDR glow - Lattice cube", fractal: 7, variant: 0, iters: 14, params: &[], cam_pos: [2.2, 1.6, -3.0], cam_target: [0.0, 0.0, 0.0], palette: 3, color_scale: 0.25, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: None, style: 5, recipe: 1, name: "HDR glow - Hollow vault", fractal: 7, variant: 0, iters: 14, params: &[], cam_pos: [3.0, 2.2, -4.0], cam_target: [0.0, 0.0, 0.0], palette: 3, color_scale: 0.25, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
    Preset { extra: Some(setup_amber_lattice), style: 6, recipe: -1, name: "Lattice Shell - Amber", fractal: 9, variant: 0, iters: 5, params: &[(0, 1.2), (1, 0.11), (3, 0.4), (4, 5.0), (6, 0.45), (11, 0.55)], cam_pos: [0.5, 0.55, 0.5], cam_target: [2.0, 0.3, 1.6], palette: 6, color_scale: 1.0, color_offset: 0.0, color_mode: 0, scale: 1.0, rot: [0.0; 3] },
];

// ---------------------------------------------------------------------------
//  Scene
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum SkyKind {
    Physical,
    Studio,
    Neon,
    Hdri,
    Sunset,
    Overcast,
    Moonlit,
    Nebula,
    Cinema,
}
impl SkyKind {
    pub const ALL: [SkyKind; 9] = [
        SkyKind::Physical,
        SkyKind::Cinema,
        SkyKind::Sunset,
        SkyKind::Overcast,
        SkyKind::Moonlit,
        SkyKind::Nebula,
        SkyKind::Studio,
        SkyKind::Neon,
        SkyKind::Hdri,
    ];
    pub fn name(self) -> &'static str {
        match self {
            SkyKind::Physical => "Physical sky",
            SkyKind::Studio => "Studio softboxes",
            SkyKind::Neon => "Neon grid horizon",
            SkyKind::Hdri => "HDRI file",
            SkyKind::Sunset => "Sunset canyon",
            SkyKind::Overcast => "Overcast soft box",
            SkyKind::Moonlit => "Moonlit night",
            SkyKind::Nebula => "Deep space nebula",
            SkyKind::Cinema => "Cinema (dark, key + rim)",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera {
    pub pos: [f32; 3],
    pub rot: [f32; 4], // quaternion xyzw ; forward is -Z
    pub fov: f32,      // vertical, degrees
    pub focus: f32,
    pub aperture: f32,
}
impl Default for Camera {
    fn default() -> Self {
        let mut c = Camera { pos: [0.0, 0.0, 0.0], rot: [0.0, 0.0, 0.0, 1.0], fov: 60.0, focus: 2.5, aperture: 0.0 };
        c.look_at([1.5, 1.1, -2.2], [0.0, 0.0, 0.0]);
        c
    }
}
impl Camera {
    pub fn quat(&self) -> Quat {
        Quat::from_xyzw(self.rot[0], self.rot[1], self.rot[2], self.rot[3]).normalize()
    }
    pub fn position(&self) -> Vec3 {
        Vec3::from(self.pos)
    }
    pub fn basis(&self) -> (Vec3, Vec3, Vec3) {
        let q = self.quat();
        (q * Vec3::X, q * Vec3::Y, q * Vec3::NEG_Z)
    }
    pub fn look_at(&mut self, pos: [f32; 3], target: [f32; 3]) {
        let p = Vec3::from(pos);
        let f = (Vec3::from(target) - p).normalize_or_zero();
        if f == Vec3::ZERO {
            return;
        }
        let mut r = f.cross(Vec3::Y);
        if r.length_squared() < 1e-8 {
            r = Vec3::X;
        }
        let r = r.normalize();
        let u = r.cross(f);
        let m = Mat3::from_cols(r, u, -f);
        let q = Quat::from_mat3(&m).normalize();
        self.pos = pos;
        self.rot = q.to_array();
        self.focus = (Vec3::from(target) - p).length();
    }
    pub fn rotate_local(&mut self, yaw: f32, pitch: f32, roll: f32) {
        let q = self.quat() * Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch) * Quat::from_rotation_z(roll);
        self.rot = q.normalize().to_array();
    }
    pub fn move_local(&mut self, d: Vec3) {
        let (r, u, f) = self.basis();
        let p = self.position() + r * d.x + u * d.y + f * d.z;
        self.pos = p.to_array();
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct March {
    pub max_steps: u32,
    pub detail: f32,
    pub max_dist: f32,
    pub step_mult: f32,
}
impl Default for March {
    fn default() -> Self {
        // detail 0.12: rays must get within ~1/8 pixel. Looser (0.5) draws a lumpy shell around dust-like
        // fractals that changes with camera distance (the 'crumpled paper' look, pieces popping in and out)
        March { max_steps: 600, detail: 0.12, max_dist: 40.0, step_mult: 0.8 }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Shading {
    pub roughness: f32,
    pub metallic: f32,
    pub spec: f32,
    pub reflect: f32,
    pub reflect_bounce: bool,
    pub ao_strength: f32,
    pub ao_radius: f32,
    /// per-channel AO exponent: >1 on a channel darkens it more inside cavities (1,1.3,2 = warm shadows)
    pub ao_tint: [f32; 3],
    /// multi-bounce AO (light bouncing inside cavities picks up the surface colour)
    pub ao_bounce: bool,
    pub step_ao: f32,
    pub shadows: bool,
    pub shadow_strength: f32,
    pub shadow_softness: f32,
    pub glow: f32,
    pub glow_col: [f32; 3],
    pub glow_falloff: f32,
    pub fog_density: f32,
    pub fog_col: [f32; 3],
    pub fog_use_sky: bool,
    pub fog_mode: u32,
    pub fog_start: f32,
    pub fog_end: f32,
    pub fog_scatter: f32,
    pub fog_sky: bool,
    pub fog_bright: f32,
    /// how blurred the sky is when it tints the haze (env mip level; high = soft gradient, no horizon line)
    pub fog_blur: f32,
    /// minimum roughness of the reflected environment for non-metals (0 = off): removes hard horizon bands on glossy spheres
    pub refl_soft: f32,
    /// normal filtering in PIXELS: the lighting reads the surface over this many pixels, so detail too small to
    /// see stops scattering the light ('crumpled paper') while every visible form stays. 1 = off. Scales with
    /// resolution, so big final renders keep proportionally more detail
    pub form_px: f32,
    /// path traced light bounces (0 = off: fast direct renderer with estimated AO)
    pub gi_bounces: u32,
    /// angular radius of the sun in degrees for path traced shadows (bigger = softer)
    pub sun_soft: f32,
}
pub const FOG_MODES: &[&str] = &["Exponential", "Exponential squared", "Linear (start / end)"];
impl Default for Shading {
    fn default() -> Self {
        Shading {
            roughness: 0.35,
            metallic: 0.0,
            spec: 1.0,
            reflect: 0.5,
            reflect_bounce: false,
            ao_strength: 1.0,
            ao_radius: 0.12,
            ao_tint: [1.0, 1.0, 1.0],
            ao_bounce: false,
            step_ao: 0.8,
            shadows: true,
            shadow_strength: 1.0,
            shadow_softness: 10.0,
            glow: 0.0,
            glow_col: [0.0, 0.8, 1.0],
            glow_falloff: 10.0,
            fog_density: 0.0,
            fog_col: [0.02, 0.05, 0.08],
            fog_use_sky: true,
            fog_mode: 0,
            fog_start: 1.0,
            fog_end: 10.0,
            fog_scatter: 0.0,
            fog_sky: false,
            fog_bright: 1.0,
            fog_blur: 3.0,
            refl_soft: 0.0,
            form_px: 1.0,
            gi_bounces: 0,
            sun_soft: 2.0,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Coloring {
    pub mode: u32,
    pub scale: f32,
    pub offset: f32,
    pub trap_mix: f32,
    pub palette: usize,
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub c: [f32; 3],
    pub d: [f32; 3],
    /// hand-made gradient (replaces the cosine palette when on)
    pub grad_on: bool,
    /// 0 repeat, 1 mirror, 2 clamp
    pub grad_wrap: u32,
    pub stops: Vec<GradStop>,
    /// 'Form exposure' mapping: how much of the fractal's own fine colour detail rides on top of the form colour
    pub detail: f32,
    /// blur the orbit-trap colour over this many pixels: hides the seams/swirls on smooth spheres (0 = off)
    pub blur_px: f32,
}
impl Default for Coloring {
    fn default() -> Self {
        let p = &PALETTES[0];
        Coloring { mode: 0, scale: 1.4, offset: 0.1, trap_mix: 0.0, palette: 0, a: p.a, b: p.b, c: p.c, d: p.d, grad_on: false, grad_wrap: 1, stops: gradient_preset(0), detail: 0.25, blur_px: 0.0 }
    }
}

pub const MAX_STOPS: usize = 8;
pub const GRAD_WRAPS: &[&str] = &["repeat", "mirror", "clamp"];

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct GradStop {
    pub pos: f32,
    pub col: [f32; 3],
}

pub const GRADIENT_PRESETS: &[&str] = &["Coral reference", "Weathered rust", "Sapphire", "Copper & teal", "Bone & ink", "Crimson & jade"];

pub fn gradient_preset(i: usize) -> Vec<GradStop> {
    let mk = |v: &[(f32, [f32; 3])]| v.iter().map(|&(pos, col)| GradStop { pos, col }).collect();
    match i {
        // picked from the purple / coral / gold reference: shadow violet -> violet -> magenta -> coral -> gold -> lavender
        0 => mk(&[(0.0, [0.10, 0.03, 0.18]), (0.22, [0.42, 0.18, 0.58]), (0.45, [0.82, 0.24, 0.48]), (0.65, [0.98, 0.45, 0.32]), (0.82, [1.0, 0.78, 0.45]), (1.0, [0.78, 0.66, 0.90])]),
        1 => mk(&[(0.0, [0.08, 0.05, 0.03]), (0.3, [0.30, 0.15, 0.06]), (0.6, [0.55, 0.45, 0.32]), (1.0, [0.85, 0.82, 0.74])]),
        2 => mk(&[(0.0, [0.02, 0.03, 0.12]), (0.35, [0.10, 0.18, 0.55]), (0.65, [0.35, 0.45, 0.90]), (0.85, [0.75, 0.80, 0.95]), (1.0, [0.95, 0.90, 0.80])]),
        3 => mk(&[(0.0, [0.03, 0.10, 0.10]), (0.3, [0.10, 0.40, 0.38]), (0.6, [0.70, 0.38, 0.15]), (0.85, [0.95, 0.65, 0.35]), (1.0, [1.0, 0.88, 0.65])]),
        4 => mk(&[(0.0, [0.02, 0.02, 0.03]), (0.5, [0.35, 0.33, 0.30]), (1.0, [0.92, 0.88, 0.80])]),
        _ => mk(&[(0.0, [0.03, 0.08, 0.05]), (0.35, [0.08, 0.30, 0.18]), (0.6, [0.55, 0.05, 0.08]), (0.85, [0.90, 0.20, 0.15]), (1.0, [1.0, 0.75, 0.55])]),
    }
}

/// CPU copy of the shader's gradient lookup (for the UI preview)
pub fn eval_gradient(stops: &[GradStop], wrap: u32, t: f32) -> [f32; 3] {
    let mut st: Vec<GradStop> = stops.to_vec();
    st.sort_by(|a, b| a.pos.partial_cmp(&b.pos).unwrap_or(std::cmp::Ordering::Equal));
    if st.is_empty() { return [0.0; 3]; }
    let x = match wrap {
        0 => t.rem_euclid(1.0),
        1 => 1.0 - ((t * 0.5).rem_euclid(1.0) * 2.0 - 1.0).abs(),
        _ => t.clamp(0.0, 1.0),
    };
    if x <= st[0].pos { return st[0].col; }
    for w in st.windows(2) {
        if x <= w[1].pos {
            let f = ((x - w[0].pos) / (w[1].pos - w[0].pos).max(1e-5)).clamp(0.0, 1.0);
            let f = f * f * (3.0 - 2.0 * f);
            return [0, 1, 2].map(|i| w[0].col[i] + (w[1].col[i] - w[0].col[i]) * f);
        }
    }
    st[st.len() - 1].col
}

pub fn eval_cosine(c: &Coloring, t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| (c.a[i] + c.b[i] * (std::f32::consts::TAU * (c.c[i] * t + c.d[i])).cos()).clamp(0.0, 1.0))
}

/// k-means colour extraction from an image: `k` stops sorted dark -> light
pub fn gradient_from_image(path: &std::path::Path, k: usize) -> Result<Vec<GradStop>, String> {
    let img = image::open(path).map_err(|e| e.to_string())?.thumbnail(96, 96).to_rgb8();
    let px: Vec<[f32; 3]> = img.pixels().map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]).collect();
    if px.is_empty() {
        return Err("empty image".into());
    }
    let k = k.clamp(2, MAX_STOPS);
    let lum = |c: &[f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    // seed centres spread across the brightness range
    let mut sorted = px.clone();
    sorted.sort_by(|a, b| lum(a).partial_cmp(&lum(b)).unwrap());
    let mut cen: Vec<[f32; 3]> = (0..k).map(|i| sorted[((i as f32 + 0.5) / k as f32 * sorted.len() as f32) as usize]).collect();
    for _ in 0..12 {
        let mut sum = vec![[0.0f32; 3]; k];
        let mut cnt = vec![0usize; k];
        for p in &px {
            let mut best = 0;
            let mut bd = f32::MAX;
            for (j, c) in cen.iter().enumerate() {
                let d = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
                if d < bd { bd = d; best = j; }
            }
            for ch in 0..3 { sum[best][ch] += p[ch]; }
            cnt[best] += 1;
        }
        for j in 0..k {
            if cnt[j] > 0 {
                for ch in 0..3 { cen[j][ch] = sum[j][ch] / cnt[j] as f32; }
            }
        }
    }
    // averaging a cluster dulls it; the eye picks the vivid members, so re-average the more saturated half
    let sat = |c: &[f32; 3]| { let mx = c[0].max(c[1]).max(c[2]); let mn = c[0].min(c[1]).min(c[2]); if mx > 1e-4 { (mx - mn) / mx } else { 0.0 } };
    let mut members: Vec<Vec<[f32; 3]>> = vec![Vec::new(); k];
    for p in &px {
        let mut best = 0;
        let mut bd = f32::MAX;
        for (j, c) in cen.iter().enumerate() {
            let d = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
            if d < bd { bd = d; best = j; }
        }
        members[best].push(*p);
    }
    for (j, m) in members.iter_mut().enumerate() {
        if m.len() >= 4 {
            m.sort_by(|a, b| sat(b).partial_cmp(&sat(a)).unwrap());
            let half = &m[..m.len() / 2];
            for ch in 0..3 { cen[j][ch] = half.iter().map(|c| c[ch]).sum::<f32>() / half.len() as f32; }
        }
    }
    cen.sort_by(|a, b| lum(a).partial_cmp(&lum(b)).unwrap());
    Ok(cen.iter().enumerate().map(|(i, c)| GradStop { pos: i as f32 / (k - 1) as f32, col: *c }).collect())
}
pub const COLOR_MODES: &[&str] = &[
    "Orbit radius",
    "Orbit trap X",
    "Orbit trap Y",
    "Orbit trap Z",
    "Height (Y)",
    "Distance from origin",
    "Orbit mean",
    "Form exposure (smooth)",
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Lighting {
    pub sky: SkyKind,
    pub sun_az: f32, // degrees
    pub sun_el: f32, // degrees
    pub sun_intensity: f32,
    pub sun_color: [f32; 3],
    pub sun_size: f32, // degrees (angular radius of the visible disc)
    pub turbidity: f32,
    pub ground: f32,
    pub env_intensity: f32,
    pub env_rot: f32, // degrees
    pub show_bg: bool,
    pub transparent_bg: bool,
    pub hdri_path: String,
    pub hdri_clamp: f32,
    pub sun_from_sky: bool,
}
impl Default for Lighting {
    fn default() -> Self {
        Lighting {
            sky: SkyKind::Physical,
            sun_az: 140.0,
            sun_el: 28.0,
            sun_intensity: 3.0,
            sun_color: [1.0, 0.95, 0.85],
            sun_size: 0.8,
            turbidity: 2.0,
            ground: 0.25,
            env_intensity: 1.0,
            env_rot: 0.0,
            show_bg: true,
            transparent_bg: false,
            hdri_path: String::new(),
            hdri_clamp: 50.0,
            sun_from_sky: true,
        }
    }
}
impl Lighting {
    pub fn sun_dir(&self) -> Vec3 {
        let az = self.sun_az.to_radians();
        let el = self.sun_el.to_radians();
        Vec3::new(el.cos() * az.sin(), el.sin(), -el.cos() * az.cos())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Tone {
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub mode: u32,
}
impl Default for Tone {
    fn default() -> Self {
        Tone { exposure: 1.0, contrast: 1.05, saturation: 1.1, mode: 0 }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Post {
    pub bloom: f32,
    pub bloom_radius: f32,
    pub bloom_threshold: f32,
    pub halation: f32,
    pub chroma: f32,
    pub vignette: f32,
    pub vignette_soft: f32,
    pub grain: f32,
    pub letterbox: f32,
    pub warmth: f32,
    pub tint: f32,
    pub shadow_col: [f32; 3],
    pub shadow_amt: f32,
    pub high_col: [f32; 3],
    pub high_amt: f32,
}
impl Default for Post {
    fn default() -> Self {
        Post {
            bloom: 0.0, bloom_radius: 0.06, bloom_threshold: 1.0, halation: 0.0, chroma: 0.0, vignette: 0.0, vignette_soft: 0.6, grain: 0.0,
            letterbox: 0.0, warmth: 0.0, tint: 0.0, shadow_col: [0.25, 0.5, 0.65], shadow_amt: 0.0, high_col: [0.7, 0.55, 0.35], high_amt: 0.0,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Light {
    pub on: bool,
    /// 0 = point, 1 = spot
    pub kind: u32,
    pub pos: [f32; 3],
    /// orientation (quaternion xyzw); a spot shines down its local -Z
    pub rot: [f32; 4],
    pub color: [f32; 3],
    pub intensity: f32,
    /// distance at which the light has fallen to half strength
    pub radius: f32,
    /// full cone angle in degrees (spot)
    pub cone: f32,
    /// 0 = hard edge .. 1 = very soft edge (spot)
    pub soft: f32,
    /// visible glow volume around the light (0 = none)
    pub volume: f32,
    /// glow size as a multiple of the falloff distance
    pub vol_size: f32,
    /// placed by a style / cinematic setup, so the next one replaces it. Lights dropped by hand stay
    pub from_look: bool,
}
impl Default for Light {
    fn default() -> Self {
        Light {
            on: true,
            kind: 0,
            pos: [0.0, 1.0, 0.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            color: [1.0, 0.85, 0.65],
            intensity: 6.0,
            radius: 0.5,
            cone: 50.0,
            soft: 0.4,
            volume: 0.0,
            vol_size: 0.5,
            from_look: false,
        }
    }
}
impl Light {
    pub fn dir(&self) -> Vec3 {
        (Quat::from_xyzw(self.rot[0], self.rot[1], self.rot[2], self.rot[3]).normalize() * Vec3::NEG_Z).normalize()
    }
    pub fn aim(&mut self, dir: Vec3) {
        let q = Quat::from_rotation_arc(Vec3::NEG_Z, dir.normalize_or_zero());
        self.rot = q.to_array();
    }
}
pub const MAX_LIGHTS: usize = 6;
pub const LIGHT_COLORS: &[(&str, [f32; 3])] = &[
    ("Warm", [1.0, 0.72, 0.45]),
    ("Cool", [0.45, 0.7, 1.0]),
    ("Cyan", [0.1, 0.9, 1.0]),
    ("Magenta", [1.0, 0.15, 0.7]),
    ("Orange", [1.0, 0.4, 0.08]),
    ("White", [1.0, 1.0, 1.0]),
];

/// Log-polar spiral wrap around the Z axis: the fractal is tiled into square cells that shrink toward the
/// axis and coil into a spiral (Droste effect). Seamless when the fractal fits its cell or repeats with it.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Vortex {
    pub on: bool,
    /// cells per full turn (each cell is one copy)
    pub cells: u32,
    /// spiral arms: 0 = concentric rings, +-1.. = arms coiling in or out
    pub arms: i32,
    /// cell size in fractal units (2 suits Menger / Apollonian / Mandelbox-like period-2 shapes)
    pub cell_size: f32,
    /// added to the point inside each cell: centres a shape that is not built around the origin
    pub offset: [f32; 3],
    /// rotation of the shape inside its cell (degrees)
    pub cell_rot: [f32; 3],
    /// smooth-blend radius with the 4 neighbouring cells (cell units): fuses pieces into continuous coils. 0 = off (fast)
    pub blend: f32,
    /// twist of the shape along the spiral direction (radians per cell size): pieces curl like tentacles
    pub curl: f32,
    /// warm emissive glow on surfaces near the vortex axis (0 = off)
    pub core_glow: f32,
    pub core_col: [f32; 3],
    /// how far from the axis the glow reaches (object units)
    pub core_radius: f32,
}
impl Default for Vortex {
    fn default() -> Self {
        Vortex { on: false, cells: 12, arms: 1, cell_size: 2.0, offset: [0.0; 3], cell_rot: [0.0; 3], blend: 0.0, curl: 0.0, core_glow: 0.0, core_col: [1.0, 0.75, 0.45], core_radius: 0.15 }
    }
}

pub const STYLE_PRESETS: &[&str] = &["Weathered stone (rust + bone)", "Coral bloom (soft subsurface)", "Sapphire vortex (deep blue, warm core)", "Midnight rim (black body, pale edges, indigo haze)", "Ember forge (dark basalt, hot cavities)", "HDR glow (hot highlights, deep dark)", "Amber lattice (bone, rust, teal depths)", "Clean (reset)"];
/// the neutral style: plain clay, no glow or grade (haze only on the endless Kleinian). Easy to see and quick to draw while finding a view
pub const STYLE_CLEAN: usize = 7;

/// A look saved by the user: everything about surface, colour, haze and grade,
/// plus the sky / sun and the lights that came with the look. Not the shape, camera or hand-placed lights.
#[derive(Clone, Serialize, Deserialize)]
pub struct UserStyle {
    pub name: String,
    pub material: Material,
    pub fresnel: Fresnel,
    pub grunge: Grunge,
    pub texture: TexLayer,
    pub shading: Shading,
    pub color: Coloring,
    pub tone: Tone,
    pub post: Post,
    /// None in styles saved before 0.5.3: those get the default sky
    #[serde(default)]
    pub light: Option<Lighting>,
    #[serde(default)]
    pub lights: Vec<Light>,
}
impl UserStyle {
    pub fn from_scene(name: &str, s: &Scene) -> UserStyle {
        UserStyle {
            name: name.to_string(),
            material: s.material.clone(),
            fresnel: s.fresnel.clone(),
            grunge: s.grunge.clone(),
            texture: s.texture.clone(),
            shading: s.shading.clone(),
            color: s.color.clone(),
            tone: s.tone.clone(),
            post: s.post.clone(),
            light: Some(s.light.clone()),
            lights: s.lights.iter().filter(|l| l.from_look).cloned().collect(),
        }
    }
    pub fn apply(&self, s: &mut Scene) {
        s.reset_look();
        s.material = self.material.clone();
        s.fresnel = self.fresnel.clone();
        s.grunge = self.grunge.clone();
        s.texture = self.texture.clone();
        s.shading = self.shading.clone();
        s.color = self.color.clone();
        s.tone = self.tone.clone();
        s.post = self.post.clone();
        if let Some(l) = &self.light {
            let transparent_bg = s.light.transparent_bg;
            s.light = Lighting { transparent_bg, ..l.clone() };
        }
        s.set_look_lights(self.lights.clone());
    }
}

pub fn load_user_styles(path: &std::path::Path) -> Vec<UserStyle> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_user_styles(path: &std::path::Path, v: &[UserStyle]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let txt = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    // write to a temp file first so a crash mid-write can't wipe the saved styles
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, txt).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub const LOOK_PRESETS: &[&str] = &["Teal & orange", "Neon night", "Golden hour", "Cold moonlight", "Film noir", "Dreamy glow", "Clean (reset)"];

impl Scene {
    /// Put everything a look may touch back to its default, so each look starts from the same clean state and
    /// nothing leaks from the one before. Keeps the shape, camera, hand-placed lights and renderer choices.
    pub fn reset_look(&mut self) {
        self.before_cinematic = None;
        self.material = Material::default();
        self.fresnel = Fresnel::default();
        self.grunge = Grunge::default();
        self.texture = TexLayer::default();
        self.shading = Shading { gi_bounces: self.shading.gi_bounces, sun_soft: self.shading.sun_soft, ..Default::default() };
        self.tone = Tone::default();
        self.post = Post::default();
        self.light = Lighting {
            // the file stays loaded so the HDRI sky is one click away; transparent background is an output setting
            hdri_path: std::mem::take(&mut self.light.hdri_path),
            hdri_clamp: self.light.hdri_clamp,
            transparent_bg: self.light.transparent_bg,
            ..Default::default()
        };
        self.lights.retain(|l| !l.from_look);
        self.color = Coloring::default();
    }

    /// Colour mapping that suits the current shape (taken from its preset), for what a style leaves open
    fn shape_coloring(&mut self, style: i32) {
        let (f, v) = (self.fractal, self.variant);
        let find = |t: &dyn Fn(&Preset) -> bool| PRESETS.iter().find(|p| p.fractal == f && t(p));
        let hit = find(&|p| p.variant == v && p.style == style).or_else(|| find(&|p| p.style == style)).or_else(|| find(&|p| p.variant == v)).or_else(|| find(&|_| true));
        if let Some(p) = hit {
            self.set_palette(p.palette);
            self.color.scale = p.color_scale;
            self.color.offset = p.color_offset;
            self.color.mode = p.color_mode;
        }
    }

    /// Replace the lights of the previous look; lights dropped by hand stay
    fn set_look_lights(&mut self, lights: Vec<Light>) {
        self.lights.retain(|l| !l.from_look);
        let room = MAX_LIGHTS.saturating_sub(self.lights.len());
        self.lights.extend(lights.into_iter().take(room).map(|l| Light { from_look: true, ..l }));
    }

    /// one-click cinematic setup for any fractal: dark stage sky, depth fog scaled to the subject distance,
    /// a warm key and a cool fill light placed relative to the camera, and a graded look
    pub fn apply_cinematic(&mut self, dist: f32) {
        let d = dist.max(1e-5);
        self.light.sky = SkyKind::Cinema;
        self.light.show_bg = true;
        self.light.env_intensity = 1.0;
        self.light.sun_intensity = 2.0;
        self.apply_look(0);
        let sh = &mut self.shading;
        sh.fog_mode = 1;
        sh.fog_density = 0.6 / d;
        sh.fog_use_sky = true;
        sh.fog_bright = 0.8;
        sh.fog_scatter = 0.3;
        let (r, u, f) = self.camera.basis();
        let c = self.camera.position();
        let mk = |p: Vec3, col: [f32; 3], k: f32, rad: f32| Light { pos: p.to_array(), color: col, intensity: k, radius: rad, ..Default::default() };
        self.set_look_lights(vec![
            mk(c + f * d * 0.55 - r * d * 0.35 + u * d * 0.25, [1.0, 0.62, 0.3], 9.0, d * 0.3),
            mk(c + f * d * 0.7 + r * d * 0.4 - u * d * 0.05, [0.3, 0.65, 1.0], 7.0, d * 0.35),
        ]);
    }

    pub fn cinematic_on(&mut self, dist: f32) {
        if self.before_cinematic.is_none() {
            self.before_cinematic = Some(Box::new(BeforeCinematic {
                light: self.light.clone(),
                shading: self.shading.clone(),
                tone: self.tone.clone(),
                post: self.post.clone(),
                lights: self.lights.iter().filter(|l| l.from_look).cloned().collect(),
            }));
        }
        self.apply_cinematic(dist);
    }

    /// Undo `cinematic_on`: puts back only what it replaced, so other edits made since then stay
    pub fn cinematic_off(&mut self) {
        let Some(b) = self.before_cinematic.take() else { return };
        let (l, s) = (&mut self.light, &mut self.shading);
        l.sky = b.light.sky;
        l.show_bg = b.light.show_bg;
        l.env_intensity = b.light.env_intensity;
        l.sun_intensity = b.light.sun_intensity;
        s.fog_mode = b.shading.fog_mode;
        s.fog_density = b.shading.fog_density;
        s.fog_use_sky = b.shading.fog_use_sky;
        s.fog_bright = b.shading.fog_bright;
        s.fog_scatter = b.shading.fog_scatter;
        self.tone = b.tone;
        self.post = b.post;
        self.set_look_lights(b.lights);
    }

    /// two tinted point lights placed relative to the camera (key and fill) for the hybrid fractals
    pub fn tinted_lights(&mut self, key: [f32; 3], fill: [f32; 3], k: f32) {
        if self.fractal != 7 { return; }   // the Kleinians are lit well by the sun alone
        let d = 4.0;
        let (r, u, f) = self.camera.basis();
        let c = self.camera.position();
        let mk = |p: Vec3, col: [f32; 3], i: f32, rad: f32| Light { pos: p.to_array(), color: col, intensity: i, radius: rad, ..Default::default() };
        self.set_look_lights(vec![
            mk(c + f * d * 0.55 - r * d * 0.35 + u * d * 0.25, key, k, d * 0.3),
            mk(c + f * d * 0.7 + r * d * 0.4 - u * d * 0.05, fill, k * 0.7, d * 0.35),
        ]);
    }

    /// one-click cinematic grade: post stack + tone curve (leaves lights / environment alone)
    pub fn apply_look(&mut self, i: usize) {
        let keep_bars = self.post.letterbox;
        self.post = Post::default();
        self.post.letterbox = keep_bars;
        let (p, t) = (&mut self.post, &mut self.tone);
        t.contrast = 1.05;
        t.saturation = 1.1;
        t.mode = 0;
        match i {
            0 => {
                p.bloom = 0.35; p.bloom_radius = 0.05; p.bloom_threshold = 1.0; p.halation = 0.25; p.chroma = 0.25; p.vignette = 0.45; p.grain = 0.25;
                p.warmth = 0.15; p.shadow_col = [0.2, 0.5, 0.6]; p.shadow_amt = 0.5; p.high_col = [0.75, 0.5, 0.3]; p.high_amt = 0.45;
                t.contrast = 1.15; t.saturation = 1.15;
            }
            1 => {
                p.bloom = 0.9; p.bloom_radius = 0.08; p.bloom_threshold = 0.6; p.halation = 0.15; p.chroma = 0.35; p.vignette = 0.6; p.grain = 0.2;
                p.warmth = -0.2; p.shadow_col = [0.35, 0.2, 0.6]; p.shadow_amt = 0.6; p.high_col = [0.3, 0.7, 0.8]; p.high_amt = 0.4;
                t.contrast = 1.2; t.saturation = 1.3;
            }
            2 => {
                p.bloom = 0.4; p.bloom_radius = 0.06; p.bloom_threshold = 0.9; p.halation = 0.45; p.chroma = 0.15; p.vignette = 0.4; p.grain = 0.15;
                p.warmth = 0.45; p.tint = 0.1; p.shadow_col = [0.35, 0.4, 0.6]; p.shadow_amt = 0.3; p.high_col = [0.9, 0.65, 0.35]; p.high_amt = 0.5;
            }
            3 => {
                p.bloom = 0.5; p.bloom_radius = 0.07; p.bloom_threshold = 0.8; p.halation = 0.1; p.chroma = 0.2; p.vignette = 0.55; p.grain = 0.3;
                p.warmth = -0.5; p.shadow_col = [0.2, 0.35, 0.65]; p.shadow_amt = 0.6; p.high_col = [0.5, 0.65, 0.85]; p.high_amt = 0.35;
                t.saturation = 0.85;
            }
            4 => {
                p.bloom = 0.3; p.bloom_radius = 0.05; p.halation = 0.1; p.chroma = 0.1; p.vignette = 0.7; p.vignette_soft = 0.5; p.grain = 0.55;
                t.contrast = 1.35; t.saturation = 0.05;
            }
            5 => {
                p.bloom = 1.3; p.bloom_radius = 0.1; p.bloom_threshold = 0.4; p.halation = 0.6; p.chroma = 0.1; p.vignette = 0.3; p.grain = 0.1; p.warmth = 0.1;
                t.contrast = 0.95; t.saturation = 1.1;
            }
            _ => {}
        }
    }
}

pub const TONE_MODES: &[&str] = &["ACES", "Reinhard", "Filmic", "Clamp"];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Clip {
    pub on: bool,
    pub az: f32,
    pub el: f32,
    pub offset: f32,
}
impl Default for Clip {
    fn default() -> Self {
        Clip { on: false, az: 0.0, el: 0.0, offset: 0.0 }
    }
}
impl Clip {
    pub fn normal(&self) -> Vec3 {
        let a = self.az.to_radians();
        let e = self.el.to_radians();
        Vec3::new(e.cos() * a.sin(), e.sin(), e.cos() * a.cos())
    }
}


pub const TEXTURE_PRESETS: &[&str] = &[
    "None", "Concrete", "Rough concrete / plaster", "Grunge streaks", "Scratched metal", "Brick", "Cobblestone", "Rust",
    "Organic cells", "Veins / coral", "Bark", "Scales", "Psychedelic swirl", "Psychedelic rings", "Tron circuit", "Marble",
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TexLayer {
    pub id: u32,
    pub scale: f32,
    pub mix: f32,
    pub bump: f32,
    pub rough: f32,
    pub contrast: f32,
    pub phase: f32,
    pub keep: f32,
}
impl TexLayer {
    /// sensible tile scale / contrast / bump for each preset (the patterns differ a lot in feature size)
    pub fn apply_preset(&mut self, id: u32) {
        let (scale, contrast, bump, rough) = match id {
            1 => (4.0, 1.5, 0.5, 0.6),
            2 => (3.0, 1.5, 0.6, 0.7),
            3 => (2.5, 1.7, 0.4, 0.5),
            4 => (3.0, 1.4, 0.3, 0.4),
            5 => (1.2, 1.2, 1.2, 0.5),
            6 => (1.5, 1.2, 1.4, 0.5),
            7 => (2.5, 1.5, 0.6, 0.6),
            8 => (2.0, 1.2, 1.0, 0.4),
            9 => (2.0, 1.3, 1.2, 0.3),
            10 => (2.0, 1.3, 1.5, 0.5),
            11 => (2.5, 1.2, 1.0, 0.3),
            12 | 13 => (1.5, 1.0, 0.2, 0.0),
            14 => (2.0, 1.0, 0.3, 0.0),
            15 => (1.2, 1.1, 0.2, 0.2),
            _ => (1.5, 1.0, 0.5, 0.5),
        };
        self.id = id;
        self.scale = scale;
        self.contrast = contrast;
        self.bump = bump;
        self.rough = rough;
        self.mix = 1.0;
        self.keep = 0.0;
    }
}
impl Default for TexLayer {
    fn default() -> Self {
        TexLayer { id: 0, scale: 1.5, mix: 1.0, bump: 0.5, rough: 0.5, contrast: 1.0, phase: 0.0, keep: 0.0 }
    }
}

// ---------------------------------------------------------------------------
//  Material kinds, fresnel, grunge
// ---------------------------------------------------------------------------
pub const MATERIAL_KINDS: &[&str] = &["Standard (PBR)", "Matcap", "Glass"];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Material {
    pub kind: u32,
    pub wrap: f32,
    pub sheen: f32,
    pub sss: f32,
    pub tint: [f32; 3],
    pub tint_amt: f32,
    pub ior: f32,
    pub density: f32,
    pub glass_col: [f32; 3],
    pub matcap: u32,
    pub matcap_path: String,
    pub matcap_tint: f32,
    /// subsurface scattering: strength, colour light picks up inside, how deep it travels (world units),
    /// and how far it bleeds past the shadow edge
    pub scatter: f32,
    pub scatter_col: [f32; 3],
    pub scatter_depth: f32,
    pub scatter_soft: f32,
}
impl Default for Material {
    fn default() -> Self {
        Material {
            kind: 0, wrap: 0.0, sheen: 0.0, sss: 0.0, tint: [1.0; 3], tint_amt: 0.0, ior: 1.5, density: 1.0, glass_col: [0.8, 0.95, 1.0],
            matcap: 0, matcap_path: String::new(), matcap_tint: 0.0,
            scatter: 0.0, scatter_col: [1.0, 0.35, 0.25], scatter_depth: 0.05, scatter_soft: 0.5,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Fresnel {
    pub color: [f32; 3],
    pub amount: f32,
    pub power: f32,
    pub dark: f32,
}
impl Default for Fresnel {
    fn default() -> Self {
        Fresnel { color: [0.1, 0.9, 1.0], amount: 0.0, power: 3.0, dark: 0.0 }
    }
}

pub const GRUNGE_KINDS: &[&str] = &["Fractal noise", "Ridged", "Billow", "Cellular", "Cracks", "Speckle"];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Grunge {
    pub kind: u32,
    pub scale: f32,
    pub contrast: f32,
    pub octaves: u32,
    pub edge: f32,
    pub dirt: f32,
    pub rough: f32,
    pub bump: f32,
    pub curv_px: f32,
    pub edge_gain: f32,
    pub dirt_gain: f32,
    pub albedo_var: f32,
    pub edge_col: [f32; 3],
    pub edge_metal: f32,
    pub dirt_col: [f32; 3],
    pub dirt_rough: f32,
}
impl Default for Grunge {
    fn default() -> Self {
        Grunge {
            kind: 0, scale: 8.0, contrast: 2.5, octaves: 5, edge: 0.0, dirt: 0.0, rough: 0.0, bump: 0.0, curv_px: 9.0,
            edge_gain: 1.5, dirt_gain: 1.5, albedo_var: 0.0, edge_col: [0.75, 0.75, 0.78], edge_metal: 1.0, dirt_col: [0.05, 0.04, 0.03], dirt_rough: 0.95,
        }
    }
}

pub const MATERIAL_PRESETS: &[&str] = &[
    "Clay (matte)", "Satin plastic", "Glossy ceramic", "Rubber", "Chrome", "Brushed gold", "Worn painted metal", "Rough stone",
    "Clear glass", "Tinted glass (cyan)", "Ice", "Jade (soft SSS)", "Pearl", "Neon Tron", "Matcap: Clay", "Matcap: Chrome",
    "Matcap: Studio gold", "Matcap: Jade", "Matcap: Red wax", "Matcap: Cyan rim", "Matcap: Pearl",
];

pub const NOISE_KINDS: &[&str] = &["Gradient fBm", "Ridged", "Billow", "Worley cells", "Gyroid", "Schwarz P", "Voronoi cracks", "Worley F2 (membranes)", "Alligator (scales)", "Creased turbulence", "Value noise", "Curly (warped)", "Sparse pits", "Terraced strata", "Neovius lattice", "Schoen I-WP"];
pub const NOISE_MODES: &[&str] = &["Off", "Displace surface", "Domain warp", "Smooth union", "Intersect (carve)", "Subtract (holes)", "Warp + displace", "Erode (eat into surface)", "Carve (cracks / tunnels)"];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Noise {
    pub kind: u32,
    pub mode: u32,
    pub amp: f32,
    pub freq: f32,
    pub octaves: u32,
    pub lacunarity: f32,
    pub gain: f32,
    pub warp: f32,
    pub threshold: f32,
    pub blend: f32,
    pub color_mix: f32,
    pub offset: [f32; 3],
    pub invert: bool,
    pub contrast: f32,
    pub bias: f32,
}
impl Default for Noise {
    fn default() -> Self {
        Noise { kind: 0, mode: 0, amp: 0.03, freq: 6.0, octaves: 4, lacunarity: 2.0, gain: 0.5, warp: 0.08, threshold: 0.0, blend: 0.05, color_mix: 0.0, offset: [0.0; 3], invert: false, contrast: 1.0, bias: 0.0 }
    }
}
impl Noise {
    /// bound on |grad noise_val| per unit of (frequency-scaled) space; keeps marching safe
    pub fn lipschitz_k(&self) -> f32 {
        let octave_sum = |k: f32| {
            let (mut s, mut n, mut a, mut f) = (0.0, 0.0, 1.0, 1.0);
            for _ in 0..self.octaves.max(1) {
                s += a * f;
                n += a;
                a *= self.gain;
                f *= self.lacunarity;
            }
            k * s / n
        };
        let base = match self.kind {
            0 => octave_sum(2.0),
            1 | 2 => octave_sum(4.0),
            9 => octave_sum(8.0),
            10 => octave_sum(2.5),
            11 => octave_sum(5.0),
            13 => octave_sum(2.0) * 4.0,
            3 => 2.0,
            4 => 1.6,
            6 | 8 | 12 => 12.0,
            7 => 2.5,
            14 | 15 => 2.4,
            _ => 0.6,
        };
        base * self.contrast.max(1.0)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CamKey {
    pub t: f32,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub fov: f32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ParamKey {
    pub t: f32,
    pub vals: Vec<f32>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Animation {
    pub duration: f32,
    pub fps: u32,
    pub cam_keys: Vec<CamKey>,
    pub param_keys: Vec<ParamKey>,
    pub looping: bool,
}
impl Default for Animation {
    fn default() -> Self {
        Animation { duration: 10.0, fps: 24, cam_keys: vec![], param_keys: vec![], looping: true }
    }
}

pub const ANIM_EXTRA: &[&str] = &[
    "Rotate X", "Rotate Y", "Rotate Z", "Object scale", "Sun azimuth", "Sun elevation", "Env rotation",
    "Colour offset", "Colour scale", "Clip offset", "Exposure", "Fog density",
    "Noise amplitude", "Noise frequency", "Noise warp", "Noise offset X", "Noise offset Y", "Noise offset Z",
];
pub const ANIM_LEN: usize = 16 + 18;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Scene {
    pub fractal: usize,
    pub variant: u32,
    pub iterations: u32,
    pub params: [f32; 16],
    pub stages: Vec<Stage>,
    pub rot: [f32; 3],
    pub scale: f32,
    pub march: March,
    pub shading: Shading,
    pub color: Coloring,
    pub light: Lighting,
    pub tone: Tone,
    pub clip: Clip,
    pub vortex: Vortex,
    pub noise: Noise,
    pub material: Material,
    pub texture: TexLayer,
    pub post: Post,
    pub lights: Vec<Light>,
    pub fresnel: Fresnel,
    pub grunge: Grunge,
    pub home: Camera,
    pub camera: Camera,
    pub anim: Animation,
    /// what the cinematic setup replaced; Some = it is on and can be switched off
    pub before_cinematic: Option<Box<BeforeCinematic>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct BeforeCinematic {
    light: Lighting,
    shading: Shading,
    tone: Tone,
    post: Post,
    lights: Vec<Light>,
}

impl Default for Scene {
    fn default() -> Self {
        let mut s = Scene {
            fractal: 0,
            variant: 0,
            iterations: 12,
            params: default_params(0),
            stages: default_stages(),
            rot: [0.0; 3],
            scale: 1.0,
            march: March::default(),
            shading: Shading::default(),
            color: Coloring::default(),
            light: Lighting::default(),
            tone: Tone::default(),
            clip: Clip::default(),
            vortex: Vortex::default(),
            noise: Noise::default(),
            material: Material::default(),
            texture: TexLayer::default(),
            post: Post::default(),
            lights: Vec::new(),
            fresnel: Fresnel::default(),
            grunge: Grunge::default(),
            home: Camera::default(),
            camera: Camera::default(),
            anim: Animation::default(),
            before_cinematic: None,
        };
        s.apply_preset(&PRESETS[0]);
        s
    }
}

impl Scene {
    pub fn apply_preset(&mut self, p: &Preset) {
        self.reset_look();
        self.clip = Clip::default();
        self.camera.aperture = 0.0;
        self.fractal = p.fractal;
        self.variant = p.variant;
        self.iterations = p.iters;
        self.params = default_params(p.fractal);
        for &(i, v) in p.params {
            self.params[i] = v;
        }
        self.rot = p.rot;
        self.stages = default_stages();
        if p.recipe >= 0 {
            self.apply_recipe(p.recipe as usize);
        }
        self.march = March::default();
        self.noise = Noise::default();
        self.texture = TexLayer::default();
        self.scale = p.scale;
        self.set_palette(p.palette);
        self.color.scale = p.color_scale;
        self.color.offset = p.color_offset;
        self.color.mode = p.color_mode;
        // Kleinian distance estimates under-read by varying amounts: a wide AO radius paints swirls on the smooth spheres
        if p.fractal == 1 && p.variant <= 2 && p.style < 0 { self.shading.ao_radius = 0.015; self.shading.refl_soft = 0.5; }
        self.camera.look_at(p.cam_pos, p.cam_target);
        self.camera.fov = 60.0;
        self.home = self.camera.clone();
        if p.style >= 0 {
            self.apply_style(p.style as usize);
        }
        self.vortex = Vortex::default();
        self.lights.clear();
        if let Some(f) = p.extra {
            f(self);
        }
        self.anim.cam_keys.clear();
        self.anim.param_keys.clear();
    }

    /// Replace the hybrid chain (and its globals) with a randomly generated one.
    /// Several families, each tuned so most seeds give something solid and detailed.
    pub fn randomize_hybrid(&mut self, seed: u64) {
        // seed % 5 picks the family, so seeds 0,5,10.. are one family, 1,6,11.. the next
        let mut r = Rng((seed / 5).wrapping_add(1).wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD1B54A32D192ED03);
        for _ in 0..4 { r.next(); }
        self.fractal = 7;
        self.params = default_params(7);
        let mut st: Vec<Stage> = Vec::new();
        let family = (seed % 5) as u32;
        let small = |r: &mut Rng| [r.signed(0.0, 25.0), r.signed(0.0, 25.0), r.signed(0.0, 25.0)];
        match family {
            0 => {
                // Mandelbox flavour
                self.variant = 0;
                self.iterations = 14;
                st.push(Stage::with(0, r.range(0.8, 1.2), 0.0, 0.0));
                st.push(Stage::with(1, r.range(0.2, 0.6), r.range(0.9, 1.4), 0.0));
                if r.chance(0.6) { st.push(Stage::new(2).rotated(small(&mut r))); }
                self.params[0] = r.pick(&[-2.0, -1.8, 2.0, 2.2, 2.5, -2.5]) + r.range(-0.1, 0.1);
                self.params[5] = 0.0;
            }
            1 => {
                // Kali / pseudo-Kleinian: abs fold + inversion + translate, tube DE
                self.variant = 3;
                self.iterations = 12;
                st.push(Stage::with(2, r.range(-0.1, 0.1), 0.0, 0.0));
                st.push(Stage::with(1, r.range(0.05, 0.3), r.range(0.8, 1.2), 0.0).rotated(small(&mut r)));
                st.push(Stage::with(7, r.signed(0.2, 0.6), r.signed(0.1, 0.5), r.signed(0.0, 0.4)));
                self.params[0] = r.range(1.0, 1.3);
                self.params[5] = r.range(0.01, 0.08);
            }
            2 => {
                // KIFS: menger / tetra fold + scale about an offset, box DE
                self.variant = 2;
                self.iterations = 10;
                st.push(Stage::new(if r.chance(0.5) { 4 } else { 3 }));
                st.push(Stage::with(7, -r.range(0.6, 1.2), -r.range(0.6, 1.2), -r.range(0.6, 1.2)).rotated(small(&mut r)));
                self.params[0] = r.range(1.8, 2.6);
                self.params[5] = r.range(0.4, 0.9);
            }
            3 => {
                // bulb hybrid: fold first then a triplex power
                self.variant = 1;
                self.iterations = 10;
                if r.chance(0.7) { st.push(Stage::with(2, 0.0, 0.0, 0.0)); }
                if r.chance(0.5) { st.push(Stage::with(0, r.range(1.0, 1.6), 0.0, 0.0)); }
                st.push(Stage::with(6, r.range(2.5, 9.0), 0.0, 0.0).rotated(small(&mut r)));
                self.params[0] = 1.0;
                self.params[6] = 8.0;
                self.params[5] = 0.0;
            }
            _ => {
                // spiral: twist + inversion + kaleidoscope
                self.variant = 3;
                self.iterations = 12;
                st.push(Stage::with(2, 0.0, 0.0, 0.0));
                st.push(Stage::with(8, r.signed(0.2, 0.9), 0.0, 0.0));
                st.push(Stage::with(1, r.range(0.1, 0.35), r.range(0.9, 1.3), 0.0));
                st.push(Stage::with(7, r.signed(0.25, 0.6), r.signed(0.1, 0.4), r.signed(0.1, 0.4)));
                self.params[0] = r.range(1.0, 1.25);
                self.params[5] = r.range(0.02, 0.08);
            }
        }
        if r.chance(0.35) && st.len() < MAX_STAGES - 1 {
            st.insert(0, Stage::with(9, r.pick(&[3.0, 4.0, 5.0, 6.0, 8.0]), 0.0, 0.0));
        }
        self.stages = st;
        let (pos, tgt): ([f32; 3], [f32; 3]) = match family {
            0 => ([9.0, 7.0, -12.0], [0.0; 3]),
            1 => ([0.3, 0.3, -1.2], [0.0, 0.0, 0.0]),
            2 => ([3.2, 2.2, -4.0], [0.0; 3]),
            3 => ([2.0, 1.5, -3.0], [0.0; 3]),
            _ => ([0.8, 0.6, -1.6], [0.0; 3]),
        };
        self.camera.look_at(pos, tgt);
        self.camera.fov = 60.0;
        self.home = self.camera.clone();
    }

    pub fn apply_recipe(&mut self, i: usize) {
        if let Some(r) = RECIPES.get(i) {
            self.randomize_hybrid(r.seed);
            for &(k, v) in r.params { self.params[k] = v; }
            if let Some(v) = r.variant { self.variant = v; }
            if let Some(n) = r.iters { self.iterations = n; }
            if let Some((pos, tgt)) = r.cam {
                self.camera.look_at(pos, tgt);
                self.camera.fov = 60.0;
                self.home = self.camera.clone();
            }
        }
    }

    pub fn set_palette(&mut self, i: usize) {
        let p = &PALETTES[i.min(PALETTES.len() - 1)];
        self.color.palette = i;
        self.color.a = p.a;
        self.color.b = p.b;
        self.color.c = p.c;
        self.color.d = p.d;
    }

    /// Switch fractal type keeping the look but resetting maths parameters.
    pub fn set_fractal(&mut self, f: usize) {
        self.fractal = f;
        self.variant = 0;
        self.iterations = default_iters(f);
        self.params = default_params(f);
        self.stages = default_stages();
        if let Some(p) = PRESETS.iter().find(|p| p.fractal == f) {
            self.rot = p.rot;
            self.camera.look_at(p.cam_pos, p.cam_target);
            self.camera.fov = 60.0;
            self.home = self.camera.clone();
        }
    }

    /// One-click complete look (material + colour + AO tint + haze + sky + lights + grade).
    /// Always the same result, whatever look was on before.
    pub fn apply_style(&mut self, i: usize) {
        self.reset_look();
        self.shape_coloring(i as i32);
        match i {
            STYLE_CLEAN => {
                // the reset already removed everything else; open up the shadows so interiors can be read
                self.apply_material(0);
                let sh = &mut self.shading;
                sh.gi_bounces = 0;   // path tracing is too slow to fly around in
                sh.shadow_strength = 0.8;
                sh.ao_strength = 1.2;
                if self.fractal == 1 { sh.ao_radius = 0.015; }
                if self.fractal == 1 && self.variant == 1 {
                    // repeats forever: without some haze the far copies bury the near shape in noise
                    sh.fog_mode = 1; sh.fog_density = 0.5; sh.fog_sky = true; sh.fog_use_sky = false; sh.fog_col = [0.42, 0.47, 0.52];
                }
                self.light.env_intensity = 1.1;
                // one clay tone: the orbit colours break up the forms like camouflage
                self.color.grad_on = true;
                self.color.stops = [(0.0, [0.40, 0.38, 0.35]), (1.0, [0.52, 0.50, 0.46])].iter().map(|&(pos, col)| GradStop { pos, col }).collect();
                self.tone.saturation = 1.0;
            }
            6 => {
                // amber lattice: hard warm key, teal shadows, deep cavities, clean (no grain, little haze)
                self.apply_material(0);
                self.color.grad_on = true;
                self.color.grad_wrap = 2;
                self.color.mode = 0;
                self.color.scale = 1.0;
                self.color.offset = 0.0;
                self.color.stops = [(0.0, [0.012, 0.055, 0.06]), (0.22, [0.09, 0.045, 0.02]), (0.46, [0.56, 0.14, 0.015]), (0.72, [0.66, 0.40, 0.10]), (1.0, [0.86, 0.72, 0.44])]
                    .iter().map(|&(pos, col)| GradStop { pos, col }).collect();
                let sh = &mut self.shading;
                sh.roughness = 0.52; sh.metallic = 0.08; sh.spec = 0.7; sh.reflect = 0.12; sh.refl_soft = 0.6;
                sh.ao_strength = 1.25; sh.ao_radius = 0.16; sh.ao_tint = [1.0, 1.25, 1.35]; sh.ao_bounce = false;
                sh.shadows = true; sh.shadow_strength = 0.95; sh.shadow_softness = 14.0;
                sh.fog_mode = 1; sh.fog_density = 0.16; sh.fog_start = 0.0; sh.fog_end = 3.0;
                sh.fog_sky = true; sh.fog_use_sky = false; sh.fog_col = [0.30, 0.23, 0.12]; sh.fog_bright = 1.0;
                self.light.sun_az = 215.0;
                self.light.sun_el = 48.0;
                self.light.sun_intensity = 5.0;
                self.light.sun_color = [1.0, 0.86, 0.62];
                self.light.sun_from_sky = false;
                self.light.env_intensity = 0.8;
                let p = &mut self.post;
                *p = Post::default();
                p.bloom = 0.12; p.bloom_threshold = 1.4; p.vignette = 0.35;
                p.shadow_col = [0.2, 0.5, 0.55]; p.shadow_amt = 0.3; p.high_col = [1.0, 0.78, 0.45]; p.high_amt = 0.25;
                // these lights are placed for the lattice shell; on other shapes the sun does the work
                if self.fractal == 9 { amber_lattice_lights(self); }
                self.tone.exposure = 0.8; self.tone.contrast = 1.08; self.tone.saturation = 0.95;
            }
            0 => {
                // weathered stone / rust: pale worn ridges, rust-brown grime in the cavities, warm shadows
                self.apply_material(7);
                self.set_palette(6);
                self.color.scale = 0.7;
                let g = &mut self.grunge;
                g.edge = 1.4; g.dirt = 1.3; g.curv_px = 12.0; g.rough = 0.45; g.bump = 0.35; g.scale = 9.0; g.albedo_var = 0.5;
                g.edge_gain = 2.2; g.dirt_gain = 2.2;
                g.edge_col = [0.78, 0.74, 0.64]; g.edge_metal = 0.0;
                g.dirt_col = [0.30, 0.15, 0.06]; g.dirt_rough = 0.9;
                let sh = &mut self.shading;
                sh.ao_strength = 1.5; sh.ao_radius = 0.08; sh.ao_tint = [1.0, 1.35, 2.1]; sh.ao_bounce = false;
                sh.roughness = 0.6; sh.spec = 0.6; sh.reflect = 0.15;
                // haze tinted by the (blurred) sky; it covers the sky too, so holes show the same soft haze, never the raw sky / sun
                sh.fog_mode = 1; sh.fog_density = 0.14; sh.fog_start = 0.0; sh.fog_end = 3.0;
                sh.fog_sky = true; sh.fog_use_sky = true; sh.fog_bright = 1.0; sh.fog_blur = 9.0;
                self.apply_look(2);
                self.tone.exposure = 1.25;
                self.tone.saturation = 0.8;
            }
            1 => {
                // coral bloom: soft waxy subsurface, pink / orange / violet bands, purple shadows and haze, warm glow
                self.apply_material(0);
                self.set_palette(8);
                self.color.grad_on = true;
                self.color.grad_wrap = 1;
                self.color.stops = gradient_preset(0);
                // scatter depth must suit the size of the features: Julia relief beads are ~ the relief radius
                let depth = if self.fractal == 8 { (self.params[5] * 1.5).max(0.002) } else { 0.05 };
                let m = &mut self.material;
                m.wrap = 0.3; m.sheen = 0.35;
                m.scatter = 0.0; m.scatter_col = [1.0, 0.42, 0.35]; m.scatter_depth = depth; m.scatter_soft = 0.7;
                let sh = &mut self.shading;
                sh.roughness = 0.45; sh.spec = 0.5; sh.reflect = 0.2; sh.metallic = 0.0;
                sh.ao_strength = 1.0; sh.ao_tint = [1.25, 1.8, 1.0];
                sh.ao_bounce = false;
                sh.ao_radius = 0.03;   // DE-based AO is only trustworthy close to the surface: larger radii blotch Kleinians
                sh.form_px = 1.0;   // no normal filtering: it softens the fine detail; use more samples / resolution instead
                sh.fog_mode = 1; sh.fog_density = 0.25; sh.fog_start = 0.0; sh.fog_end = 3.0;
                sh.fog_sky = true; sh.fog_use_sky = false; sh.fog_col = [0.32, 0.16, 0.38]; sh.fog_bright = 1.0;
                self.apply_look(5);
                let p = &mut self.post;
                p.bloom = 0.35; p.bloom_threshold = 1.0; p.halation = 0.15; p.vignette = 0.45;
                p.shadow_col = [0.45, 0.2, 0.6]; p.shadow_amt = 0.5; p.high_col = [1.0, 0.62, 0.42]; p.high_amt = 0.35;
                self.tone.exposure = 1.4; self.tone.contrast = 1.15; self.tone.saturation = 1.2;
            }
            2 => {
                // sapphire vortex: glossy blue ceramic with pearl highlights, navy depth, warm glow from the core
                self.apply_material(1);
                self.color.grad_on = true;
                self.color.grad_wrap = 1;
                self.color.stops = gradient_preset(2);
                let m = &mut self.material;
                m.scatter = 0.4; m.scatter_col = [0.45, 0.65, 1.0]; m.scatter_depth = 0.03; m.scatter_soft = 0.4;
                let f = &mut self.fresnel;
                f.amount = 0.35; f.power = 3.0; f.color = [0.7, 0.85, 1.0];
                let sh = &mut self.shading;
                sh.roughness = 0.3; sh.spec = 1.2; sh.reflect = 0.45; sh.metallic = 0.0;
                sh.ao_strength = 1.3; sh.ao_tint = [1.8, 1.4, 1.0]; sh.ao_bounce = false;
                sh.ao_radius = 0.03; sh.refl_soft = 0.55;
                sh.fog_mode = 1; sh.fog_density = 0.35; sh.fog_start = 0.0; sh.fog_end = 3.0;
                sh.fog_sky = true; sh.fog_use_sky = false; sh.fog_col = [0.015, 0.03, 0.09]; sh.fog_bright = 1.0;
                self.apply_look(0);
                let p = &mut self.post;
                p.bloom = 0.55; p.bloom_threshold = 0.9; p.halation = 0.3; p.vignette = 0.55;
                p.shadow_col = [0.1, 0.2, 0.55]; p.shadow_amt = 0.5; p.high_col = [1.0, 0.82, 0.6]; p.high_amt = 0.45;
                self.tone.exposure = 1.0; self.tone.contrast = 1.15; self.tone.saturation = 1.15;
            }
            3 => {
                // midnight rim: near-black bodies, every edge lit pale blue-white, indigo haze, strong glow, scope bars
                self.apply_material(0);
                self.set_palette(5);
                self.color.a = [0.025, 0.025, 0.06];
                self.color.b = [0.03, 0.03, 0.08];
                self.color.scale = 0.5;
                let g = &mut self.grunge;
                g.edge = 1.8; g.dirt = 0.0; g.curv_px = 10.0; g.rough = 0.3; g.bump = 0.2; g.scale = 12.0; g.albedo_var = 0.15;
                g.edge_gain = 3.6; g.edge_col = [0.93, 0.95, 1.0]; g.edge_metal = 0.0;
                let f = &mut self.fresnel;
                f.amount = 0.45; f.power = 3.5; f.color = [0.78, 0.82, 1.0]; f.dark = 0.0;
                let sh = &mut self.shading;
                sh.roughness = 0.5; sh.spec = 0.5; sh.reflect = 0.1; sh.metallic = 0.0;
                sh.ao_strength = 1.6; sh.ao_radius = 0.02; sh.ao_tint = [1.0, 1.0, 1.0]; sh.ao_bounce = false;
                sh.fog_mode = 1; sh.fog_density = 0.12; sh.fog_start = 0.0; sh.fog_end = 3.0;
                sh.fog_sky = true; sh.fog_use_sky = false; sh.fog_col = [0.04, 0.035, 0.16]; sh.fog_bright = 0.22;
                self.light.sky = SkyKind::Cinema;
                self.light.env_intensity = 0.3;
                self.light.sun_intensity = 4.0;
                self.light.sun_az = 200.0; self.light.sun_el = 25.0;
                self.tinted_lights([0.75, 0.82, 1.0], [0.35, 0.2, 1.0], 7.0);
                self.apply_look(1);
                let p = &mut self.post;
                p.bloom = 0.9; p.bloom_radius = 0.07; p.bloom_threshold = 0.55; p.halation = 0.1; p.chroma = 0.15; p.vignette = 0.6; p.grain = 0.25; p.letterbox = 2.35;
                p.shadow_col = [0.12, 0.1, 0.45]; p.shadow_amt = 0.6; p.high_col = [0.8, 0.85, 1.0]; p.high_amt = 0.3;
                self.tone.exposure = 1.7; self.tone.contrast = 1.3; self.tone.saturation = 0.8;
            }
            4 => {
                // ember forge: dark basalt with white-hot rims and orange fire in the cavities, smoky red haze
                self.apply_material(7);
                self.set_palette(1);
                self.color.a = [0.05, 0.035, 0.03];
                self.color.b = [0.06, 0.04, 0.03];
                self.color.scale = 0.6;
                let g = &mut self.grunge;
                g.edge = 1.5; g.dirt = 1.6; g.curv_px = 11.0; g.rough = 0.4; g.bump = 0.3; g.scale = 8.0; g.albedo_var = 0.3;
                g.edge_gain = 2.6; g.edge_col = [1.0, 0.72, 0.4]; g.edge_metal = 0.0;
                g.dirt_gain = 3.0; g.dirt_col = [1.0, 0.28, 0.04]; g.dirt_rough = 0.6;
                let sh = &mut self.shading;
                sh.roughness = 0.6; sh.spec = 0.5; sh.reflect = 0.1; sh.metallic = 0.0;
                sh.ao_strength = 1.4; sh.ao_radius = 0.02; sh.ao_tint = [0.8, 1.4, 2.4]; sh.ao_bounce = false;
                sh.fog_mode = 1; sh.fog_density = 0.12; sh.fog_start = 0.0; sh.fog_end = 3.0;
                sh.fog_sky = true; sh.fog_use_sky = false; sh.fog_col = [0.16, 0.04, 0.015]; sh.fog_bright = 0.25;
                self.light.sky = SkyKind::Cinema;
                self.light.env_intensity = 0.2;
                self.light.sun_intensity = 6.0;
                self.light.sun_az = 30.0; self.light.sun_el = 20.0;
                self.tinted_lights([1.0, 0.55, 0.22], [0.9, 0.2, 0.05], 18.0);
                self.apply_look(2);
                let p = &mut self.post;
                p.bloom = 0.8; p.bloom_radius = 0.06; p.bloom_threshold = 0.6; p.halation = 0.7; p.vignette = 0.55; p.grain = 0.25; p.letterbox = 2.0;
                p.shadow_col = [0.25, 0.08, 0.05]; p.shadow_amt = 0.5; p.high_col = [1.0, 0.6, 0.3]; p.high_amt = 0.5;
                self.tone.exposure = 2.0; self.tone.contrast = 1.25; self.tone.saturation = 1.1;
            }
            5 => {
                // HDR glow: deep darks and a few very hot highlights that bloom (made to be rendered as HDR10)
                self.apply_material(1);
                self.set_palette(3);
                self.color.scale = 0.25;
                self.color.offset = 0.1;
                self.apply_cinematic(4.0);
                for l in self.lights.iter_mut().filter(|l| l.from_look) { l.intensity *= 4.0; }
                let sh = &mut self.shading;
                sh.roughness = 0.4; sh.spec = 1.2; sh.reflect = 0.3; sh.ao_strength = 1.4; sh.ao_radius = 0.02; sh.refl_soft = 0.4;
                sh.fog_density *= 0.8;
                self.apply_look(1);
                let p = &mut self.post;
                p.bloom = 1.25; p.bloom_radius = 0.09; p.bloom_threshold = 0.7; p.halation = 0.5; p.chroma = 0.2; p.vignette = 0.5; p.grain = 0.15;
                p.shadow_col = [0.05, 0.3, 0.4]; p.shadow_amt = 0.6; p.high_col = [1.0, 0.7, 0.4]; p.high_amt = 0.5;
                self.tone.exposure = 1.0; self.tone.contrast = 1.3; self.tone.saturation = 1.1;
            }
            _ => {}
        }
    }

    pub fn apply_material(&mut self, i: usize) {
        self.material = Material::default();
        self.fresnel = Fresnel::default();
        self.grunge = Grunge::default();
        let sh = &mut self.shading;
        let (m, f, g) = (&mut self.material, &mut self.fresnel, &mut self.grunge);
        sh.roughness = 0.35;
        sh.metallic = 0.0;
        sh.spec = 1.0;
        sh.reflect = 0.5;
        sh.glow = 0.0;
        match i {
            0 => { sh.roughness = 0.85; sh.spec = 0.3; sh.reflect = 0.1; m.wrap = 0.2; }
            1 => { sh.roughness = 0.35; }
            2 => { sh.roughness = 0.12; sh.spec = 1.4; sh.reflect = 0.7; f.amount = 0.25; f.power = 4.0; f.color = [1.0, 1.0, 1.0]; }
            3 => { sh.roughness = 0.8; sh.spec = 0.35; sh.reflect = 0.15; m.wrap = 0.35; m.sheen = 0.5; }
            4 => { sh.roughness = 0.06; sh.metallic = 1.0; sh.reflect = 1.0; m.tint = [0.95, 0.96, 1.0]; m.tint_amt = 0.9; }
            5 => { sh.roughness = 0.3; sh.metallic = 1.0; sh.reflect = 1.0; m.tint = [1.0, 0.78, 0.34]; m.tint_amt = 1.0; }
            6 => {
                sh.roughness = 0.45; sh.metallic = 0.0; sh.reflect = 0.3;
                g.edge = 1.2; g.dirt = 1.0; g.curv_px = 14.0; g.rough = 0.4; g.bump = 0.25; g.scale = 10.0; g.albedo_var = 0.3; g.edge_gain = 2.5; g.dirt_gain = 2.0;
                g.edge_col = [0.72, 0.72, 0.75]; g.edge_metal = 1.0;
            }
            7 => { sh.roughness = 0.9; sh.spec = 0.2; sh.reflect = 0.05; g.kind = 0; g.scale = 6.0; g.albedo_var = 0.6; g.bump = 0.6; g.dirt = 0.8; g.rough = 0.3; g.octaves = 6; }
            8 => { m.kind = 2; m.ior = 1.5; m.density = 0.3; m.glass_col = [0.9, 1.0, 0.95]; sh.roughness = 0.03; }
            9 => { m.kind = 2; m.ior = 1.5; m.density = 1.6; m.glass_col = [0.15, 0.85, 1.0]; sh.roughness = 0.03; }
            10 => { m.kind = 2; m.ior = 1.31; m.density = 0.7; m.glass_col = [0.7, 0.92, 1.0]; sh.roughness = 0.15; g.bump = 0.2; g.scale = 5.0; }
            11 => { sh.roughness = 0.25; sh.reflect = 0.4; m.sss = 0.9; m.wrap = 0.5; m.tint = [0.25, 0.75, 0.45]; m.tint_amt = 0.7; f.color = [0.3, 1.0, 0.6]; f.amount = 0.3; f.power = 3.0; }
            12 => { sh.roughness = 0.18; sh.reflect = 0.7; m.wrap = 0.4; m.tint = [0.95, 0.92, 0.95]; m.tint_amt = 0.8; f.color = [0.9, 0.6, 1.0]; f.amount = 0.9; f.power = 2.5; }
            13 => {
                sh.roughness = 0.25; sh.metallic = 0.6; sh.reflect = 0.8; m.tint = [0.01, 0.02, 0.03]; m.tint_amt = 0.92;
                f.color = [0.1, 0.9, 1.0]; f.amount = 3.0; f.power = 2.6; f.dark = 0.5; sh.glow = 1.0; sh.glow_col = [0.0, 0.8, 1.0];
            }
            14..=20 => { m.kind = 1; m.matcap = (i - 14) as u32; m.matcap_tint = 0.0; }
            _ => {}
        }
    }

    pub fn rot_matrix_rows(&self) -> [[f32; 3]; 3] {
        // rows of the matrix that maps world -> fractal space (inverse rotation)
        let q = Quat::from_rotation_z(self.rot[2].to_radians())
            * Quat::from_rotation_y(self.rot[1].to_radians())
            * Quat::from_rotation_x(self.rot[0].to_radians());
        let m = Mat3::from_quat(q.inverse());
        let r = m.transpose();
        [r.x_axis.to_array(), r.y_axis.to_array(), r.z_axis.to_array()]
    }

    // ---- animation packing -------------------------------------------------
    pub fn pack_anim(&self) -> Vec<f32> {
        let mut v = Vec::with_capacity(ANIM_LEN);
        v.extend_from_slice(&self.params);
        v.extend_from_slice(&self.rot);
        v.push(self.scale);
        v.push(self.light.sun_az);
        v.push(self.light.sun_el);
        v.push(self.light.env_rot);
        v.push(self.color.offset);
        v.push(self.color.scale);
        v.push(self.clip.offset);
        v.push(self.tone.exposure);
        v.push(self.shading.fog_density);
        v.push(self.noise.amp);
        v.push(self.noise.freq);
        v.push(self.noise.warp);
        v.extend_from_slice(&self.noise.offset);
        v
    }
    pub fn unpack_anim(&mut self, v: &[f32]) {
        if v.len() < 28 {
            return;
        }
        self.params.copy_from_slice(&v[0..16]);
        self.rot = [v[16], v[17], v[18]];
        self.scale = v[19].max(1e-4);
        self.light.sun_az = v[20];
        self.light.sun_el = v[21];
        self.light.env_rot = v[22];
        self.color.offset = v[23];
        self.color.scale = v[24];
        self.clip.offset = v[25];
        self.tone.exposure = v[26];
        self.shading.fog_density = v[27].max(0.0);
        if v.len() >= 34 {
            self.noise.amp = v[28];
            self.noise.freq = v[29].max(1e-4);
            self.noise.warp = v[30];
            self.noise.offset = [v[31], v[32], v[33]];
        }
    }

    /// Apply the animation at time `t` (camera + parameters).
    pub fn apply_animation(&mut self, t: f32) {
        if let Some(c) = self.anim.eval_camera(t) {
            self.camera.pos = [c[0], c[1], c[2]];
            let q = Quat::from_xyzw(c[3], c[4], c[5], c[6]).normalize();
            self.camera.rot = q.to_array();
            self.camera.fov = c[7].clamp(5.0, 170.0);
        }
        if let Some(v) = self.anim.eval_params(t) {
            self.unpack_anim(&v);
        }
    }
}

// ---------------------------------------------------------------------------
//  Keyframe interpolation (Catmull-Rom)
// ---------------------------------------------------------------------------
fn catmull(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1) + (-p0 + p2) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2 + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

fn eval_track(times: &[f32], vals: &[Vec<f32>], t: f32) -> Option<Vec<f32>> {
    let n = times.len();
    if n == 0 {
        return None;
    }
    if n == 1 || t <= times[0] {
        return Some(vals[0].clone());
    }
    if t >= times[n - 1] {
        return Some(vals[n - 1].clone());
    }
    let mut i = 0;
    while i + 1 < n && times[i + 1] <= t {
        i += 1;
    }
    let span = (times[i + 1] - times[i]).max(1e-6);
    let u = ((t - times[i]) / span).clamp(0.0, 1.0);
    let i0 = i.saturating_sub(1);
    let i3 = (i + 2).min(n - 1);
    let len = vals[i].len();
    let mut out = vec![0.0; len];
    for k in 0..len {
        out[k] = catmull(vals[i0][k], vals[i][k], vals[i + 1][k], vals[i3][k], u);
    }
    Some(out)
}

impl Animation {
    pub fn eval_camera(&self, t: f32) -> Option<[f32; 8]> {
        if self.cam_keys.is_empty() {
            return None;
        }
        let mut keys = self.cam_keys.clone();
        keys.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap());
        // make quaternions continuous
        let mut vals: Vec<Vec<f32>> = Vec::new();
        let mut prev: Option<Quat> = None;
        for k in &keys {
            let mut q = Quat::from_xyzw(k.rot[0], k.rot[1], k.rot[2], k.rot[3]).normalize();
            if let Some(p) = prev {
                if p.dot(q) < 0.0 {
                    q = -q;
                }
            }
            prev = Some(q);
            vals.push(vec![k.pos[0], k.pos[1], k.pos[2], q.x, q.y, q.z, q.w, k.fov]);
        }
        let times: Vec<f32> = keys.iter().map(|k| k.t).collect();
        let v = eval_track(&times, &vals, t)?;
        Some([v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7]])
    }

    pub fn eval_params(&self, t: f32) -> Option<Vec<f32>> {
        if self.param_keys.is_empty() {
            return None;
        }
        let mut keys = self.param_keys.clone();
        keys.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap());
        let times: Vec<f32> = keys.iter().map(|k| k.t).collect();
        let vals: Vec<Vec<f32>> = keys.iter().map(|k| k.vals.clone()).collect();
        eval_track(&times, &vals, t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn js(s: &Scene) -> serde_json::Value {
        serde_json::to_value(s).unwrap()
    }

    #[test]
    fn dump_golden() {
        let Ok(path) = std::env::var("FF_GOLDEN") else { return };
        let mut v = Vec::new();
        for p in PRESETS {
            let mut s = Scene::default();
            s.apply_preset(p);
            v.push((p.name.to_string(), js(&s)));
        }
        for i in 0..STYLE_PRESETS.len() {
            let mut s = Scene::default();
            s.apply_style(i);
            v.push((format!("style {i}"), js(&s)));
        }
        std::fs::write(path, serde_json::to_string(&v).unwrap()).unwrap();
    }

    /// a scene with every look-related section changed by hand
    fn messy(mut s: Scene) -> Scene {
        s.apply_material(13);
        s.apply_cinematic(2.0);
        s.texture.apply_preset(5);
        s.shading.form_px = 4.0;
        s.shading.refl_soft = 0.9;
        s.color.blur_px = 3.0;
        s.color.mode = 5;
        s.tone.mode = 2;
        s.light.turbidity = 7.0;
        s.post.letterbox = 2.35;
        s
    }

    #[test]
    fn styles_do_not_inherit() {
        for p in PRESETS {
            for b in 0..STYLE_PRESETS.len() {
                let mut base = Scene::default();
                base.apply_preset(p);
                let mut want = base.clone();
                want.apply_style(b);
                for a in 0..STYLE_PRESETS.len() {
                    let mut s = base.clone();
                    s.apply_style(a);
                    s.apply_style(b);
                    assert_eq!(js(&s), js(&want), "{}: style {a} leaks into {b}", p.name);
                    let mut s = messy(s);
                    s.apply_style(b);
                    assert_eq!(js(&s), js(&want), "{}: hand edits leak into {b}", p.name);
                }
            }
        }
    }

    #[test]
    fn presets_do_not_inherit() {
        for b in PRESETS {
            let mut want = Scene::default();
            want.apply_preset(b);
            for a in PRESETS {
                let mut s = Scene::default();
                s.apply_preset(a);
                let mut s = messy(s);
                s.clip.on = true;
                s.camera.aperture = 0.1;
                s.apply_preset(b);
                assert_eq!(js(&s), js(&want), "{} leaks into {}", a.name, b.name);
            }
        }
    }

    #[test]
    fn cinematic_switches_off_cleanly() {
        for p in PRESETS {
            for i in 0..STYLE_PRESETS.len() {
                let mut before = Scene::default();
                before.apply_preset(p);
                before.apply_style(i);
                let mut s = before.clone();
                s.cinematic_on(2.0);
                s.cinematic_on(3.0);
                s.apply_look(4);
                // the switch must survive saving and loading the scene
                let mut s: Scene = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
                s.cinematic_off();
                assert_eq!(js(&s), js(&before), "{} style {i}", p.name);
            }
        }
    }

    #[test]
    fn user_style_round_trip() {
        let mut src = Scene::default();
        src.apply_preset(&PRESETS[31]);
        src.apply_style(4);
        src.lights.push(Light { intensity: 1.5, ..Default::default() }); // by hand: must not be saved
        let st = UserStyle::from_scene("x", &src);
        let st: UserStyle = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        for a in 0..STYLE_PRESETS.len() {
            let mut s = src.clone();
            s.apply_style(a);
            assert_eq!(s.lights.iter().filter(|l| !l.from_look).count(), 1, "hand-placed light lost");
            st.apply(&mut s);
            let (x, y) = (UserStyle::from_scene("x", &s), UserStyle::from_scene("x", &src));
            assert_eq!(serde_json::to_value(x).unwrap(), serde_json::to_value(y).unwrap());
            assert_eq!(s.lights.len(), src.lights.len());
        }
    }
}
