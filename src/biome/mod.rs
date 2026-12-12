//! Where Minecraft 1.21.11 really places strongholds: ring positions moved by the biome search.

pub mod climate;
pub mod data;
pub(crate) mod density;
pub mod noise;
mod overworld;
mod pick;
pub mod random;
mod sampler;
mod search;

pub use climate::{LastResult, Parameter, ParameterPoint, SearchTree, TargetPoint};
pub use data::{DataError, WorldgenData};
pub use overworld::overworld_parameters;
pub use pick::{MAX_PICK, pick_within, predicted_start};
pub use sampler::ClimateSampler;
pub use search::{
    OverworldBiomes, Placement, StrongholdFinder, stronghold_start_chunk, stronghold_start_chunks,
};
