//! `MonsterRoomFeature`: dungeons.

use super::blocks::{Block, XFlags};
use super::geode::safe_set;
use super::random::FeatureRandom;
use super::region::{FeatureTerrain, MIN_Y, Region};
use crate::structures::Direction;

/// `Direction.Plane.HORIZONTAL`.
const HORIZONTAL: [Direction; 4] = [
    Direction::North,
    Direction::East,
    Direction::South,
    Direction::West,
];

const fn clockwise(direction: Direction) -> Direction {
    match direction {
        Direction::North => Direction::East,
        Direction::East => Direction::South,
        Direction::South => Direction::West,
        _ => Direction::North,
    }
}

fn offset(pos: [i32; 3], direction: Direction) -> [i32; 3] {
    let [dx, dy, dz] = direction.step();
    [pos[0] + dx, pos[1] + dy, pos[2] + dz]
}

/// `StructurePiece.reorient` for a chest that starts facing north.
fn chest_facing<T: FeatureTerrain>(region: &Region<'_, T>, pos: [i32; 3]) -> Direction {
    let flags = |p: [i32; 3]| region.block(p[0], p[1], p[2]);
    let mut found = None;
    for direction in HORIZONTAL {
        let state = flags(offset(pos, direction));
        if state.has(XFlags::CHEST) {
            return Direction::North;
        }
        if state.solid_render() {
            if found.is_some() {
                found = None;
                break;
            }
            found = Some(direction);
        }
    }
    if let Some(direction) = found {
        return direction.opposite();
    }
    let mut direction = Direction::North;
    if flags(offset(pos, direction)).solid_render() {
        direction = direction.opposite();
    }
    if flags(offset(pos, direction)).solid_render() {
        direction = clockwise(direction);
    }
    if flags(offset(pos, direction)).solid_render() {
        direction = direction.opposite();
    }
    direction
}

pub fn place<T: FeatureTerrain>(
    region: &mut Region<'_, T>,
    random: &mut FeatureRandom,
    origin: [i32; 3],
) -> bool {
    let [ox, oy, oz] = origin;
    let j = random.next_int(2) + 2;
    let (k, l) = (-j - 1, j + 1);
    let o = random.next_int(2) + 2;
    let (p, q) = (-o - 1, o + 1);
    let mut openings = 0;
    for s in k..=l {
        for t in -1..=4 {
            for u in p..=q {
                let pos = [ox + s, oy + t, oz + u];
                let solid = region.block(pos[0], pos[1], pos[2]).has(XFlags::SOLID);
                if (t == -1 || t == 4) && !solid {
                    return false;
                }
                if (s == k || s == l || u == p || u == q)
                    && t == 0
                    && region.block(pos[0], pos[1], pos[2]).is_air()
                    && region.block(pos[0], pos[1] + 1, pos[2]).is_air()
                {
                    openings += 1;
                }
            }
        }
    }
    if !(1..=5).contains(&openings) {
        return false;
    }

    let air = Block::expect_named("minecraft:cave_air");
    let cobblestone = Block::expect_named("minecraft:cobblestone");
    let mossy = Block::expect_named("minecraft:mossy_cobblestone");
    for s in k..=l {
        for t in (-1..=3).rev() {
            for u in p..=q {
                let pos = [ox + s, oy + t, oz + u];
                let state = region.block(pos[0], pos[1], pos[2]);
                if s == k || t == -1 || u == p || s == l || t == 4 || u == q {
                    let below_solid = region.block(pos[0], pos[1] - 1, pos[2]).has(XFlags::SOLID);
                    if pos[1] >= MIN_Y && !below_solid {
                        region.set_block(pos[0], pos[1], pos[2], air);
                    } else if state.has(XFlags::SOLID) && !state.has(XFlags::CHEST) {
                        if t == -1 && random.next_int(4) != 0 {
                            safe_set(region, pos, mossy);
                        } else {
                            safe_set(region, pos, cobblestone);
                        }
                    }
                } else if !state.has(XFlags::CHEST) && !state.has(XFlags::SPAWNER) {
                    safe_set(region, pos, air);
                }
            }
        }
    }

    for _ in 0..2 {
        for _ in 0..3 {
            let x = ox + random.next_int(j * 2 + 1) - j;
            let z = oz + random.next_int(o * 2 + 1) - o;
            let pos = [x, oy, z];
            if region.block(x, oy, z).is_air() {
                let walls = HORIZONTAL
                    .iter()
                    .filter(|&&direction| {
                        let n = offset(pos, direction);
                        region.block(n[0], n[1], n[2]).has(XFlags::SOLID)
                    })
                    .count();
                if walls == 1 {
                    let facing = chest_facing(region, pos);
                    let name = format!(
                        "minecraft:chest[facing={},type=single,waterlogged=false]",
                        facing.name()
                    );
                    safe_set(region, pos, Block::expect_named(&name));
                    if region.block(pos[0], pos[1], pos[2]).has(XFlags::CHEST) {
                        random.next_long();
                    }
                    break;
                }
            }
        }
    }

    safe_set(region, origin, Block::expect_named("minecraft:spawner"));
    if region.block(ox, oy, oz).has(XFlags::SPAWNER) {
        random.next_int(4);
    }
    true
}
