//! Search for world seeds whose strongholds have a 12-eye portal.
//!
//! For each low-48-bit seed, every stronghold's layout is generated once at its ring position
//! and checked against all 65,536 values of the upper 16 bits. This assumes the ring position
//! is not moved by the biome search, so candidates still need confirming against the real game.

use crate::eye_scan::PortalCheck;
use crate::stronghold::generate_stronghold_positions;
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

/// Candidates for every world seed whose low 48 bits are `low48`.
pub fn scan_low48(low48: u64) -> Vec<Candidate> {
    scan_low48_eyes(low48, 12)
}

/// Like [`scan_low48`], but only the first `eyes` frames (in eye roll order) must have eyes.
///
/// Fewer required eyes makes hits common, which is how the pipeline is validated against the game.
pub fn scan_low48_eyes(low48: u64, eyes: u32) -> Vec<Candidate> {
    let required = ((1u32 << eyes) - 1) as u16;
    let seed = low48 as i64;
    let mut found = Vec::new();
    for (index, pos) in generate_stronghold_positions(seed).into_iter().enumerate() {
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
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stronghold_gen::generate_stronghold as generate;
    use assert2::assert;

    const KNOWN_SEED: i64 = -4009611042014201934;

    // The known seed's stronghold is biome-shifted off its ring position, so the ring-based
    // scan cannot reach it; feeding the real start chunk exercises the same layout + scan path.
    #[test]
    fn layout_and_scan_recover_known_seed_from_real_start_chunk() {
        let low48 = KNOWN_SEED as u64 & ((1 << LOW_BITS) - 1);
        let stronghold = generate(low48 as i64, 103, 72);
        let check = PortalCheck::new(&portal_eye_requirements(&stronghold));
        assert!(check.scan_high_bits(low48) == vec![KNOWN_SEED]);
    }
}
