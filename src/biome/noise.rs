//! `ImprovedNoise`, `PerlinNoise` and `NormalNoise` as 1.21.11 builds them from a Xoroshiro source.

use super::random::XoroshiroRandom;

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

/// The second stack of a `NormalNoise` is sampled at this multiple of the first.
const SECOND_STACK_SCALE: f64 = 1.018_126_888_217_522_7;

/// Noise parameters as the `worldgen/noise` JSON spells them.
#[derive(Debug, Clone, PartialEq)]
pub struct NoiseParameters {
    pub first_octave: i32,
    pub amplitudes: Vec<f64>,
}

#[inline]
fn floor_i32(value: f64) -> i32 {
    let truncated = value as i32;
    if value < f64::from(truncated) {
        truncated - 1
    } else {
        truncated
    }
}

#[inline]
fn floor_i64(value: f64) -> i64 {
    let truncated = value as i64;
    if value < truncated as f64 {
        truncated - 1
    } else {
        truncated
    }
}

#[inline]
fn lerp(t: f64, a: f64, b: f64) -> f64 {
    a + t * (b - a)
}

#[inline]
fn smoothstep(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// `PerlinNoise.wrap`: keeps coordinates small enough to stay precise.
#[inline]
fn wrap(value: f64) -> f64 {
    value - floor_i64(value / 3.3554432E7 + 0.5) as f64 * 3.3554432E7
}

#[derive(Debug, Clone)]
struct ImprovedNoise {
    permutation: [u8; 256],
    xo: f64,
    yo: f64,
    zo: f64,
}

impl ImprovedNoise {
    fn new(random: &mut XoroshiroRandom) -> Self {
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

    #[inline]
    fn perm(&self, index: i32) -> i32 {
        i32::from(self.permutation[(index & 0xFF) as usize])
    }

    #[inline]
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

#[derive(Debug, Clone)]
struct Octave {
    noise: ImprovedNoise,
    amplitude: f64,
    input_factor: f64,
    value_factor: f64,
}

#[derive(Debug, Clone)]
struct PerlinNoise {
    octaves: Vec<Octave>,
}

impl PerlinNoise {
    fn create(random: &mut XoroshiroRandom, first_octave: i32, amplitudes: &[f64]) -> Self {
        let factory = random.fork_positional();
        let count = amplitudes.len() as i32;
        let mut input_factor = 2.0_f64.powi(first_octave);
        let mut value_factor = 2.0_f64.powi(count - 1) / (2.0_f64.powi(count) - 1.0);
        let mut octaves = Vec::new();
        for (slot, &amplitude) in amplitudes.iter().enumerate() {
            if amplitude != 0.0 {
                let name = format!("octave_{}", first_octave + slot as i32);
                octaves.push(Octave {
                    noise: ImprovedNoise::new(&mut factory.from_hash_of(&name)),
                    amplitude,
                    input_factor,
                    value_factor,
                });
            }
            input_factor *= 2.0;
            value_factor /= 2.0;
        }
        Self { octaves }
    }

    fn value(&self, x: f64, y: f64, z: f64) -> f64 {
        let mut total = 0.0;
        for octave in &self.octaves {
            let sampled = octave.noise.noise(
                wrap(x * octave.input_factor),
                wrap(y * octave.input_factor),
                wrap(z * octave.input_factor),
            );
            total += octave.amplitude * sampled * octave.value_factor;
        }
        total
    }
}

/// `NormalNoise`: two Perlin stacks, the second sampled at an irrational multiple.
#[derive(Debug, Clone)]
pub struct NormalNoise {
    first: PerlinNoise,
    second: PerlinNoise,
    value_factor: f64,
}

impl NormalNoise {
    pub fn create(random: &mut XoroshiroRandom, parameters: &NoiseParameters) -> Self {
        let first = PerlinNoise::create(random, parameters.first_octave, &parameters.amplitudes);
        let second = PerlinNoise::create(random, parameters.first_octave, &parameters.amplitudes);

        let mut lowest = i32::MAX;
        let mut highest = i32::MIN;
        for (index, &amplitude) in parameters.amplitudes.iter().enumerate() {
            if amplitude != 0.0 {
                lowest = lowest.min(index as i32);
                highest = highest.max(index as i32);
            }
        }
        let span = highest.wrapping_sub(lowest);
        let expected_deviation = 0.1 * (1.0 + 1.0 / f64::from(span.wrapping_add(1)));
        Self {
            first,
            second,
            value_factor: 0.166_666_666_666_666_66 / expected_deviation,
        }
    }

    pub fn value(&self, x: f64, y: f64, z: f64) -> f64 {
        (self.first.value(x, y, z)
            + self.second.value(
                x * SECOND_STACK_SCALE,
                y * SECOND_STACK_SCALE,
                z * SECOND_STACK_SCALE,
            ))
            * self.value_factor
    }
}

#[cfg(test)]
mod tests {
    use assert2::check;

    use super::*;

    /// Values of the real `NormalNoise` built from `XoroshiroRandomSource(42)`.
    #[test]
    fn normal_noise_matches_the_jar() {
        let noise = NormalNoise::create(
            &mut XoroshiroRandom::new(42),
            &NoiseParameters {
                first_octave: -7,
                amplitudes: vec![1.0, 1.0],
            },
        );
        let sampled: Vec<f64> = (0..4)
            .map(|i| {
                let i = f64::from(i);
                noise.value(i * 0.7 - 30.0, i * 0.31 - 12.0, i * 1.3 - 50.0)
            })
            .collect();
        check!(
            sampled
                == [
                    -0.082_120_500_144_421_02,
                    -0.079_005_579_260_829_92,
                    -0.076_436_719_664_314_7,
                    -0.074_456_326_702_072_7,
                ]
        );
    }
}
