//! Block states as the feature ports see them: a bit set of the properties features test.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::structures::{BlockFlags, Direction};

/// What the feature ports need to know about one block state.
///
/// The low 32 bits are [`BlockFlags`] (the layout the draw oracle's fixtures share); the high bits
/// are the extra properties below, computed by `FeatureHooks.extra` in the oracle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct XFlags(pub u64);

impl XFlags {
    pub const SOLID: Self = Self(1 << 32);
    pub const GEODE_INVALID: Self = Self(1 << 33);
    pub const LAVA_POOL_STONE_CANNOT_REPLACE: Self = Self(1 << 34);
    /// The block's fluid state is water (water itself or a waterlogged block).
    pub const WATER_FLUID: Self = Self(1 << 35);
    /// The block's fluid state is a source.
    pub const FLUID_SOURCE: Self = Self(1 << 36);
    pub const BASE_STONE_OVERWORLD: Self = Self(1 << 37);
    pub const STONE_ORE_REPLACEABLES: Self = Self(1 << 38);
    pub const DEEPSLATE_ORE_REPLACEABLES: Self = Self(1 << 39);
    pub const CHEST: Self = Self(1 << 40);
    pub const SPAWNER: Self = Self(1 << 41);
    pub const WATER_BLOCK: Self = Self(1 << 42);
    pub const BEDROCK: Self = Self(1 << 43);
    pub const LAVA_FLUID: Self = Self(1 << 44);
    pub const LAVA_SOURCE: Self = Self(1 << 45);
    pub const HAS_FLUID: Self = Self(1 << 46);
    /// Exactly `minecraft:air`, not cave or void air.
    pub const PLAIN_AIR: Self = Self(1 << 47);
    /// `BuddingAmethystBlock.canClusterGrowAtState`.
    pub const CLUSTER_CAN_GROW: Self = Self(1 << 48);
    /// Exactly `minecraft:dripstone_block`.
    pub const DRIPSTONE_BLOCK: Self = Self(1 << 49);

    #[inline]
    pub const fn has(self, flag: Self) -> bool {
        self.0 & flag.0 == flag.0
    }

    #[inline]
    pub const fn is_air(self) -> bool {
        self.has(Self(BlockFlags::AIR.0 as u64))
    }

    #[inline]
    pub const fn is_liquid(self) -> bool {
        self.has(Self(BlockFlags::LIQUID.0 as u64))
    }

    #[inline]
    pub const fn solid_render(self) -> bool {
        self.has(Self(BlockFlags::SOLID_RENDER.0 as u64))
    }

    #[inline]
    pub const fn cannot_replace(self) -> bool {
        self.has(Self(BlockFlags::FEATURES_CANNOT_REPLACE.0 as u64))
    }

    /// The shared low-bit flags.
    pub const fn block_flags(self) -> BlockFlags {
        BlockFlags(self.0 as u32)
    }
}

/// `Blocks.VOID_AIR` as a read outside the build height reports it: air and nothing else.
pub const VOID_AIR: u64 = 1;

/// A block state a feature writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Block {
    pub state: &'static str,
    pub flags: XFlags,
}

include!("block_table.rs");

fn table() -> &'static HashMap<&'static str, Block> {
    static TABLE: OnceLock<HashMap<&'static str, Block>> = OnceLock::new();
    TABLE.get_or_init(|| {
        BLOCK_TABLE
            .iter()
            .map(|&(state, flags)| {
                (
                    state,
                    Block {
                        state,
                        flags: XFlags(flags),
                    },
                )
            })
            .collect()
    })
}

impl Block {
    /// A written block by its state string, such as `minecraft:calcite` or
    /// `minecraft:amethyst_cluster[facing=up,waterlogged=false]`.
    pub fn named(state: &str) -> Option<Self> {
        table().get(state).copied()
    }

    /// Like [`Block::named`] for blocks the ports hard-code.
    ///
    /// # Panics
    ///
    /// If the table lacks the state: a fixture error, not a runtime condition.
    pub fn expect_named(state: &str) -> Self {
        Self::named(state).unwrap_or_else(|| panic!("block {state} is not in the table"))
    }

    pub fn name(self) -> &'static str {
        self.state.split('[').next().unwrap_or(self.state)
    }

    /// The state string with a direction and waterlogging, for blocks that carry both.
    pub fn with_facing(name: &str, facing: Direction, waterlogged: bool) -> Option<Self> {
        Self::named(&format!(
            "{name}[facing={},waterlogged={waterlogged}]",
            facing.name()
        ))
    }
}
