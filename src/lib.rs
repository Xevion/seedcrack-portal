//! Minecraft seed cracker library
//! 
//! Finds Minecraft world seeds where End Portals spawn with all 12 eyes (1 in 1 trillion chance).
//! 
//! Two-step process:
//! 1. Search portal seed space (2^48) for valid portal seeds (~281 expected)
//! 2. Find matching world seeds (2^64) that produce those portal seeds (~144k expected)

pub mod biome;
pub mod reverse;
pub mod reverse_cpu;
pub mod reverse_gpu;
pub mod reverse_searcher;
pub mod rng;
pub mod stronghold;
pub mod stronghold_gen;

// Re-export commonly used types for convenience
pub use biome::{ClimateSampler, stronghold_start_chunk, stronghold_start_chunks};
pub use reverse::{find_world_seeds, WorldSeedMatch};
pub use reverse_searcher::{ReverseResult, ReverseSearcher};
pub use rng::{LegacyRandom, WorldgenRandom, Xoroshiro128PlusPlus};
pub use stronghold::{derive_portal_seed, generate_stronghold_positions, ChunkPos};
