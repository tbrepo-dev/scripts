//! Low-discrepancy random numbers: padded 2D Sobol' points with Owen scrambling (PBRT 4th ed. 8.7; Burley 2020).

pub fn hash(mut h: u64) -> u32 {
    h = (h ^ (h >> 31)).wrapping_mul(0x7fb5d329728ea185);
    h = (h ^ (h >> 27)).wrapping_mul(0x81dadef4bc2dd44d);
    (h ^ (h >> 33)) as u32
}
fn owen(x: u32, seed: u32) -> u32 {
    let mut v = x.reverse_bits();
    v = v.wrapping_add(seed);
    v ^= v.wrapping_mul(0x6c50b47c);
    v ^= v.wrapping_mul(0xb82f1e52);
    v ^= v.wrapping_mul(0xc7afe638);
    v ^= v.wrapping_mul(0x8d22f6e6);
    v.reverse_bits()
}
fn sobol1(mut i: u32) -> u32 {
    let (mut r, mut v) = (0u32, 1u32 << 31);
    while i != 0 {
        if i & 1 != 0 { r ^= v; }
        i >>= 1;
        v ^= v >> 1;
    }
    r
}
const ONE: f64 = 1.0 / 4294967296.0;

pub struct Sampler {
    key: u64,
    index: u32,
    dim: u32,
}
impl Sampler {
    /// `frame` changes the noise pattern between animation frames
    pub fn new(x: u32, y: u32, frame: u32, index: u32) -> Self {
        Sampler { key: ((hash(((x as u64) << 32) | y as u64) as u64) << 32) ^ ((frame as u64) << 12), index, dim: 0 }
    }
    /// every bounce starts at a fixed dimension, so the same decision always uses the same, well spread numbers
    pub fn bounce(&mut self, b: u32) { self.dim = 8 + b * 40; }
    pub fn two(&mut self) -> (f64, f64) {
        self.dim += 1;
        let s = hash(self.key ^ (self.dim as u64).wrapping_mul(0x9E3779B97F4A7C15));
        // shuffling the index decorrelates the dimension pairs and keeps every power-of-two block well spread
        let i = owen(self.index, s);
        let a = owen(i.reverse_bits(), hash(s as u64 ^ 0xa511e9b3));
        let b = owen(sobol1(i), hash(s as u64 ^ 0x63d83595));
        (a as f64 * ONE, b as f64 * ONE)
    }
    pub fn one(&mut self) -> f64 { self.two().0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn well_spread() {
        // 64 points must fall one per cell on an 8 x 8 grid, in every dimension pair
        for d in 0..20 {
            let mut hit = [0; 64];
            for i in 0..64 {
                let mut s = Sampler::new(3, 7, 0, i);
                for _ in 0..d { s.two(); }
                let (a, b) = s.two();
                assert!(a < 1.0 && b < 1.0);
                hit[(a * 8.0) as usize * 8 + (b * 8.0) as usize] += 1;
            }
            assert!(hit.iter().all(|&h| h == 1), "dimension {d}: {hit:?}");
        }
    }
}
