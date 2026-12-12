//! Search for world seeds whose strongholds have a 12-eye portal.
//!
//! For each low-48-bit seed, a stronghold's layout is generated once at the start chunk its
//! biome search is predicted to pick, and checked against all 65,536 values of the upper 16
//! bits. The prediction holds for about a third of the strongholds scanned, so candidates still
//! need confirming against the real biome search.

use crate::biome::{pick_within, predicted_start};
use crate::eye_scan::PortalCheck;
use crate::stronghold::{ChunkPos, generate_ring_strongholds};
use crate::stronghold_gen::{
    generate_stronghold, generate_stronghold_prefix, portal_eye_requirements,
    portal_frame_positions,
};

/// A world seed predicted to give a stronghold portal with all 12 eyes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub world_seed: i64,
    pub stronghold_index: usize,
    pub chunk_x: i32,
    pub chunk_z: i32,
    /// Block position of each required frame, in eye roll order.
    pub frames: Vec<(i32, i32, i32)>,
}

pub const LOW_BITS: u32 = 48;

/// The strongholds of `low48` whose pick is at most `max_pick`, each with its predicted start
/// chunk.
///
/// A smaller pick needs fewer preferred quarts for the prediction to be real, so `max_pick`
/// trades how many strongholds are scanned against how often a scanned one is real.
pub fn scan_targets(low48: u64, max_pick: u32) -> impl Iterator<Item = (usize, ChunkPos)> {
    generate_ring_strongholds(low48 as i64)
        .into_iter()
        .enumerate()
        .filter_map(move |(index, stronghold)| {
            let pick = pick_within(stronghold.search_seed, max_pick)?;
            Some((index, predicted_start(stronghold.ring, pick)))
        })
}

/// Candidates among the world seeds whose low 48 bits are `low48`, and the layouts scanned.
///
/// Only the first `eyes` frames (in eye roll order) must have eyes. Fewer required eyes makes
/// hits common, which is how the pipeline is validated against the game.
pub fn scan_low48_eyes(low48: u64, eyes: u32, max_pick: u32) -> (Vec<Candidate>, u64) {
    let required = ((1u32 << eyes) - 1) as u16;
    let seed = low48 as i64;
    let mut found = Vec::new();
    let mut layouts = 0;
    for (index, pos) in scan_targets(low48, max_pick) {
        layouts += 1;
        let stronghold = generate_stronghold_prefix(seed, pos.x, pos.z);
        let mut reqs = portal_eye_requirements(&stronghold);
        for req in &mut reqs {
            req.eye_mask &= required;
        }
        let check = PortalCheck::new(&reqs);
        let hits = check.scan_high_bits(low48);
        if hits.is_empty() {
            continue;
        }
        let stronghold = generate_stronghold(seed, pos.x, pos.z);
        let all = portal_frame_positions(&stronghold.pieces[stronghold.portal_room]);
        let frames: Vec<_> = (0..eyes as usize).map(|l| all[l]).collect();
        found.extend(hits.into_iter().map(|world_seed| Candidate {
            world_seed,
            stronghold_index: index,
            chunk_x: pos.x,
            chunk_z: pos.z,
            frames: frames.clone(),
        }));
    }
    (found, layouts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::biome::MAX_PICK;
    use crate::stronghold_gen::generate_stronghold as generate;
    use assert2::assert;

    const KNOWN_SEED: i64 = -4009611042014201934;

    // The known seed's portal is in stronghold 0, which the game starts at chunk (103, 72)
    #[test]
    fn predicted_start_and_scan_recover_the_known_seed() {
        let low48 = KNOWN_SEED as u64 & ((1 << LOW_BITS) - 1);
        let (index, start) = scan_targets(low48, MAX_PICK).next().unwrap();
        assert!((index, start) == (0, ChunkPos::new(103, 72)));
        let stronghold = generate(low48 as i64, start.x, start.z);
        let check = PortalCheck::new(&portal_eye_requirements(&stronghold));
        assert!(check.scan_high_bits(low48) == vec![KNOWN_SEED]);
    }
}
