#!/usr/bin/env python3
"""Cut a small committed fixture out of a mineshaft oracle dump.

usage: mineshaft_fixture.py OUT.jsonl [--force SEED:CX:CZ ...] DUMP.jsonl [DUMP.jsonl ...]

--force keeps a chunk regardless of what it covers, for the cases that once broke the port:
a spider corridor continued from an earlier chunk, a piece skipped for its biome, a biome
lookup decided by search-tree tie order, and cave air written into an all-air section.

The dump comes from `run_oracle.sh run --mineshaft-out FILE --mineshaft-survey N`. The fixture
keeps a handful of chunks that between them show every kind of write (chains, spawners, cobwebs,
rails, dark oak, several starts in one chunk), trimmed to the heights a placement can read, the
starts that decorate them, and some survey candidates (valid and rejected) for placement checks.
"""

import json
import sys

WANT = [
    "minecraft:iron_chain",
    "minecraft:spawner",
    "minecraft:cobweb",
    "minecraft:rail",
    "minecraft:wall_torch",
    "minecraft:dark_oak_planks",
    "minecraft:oak_log",
]
CHUNKS = 12
CANDIDATES = 120


def trim(place, lo, hi):
    h = place["y_hi"] - place["y_lo"] + 1
    cells = []
    for pal, length in zip(place["pre"][0::2], place["pre"][1::2]):
        cells.extend([pal] * length)
    runs = []
    for column in range(256):
        col = cells[column * h : (column + 1) * h][lo - place["y_lo"] : hi - place["y_lo"] + 1]
        start = 0
        for i in range(1, len(col) + 1):
            if i == len(col) or col[i] != col[start]:
                runs += [col[start], i - start]
                start = i
    for y in place["diff"][1::4]:
        assert lo <= y <= hi, "write outside the trimmed window"
    place = dict(place, pre=runs, y_lo=lo, y_hi=hi)
    place.pop("watched_changed", None)
    place.pop("watched_cells", None)
    return place


def main(out_path, dumps, forced):
    starts, places, candidates = {}, {}, []
    for path in dumps:
        with open(path) as f:
            for line in f:
                try:
                    rec = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if rec["kind"] == "start":
                    starts[(rec["seed"], rec["sx"], rec["sz"])] = rec
                elif rec["kind"] == "place":
                    places.setdefault((rec["seed"], rec["cx"], rec["cz"]), []).append(rec)
                else:
                    candidates.append(rec)

    def names(chunk):
        found = set()
        for place in chunk:
            found.update(place["palette"][p]["n"] for p in place["diff"][3::4])
        return found

    chosen, covered = list(forced), set()
    ranked = sorted(places.items(), key=lambda kv: (len(kv[1]) == 1, len(kv[1][0]["diff"])))
    for key, chunk in ranked:
        if len(chosen) >= CHUNKS:
            break
        gain = (names(chunk) & set(WANT)) - covered
        multi = len(chunk) > 1 and not any(len(places[k]) > 1 for k in chosen)
        if gain or multi:
            chosen.append(key)
            covered |= gain
    out = []
    used_starts = set()
    for key in chosen:
        chunk = sorted(places[key], key=lambda p: p["order"])
        lo, hi = None, None
        for place in chunk:
            start = starts[(place["seed"], place["sx"], place["sz"])]
            used_starts.add((start["seed"], start["sx"], start["sz"]))
            cx0, cz0 = place["cx"] * 16, place["cz"] * 16
            for piece in start["pieces"]:
                x0, y0, z0, x1, y1, z1 = piece["bb"]
                if x1 >= cx0 and x0 <= cx0 + 15 and z1 >= cz0 and z0 <= cz0 + 15:
                    lo = y0 if lo is None else min(lo, y0)
                    hi = y1 if hi is None else max(hi, y1)
        lo = max(chunk[0]["y_lo"], lo - 22)
        hi = min(chunk[0]["y_hi"], hi + 52)
        for index, place in enumerate(chunk):
            kept = trim(place, lo, hi)
            if index > 0:
                kept["pre"] = []
            out.append(kept)
    for key in sorted(used_starts):
        out.append(starts[key])
    valid = [c for c in candidates if c["normal"] or c["mesa"]]
    invalid = [c for c in candidates if not (c["normal"] or c["mesa"])]
    out.extend(valid[: CANDIDATES // 3] + invalid[: CANDIDATES - CANDIDATES // 3])
    with open(out_path, "w") as f:
        for rec in out:
            f.write(json.dumps(rec, separators=(",", ":")) + "\n")
    print(f"{len(chosen)} chunks, {len(used_starts)} starts, covered {sorted(covered)}")


if __name__ == "__main__":
    forced, dumps, args = [], [], iter(sys.argv[2:])
    for arg in args:
        if arg == "--force":
            seed, cx, cz = next(args).split(":")
            forced.append((int(seed), int(cx), int(cz)))
        else:
            dumps.append(arg)
    main(sys.argv[1], dumps, forced)
