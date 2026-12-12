//! `OverworldBiomeBuilder` of 1.21.11: the overworld multi-noise parameter list, in build order.

use super::climate::{Parameter, ParameterPoint, quantize};

type Biome = &'static str;
type Table = [[Option<Biome>; 5]; 5];

fn span(min: f32, max: f32) -> Parameter {
    assert!(min <= max, "min > max: {min} {max}");
    Parameter::new(quantize(min), quantize(max))
}

fn point(value: f32) -> Parameter {
    span(value, value)
}

fn join(first: Parameter, last: Parameter) -> Parameter {
    assert!(first.min <= last.max, "min > max");
    Parameter::new(first.min, last.max)
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "fills Option<Biome> table cells beside None"
)]
const fn full(biome: Biome) -> Option<Biome> {
    Some(biome)
}

const OCEANS: [[Biome; 5]; 2] = [
    [
        "deep_frozen_ocean",
        "deep_cold_ocean",
        "deep_ocean",
        "deep_lukewarm_ocean",
        "warm_ocean",
    ],
    [
        "frozen_ocean",
        "cold_ocean",
        "ocean",
        "lukewarm_ocean",
        "warm_ocean",
    ],
];

const MIDDLE_BIOMES: [[Biome; 5]; 5] = [
    [
        "snowy_plains",
        "snowy_plains",
        "snowy_plains",
        "snowy_taiga",
        "taiga",
    ],
    [
        "plains",
        "plains",
        "forest",
        "taiga",
        "old_growth_spruce_taiga",
    ],
    [
        "flower_forest",
        "plains",
        "forest",
        "birch_forest",
        "dark_forest",
    ],
    ["savanna", "savanna", "forest", "jungle", "jungle"],
    ["desert", "desert", "desert", "desert", "desert"],
];

fn middle_biomes_variant() -> Table {
    [
        [full("ice_spikes"), None, full("snowy_taiga"), None, None],
        [None, None, None, None, full("old_growth_pine_taiga")],
        [
            full("sunflower_plains"),
            None,
            None,
            full("old_growth_birch_forest"),
            None,
        ],
        [
            None,
            None,
            full("plains"),
            full("sparse_jungle"),
            full("bamboo_jungle"),
        ],
        [None, None, None, None, None],
    ]
}

const PLATEAU_BIOMES: [[Biome; 5]; 5] = [
    [
        "snowy_plains",
        "snowy_plains",
        "snowy_plains",
        "snowy_taiga",
        "snowy_taiga",
    ],
    [
        "meadow",
        "meadow",
        "forest",
        "taiga",
        "old_growth_spruce_taiga",
    ],
    ["meadow", "meadow", "meadow", "meadow", "pale_garden"],
    [
        "savanna_plateau",
        "savanna_plateau",
        "forest",
        "forest",
        "jungle",
    ],
    [
        "badlands",
        "badlands",
        "badlands",
        "wooded_badlands",
        "wooded_badlands",
    ],
];

fn plateau_biomes_variant() -> Table {
    [
        [full("ice_spikes"), None, None, None, None],
        [
            full("cherry_grove"),
            None,
            full("meadow"),
            full("meadow"),
            full("old_growth_pine_taiga"),
        ],
        [
            full("cherry_grove"),
            full("cherry_grove"),
            full("forest"),
            full("birch_forest"),
            None,
        ],
        [None, None, None, None, None],
        [
            full("eroded_badlands"),
            full("eroded_badlands"),
            None,
            None,
            None,
        ],
    ]
}

fn shattered_biomes() -> Table {
    [
        [
            full("windswept_gravelly_hills"),
            full("windswept_gravelly_hills"),
            full("windswept_hills"),
            full("windswept_forest"),
            full("windswept_forest"),
        ],
        [
            full("windswept_gravelly_hills"),
            full("windswept_gravelly_hills"),
            full("windswept_hills"),
            full("windswept_forest"),
            full("windswept_forest"),
        ],
        [
            full("windswept_hills"),
            full("windswept_hills"),
            full("windswept_hills"),
            full("windswept_forest"),
            full("windswept_forest"),
        ],
        [None, None, None, None, None],
        [None, None, None, None, None],
    ]
}

struct Builder {
    full_range: Parameter,
    temperatures: [Parameter; 5],
    humidities: [Parameter; 5],
    erosions: [Parameter; 7],
    frozen_range: Parameter,
    unfrozen_range: Parameter,
    mushroom_fields: Parameter,
    deep_ocean: Parameter,
    ocean: Parameter,
    coast: Parameter,
    inland: Parameter,
    near_inland: Parameter,
    mid_inland: Parameter,
    far_inland: Parameter,
    middle_variant: Table,
    plateau_variant: Table,
    shattered: Table,
    out: Vec<(ParameterPoint, Biome)>,
}

/// The entries `OverworldBiomeBuilder.addBiomes` emits, in order.
pub fn overworld_parameters() -> Vec<(ParameterPoint, &'static str)> {
    let temperatures = [
        span(-1.0, -0.45),
        span(-0.45, -0.15),
        span(-0.15, 0.2),
        span(0.2, 0.55),
        span(0.55, 1.0),
    ];
    let mut builder = Builder {
        full_range: span(-1.0, 1.0),
        temperatures,
        humidities: [
            span(-1.0, -0.35),
            span(-0.35, -0.1),
            span(-0.1, 0.1),
            span(0.1, 0.3),
            span(0.3, 1.0),
        ],
        erosions: [
            span(-1.0, -0.78),
            span(-0.78, -0.375),
            span(-0.375, -0.2225),
            span(-0.2225, 0.05),
            span(0.05, 0.45),
            span(0.45, 0.55),
            span(0.55, 1.0),
        ],
        frozen_range: temperatures[0],
        unfrozen_range: join(temperatures[1], temperatures[4]),
        mushroom_fields: span(-1.2, -1.05),
        deep_ocean: span(-1.05, -0.455),
        ocean: span(-0.455, -0.19),
        coast: span(-0.19, -0.11),
        inland: span(-0.11, 0.55),
        near_inland: span(-0.11, 0.03),
        mid_inland: span(0.03, 0.3),
        far_inland: span(0.3, 1.0),
        middle_variant: middle_biomes_variant(),
        plateau_variant: plateau_biomes_variant(),
        shattered: shattered_biomes(),
        out: Vec::new(),
    };
    builder.add_off_coast_biomes();
    builder.add_inland_biomes();
    builder.add_underground_biomes();
    builder.out
}

impl Builder {
    fn add_surface(
        &mut self,
        temperature: Parameter,
        humidity: Parameter,
        continentalness: Parameter,
        erosion: Parameter,
        weirdness: Parameter,
        biome: Biome,
    ) {
        for depth in [0.0, 1.0] {
            self.out.push((
                ParameterPoint {
                    climate: [
                        temperature,
                        humidity,
                        continentalness,
                        erosion,
                        point(depth),
                        weirdness,
                    ],
                    offset: 0,
                },
                biome,
            ));
        }
    }

    fn add_underground(
        &mut self,
        temperature: Parameter,
        humidity: Parameter,
        continentalness: Parameter,
        erosion: Parameter,
        weirdness: Parameter,
        biome: Biome,
    ) {
        self.out.push((
            ParameterPoint {
                climate: [
                    temperature,
                    humidity,
                    continentalness,
                    erosion,
                    span(0.2, 0.9),
                    weirdness,
                ],
                offset: 0,
            },
            biome,
        ));
    }

    fn add_bottom(
        &mut self,
        temperature: Parameter,
        humidity: Parameter,
        continentalness: Parameter,
        erosion: Parameter,
        weirdness: Parameter,
        biome: Biome,
    ) {
        self.out.push((
            ParameterPoint {
                climate: [
                    temperature,
                    humidity,
                    continentalness,
                    erosion,
                    point(1.1),
                    weirdness,
                ],
                offset: 0,
            },
            biome,
        ));
    }

    fn add_off_coast_biomes(&mut self) {
        let (full_range, mushroom, deep, ocean) = (
            self.full_range,
            self.mushroom_fields,
            self.deep_ocean,
            self.ocean,
        );
        self.add_surface(
            full_range,
            full_range,
            mushroom,
            full_range,
            full_range,
            "mushroom_fields",
        );
        for (i, temperature) in self.temperatures.into_iter().enumerate() {
            self.add_surface(
                temperature,
                full_range,
                deep,
                full_range,
                full_range,
                OCEANS[0][i],
            );
            self.add_surface(
                temperature,
                full_range,
                ocean,
                full_range,
                full_range,
                OCEANS[1][i],
            );
        }
    }

    fn add_inland_biomes(&mut self) {
        self.add_mid_slice(span(-1.0, -0.93333334));
        self.add_high_slice(span(-0.93333334, -0.7666667));
        self.add_peaks(span(-0.7666667, -0.56666666));
        self.add_high_slice(span(-0.56666666, -0.4));
        self.add_mid_slice(span(-0.4, -0.26666668));
        self.add_low_slice(span(-0.26666668, -0.05));
        self.add_valleys(span(-0.05, 0.05));
        self.add_low_slice(span(0.05, 0.26666668));
        self.add_mid_slice(span(0.26666668, 0.4));
        self.add_high_slice(span(0.4, 0.56666666));
        self.add_peaks(span(0.56666666, 0.7666667));
        self.add_high_slice(span(0.7666667, 0.93333334));
        self.add_mid_slice(span(0.93333334, 1.0));
    }

    fn add_peaks(&mut self, weirdness: Parameter) {
        let (coast, near, mid, far) = (
            self.coast,
            self.near_inland,
            self.mid_inland,
            self.far_inland,
        );
        let e = self.erosions;
        for i in 0..5 {
            for j in 0..5 {
                let (temperature, humidity) = (self.temperatures[i], self.humidities[j]);
                let middle = self.pick_middle(i, j, weirdness);
                let middle_or_badlands = self.pick_middle_or_badlands_if_hot(i, j, weirdness);
                let middle_or_badlands_or_slope =
                    self.pick_middle_or_badlands_if_hot_or_slope_if_cold(i, j, weirdness);
                let plateau = self.pick_plateau(i, j, weirdness);
                let shattered = self.pick_shattered(i, j, weirdness);
                let windswept_savanna = maybe_windswept_savanna(i, j, weirdness, shattered);
                let peak = self.pick_peak(i, j, weirdness);
                let mut add = |continentalness, erosion, biome| {
                    self.add_surface(
                        temperature,
                        humidity,
                        continentalness,
                        erosion,
                        weirdness,
                        biome,
                    );
                };
                add(join(coast, far), e[0], peak);
                add(join(coast, near), e[1], middle_or_badlands_or_slope);
                add(join(mid, far), e[1], peak);
                add(join(coast, near), join(e[2], e[3]), middle);
                add(join(mid, far), e[2], plateau);
                add(mid, e[3], middle_or_badlands);
                add(far, e[3], plateau);
                add(join(coast, far), e[4], middle);
                add(join(coast, near), e[5], windswept_savanna);
                add(join(mid, far), e[5], shattered);
                add(join(coast, far), e[6], middle);
            }
        }
    }

    fn add_high_slice(&mut self, weirdness: Parameter) {
        let (coast, near, mid, far) = (
            self.coast,
            self.near_inland,
            self.mid_inland,
            self.far_inland,
        );
        let e = self.erosions;
        for i in 0..5 {
            for j in 0..5 {
                let (temperature, humidity) = (self.temperatures[i], self.humidities[j]);
                let middle = self.pick_middle(i, j, weirdness);
                let middle_or_badlands = self.pick_middle_or_badlands_if_hot(i, j, weirdness);
                let middle_or_badlands_or_slope =
                    self.pick_middle_or_badlands_if_hot_or_slope_if_cold(i, j, weirdness);
                let plateau = self.pick_plateau(i, j, weirdness);
                let shattered = self.pick_shattered(i, j, weirdness);
                let windswept_savanna = maybe_windswept_savanna(i, j, weirdness, middle);
                let slope = self.pick_slope(i, j, weirdness);
                let peak = self.pick_peak(i, j, weirdness);
                let mut add = |continentalness, erosion, biome| {
                    self.add_surface(
                        temperature,
                        humidity,
                        continentalness,
                        erosion,
                        weirdness,
                        biome,
                    );
                };
                add(coast, join(e[0], e[1]), middle);
                add(near, e[0], slope);
                add(join(mid, far), e[0], peak);
                add(near, e[1], middle_or_badlands_or_slope);
                add(join(mid, far), e[1], slope);
                add(join(coast, near), join(e[2], e[3]), middle);
                add(join(mid, far), e[2], plateau);
                add(mid, e[3], middle_or_badlands);
                add(far, e[3], plateau);
                add(join(coast, far), e[4], middle);
                add(join(coast, near), e[5], windswept_savanna);
                add(join(mid, far), e[5], shattered);
                add(join(coast, far), e[6], middle);
            }
        }
    }

    fn add_mid_slice(&mut self, weirdness: Parameter) {
        let (full_range, coast, near, mid, far) = (
            self.full_range,
            self.coast,
            self.near_inland,
            self.mid_inland,
            self.far_inland,
        );
        let (t, e) = (self.temperatures, self.erosions);
        self.add_surface(
            full_range,
            full_range,
            coast,
            join(e[0], e[2]),
            weirdness,
            "stony_shore",
        );
        self.add_surface(
            join(t[1], t[2]),
            full_range,
            join(near, far),
            e[6],
            weirdness,
            "swamp",
        );
        self.add_surface(
            join(t[3], t[4]),
            full_range,
            join(near, far),
            e[6],
            weirdness,
            "mangrove_swamp",
        );
        let negative = weirdness.max < 0;
        for i in 0..5 {
            for j in 0..5 {
                let (temperature, humidity) = (self.temperatures[i], self.humidities[j]);
                let middle = self.pick_middle(i, j, weirdness);
                let middle_or_badlands = self.pick_middle_or_badlands_if_hot(i, j, weirdness);
                let middle_or_badlands_or_slope =
                    self.pick_middle_or_badlands_if_hot_or_slope_if_cold(i, j, weirdness);
                let shattered = self.pick_shattered(i, j, weirdness);
                let plateau = self.pick_plateau(i, j, weirdness);
                let beach = pick_beach(i);
                let windswept_savanna = maybe_windswept_savanna(i, j, weirdness, middle);
                let shattered_coast = self.pick_shattered_coast(i, j, weirdness);
                let slope = self.pick_slope(i, j, weirdness);
                let mut add = |continentalness, erosion, biome| {
                    self.add_surface(
                        temperature,
                        humidity,
                        continentalness,
                        erosion,
                        weirdness,
                        biome,
                    );
                };
                add(join(near, far), e[0], slope);
                add(join(near, mid), e[1], middle_or_badlands_or_slope);
                add(far, e[1], if i == 0 { slope } else { plateau });
                add(near, e[2], middle);
                add(mid, e[2], middle_or_badlands);
                add(far, e[2], plateau);
                add(join(coast, near), e[3], middle);
                add(join(mid, far), e[3], middle_or_badlands);
                if negative {
                    add(coast, e[4], beach);
                    add(join(near, far), e[4], middle);
                } else {
                    add(join(coast, far), e[4], middle);
                }
                add(coast, e[5], shattered_coast);
                add(near, e[5], windswept_savanna);
                add(join(mid, far), e[5], shattered);
                if negative {
                    add(coast, e[6], beach);
                } else {
                    add(coast, e[6], middle);
                }
                if i == 0 {
                    add(join(near, far), e[6], middle);
                }
            }
        }
    }

    fn add_low_slice(&mut self, weirdness: Parameter) {
        let (full_range, coast, near, mid, far) = (
            self.full_range,
            self.coast,
            self.near_inland,
            self.mid_inland,
            self.far_inland,
        );
        let (t, e) = (self.temperatures, self.erosions);
        self.add_surface(
            full_range,
            full_range,
            coast,
            join(e[0], e[2]),
            weirdness,
            "stony_shore",
        );
        self.add_surface(
            join(t[1], t[2]),
            full_range,
            join(near, far),
            e[6],
            weirdness,
            "swamp",
        );
        self.add_surface(
            join(t[3], t[4]),
            full_range,
            join(near, far),
            e[6],
            weirdness,
            "mangrove_swamp",
        );
        for i in 0..5 {
            for j in 0..5 {
                let (temperature, humidity) = (self.temperatures[i], self.humidities[j]);
                let middle = self.pick_middle(i, j, weirdness);
                let middle_or_badlands = self.pick_middle_or_badlands_if_hot(i, j, weirdness);
                let middle_or_badlands_or_slope =
                    self.pick_middle_or_badlands_if_hot_or_slope_if_cold(i, j, weirdness);
                let beach = pick_beach(i);
                let windswept_savanna = maybe_windswept_savanna(i, j, weirdness, middle);
                let shattered_coast = self.pick_shattered_coast(i, j, weirdness);
                let mut add = |continentalness, erosion, biome| {
                    self.add_surface(
                        temperature,
                        humidity,
                        continentalness,
                        erosion,
                        weirdness,
                        biome,
                    );
                };
                add(near, join(e[0], e[1]), middle_or_badlands);
                add(
                    join(mid, far),
                    join(e[0], e[1]),
                    middle_or_badlands_or_slope,
                );
                add(near, join(e[2], e[3]), middle);
                add(join(mid, far), join(e[2], e[3]), middle_or_badlands);
                add(coast, join(e[3], e[4]), beach);
                add(join(near, far), e[4], middle);
                add(coast, e[5], shattered_coast);
                add(near, e[5], windswept_savanna);
                add(join(mid, far), e[5], middle);
                add(coast, e[6], beach);
                if i == 0 {
                    add(join(near, far), e[6], middle);
                }
            }
        }
    }

    #[expect(clippy::too_many_lines, reason = "port of addValleys, kept whole")]
    fn add_valleys(&mut self, weirdness: Parameter) {
        let (full_range, coast, near, mid, far, inland) = (
            self.full_range,
            self.coast,
            self.near_inland,
            self.mid_inland,
            self.far_inland,
            self.inland,
        );
        let (frozen, unfrozen) = (self.frozen_range, self.unfrozen_range);
        let (t, e) = (self.temperatures, self.erosions);
        let negative = weirdness.max < 0;
        self.add_surface(
            frozen,
            full_range,
            coast,
            join(e[0], e[1]),
            weirdness,
            if negative {
                "stony_shore"
            } else {
                "frozen_river"
            },
        );
        self.add_surface(
            unfrozen,
            full_range,
            coast,
            join(e[0], e[1]),
            weirdness,
            if negative { "stony_shore" } else { "river" },
        );
        self.add_surface(
            frozen,
            full_range,
            near,
            join(e[0], e[1]),
            weirdness,
            "frozen_river",
        );
        self.add_surface(
            unfrozen,
            full_range,
            near,
            join(e[0], e[1]),
            weirdness,
            "river",
        );
        self.add_surface(
            frozen,
            full_range,
            join(coast, far),
            join(e[2], e[5]),
            weirdness,
            "frozen_river",
        );
        self.add_surface(
            unfrozen,
            full_range,
            join(coast, far),
            join(e[2], e[5]),
            weirdness,
            "river",
        );
        self.add_surface(frozen, full_range, coast, e[6], weirdness, "frozen_river");
        self.add_surface(unfrozen, full_range, coast, e[6], weirdness, "river");
        self.add_surface(
            join(t[1], t[2]),
            full_range,
            join(inland, far),
            e[6],
            weirdness,
            "swamp",
        );
        self.add_surface(
            join(t[3], t[4]),
            full_range,
            join(inland, far),
            e[6],
            weirdness,
            "mangrove_swamp",
        );
        self.add_surface(
            frozen,
            full_range,
            join(inland, far),
            e[6],
            weirdness,
            "frozen_river",
        );
        for i in 0..5 {
            for j in 0..5 {
                let (temperature, humidity) = (self.temperatures[i], self.humidities[j]);
                let biome = self.pick_middle_or_badlands_if_hot(i, j, weirdness);
                self.add_surface(
                    temperature,
                    humidity,
                    join(mid, far),
                    join(e[0], e[1]),
                    weirdness,
                    biome,
                );
            }
        }
    }

    fn add_underground_biomes(&mut self) {
        let full_range = self.full_range;
        let e = self.erosions;
        self.add_underground(
            full_range,
            full_range,
            span(0.8, 1.0),
            full_range,
            full_range,
            "dripstone_caves",
        );
        self.add_underground(
            full_range,
            span(0.7, 1.0),
            full_range,
            full_range,
            full_range,
            "lush_caves",
        );
        self.add_bottom(
            full_range,
            full_range,
            full_range,
            join(e[0], e[1]),
            full_range,
            "deep_dark",
        );
    }

    fn pick_middle(&self, i: usize, j: usize, weirdness: Parameter) -> Biome {
        if weirdness.max < 0 {
            MIDDLE_BIOMES[i][j]
        } else {
            self.middle_variant[i][j].unwrap_or(MIDDLE_BIOMES[i][j])
        }
    }

    fn pick_middle_or_badlands_if_hot(&self, i: usize, j: usize, weirdness: Parameter) -> Biome {
        if i == 4 {
            pick_badlands(j, weirdness)
        } else {
            self.pick_middle(i, j, weirdness)
        }
    }

    fn pick_middle_or_badlands_if_hot_or_slope_if_cold(
        &self,
        i: usize,
        j: usize,
        weirdness: Parameter,
    ) -> Biome {
        if i == 0 {
            self.pick_slope(i, j, weirdness)
        } else {
            self.pick_middle_or_badlands_if_hot(i, j, weirdness)
        }
    }

    fn pick_shattered_coast(&self, i: usize, j: usize, weirdness: Parameter) -> Biome {
        let biome = if weirdness.max >= 0 {
            self.pick_middle(i, j, weirdness)
        } else {
            pick_beach(i)
        };
        maybe_windswept_savanna(i, j, weirdness, biome)
    }

    fn pick_plateau(&self, i: usize, j: usize, weirdness: Parameter) -> Biome {
        if weirdness.max >= 0
            && let Some(variant) = self.plateau_variant[i][j]
        {
            return variant;
        }
        PLATEAU_BIOMES[i][j]
    }

    #[expect(
        clippy::unused_self,
        reason = "kept beside the other pick_* methods, as in Java"
    )]
    fn pick_peak(&self, i: usize, j: usize, weirdness: Parameter) -> Biome {
        if i <= 2 {
            if weirdness.max < 0 {
                "jagged_peaks"
            } else {
                "frozen_peaks"
            }
        } else if i == 3 {
            "stony_peaks"
        } else {
            pick_badlands(j, weirdness)
        }
    }

    fn pick_slope(&self, i: usize, j: usize, weirdness: Parameter) -> Biome {
        if i >= 3 {
            self.pick_plateau(i, j, weirdness)
        } else if j <= 1 {
            "snowy_slopes"
        } else {
            "grove"
        }
    }

    fn pick_shattered(&self, i: usize, j: usize, weirdness: Parameter) -> Biome {
        self.shattered[i][j].unwrap_or_else(|| self.pick_middle(i, j, weirdness))
    }
}

fn maybe_windswept_savanna(i: usize, j: usize, weirdness: Parameter, fallback: Biome) -> Biome {
    if i > 1 && j < 4 && weirdness.max >= 0 {
        "windswept_savanna"
    } else {
        fallback
    }
}

fn pick_beach(i: usize) -> Biome {
    match i {
        0 => "snowy_beach",
        4 => "desert",
        _ => "beach",
    }
}

fn pick_badlands(humidity_index: usize, weirdness: Parameter) -> Biome {
    if humidity_index < 2 {
        if weirdness.max < 0 {
            "badlands"
        } else {
            "eroded_badlands"
        }
    } else if humidity_index < 3 {
        "badlands"
    } else {
        "wooded_badlands"
    }
}
