#!/usr/bin/env python3
"""Cut a small committed fixture out of jigsaw oracle dumps.

usage: jigsaw_fixture.py OUT.jsonl [--force SEED:CX:CZ ...] DUMP.jsonl [DUMP.jsonl ...]

--force keeps a chunk regardless of what it covers, for the cases that once broke the port:
an existing protected block in the way of a template block.

The dumps come from `run_oracle.sh run --mineshaft-out FILE --jigsaw-survey N` (trial chambers by
default, `--jigsaw-structure ancient_city` for cities). The fixture keeps a few starts, the
chunks they decorate that show the most kinds of writes (trimmed to the heights their pieces
reach), the beardifier inputs of chunks around them, and survey candidates (valid and rejected).
"""

import json
import sys

WANT = [
    "minecraft:vault",
    "minecraft:trial_spawner",
    "minecraft:waxed_oxidized_copper_bulb",
    "minecraft:waxed_weathered_copper_bulb",
    "minecraft:waxed_exposed_copper_bulb",
    "minecraft:chest",
    "minecraft:water",
    "minecraft:spawner",
    "minecraft:air",
]
CHUNKS = 8
BEARDS = 40
CANDIDATES = {"minecraft:trial_chambers": 70, "minecraft:ancient_city": 45}
TRIAL_STARTS = 3
CITY_STARTS = 2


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
    for key in ("watched_changed", "watched_cells", "hm_pre", "hm_post", "carved_diff"):
        place.pop(key, None)
    place["hm_pre"] = [0] * 256
    place["hm_post"] = [0] * 256
    return place


def main(out_path, dumps, forced):
    starts, places, candidates, beards = {}, {}, [], []
    for path in dumps:
        with open(path) as f:
            for line in f:
                try:
                    rec = json.loads(line)
                except json.JSONDecodeError:
                    continue
                kind = rec["kind"]
                if kind == "start":
                    starts[(rec["seed"], rec["sx"], rec["sz"], rec["structure"])] = rec
                elif kind == "place":
                    places.setdefault((rec["seed"], rec["cx"], rec["cz"]), []).append(rec)
                elif kind == "beard":
                    beards.append(rec)
                elif kind == "jigsaw_candidate":
                    candidates.append(rec)

    def names(chunk):
        found = set()
        for place in chunk:
            found.update(place["palette"][p]["n"] for p in place["diff"][3::4])
        return found

    trial = sorted(
        (s for s in starts.values() if s["structure"] == "minecraft:trial_chambers"),
        key=lambda s: len(s["pieces"]),
    )
    cities = sorted(
        (s for s in starts.values() if s["structure"] == "minecraft:ancient_city"),
        key=lambda s: len(s["pieces"]),
    )
    # One small start per world first, so several seeds are covered.
    seen, picked = set(), []
    for s in trial:
        if s["seed"] not in seen and len(picked) < TRIAL_STARTS:
            seen.add(s["seed"])
            picked.append(s)
    picked += cities[:CITY_STARTS]
    for seed, cx, cz in forced:
        for place in places[(seed, cx, cz)]:
            key = (seed, place["sx"], place["sz"], "minecraft:trial_chambers")
            if starts[key] not in picked:
                picked.append(starts[key])
    used = {(s["seed"], s["sx"], s["sz"], s["structure"]) for s in picked}

    ranked = sorted(places.items(), key=lambda kv: (len(kv[1]) == 1, len(kv[1][0]["diff"])))
    chosen, covered = list(forced), set()
    for key, chunk in ranked:
        if len(chosen) >= CHUNKS:
            break
        if key in chosen or not all((p["seed"], p["sx"], p["sz"], "minecraft:trial_chambers") in used for p in chunk):
            continue
        gain = (names(chunk) & set(WANT)) - covered
        multi = len(chunk) > 1 and not any(len(places[k]) > 1 for k in chosen)
        if gain or multi:
            chosen.append(key)
            covered |= gain
    out = []
    for key in chosen:
        chunk = sorted(places[key], key=lambda p: p["order"])
        lo, hi = None, None
        for place in chunk:
            start = starts[(place["seed"], place["sx"], place["sz"], "minecraft:trial_chambers")]
            cx0, cz0 = place["cx"] * 16, place["cz"] * 16
            for piece in start["pieces"]:
                x0, y0, z0, x1, y1, z1 = piece["bb"]
                if x1 >= cx0 and x0 <= cx0 + 15 and z1 >= cz0 and z0 <= cz0 + 15:
                    lo = y0 if lo is None else min(lo, y0)
                    hi = y1 if hi is None else max(hi, y1)
        lo = max(chunk[0]["y_lo"], lo)
        hi = min(chunk[0]["y_hi"], hi)
        for index, place in enumerate(chunk):
            kept = trim(place, lo, hi)
            if index > 0:
                kept["pre"] = []
            out.append(kept)

    for s in picked:
        out.append(s)

    def near_start(b):
        for s in picked:
            if s["seed"] != b["seed"]:
                continue
            x0 = min(p["bb"][0] for p in s["pieces"]) >> 4
            x1 = max(p["bb"][3] for p in s["pieces"]) >> 4
            z0 = min(p["bb"][2] for p in s["pieces"]) >> 4
            z1 = max(p["bb"][5] for p in s["pieces"]) >> 4
            if x0 - 2 <= b["cx"] <= x1 + 2 and z0 - 2 <= b["cz"] <= z1 + 2:
                return True
        return False

    def weight(b):
        return len(b["pieces"]) + len(b["junctions"])

    useful = [b for b in beards if near_start(b) and weight(b) > 0]
    useful.sort(key=weight)
    step = max(1, len(useful) // BEARDS)
    out.extend(useful[::step][:BEARDS])
    for structure, count in CANDIDATES.items():
        pool = [c for c in candidates if c["structure"] == structure]
        valid = [c for c in pool if c["valid"]]
        invalid = [c for c in pool if not c["valid"]]
        out.extend(valid[: count // 3] + invalid[: count - count // 3])
    with open(out_path, "w") as f:
        for rec in out:
            f.write(json.dumps(rec, separators=(",", ":")) + "\n")
    print(f"{len(chosen)} chunks, {len(picked)} starts, covered {sorted(covered)}")


if __name__ == "__main__":
    forced, dumps, args = [], [], iter(sys.argv[2:])
    for arg in args:
        if arg == "--force":
            seed, cx, cz = next(args).split(":")
            forced.append((int(seed), int(cx), int(cz)))
        else:
            dumps.append(arg)
    main(sys.argv[1], dumps, forced)
