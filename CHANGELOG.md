# Changelog

## [0.2.0] - 2026-12-11

### Changed

- Portal eyes are now modelled as draws of the chunk's decoration stream after earlier stronghold pieces, verified against a real 1.21.11 server. The old "portal seed" search, reverse lookup, `verify` and `bench` commands are gone, and their output files are meaningless.
- `scan` checks every candidate against the game's stronghold biome search and writes candidates whose stronghold moves off its ring position to `candidates.shifted.txt`.
- `--resume` keeps the checkpoint's `--eyes` and `--output`, refuses values that contradict them, and rejects `--count`.
- Errors print their full cause, and a bad `--count` lists the accepted forms.
- GPU scan is about 60% faster on a GTX 1080 Ti (5.1G to 8.4G portal checks/s).

### Fixed

- GPU scans no longer drop hits when one launch finds more than 65,536 (`--eyes 4` or fewer).
- The checkpoint is written atomically, so a crash cannot leave it half-written.
- Ring positions round exactly like Java's `Math.round`.
