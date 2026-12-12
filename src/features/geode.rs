//! `GeodeFeature`: amethyst geodes.

use serde_json::Value;

use super::blocks::{Block, XFlags};
use super::noise::LegacyNormalNoise;
use super::placement::IntProvider;
use super::random::FeatureRandom;
use super::region::{FeatureTerrain, Region};
use crate::structures::Direction;

/// `GeodeConfiguration`.
#[derive(Debug, Clone)]
pub struct GeodeConfig {
    filling: Block,
    inner_layer: Block,
    alternate_inner_layer: Block,
    middle_layer: Block,
    outer_layer: Block,
    /// Names of the blocks placed on the inner layer's potential spots (facing and waterlogging
    /// are set at placement).
    inner_placements: Vec<String>,
    layer_filling: f64,
    layer_inner: f64,
    layer_middle: f64,
    layer_outer: f64,
    crack_base_size: f64,
    crack_point_offset: i32,
    crack_chance: f64,
    distribution_points: IntProvider,
    invalid_blocks_threshold: i32,
    min_gen_offset: i32,
    max_gen_offset: i32,
    noise_multiplier: f64,
    outer_wall_distance: IntProvider,
    placements_require_alternate: bool,
    point_offset: IntProvider,
    alternate_chance: f64,
    potential_chance: f64,
}

/// A `simple_state_provider`'s block.
pub fn simple_block(provider: &Value) -> Option<Block> {
    if provider["type"].as_str()? != "minecraft:simple_state_provider" {
        return None;
    }
    state_block(&provider["state"])
}

/// A block state JSON (`Name` and `Properties`) as a table block.
pub fn state_block(state: &Value) -> Option<Block> {
    let mut text = state["Name"].as_str()?.to_owned();
    if let Some(properties) = state["Properties"].as_object() {
        let list: Vec<String> = properties
            .iter()
            .map(|(key, value)| format!("{key}={}", value.as_str().unwrap_or_default()))
            .collect();
        text = format!("{text}[{}]", list.join(","));
    }
    Block::named(&text)
}

impl GeodeConfig {
    pub fn parse(config: &Value) -> Option<Self> {
        let blocks = &config["blocks"];
        let int = |value: &Value| value.as_i64().and_then(|v| i32::try_from(v).ok());
        Some(Self {
            filling: simple_block(&blocks["filling_provider"])?,
            inner_layer: simple_block(&blocks["inner_layer_provider"])?,
            alternate_inner_layer: simple_block(&blocks["alternate_inner_layer_provider"])?,
            middle_layer: simple_block(&blocks["middle_layer_provider"])?,
            outer_layer: simple_block(&blocks["outer_layer_provider"])?,
            inner_placements: blocks["inner_placements"]
                .as_array()?
                .iter()
                .map(|state| state["Name"].as_str().map(str::to_owned))
                .collect::<Option<_>>()?,
            layer_filling: config["layers"]["filling"].as_f64()?,
            layer_inner: config["layers"]["inner_layer"].as_f64()?,
            layer_middle: config["layers"]["middle_layer"].as_f64()?,
            layer_outer: config["layers"]["outer_layer"].as_f64()?,
            crack_base_size: config["crack"]["base_crack_size"].as_f64()?,
            crack_point_offset: int(&config["crack"]["crack_point_offset"])?,
            crack_chance: config["crack"]["generate_crack_chance"].as_f64()?,
            distribution_points: IntProvider::parse(&config["distribution_points"])?,
            invalid_blocks_threshold: int(&config["invalid_blocks_threshold"])?,
            min_gen_offset: int(&config["min_gen_offset"])?,
            max_gen_offset: int(&config["max_gen_offset"])?,
            noise_multiplier: config["noise_multiplier"].as_f64()?,
            outer_wall_distance: IntProvider::parse(&config["outer_wall_distance"])?,
            placements_require_alternate: config["placements_require_layer0_alternate"]
                .as_bool()?,
            point_offset: IntProvider::parse(&config["point_offset"])?,
            alternate_chance: config["use_alternate_layer0_chance"].as_f64()?,
            potential_chance: config["use_potential_placements_chance"].as_f64()?,
        })
    }

    /// Whether the geode placed. The noise is `NormalNoise` seeded from the world seed.
    #[expect(
        clippy::too_many_lines,
        reason = "one method mirrors GeodeFeature.place"
    )]
    pub fn place<T: FeatureTerrain>(
        &self,
        region: &mut Region<'_, T>,
        random: &mut FeatureRandom,
        origin: [i32; 3],
        world_seed: i64,
    ) -> bool {
        let [ox, oy, oz] = origin;
        let k = self.distribution_points.sample(random);
        let noise = LegacyNormalNoise::single_octave(world_seed, -4);
        let d = f64::from(k) / f64::from(self.outer_wall_distance.max_value());
        let e = 1.0 / self.layer_filling.sqrt();
        let f = 1.0 / (self.layer_inner + d).sqrt();
        let g = 1.0 / (self.layer_middle + d).sqrt();
        let h = 1.0 / (self.layer_outer + d).sqrt();
        let l = 1.0
            / (self.crack_base_size + random.next_double() / 2.0 + if k > 3 { d } else { 0.0 })
                .sqrt();
        let cracked = f64::from(random.next_float()) < self.crack_chance;
        let mut invalid = 0;
        let mut points: Vec<([i32; 3], i32)> = Vec::new();
        for _ in 0..k {
            let o = self.outer_wall_distance.sample(random);
            let p = self.outer_wall_distance.sample(random);
            let q = self.outer_wall_distance.sample(random);
            let pos = [ox + o, oy + p, oz + q];
            let state = region.block(pos[0], pos[1], pos[2]);
            if state.is_air() || state.has(XFlags::GEODE_INVALID) {
                invalid += 1;
                if invalid > self.invalid_blocks_threshold {
                    return false;
                }
            }
            points.push((pos, self.point_offset.sample(random)));
        }

        let mut crack_points: Vec<[i32; 3]> = Vec::new();
        if cracked {
            let n = random.next_int(4);
            let o = k * 2 + 1;
            let offsets: [[i32; 3]; 3] = match n {
                0 => [[o, 7, 0], [o, 5, 0], [o, 1, 0]],
                1 => [[0, 7, o], [0, 5, o], [0, 1, o]],
                2 => [[o, 7, o], [o, 5, o], [o, 1, o]],
                _ => [[0, 7, 0], [0, 5, 0], [0, 1, 0]],
            };
            crack_points.extend(offsets.iter().map(|d| [ox + d[0], oy + d[1], oz + d[2]]));
        }

        let air = Block::expect_named("minecraft:air");
        let mut potential: Vec<[i32; 3]> = Vec::new();
        let (lo, hi) = (self.min_gen_offset, self.max_gen_offset);
        for z in oz + lo..=oz + hi {
            for y in oy + lo..=oy + hi {
                for x in ox + lo..=ox + hi {
                    let r = noise.value(f64::from(x), f64::from(y), f64::from(z))
                        * self.noise_multiplier;
                    let mut s = 0.0;
                    let mut t = 0.0;
                    for &(point, offset) in &points {
                        s += 1.0 / (dist_sqr([x, y, z], point) + f64::from(offset)).sqrt() + r;
                    }
                    for &point in &crack_points {
                        t += 1.0
                            / (dist_sqr([x, y, z], point) + f64::from(self.crack_point_offset))
                                .sqrt()
                            + r;
                    }
                    if s < h {
                        continue;
                    }
                    if cracked && t >= l && s < e {
                        safe_set(region, [x, y, z], air);
                    } else if s >= e {
                        safe_set(region, [x, y, z], self.filling);
                    } else if s >= f {
                        let alternate = f64::from(random.next_float()) < self.alternate_chance;
                        let block = if alternate {
                            self.alternate_inner_layer
                        } else {
                            self.inner_layer
                        };
                        safe_set(region, [x, y, z], block);
                        if (!self.placements_require_alternate || alternate)
                            && f64::from(random.next_float()) < self.potential_chance
                        {
                            potential.push([x, y, z]);
                        }
                    } else if s >= g {
                        safe_set(region, [x, y, z], self.middle_layer);
                    } else {
                        safe_set(region, [x, y, z], self.outer_layer);
                    }
                }
            }
        }

        for [x, y, z] in potential {
            let name = &self.inner_placements
                [random.next_int(self.inner_placements.len() as i32) as usize];
            for direction in Direction::ALL {
                let [dx, dy, dz] = direction.step();
                let neighbour = [x + dx, y + dy, z + dz];
                let state = region.block(neighbour[0], neighbour[1], neighbour[2]);
                let waterlogged = state.has(XFlags::FLUID_SOURCE);
                if state.has(XFlags::CLUSTER_CAN_GROW) {
                    if let Some(block) = Block::with_facing(name, direction, waterlogged) {
                        safe_set(region, neighbour, block);
                    }
                    break;
                }
            }
        }
        true
    }
}

/// `Vec3i.distSqr`.
fn dist_sqr(a: [i32; 3], b: [i32; 3]) -> f64 {
    let (dx, dy, dz) = (
        f64::from(a[0]) - f64::from(b[0]),
        f64::from(a[1]) - f64::from(b[1]),
        f64::from(a[2]) - f64::from(b[2]),
    );
    dx * dx + dy * dy + dz * dz
}

/// `Feature.safeSetBlock` with the `features_cannot_replace` predicate.
pub fn safe_set<T: FeatureTerrain>(region: &mut Region<'_, T>, [x, y, z]: [i32; 3], block: Block) {
    if !region.block(x, y, z).cannot_replace() {
        region.set_block(x, y, z, block);
    }
}
