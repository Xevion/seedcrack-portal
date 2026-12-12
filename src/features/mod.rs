//! Chunk decoration features that rewrite cells before the stronghold places.
//!
//! [`Decorator`] answers which placed features a chunk attempts (the game's per-step feature
//! order, read from the jar's biome and placed-feature JSON) and runs the ported ones over a
//! [`Region`] of terrain: `amethyst_geode`, `monster_room`, `monster_room_deep`,
//! `lake_lava_underground`, `lake_lava_surface` and `large_dripstone`. Every other placed
//! feature is reported as unported by [`Decorator::decorate_chunk`]. [`order`] decides whether the order neighbouring
//! chunks decorate in can change what a stronghold's shell holds.
//!
//! The ports are checked against the game's recorded writes with
//! `cargo run --release --example feature_compare DUMP` (dump from `run_oracle.sh run
//! --feature-out FILE --feature-all --feature-margin 400 --feature-only <placed features>`) and
//! the order analysis with `cargo run --release --example order_compare` (see its header).

pub mod blocks;
pub mod data;
pub mod decorate;
pub mod geode;
pub mod lake;
pub mod large_dripstone;
pub mod monster_room;
pub mod noise;
pub mod order;
pub mod placement;
pub mod random;
pub mod region;

pub use blocks::{Block, XFlags};
pub use data::FeatureData;
pub use decorate::{ChunkRun, Decorator, Kind, NoStructures, Planned, StructureHook};
pub use random::FeatureRandom;
pub use region::{Call, FeatureTerrain, Region, Write};
