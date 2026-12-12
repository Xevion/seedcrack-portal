//! Compares the carver port with the game's carve detail dumped by the draw oracle.
//!
//! usage: `carver_compare` `ORACLE_JSONL`...
//!
//! The oracle must have run with `--carve-detail`. For every portal chunk the dump lists the
//! watched cells (inside a stronghold piece's bounding box) that some carve call claimed, with
//! the carver, its source chunk, and the block before and after. Reported separately:
//!
//! 1. claims: which carve call visited each watched cell;
//! 2. the block after carving, given the game's own block before it (isolates carvers and aquifer);
//! 3. the same under the default terrain model (stone with a bedrock floor);
//! 4. the model's bedrock answers against the game's.
//!
//! With `--noise-detail` in the dump as well, the whole pipeline is compared for every watched cell:
//!
//! 5. the block right after the noise stage (terrain density, beardifier, aquifer, ore veins);
//! 6. the block when the carvers start (adds the surface stage's bedrock floor);
//! 7. the block when the carvers are done, and for air its cause (noise or which carver).
//!
//! Layers 5 to 7 run twice: with the beardifier pieces the game recorded, and with only the
//! stronghold's own pieces (what a caller knows). The second run differs only in chunks where
//! another structure also reshapes the terrain.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "throwaway tool: fail loudly on bad input"
)]

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};

use seedcrack::carver::{
    Adaptation, AirCause, Beardifier, CarverConfig, Carvers, CellOutcome, CellReport, CellState,
    NoiseBlock, PreCarver, TerrainPiece, shell_cells,
};
use seedcrack::stronghold::ChunkPos;
use seedcrack::stronghold_gen::{Stronghold, generate_stronghold};
use serde_json::Value;

const MIN_WATCH_Y: i32 = -63;
const MAX_WATCH_Y: i32 = 319;
const SHOWN: usize = 15;

fn int(value: &Value) -> i32 {
    i32::try_from(value.as_i64().expect("integer")).expect("fits i32")
}

/// What the game did to a cell, in the carvers' terms.
fn game_outcome(pre: &str, post: &str) -> Result<CellOutcome, String> {
    if pre == post {
        return Ok(CellOutcome::Unchanged);
    }
    match post {
        "air" | "cave_air" => Ok(CellOutcome::Air),
        "water" => Ok(CellOutcome::Water),
        "lava" => Ok(CellOutcome::Lava),
        other => Err(format!("{pre} became {other}")),
    }
}

#[derive(Default)]
struct Tally {
    chunks: u64,
    watched: u64,
    game_claims: u64,
    rust_claims: u64,
    claim_missing: u64,
    claim_extra: u64,
    claim_wrong: u64,
    chunks_with_claim_mismatch: u64,
    carved: u64,
    by_game_outcome: BTreeMap<String, u64>,
    truth_pre_mismatch: BTreeMap<String, u64>,
    model_mismatch: BTreeMap<String, u64>,
    bedrock_checked: u64,
    bedrock_mismatch: BTreeMap<String, u64>,
    full_masks: u64,
    full_mask_bad: u64,
    full_mask_cells: u64,
    shown: usize,
    stages: [StageTally; 2],
    layouts: u64,
    layout_mismatch: u64,
    shell_chunks: u64,
    shell_air: u64,
    shell_mismatch: BTreeMap<String, u64>,
    shell_foreign: u64,
    bare_chunks_wrong: u64,
    bare_cells_wrong: u64,
    bare_kinds: BTreeMap<String, u64>,
    foreign_beard_chunks: u64,
    beard_chunks: u64,
    surface_blocks: BTreeMap<String, u64>,
}

/// Layers 5 to 7 for one beardifier variant.
#[derive(Default)]
struct StageTally {
    cells: u64,
    noise_checked: u64,
    noise_mismatch: BTreeMap<String, u64>,
    pre_mismatch: BTreeMap<String, u64>,
    state_mismatch: BTreeMap<String, u64>,
    cause_mismatch: BTreeMap<String, u64>,
    chunks_with_mismatch: u64,
    air_cells: u64,
}

fn main() {
    let config = CarverConfig::global().expect("carver config");
    let names: Vec<&str> = config
        .carvers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    let mut tally = Tally::default();

    for path in std::env::args().skip(1) {
        let file = std::fs::File::open(&path).expect("open oracle output");
        for line in BufReader::new(file).lines() {
            let line = line.expect("read line");
            if line.trim().is_empty() {
                continue;
            }
            let record: Value = serde_json::from_str(&line).expect("parse record");
            let (Some(seed), Some(chunk_list)) =
                (record["seed"].as_i64(), record["chunks"].as_array())
            else {
                continue;
            };
            if !chunk_list.iter().any(|chunk| chunk.get("carve").is_some()) {
                continue;
            }
            let boxes: Vec<[i32; 6]> = record["pieces"]
                .as_array()
                .expect("pieces")
                .iter()
                .map(|piece| {
                    let bb = piece["bb"].as_array().expect("bb");
                    std::array::from_fn(|index| int(&bb[index]))
                })
                .collect();
            let mut carvers = Carvers::try_new(seed).expect("carvers");
            let stronghold = regenerate(&record, seed, &boxes, &mut tally);
            for chunk in chunk_list {
                if let Some(carve) = chunk.get("carve") {
                    compare_chunk(
                        &mut carvers,
                        config,
                        &names,
                        seed,
                        &boxes,
                        chunk,
                        carve,
                        stronghold.as_ref().map(|(sh, portal)| (sh, *portal)),
                        &mut tally,
                    );
                }
            }
        }
    }

    println!(
        "chunks {}, watched cells {}, game claims {}, rust claims {}",
        tally.chunks, tally.watched, tally.game_claims, tally.rust_claims
    );
    println!(
        "claim mismatches: missing in rust {}, extra in rust {}, wrong carve call {}, chunks affected {}",
        tally.claim_missing, tally.claim_extra, tally.claim_wrong, tally.chunks_with_claim_mismatch
    );
    println!(
        "claimed cells by what the game made of them: {:?}",
        tally.by_game_outcome
    );
    println!(
        "after-carve mismatches given the game's own block before: {:?}",
        tally.truth_pre_mismatch
    );
    println!(
        "after-carve mismatches under the stone terrain model: {:?}",
        tally.model_mismatch
    );
    println!(
        "whole-chunk masks: {} chunks ({} claimed cells), {} differ",
        tally.full_masks, tally.full_mask_cells, tally.full_mask_bad
    );
    println!(
        "bedrock model: {} cells checked, mismatches {:?}",
        tally.bedrock_checked, tally.bedrock_mismatch
    );
    println!(
        "beardifier: {} chunks recorded, {} with pieces beyond the stronghold's own",
        tally.beard_chunks, tally.foreign_beard_chunks
    );
    println!(
        "surface-stage blocks over rust stone (replaceable): {:?}",
        tally.surface_blocks
    );
    println!(
        "whole function (`Carvers::air_shell_cells`): {} layouts regenerated, {} differ from the game's pieces",
        tally.layouts, tally.layout_mismatch
    );
    println!(
        "  {} chunks ({} with pieces or junctions of other structures passed in), {} air shell cells in the game, mismatches {:?}",
        tally.shell_chunks, tally.shell_foreign, tally.shell_air, tally.shell_mismatch
    );
    println!(
        "  without other structures' pieces: {} chunks differ, {} shell cells wrong, by foreign kinds {:?}",
        tally.bare_chunks_wrong, tally.bare_cells_wrong, tally.bare_kinds
    );
    for (label, stage) in ["game's beardifier", "stronghold only"]
        .iter()
        .zip(&tally.stages)
    {
        println!(
            "[{label}] cells {}, game air after carvers {}, chunks with a mismatch {}",
            stage.cells, stage.air_cells, stage.chunks_with_mismatch
        );
        println!(
            "  noise stage ({} cells recorded): {:?}",
            stage.noise_checked, stage.noise_mismatch
        );
        println!("  carvers start: {:?}", stage.pre_mismatch);
        println!("  carvers done: {:?}", stage.state_mismatch);
        println!("  air cause: {:?}", stage.cause_mismatch);
    }
}

#[expect(clippy::too_many_arguments, reason = "throwaway tool")]
fn compare_chunk(
    carvers: &mut Carvers,
    config: &'static CarverConfig,
    names: &[&str],
    seed: i64,
    boxes: &[[i32; 6]],
    chunk: &Value,
    carve: &Value,
    stronghold: Option<(&Stronghold, usize)>,
    tally: &mut Tally,
) {
    let (cx, cz) = (int(&chunk["cx"]), int(&chunk["cz"]));
    tally.chunks += 1;
    let claims = carvers.claims(ChunkPos::new(cx, cz));
    let claimers: Vec<(usize, i32, i32)> = carve["claimers"]
        .as_array()
        .expect("claimers")
        .iter()
        .map(|entry| {
            let name = entry[0]
                .as_str()
                .expect("name")
                .trim_start_matches("minecraft:");
            let index = names.iter().position(|n| *n == name).expect("known carver");
            (index, int(&entry[1]), int(&entry[2]))
        })
        .collect();
    let blocks: Vec<&str> = carve["blocks"]
        .as_array()
        .expect("blocks")
        .iter()
        .map(|name| {
            name.as_str()
                .expect("name")
                .trim_start_matches("minecraft:")
        })
        .collect();

    // The watched cells: the union of the piece boxes inside this chunk.
    let mut cells: HashMap<[i32; 3], Option<usize>> = HashMap::new();
    for b in boxes {
        let (x0, x1) = (b[0].max(cx * 16), b[3].min(cx * 16 + 15));
        let (z0, z1) = (b[2].max(cz * 16), b[5].min(cz * 16 + 15));
        let (y0, y1) = (b[1].max(MIN_WATCH_Y), b[4].min(MAX_WATCH_Y));
        for x in x0..=x1 {
            for z in z0..=z1 {
                for y in y0..=y1 {
                    cells.insert([x, y, z], None);
                }
            }
        }
    }
    tally.watched += cells.len() as u64;
    let mut claimed: Vec<([i32; 3], &str, &str)> = Vec::new();
    for entry in carve["cells"].as_array().expect("cells").chunks(6) {
        let key = [int(&entry[0]), int(&entry[1]), int(&entry[2])];
        let slot = usize::try_from(int(&entry[3])).expect("claimer index");
        *cells.get_mut(&key).expect("claimed cell is watched") = Some(slot);
        let pre = blocks[usize::try_from(int(&entry[4])).expect("pre")];
        let post = blocks[usize::try_from(int(&entry[5])).expect("post")];
        claimed.push((key, pre, post));
        tally.game_claims += 1;
    }

    let mut chunk_bad = false;
    for (&[x, y, z], slot) in &cells {
        let rust = claims.claim_at(x, y, z);
        if rust.is_some() {
            tally.rust_claims += 1;
        }
        let expected = slot.map(|slot| claimers[slot]);
        let same = match (rust, expected) {
            (None, None) => true,
            (Some(r), Some((carver, sx, sz))) => {
                r.carver == carver && r.source == ChunkPos::new(sx, sz)
            }
            _ => false,
        };
        if same {
            continue;
        }
        chunk_bad = true;
        match (rust, expected) {
            (None, Some(_)) => tally.claim_missing += 1,
            (Some(_), None) => tally.claim_extra += 1,
            _ => tally.claim_wrong += 1,
        }
        if tally.shown < SHOWN {
            tally.shown += 1;
            println!(
                "CLAIM MISMATCH seed {seed} chunk ({cx},{cz}) cell ({x},{y},{z}): rust {rust:?}, game {expected:?}"
            );
        }
    }
    tally.chunks_with_claim_mismatch += u64::from(chunk_bad);

    if let Some(words) = carve["full_mask"].as_array() {
        let game: Vec<u64> = words
            .iter()
            .map(|word| word.as_i64().expect("mask word") as u64)
            .collect();
        tally.full_masks += 1;
        tally.full_mask_cells += game
            .iter()
            .map(|word| u64::from(word.count_ones()))
            .sum::<u64>();
        if game != claims.mask_words() {
            tally.full_mask_bad += 1;
            println!("WHOLE-CHUNK MASK MISMATCH seed {seed} chunk ({cx},{cz})");
        }
    }

    // Blocks the game held before carving that are not stone or deepslate.
    let mut bedrock_cells: HashMap<[i32; 3], bool> = HashMap::new();
    let odd = carve["odd_pre"].as_array();
    if let Some(odd) = odd {
        for entry in odd.chunks(4) {
            let name = blocks[usize::try_from(int(&entry[3])).expect("pre")];
            bedrock_cells.insert(
                [int(&entry[0]), int(&entry[1]), int(&entry[2])],
                name == "bedrock",
            );
        }
    }
    let terrain = carvers.stone_terrain();
    for &[x, y, z] in cells.keys() {
        if y > -59 || odd.is_none() {
            continue;
        }
        tally.bedrock_checked += 1;
        let game = bedrock_cells.get(&[x, y, z]).copied().unwrap_or(false);
        let rust = !terrain(x, y, z);
        if game != rust {
            *tally
                .bedrock_mismatch
                .entry(format!("game {game}, rust {rust}"))
                .or_default() += 1;
        }
    }

    let positions: Vec<[i32; 3]> = claimed.iter().map(|cell| cell.0).collect();
    let index_of: HashMap<[i32; 3], usize> = positions
        .iter()
        .enumerate()
        .map(|(index, position)| (*position, index))
        .collect();
    let truth = carvers.classify(&claims, &positions, |x, y, z| {
        config.replaceable.contains(claimed[index_of[&[x, y, z]]].1)
    });
    let model = carvers.classify(&claims, &positions, terrain);
    for (index, (position, pre, post)) in claimed.iter().enumerate() {
        let game = match game_outcome(pre, post) {
            Ok(outcome) => outcome,
            Err(why) => {
                *tally.truth_pre_mismatch.entry(why).or_default() += 1;
                continue;
            }
        };
        tally.carved += 1;
        *tally
            .by_game_outcome
            .entry(format!("{game:?}"))
            .or_default() += 1;
        for (label, rust, bucket) in [
            ("truth", truth[index], &mut tally.truth_pre_mismatch),
            ("model", model[index], &mut tally.model_mismatch),
        ] {
            // Water that stays water is the same block whether or not the carver touched it.
            let ambiguous = *pre == "water" && *post == "water" && rust == CellOutcome::Water;
            if rust == game || ambiguous {
                continue;
            }
            let key = format!("{pre}->{post}: rust {rust:?}");
            *bucket.entry(key).or_default() += 1;
            if tally.shown < SHOWN {
                tally.shown += 1;
                println!(
                    "{label} MISMATCH seed {seed} chunk ({cx},{cz}) cell {position:?} {pre}->{post}: rust {rust:?}"
                );
            }
        }
    }

    if odd.is_some() && chunk.get("noise").is_some() {
        compare_stages(
            carvers, config, seed, boxes, chunk, &blocks, carve, &cells, stronghold, tally,
        );
    }
}

/// The stronghold the record describes, regenerated from its start chunk.
fn regenerate(
    record: &Value,
    seed: i64,
    boxes: &[[i32; 6]],
    tally: &mut Tally,
) -> Option<(Stronghold, usize)> {
    let start = record["start"].as_array()?;
    let portal = usize::try_from(record["portal"].as_i64()?).ok()?;
    let stronghold = generate_stronghold(seed, int(&start[0]), int(&start[1]));
    tally.layouts += 1;
    let same = stronghold.pieces.len() == boxes.len()
        && stronghold.portal_room == portal
        && stronghold.pieces.iter().zip(boxes).all(|(piece, b)| {
            [
                piece.bb.min_x,
                piece.bb.min_y,
                piece.bb.min_z,
                piece.bb.max_x,
                piece.bb.max_y,
                piece.bb.max_z,
            ] == *b
        });
    if !same {
        tally.layout_mismatch += 1;
        return None;
    }
    Some((stronghold, portal))
}

fn parse_adaptation(name: &str) -> Adaptation {
    match name {
        "BURY" => Adaptation::Bury,
        "BEARD_THIN" => Adaptation::BeardThin,
        "BEARD_BOX" => Adaptation::BeardBox,
        "ENCAPSULATE" => Adaptation::Encapsulate,
        other => panic!("unknown terrain adjustment {other}"),
    }
}

/// The class of a game block in the pipeline's terms: `None` for blocks the surface stage placed.
fn game_pre(name: &str) -> Result<PreCarver, &str> {
    Ok(match name {
        "air" | "cave_air" => PreCarver::Air,
        "water" => PreCarver::Water,
        "lava" => PreCarver::Lava,
        "bedrock" => PreCarver::Bedrock,
        "stone" | "deepslate" => PreCarver::Stone,
        "copper_ore" => PreCarver::Vein("minecraft:copper_ore"),
        "raw_copper_block" => PreCarver::Vein("minecraft:raw_copper_block"),
        "granite" => PreCarver::Vein("minecraft:granite"),
        "deepslate_iron_ore" => PreCarver::Vein("minecraft:deepslate_iron_ore"),
        "raw_iron_block" => PreCarver::Vein("minecraft:raw_iron_block"),
        "tuff" => PreCarver::Vein("minecraft:tuff"),
        other => return Err(other),
    })
}

fn state_of(block: &str) -> CellState {
    match block {
        "air" | "cave_air" => CellState::Air(AirCause::Noise),
        "water" => CellState::Water,
        "lava" => CellState::Lava,
        _ => CellState::Solid,
    }
}

#[expect(clippy::too_many_arguments, reason = "throwaway tool")]
fn compare_stages(
    carvers: &mut Carvers,
    config: &'static CarverConfig,
    seed: i64,
    boxes: &[[i32; 6]],
    chunk: &Value,
    blocks: &[&str],
    carve: &Value,
    cells: &HashMap<[i32; 3], Option<usize>>,
    stronghold: Option<(&Stronghold, usize)>,
    tally: &mut Tally,
) {
    let (cx, cz) = (int(&chunk["cx"]), int(&chunk["cz"]));
    let chunk_pos = ChunkPos::new(cx, cz);
    let noise = &chunk["noise"];

    // The game's blocks: before the carvers (stone and deepslate unless listed) and after.
    let mut pre_block: HashMap<[i32; 3], &str> = HashMap::new();
    for entry in carve["odd_pre"].as_array().expect("odd_pre").chunks(4) {
        pre_block.insert(
            [int(&entry[0]), int(&entry[1]), int(&entry[2])],
            blocks[usize::try_from(int(&entry[3])).expect("pre")],
        );
    }
    let mut final_block: HashMap<[i32; 3], &str> = HashMap::new();
    let mut claimer: HashMap<[i32; 3], usize> = HashMap::new();
    for entry in carve["cells"].as_array().expect("cells").chunks(6) {
        let key = [int(&entry[0]), int(&entry[1]), int(&entry[2])];
        final_block.insert(key, blocks[usize::try_from(int(&entry[5])).expect("post")]);
        claimer.insert(key, usize::try_from(int(&entry[3])).expect("claimer"));
    }
    let claimers = carve["claimers"].as_array().expect("claimers");

    let noise_names: Vec<&str> = noise["blocks"]
        .as_array()
        .expect("blocks")
        .iter()
        .map(|name| {
            name.as_str()
                .expect("name")
                .trim_start_matches("minecraft:")
        })
        .collect();
    let mut noise_block: HashMap<[i32; 3], &str> = HashMap::new();
    for entry in noise["cells"].as_array().expect("cells").chunks(4) {
        noise_block.insert(
            [int(&entry[0]), int(&entry[1]), int(&entry[2])],
            noise_names[usize::try_from(int(&entry[3])).expect("noise block")],
        );
    }

    let recorded: Vec<TerrainPiece> = noise["beard"]["pieces"]
        .as_array()
        .map(|pieces| {
            pieces
                .iter()
                .map(|piece| TerrainPiece {
                    min: [int(&piece[1]), int(&piece[2]), int(&piece[3])],
                    max: [int(&piece[4]), int(&piece[5]), int(&piece[6])],
                    adaptation: parse_adaptation(piece[0].as_str().expect("kind")),
                    ground_level_delta: int(&piece[7]),
                })
                .collect()
        })
        .unwrap_or_default();
    let junctions: Vec<[i32; 3]> = noise["beard"]["junctions"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|junction| [int(&junction[0]), int(&junction[1]), int(&junction[2])])
                .collect()
        })
        .unwrap_or_default();
    let own: Vec<TerrainPiece> = boxes
        .iter()
        .map(|b| TerrainPiece {
            min: [b[0], b[1], b[2]],
            max: [b[3], b[4], b[5]],
            adaptation: Adaptation::Bury,
            ground_level_delta: 0,
        })
        .collect();
    let near = |piece: &TerrainPiece| {
        piece.max[0] >= cx * 16 - 12
            && piece.min[0] <= cx * 16 + 27
            && piece.max[2] >= cz * 16 - 12
            && piece.min[2] <= cz * 16 + 27
    };
    let own_near: Vec<TerrainPiece> = own.iter().copied().filter(near).collect();
    tally.beard_chunks += 1;
    let same_beard = {
        let mut a = recorded.clone();
        let mut b = own_near;
        let key = |piece: &TerrainPiece| (piece.min, piece.max);
        a.sort_by_key(key);
        b.sort_by_key(key);
        a == b && junctions.is_empty()
    };
    tally.foreign_beard_chunks += u64::from(!same_beard);

    let game_cause = |position: &[i32; 3]| -> AirCause {
        let pre = pre_block.get(position).copied().unwrap_or("stone");
        if matches!(game_pre(pre), Ok(PreCarver::Air)) {
            return AirCause::Noise;
        }
        let Some(&slot) = claimer.get(position) else {
            return AirCause::Noise;
        };
        let name = claimers[slot][0]
            .as_str()
            .expect("carver")
            .trim_start_matches("minecraft:");
        config
            .carvers
            .iter()
            .find(|(known, _)| known == name)
            .map(|(known, _)| AirCause::Carver(known.as_str()))
            .expect("known carver")
    };

    if let Some((stronghold, portal)) = stronghold {
        let foreign: Vec<TerrainPiece> = recorded
            .iter()
            .copied()
            .filter(|piece| !own.iter().any(|o| (o.min, o.max) == (piece.min, piece.max)))
            .collect();
        tally.shell_chunks += 1;
        tally.shell_foreign += u64::from(!foreign.is_empty() || !junctions.is_empty());
        let rust = carvers.air_shell_cells(stronghold, chunk_pos, &foreign, &junctions);
        let mut game = Vec::new();
        for (index, piece) in stronghold.pieces[..portal].iter().enumerate() {
            for position in shell_cells(&piece.bb, chunk_pos, config) {
                let block = final_block
                    .get(&position)
                    .or_else(|| pre_block.get(&position))
                    .copied()
                    .unwrap_or("stone");
                if matches!(state_of(block), CellState::Air(_)) {
                    game.push((index, position, game_cause(&position)));
                }
            }
        }
        tally.shell_air += game.len() as u64;
        let mut rust: Vec<_> = rust
            .iter()
            .map(|cell| (cell.piece, cell.pos, cell.cause))
            .collect();
        let key = |entry: &(usize, [i32; 3], AirCause)| (entry.0, entry.1);
        rust.sort_by_key(key);
        game.sort_by_key(key);
        let bare: Vec<_> = carvers
            .air_shell_cells(stronghold, chunk_pos, &[], &[])
            .iter()
            .map(|cell| (cell.piece, cell.pos, cell.cause))
            .collect();
        let wrong = bare.iter().filter(|cell| !game.contains(cell)).count()
            + game.iter().filter(|cell| !bare.contains(cell)).count();
        if wrong > 0 {
            tally.bare_chunks_wrong += 1;
            tally.bare_cells_wrong += wrong as u64;
            let mut kinds: Vec<String> = foreign
                .iter()
                .map(|piece| format!("{:?}", piece.adaptation))
                .collect();
            kinds.sort();
            kinds.dedup();
            if !junctions.is_empty() {
                kinds.push("junctions".to_owned());
            }
            *tally.bare_kinds.entry(kinds.join("+")).or_default() += 1;
        }
        if rust != game {
            let extra = rust.iter().filter(|cell| !game.contains(cell)).count();
            let missing = game.iter().filter(|cell| !rust.contains(cell)).count();
            *tally
                .shell_mismatch
                .entry(format!("rust-only {extra}, game-only {missing}"))
                .or_default() += 1;
            if tally.shown < SHOWN {
                tally.shown += 1;
                println!("SHELL MISMATCH seed {seed} chunk ({cx},{cz})");
            }
        }
    }

    let positions: Vec<[i32; 3]> = cells.keys().copied().collect();
    let variants = [
        Beardifier::new(chunk_pos, &recorded, &junctions),
        Beardifier::new(chunk_pos, &own, &[]),
    ];
    for (variant, beard) in variants.iter().enumerate() {
        let reports: Vec<CellReport> = carvers.cell_blocks(chunk_pos, &positions, beard);
        let stage = &mut tally.stages[variant];
        let mut chunk_bad = false;
        for (&position, report) in positions.iter().zip(&reports) {
            stage.cells += 1;
            let pre_name = pre_block.get(&position).copied();
            let game_pre_block = pre_name.unwrap_or("stone");
            let game_final = final_block
                .get(&position)
                .copied()
                .unwrap_or(game_pre_block);

            // Layer 5: after the noise stage.
            if noise["cells"].is_array() {
                stage.noise_checked += 1;
                let game = noise_block.get(&position).copied().unwrap_or("stone");
                let expected = match game_pre(game) {
                    Ok(PreCarver::Air) => NoiseBlock::Air,
                    Ok(PreCarver::Water) => NoiseBlock::Water,
                    Ok(PreCarver::Lava) => NoiseBlock::Lava,
                    Ok(PreCarver::Stone) => NoiseBlock::Stone,
                    Ok(PreCarver::Vein(name)) => NoiseBlock::Vein(name),
                    Ok(PreCarver::Bedrock) | Err(_) => NoiseBlock::Vein("unexpected block"),
                };
                if report.noise != expected {
                    chunk_bad = true;
                    let key = format!("game {game}, rust {:?}", report.noise);
                    *stage.noise_mismatch.entry(key).or_default() += 1;
                    if tally.shown < SHOWN {
                        tally.shown += 1;
                        println!(
                            "NOISE MISMATCH variant {variant} seed {seed} chunk ({cx},{cz}) cell {position:?}: game {game}, rust {:?}",
                            report.noise
                        );
                    }
                }
            }

            // Layer 6: when the carvers start.
            let pre_ok = match game_pre(game_pre_block) {
                Ok(expected) => report.pre == expected,
                Err(surface) => {
                    // A block the surface stage laid over stone: fine when stone was predicted
                    // and carvers may replace it.
                    let ok = report.pre == PreCarver::Stone && config.replaceable.contains(surface);
                    if ok && variant == 0 {
                        *tally.surface_blocks.entry(surface.to_owned()).or_default() += 1;
                    }
                    ok
                }
            };
            if !pre_ok {
                chunk_bad = true;
                let key = format!("game {game_pre_block}, rust {:?}", report.pre);
                *stage.pre_mismatch.entry(key).or_default() += 1;
                if tally.shown < SHOWN {
                    tally.shown += 1;
                    println!(
                        "PRE MISMATCH variant {variant} seed {seed} chunk ({cx},{cz}) cell {position:?}: game {game_pre_block}, rust {:?}",
                        report.pre
                    );
                }
            }

            // Layer 7: when the carvers are done.
            let expected = state_of(game_final);
            let air = matches!(expected, CellState::Air(_));
            stage.air_cells += u64::from(air);
            let same_state = match (report.state, expected) {
                (CellState::Air(_), CellState::Air(_)) => true,
                (a, b) => a == b,
            };
            if !same_state {
                chunk_bad = true;
                let key = format!("game {game_final}, rust {:?}", report.state);
                *stage.state_mismatch.entry(key).or_default() += 1;
                if tally.shown < SHOWN {
                    tally.shown += 1;
                    println!(
                        "STATE MISMATCH variant {variant} seed {seed} chunk ({cx},{cz}) cell {position:?}: pre {game_pre_block}, game {game_final}, rust {:?} (pre {:?})",
                        report.state, report.pre
                    );
                }
            } else if let (CellState::Air(rust), true) = (report.state, air) {
                let game_cause = game_cause(&position);
                let same = match (rust, game_cause) {
                    (AirCause::Noise, AirCause::Noise) => true,
                    (AirCause::Carver(a), AirCause::Carver(b)) => a == b,
                    _ => false,
                };
                if !same {
                    chunk_bad = true;
                    *stage
                        .cause_mismatch
                        .entry(format!("game {game_cause:?}, rust {rust:?}"))
                        .or_default() += 1;
                }
            }
        }
        stage.chunks_with_mismatch += u64::from(chunk_bad);
    }
}
