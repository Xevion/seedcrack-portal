//! `Climate.Sampler` for the overworld, built once per world seed.

use super::climate::TargetPoint;
use super::density::{Graph, Scratch};
use super::noise::NormalNoise;
use super::random::XoroshiroRandom;

/// The six climate density functions of a world seed, answering at quart positions.
#[derive(Debug, Clone)]
pub struct ClimateSampler {
    graph: &'static Graph,
    noises: Vec<NormalNoise>,
    scratch: Scratch,
}

impl ClimateSampler {
    /// Builds the sampler for a seed.
    ///
    /// # Panics
    ///
    /// If the Minecraft jar the worldgen data is read from cannot be found or read.
    pub fn new(world_seed: i64) -> Self {
        Self::try_new(world_seed).unwrap_or_else(|why| panic!("{why}"))
    }

    pub fn try_new(world_seed: i64) -> Result<Self, &'static super::data::DataError> {
        let data = super::data::WorldgenData::global()?;
        let graph = Graph::global()?;
        let factory = XoroshiroRandom::new(world_seed).fork_positional();
        let noises = graph
            .noise_names
            .iter()
            .map(|name| {
                #[expect(clippy::expect_used, reason = "graph invariant")]
                let parameters = data
                    .noise(name)
                    .expect("the graph only names noises the data holds");
                let mut random = factory.from_hash_of(&format!("minecraft:{name}"));
                NormalNoise::create(&mut random, parameters)
            })
            .collect();
        Ok(Self {
            graph,
            noises,
            scratch: graph.scratch(),
        })
    }

    /// `Climate.Sampler.sample` at a quart position.
    pub fn sample(&mut self, quart_x: i32, quart_y: i32, quart_z: i32) -> TargetPoint {
        let position = [quart_x << 2, quart_y << 2, quart_z << 2];
        let roots = self.graph.roots;
        self.scratch.next_point();
        let mut compute = |root: usize| {
            self.graph
                .compute(root, &self.noises, &mut self.scratch, position)
        };
        TargetPoint::from_sampled([
            compute(roots.temperature),
            compute(roots.humidity),
            compute(roots.continentalness),
            compute(roots.erosion),
            compute(roots.depth),
            compute(roots.weirdness),
        ])
    }
}
