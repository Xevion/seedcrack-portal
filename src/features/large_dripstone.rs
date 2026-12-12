//! `LargeDripstoneFeature`: stalactite and stalagmite columns of dripstone caves.

use serde_json::Value;

use super::blocks::{Block, XFlags};
use super::random::FeatureRandom;
use super::region::{FeatureTerrain, Region};
use crate::carver::carve::{cos, sin};

/// `minecraft:dripstone_block`: a full opaque block carrying the dripstone-block bit.
const DRIPSTONE_BLOCK: Block = Block {
    state: "minecraft:dripstone_block",
    flags: XFlags(0x1_0000_1ff0 | XFlags::DRIPSTONE_BLOCK.0),
};

/// `UniformFloat`.
#[derive(Debug, Clone, Copy)]
struct UniformFloat {
    min: f32,
    max: f32,
}

impl UniformFloat {
    fn parse(value: &Value) -> Option<Self> {
        if value["type"].as_str()? != "minecraft:uniform" {
            return None;
        }
        Some(Self {
            min: value["min_inclusive"].as_f64()? as f32,
            max: value["max_exclusive"].as_f64()? as f32,
        })
    }

    fn sample(self, random: &mut FeatureRandom) -> f32 {
        between(random, self.min, self.max)
    }
}

/// `Mth.randomBetween`.
fn between(random: &mut FeatureRandom, min: f32, max: f32) -> f32 {
    random.next_float() * (max - min) + min
}

/// `LargeDripstoneConfiguration`.
#[derive(Debug, Clone)]
pub struct LargeDripstoneConfig {
    search_range: i32,
    min_radius: i32,
    max_radius: i32,
    max_radius_ratio: f32,
    height_scale: UniformFloat,
    stalactite_bluntness: UniformFloat,
    stalagmite_bluntness: UniformFloat,
    wind_speed: UniformFloat,
    min_radius_for_wind: i32,
    min_bluntness_for_wind: f32,
}

impl LargeDripstoneConfig {
    pub fn parse(config: &Value) -> Option<Self> {
        let radius = &config["column_radius"];
        if radius["type"].as_str()? != "minecraft:uniform" {
            return None;
        }
        let int = |value: &Value| value.as_i64().and_then(|v| i32::try_from(v).ok());
        Some(Self {
            search_range: int(&config["floor_to_ceiling_search_range"])?,
            min_radius: int(&radius["min_inclusive"])?,
            max_radius: int(&radius["max_inclusive"])?,
            max_radius_ratio: config["max_column_radius_to_cave_height_ratio"].as_f64()? as f32,
            height_scale: UniformFloat::parse(&config["height_scale"])?,
            stalactite_bluntness: UniformFloat::parse(&config["stalactite_bluntness"])?,
            stalagmite_bluntness: UniformFloat::parse(&config["stalagmite_bluntness"])?,
            wind_speed: UniformFloat::parse(&config["wind_speed"])?,
            min_radius_for_wind: int(&config["min_radius_for_wind"])?,
            min_bluntness_for_wind: config["min_bluntness_for_wind"].as_f64()? as f32,
        })
    }
}

fn is_empty_or_water<T: FeatureTerrain>(region: &Region<'_, T>, [x, y, z]: [i32; 3]) -> bool {
    let flags = region.block(x, y, z);
    flags.is_air() || flags.has(XFlags::WATER_BLOCK)
}

fn is_empty_or_water_or_lava<T: FeatureTerrain>(
    region: &Region<'_, T>,
    [x, y, z]: [i32; 3],
) -> bool {
    let flags = region.block(x, y, z);
    flags.is_air() || flags.has(XFlags::WATER_BLOCK) || flags.has(XFlags::LAVA_FLUID)
}

fn is_dripstone_base_or_lava(flags: XFlags) -> bool {
    flags.has(XFlags::DRIPSTONE_BLOCK)
        || flags.has(XFlags::BASE_STONE_OVERWORLD)
        || flags.has(XFlags::LAVA_FLUID)
}

/// `DripstoneUtils.getDripstoneHeight`.
fn dripstone_height(at: f64, radius: f64, scale: f64, bluntness: f64) -> f64 {
    let d = if at < bluntness { bluntness } else { at };
    let i = d / radius * 0.384;
    let j = 0.75 * i.powf(1.333_333_333_333_333_3);
    let k = i.powf(0.666_666_666_666_666_6);
    let l = 0.333_333_333_333_333_3 * i.ln();
    let m = (scale * (j - k - l)).max(0.0);
    m / 0.384 * radius
}

/// `DripstoneUtils.isCircleMostlyEmbeddedInStone`.
#[expect(
    clippy::while_float,
    reason = "the angle is a float accumulator whose rounding the game's loop depends on"
)]
fn is_circle_mostly_embedded_in_stone<T: FeatureTerrain>(
    region: &Region<'_, T>,
    pos: [i32; 3],
    radius: i32,
) -> bool {
    if is_empty_or_water_or_lava(region, pos) {
        return false;
    }
    let step = 6.0_f32 / radius as f32;
    let mut angle = 0.0_f32;
    while angle < std::f32::consts::PI * 2.0 {
        let dx = (cos(f64::from(angle)) * radius as f32) as i32;
        let dz = (sin(f64::from(angle)) * radius as f32) as i32;
        if is_empty_or_water_or_lava(region, [pos[0] + dx, pos[1], pos[2] + dz]) {
            return false;
        }
        angle += step;
    }
    true
}

/// `LargeDripstoneFeature.WindOffsetter`.
struct Wind {
    origin_y: i32,
    speed: Option<[f64; 2]>,
}

impl Wind {
    fn new(origin_y: i32, random: &mut FeatureRandom, speed: UniformFloat) -> Self {
        let f = speed.sample(random);
        let g = between(random, 0.0, std::f32::consts::PI);
        Self {
            origin_y,
            speed: Some([
                f64::from(cos(f64::from(g)) * f),
                f64::from(sin(f64::from(g)) * f),
            ]),
        }
    }

    const fn none() -> Self {
        Self {
            origin_y: 0,
            speed: None,
        }
    }

    fn offset(&self, pos: [i32; 3]) -> [i32; 3] {
        let Some([x, z]) = self.speed else {
            return pos;
        };
        let scale = f64::from(self.origin_y - pos[1]);
        [pos[0] + floor(x * scale), pos[1], pos[2] + floor(z * scale)]
    }
}

/// `Mth.floor(double)`.
fn floor(value: f64) -> i32 {
    let truncated = value as i32;
    if value < f64::from(truncated) {
        truncated - 1
    } else {
        truncated
    }
}

/// `LargeDripstoneFeature.LargeDripstone`.
struct Dripstone {
    root: [i32; 3],
    pointing_up: bool,
    radius: i32,
    bluntness: f64,
    scale: f64,
}

impl Dripstone {
    fn height_at(&self, radius: f32) -> i32 {
        dripstone_height(
            f64::from(radius),
            f64::from(self.radius),
            self.scale,
            self.bluntness,
        ) as i32
    }

    fn is_suitable_for_wind(&self, config: &LargeDripstoneConfig) -> bool {
        self.radius >= config.min_radius_for_wind
            && self.bluntness >= f64::from(config.min_bluntness_for_wind)
    }

    fn move_back_until_base_is_inside_stone<T: FeatureTerrain>(
        &mut self,
        region: &Region<'_, T>,
        wind: &Wind,
    ) -> bool {
        while self.radius > 1 {
            let mut pos = self.root;
            let tries = 10.min(self.height_at(0.0));
            for _ in 0..tries {
                if region.block(pos[0], pos[1], pos[2]).has(XFlags::LAVA_FLUID) {
                    return false;
                }
                if is_circle_mostly_embedded_in_stone(region, wind.offset(pos), self.radius) {
                    self.root = pos;
                    return true;
                }
                pos[1] += if self.pointing_up { -1 } else { 1 };
            }
            self.radius /= 2;
        }
        false
    }

    fn place_blocks<T: FeatureTerrain>(
        &self,
        region: &mut Region<'_, T>,
        random: &mut FeatureRandom,
        wind: &Wind,
    ) {
        for i in -self.radius..=self.radius {
            for j in -self.radius..=self.radius {
                let distance = ((i * i + j * j) as f32).sqrt();
                if distance > self.radius as f32 {
                    continue;
                }
                let mut height = self.height_at(distance);
                if height <= 0 {
                    continue;
                }
                if f64::from(random.next_float()) < 0.2 {
                    height = (height as f32 * between(random, 0.8, 1.0)) as i32;
                }
                let mut pos = [self.root[0] + i, self.root[1], self.root[2] + j];
                let mut placed = false;
                let limit = if self.pointing_up {
                    region.world_surface_wg(pos[0], pos[2])
                } else {
                    i32::MAX
                };
                let mut m = 0;
                while m < height && pos[1] < limit {
                    let at = wind.offset(pos);
                    if is_empty_or_water_or_lava(region, at) {
                        placed = true;
                        region.set_block(at[0], at[1], at[2], DRIPSTONE_BLOCK);
                    } else if placed
                        && region
                            .block(at[0], at[1], at[2])
                            .has(XFlags::BASE_STONE_OVERWORLD)
                    {
                        break;
                    }
                    pos[1] += if self.pointing_up { 1 } else { -1 };
                    m += 1;
                }
            }
        }
    }
}

impl LargeDripstoneConfig {
    pub fn place<T: FeatureTerrain>(
        &self,
        region: &mut Region<'_, T>,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        if !is_empty_or_water(region, origin) {
            return false;
        }
        let Some((floor_y, ceiling_y)) = self.scan_column(region, origin) else {
            return false;
        };
        let height = ceiling_y - floor_y - 1;
        if height < 4 {
            return false;
        }
        let capped = (height as f32 * self.max_radius_ratio) as i32;
        let max = capped.clamp(self.min_radius, self.max_radius);
        let radius = random.between_inclusive(self.min_radius, max);
        let make =
            |y: i32, pointing_up: bool, bluntness: UniformFloat, random: &mut FeatureRandom| {
                let bluntness = f64::from(bluntness.sample(random));
                let scale = f64::from(self.height_scale.sample(random));
                Dripstone {
                    root: [origin[0], y, origin[2]],
                    pointing_up,
                    radius,
                    bluntness,
                    scale,
                }
            };
        let mut stalactite = make(ceiling_y - 1, false, self.stalactite_bluntness, random);
        let mut stalagmite = make(floor_y + 1, true, self.stalagmite_bluntness, random);
        let wind = if stalactite.is_suitable_for_wind(self) && stalagmite.is_suitable_for_wind(self)
        {
            Wind::new(origin[1], random, self.wind_speed)
        } else {
            Wind::none()
        };
        let place_stalactite = stalactite.move_back_until_base_is_inside_stone(region, &wind);
        let place_stalagmite = stalagmite.move_back_until_base_is_inside_stone(region, &wind);
        if place_stalactite {
            stalactite.place_blocks(region, random, &wind);
        }
        if place_stalagmite {
            stalagmite.place_blocks(region, random, &wind);
        }
        true
    }

    /// `Column.scan` with the empty-or-water and dripstone-base-or-lava predicates: the floor and
    /// ceiling positions when both are found.
    fn scan_column<T: FeatureTerrain>(
        &self,
        region: &Region<'_, T>,
        origin: [i32; 3],
    ) -> Option<(i32, i32)> {
        let scan = |step: i32| {
            let mut y = origin[1];
            let mut k = 1;
            while k < self.search_range && is_empty_or_water(region, [origin[0], y, origin[2]]) {
                y += step;
                k += 1;
            }
            is_dripstone_base_or_lava(region.block(origin[0], y, origin[2])).then_some(y)
        };
        let ceiling = scan(1);
        let floor = scan(-1);
        Some((floor?, ceiling?))
    }
}
