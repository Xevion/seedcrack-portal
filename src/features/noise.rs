//! The geode's noise: `NormalNoise.create(WorldgenRandom(LegacyRandomSource(seed)), -4, 1.0)`.
//!
//! The overworld noise code in `biome` builds its octaves from a Xoroshiro source; this one is
//! seeded from the legacy LCG, whose positional factory hashes the octave name with
//! `String.hashCode` instead of MD5.

use crate::biome::noise::wrap;
use crate::rng::LegacyRandom;

/// `SimplexNoise.GRADIENT`.
const GRADIENT: [[i32; 3]; 16] = [
    [1, 1, 0],
    [-1, 1, 0],
    [1, -1, 0],
    [-1, -1, 0],
    [1, 0, 1],
    [-1, 0, 1],
    [1, 0, -1],
    [-1, 0, -1],
    [0, 1, 1],
    [0, -1, 1],
    [0, 1, -1],
    [0, -1, -1],
    [1, 1, 0],
    [0, -1, 1],
    [-1, 1, 0],
    [0, -1, -1],
];

fn floor_i32(value: f64) -> i32 {
    let truncated = value as i32;
    if value < f64::from(truncated) {
        truncated - 1
    } else {
        truncated
    }
}

fn lerp(t: f64, a: f64, b: f64) -> f64 {
    a + t * (b - a)
}

fn smoothstep(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// `String.hashCode` of an ASCII name.
fn java_hash(name: &str) -> i32 {
    name.bytes().fold(0_i32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(i32::from(byte))
    })
}

#[derive(Debug, Clone)]
struct ImprovedNoise {
    permutation: [u8; 256],
    xo: f64,
    yo: f64,
    zo: f64,
}

impl ImprovedNoise {
    fn new(random: &mut LegacyRandom) -> Self {
        let xo = random.next_double() * 256.0;
        let yo = random.next_double() * 256.0;
        let zo = random.next_double() * 256.0;
        let mut permutation: [u8; 256] = std::array::from_fn(|i| i as u8);
        for i in 0..256 {
            let pick = random.next_int_bounded(256 - i as i32) as usize;
            permutation.swap(i, i + pick);
        }
        Self {
            permutation,
            xo,
            yo,
            zo,
        }
    }

    fn perm(&self, index: i32) -> i32 {
        i32::from(self.permutation[(index & 0xFF) as usize])
    }

    fn grad(hash: i32, x: f64, y: f64, z: f64) -> f64 {
        let g = &GRADIENT[(hash & 15) as usize];
        f64::from(g[0]) * x + f64::from(g[1]) * y + f64::from(g[2]) * z
    }

    fn noise(&self, x: f64, y: f64, z: f64) -> f64 {
        let (x, y, z) = (x + self.xo, y + self.yo, z + self.zo);
        let (xi, yi, zi) = (floor_i32(x), floor_i32(y), floor_i32(z));
        let (xf, yf, zf) = (x - f64::from(xi), y - f64::from(yi), z - f64::from(zi));
        let a = self.perm(xi);
        let b = self.perm(xi + 1);
        let aa = self.perm(a + yi);
        let ab = self.perm(a + yi + 1);
        let ba = self.perm(b + yi);
        let bb = self.perm(b + yi + 1);
        let c000 = Self::grad(self.perm(aa + zi), xf, yf, zf);
        let c100 = Self::grad(self.perm(ba + zi), xf - 1.0, yf, zf);
        let c010 = Self::grad(self.perm(ab + zi), xf, yf - 1.0, zf);
        let c110 = Self::grad(self.perm(bb + zi), xf - 1.0, yf - 1.0, zf);
        let c001 = Self::grad(self.perm(aa + zi + 1), xf, yf, zf - 1.0);
        let c101 = Self::grad(self.perm(ba + zi + 1), xf - 1.0, yf, zf - 1.0);
        let c011 = Self::grad(self.perm(ab + zi + 1), xf, yf - 1.0, zf - 1.0);
        let c111 = Self::grad(self.perm(bb + zi + 1), xf - 1.0, yf - 1.0, zf - 1.0);
        let (sx, sy, sz) = (smoothstep(xf), smoothstep(yf), smoothstep(zf));
        let lerp2 = |a: f64, b: f64, c: f64, d: f64| lerp(sy, lerp(sx, a, b), lerp(sx, c, d));
        lerp(
            sz,
            lerp2(c000, c100, c010, c110),
            lerp2(c001, c101, c011, c111),
        )
    }
}

/// A single-octave `NormalNoise` whose octaves come from a legacy random source.
#[derive(Debug, Clone)]
pub struct LegacyNormalNoise {
    first: ImprovedNoise,
    second: ImprovedNoise,
    input_factor: f64,
    value_factor: f64,
}

/// The second stack is sampled at this multiple of the first.
const SECOND_STACK_SCALE: f64 = 1.0181268882175227;

impl LegacyNormalNoise {
    /// `NormalNoise.create(new WorldgenRandom(new LegacyRandomSource(seed)), first_octave, 1.0)`.
    pub fn single_octave(seed: i64, first_octave: i32) -> Self {
        let mut random = LegacyRandom::new(seed);
        let name = format!("octave_{first_octave}");
        let octave = |random: &mut LegacyRandom| {
            let factory_seed = random.next_long();
            let mut octave_random = LegacyRandom::new(i64::from(java_hash(&name)) ^ factory_seed);
            ImprovedNoise::new(&mut octave_random)
        };
        let first = octave(&mut random);
        let second = octave(&mut random);
        // expectedDeviation(0) = 0.1 * (1 + 1 / 1)
        let value_factor = 0.16666666666666666 / 0.2;
        Self {
            first,
            second,
            input_factor: 2.0_f64.powi(first_octave),
            value_factor,
        }
    }

    pub fn value(&self, x: f64, y: f64, z: f64) -> f64 {
        let f = self.input_factor;
        let first = self.first.noise(wrap(x * f), wrap(y * f), wrap(z * f));
        let (x, y, z) = (
            x * SECOND_STACK_SCALE,
            y * SECOND_STACK_SCALE,
            z * SECOND_STACK_SCALE,
        );
        let second = self.second.noise(wrap(x * f), wrap(y * f), wrap(z * f));
        (first + second) * self.value_factor
    }
}
