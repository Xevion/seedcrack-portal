//! Where Minecraft 1.21.11 really places strongholds: ring positions moved by the biome search.

pub mod climate;
pub mod data;
mod density;
pub mod noise;
mod overworld;
pub mod random;
mod sampler;
mod search;

pub use climate::{LastResult, Parameter, ParameterPoint, SearchTree, TargetPoint};
pub use data::{DataError, WorldgenData};
pub use overworld::overworld_parameters;
pub use sampler::ClimateSampler;
pub use search::{
    OverworldBiomes, Placement, StrongholdFinder, stronghold_start_chunk, stronghold_start_chunks,
};
