//! Minecraft seed cracker library
//!
//! Finds world seeds whose End portal has all 12 frames filled with eyes (1 in 10^12 per portal).
//! One stronghold layout is evaluated once and its eye requirement is checked against all 65,536
//! values of the world seed's upper 16 bits; `biome` then confirms where the game really places
//! each candidate stronghold.

pub mod biome;
pub mod carver;
pub mod certify;
pub mod eye_scan;
pub mod features;
pub mod portal_scan;
pub mod rng;
pub mod scan_gpu;
pub mod stronghold;
pub mod stronghold_gen;
pub mod structures;

pub use biome::{ClimateSampler, stronghold_start_chunk, stronghold_start_chunks};
pub use rng::{LegacyRandom, WorldgenRandom, Xoroshiro128PlusPlus};
pub use stronghold::{ChunkPos, generate_stronghold_positions};
