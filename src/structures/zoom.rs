//! `BiomeManager.getBiome`: the fuzzy block-position biome lookup over noise biomes.

use std::collections::HashMap;

use crate::biome::LastResult;
use crate::biome::climate::TargetPoint;
use crate::biome::{ClimateSampler, OverworldBiomes};

/// The overworld's lowest and highest quart row (blocks -64 to 319).
const MIN_QUART_Y: i32 = -16;
const MAX_QUART_Y: i32 = 79;
const MAX_CACHED_CHUNKS: usize = 64;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

/// SHA-256 of one 8-byte message laid out like Guava's `hashLong`, which is little-endian.
fn sha256_of_long(value: i64) -> [u8; 32] {
    let mut block = [0_u8; 64];
    block[..8].copy_from_slice(&value.to_le_bytes());
    block[8] = 0x80;
    block[56..].copy_from_slice(&64_u64.to_be_bytes());
    let mut w = [0_u32; 64];
    for (index, word) in block.as_chunks::<4>().0.iter().enumerate() {
        w[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let mut h = H0;
    for i in 0..64 {
        let s1 = h[4].rotate_right(6) ^ h[4].rotate_right(11) ^ h[4].rotate_right(25);
        let ch = (h[4] & h[5]) ^ (!h[4] & h[6]);
        let t1 = h[7]
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[i])
            .wrapping_add(w[i]);
        let s0 = h[0].rotate_right(2) ^ h[0].rotate_right(13) ^ h[0].rotate_right(22);
        let maj = (h[0] & h[1]) ^ (h[0] & h[2]) ^ (h[1] & h[2]);
        let t2 = s0.wrapping_add(maj);
        h = [
            t1.wrapping_add(t2),
            h[0],
            h[1],
            h[2],
            h[3].wrapping_add(t1),
            h[4],
            h[5],
            h[6],
        ];
    }
    let mut out = [0_u8; 32];
    for (index, word) in h.iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.wrapping_add(H0[index]).to_be_bytes());
    }
    out
}

/// `BiomeManager.obfuscateSeed`: the first eight digest bytes as a little-endian long.
pub fn obfuscate_seed(seed: i64) -> i64 {
    let digest = sha256_of_long(seed);
    i64::from_le_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ])
}

/// `LinearCongruentialGenerator.next`.
fn lcg_next(seed: i64, increment: i64) -> i64 {
    seed.wrapping_mul(
        seed.wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407),
    )
    .wrapping_add(increment)
}

fn fiddle(value: i64) -> f64 {
    let d = f64::from((value >> 24).rem_euclid(1024) as i32) / 1024.0;
    (d - 0.5) * 0.9
}

fn fiddled_distance(seed: i64, x: i32, y: i32, z: i32, dx: f64, dy: f64, dz: f64) -> f64 {
    let mut m = lcg_next(seed, i64::from(x));
    m = lcg_next(m, i64::from(y));
    m = lcg_next(m, i64::from(z));
    m = lcg_next(m, i64::from(x));
    m = lcg_next(m, i64::from(y));
    m = lcg_next(m, i64::from(z));
    let g = fiddle(m);
    m = lcg_next(m, seed);
    let h = fiddle(m);
    m = lcg_next(m, seed);
    let n = fiddle(m);
    let (a, b, c) = (dz + n, dy + h, dx + g);
    a * a + b * b + c * c
}

/// The quart a block position's biome lookup settles on, `BiomeManager.getBiome` without the
/// final noise-biome read.
pub fn zoomed_quart(zoom_seed: i64, x: i32, y: i32, z: i32) -> [i32; 3] {
    let (i, j, k) = (x - 2, y - 2, z - 2);
    let (l, m, n) = (i >> 2, j >> 2, k >> 2);
    let d = f64::from(i & 3) / 4.0;
    let e = f64::from(j & 3) / 4.0;
    let f = f64::from(k & 3) / 4.0;
    let mut best = 0;
    let mut best_distance = f64::INFINITY;
    for p in 0..8 {
        let bl = p & 4 == 0;
        let bl2 = p & 2 == 0;
        let bl3 = p & 1 == 0;
        let q = if bl { l } else { l + 1 };
        let r = if bl2 { m } else { m + 1 };
        let s = if bl3 { n } else { n + 1 };
        let h = if bl { d } else { d - 1.0 };
        let t = if bl2 { e } else { e - 1.0 };
        let u = if bl3 { f } else { f - 1.0 };
        let v = fiddled_distance(zoom_seed, q, r, s, h, t, u);
        if best_distance > v {
            best = p;
            best_distance = v;
        }
    }
    [
        if best & 4 == 0 { l } else { l + 1 },
        if best & 2 == 0 { m } else { m + 1 },
        if best & 1 == 0 { n } else { n + 1 },
    ]
}

/// The overworld biome of a quart or block position for one world seed.
#[derive(Debug, Clone)]
pub struct Biomes {
    sampler: ClimateSampler,
    list: &'static OverworldBiomes,
    zoom_seed: i64,
    chunks: HashMap<[i32; 2], Vec<&'static str>>,
}

impl Biomes {
    pub fn new(world_seed: i64, sampler: ClimateSampler, list: &'static OverworldBiomes) -> Self {
        Self {
            sampler,
            list,
            zoom_seed: obfuscate_seed(world_seed),
            chunks: HashMap::new(),
        }
    }

    /// The noise biome at a quart position (`getNoiseBiome`).
    pub fn noise_biome(&mut self, quart_x: i32, quart_y: i32, quart_z: i32) -> &'static str {
        let target: TargetPoint = self.sampler.sample(quart_x, quart_y, quart_z);
        self.list.find(&target, &mut LastResult::default())
    }

    /// The biome the chunk stores at a quart, as `LevelReader.getNoiseBiome` reads it.
    ///
    /// The search tree keeps the leaf of its last lookup and prefers it on ties, so a chunk's
    /// stored biomes depend on the order they were filled in: sections bottom to top, then x, y, z.
    /// Replaying that order from a fresh tree reproduces what the game stored.
    pub fn stored_biome(&mut self, quart_x: i32, quart_y: i32, quart_z: i32) -> &'static str {
        let key = [quart_x >> 2, quart_z >> 2];
        if !self.chunks.contains_key(&key) {
            if self.chunks.len() >= MAX_CACHED_CHUNKS {
                self.chunks.clear();
            }
            let filled = self.fill_chunk(key);
            self.chunks.insert(key, filled);
        }
        let layer = (quart_y.clamp(MIN_QUART_Y, MAX_QUART_Y) - MIN_QUART_Y) as usize;
        let column = (quart_x & 3) * 4 + (quart_z & 3);
        self.chunks[&key][layer * 16 + column as usize]
    }

    fn fill_chunk(&mut self, [chunk_x, chunk_z]: [i32; 2]) -> Vec<&'static str> {
        let mut last = LastResult::default();
        let mut out = vec![""; ((MAX_QUART_Y - MIN_QUART_Y + 1) * 16) as usize];
        for section in MIN_QUART_Y / 4..=MAX_QUART_Y / 4 {
            for x in 0..4 {
                for y in 0..4 {
                    for z in 0..4 {
                        let (qy, qx, qz) = (section * 4 + y, chunk_x * 4 + x, chunk_z * 4 + z);
                        let target = self.sampler.sample(qx, qy, qz);
                        out[((qy - MIN_QUART_Y) * 16 + x * 4 + z) as usize] =
                            self.list.find(&target, &mut last);
                    }
                }
            }
        }
        out
    }

    /// The biome the world reads at a block position (`getBiome`).
    pub fn biome_at(&mut self, x: i32, y: i32, z: i32) -> &'static str {
        let [qx, qy, qz] = zoomed_quart(self.zoom_seed, x, y, z);
        self.stored_biome(qx, qy, qz)
    }
}
