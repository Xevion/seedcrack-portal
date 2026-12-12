#!/usr/bin/env python3
"""Cut a small committed fixture out of an iso-order stronghold dump.

usage: chain_fixture.py OUT.jsonl DUMP.jsonl [DUMP.jsonl ...]

The dump comes from `run_oracle.sh run --order iso --census --air-cells --out FILE`. For each
kind of air the fixture should cover, it keeps the smallest records in which that kind shows
up, and drops every field the chain comparison does not read: the pieces' boxes, the portal
index, the start chunk and the air cells of the pieces before the portal room.
"""

import json
import sys

WANT = [
    ("mineshaft", lambda cause: "structure / minecraft:mineshaft" in cause, 1),
    ("trial chamber", lambda cause: "trial_chambers" in cause, 1),
    ("geode", lambda cause: "amethyst_geode]" in cause, 1),
    ("neighbour geode", lambda cause: "amethyst_geode]@neighbor" in cause, 1),
    ("monster room", lambda cause: "monster_room]" in cause, 1),
    ("deep monster room", lambda cause: "monster_room_deep" in cause, 1),
    ("lava lake", lambda cause: "lake_lava_underground]" in cause, 1),
    ("neighbour lava lake", lambda cause: "lake_lava_underground]@neighbor" in cause, 1),
    ("canyon", lambda cause: cause == "carver:minecraft:canyon", 1),
    ("cave", lambda cause: cause == "carver:minecraft:cave", 1),
    ("extra cave", lambda cause: cause == "carver:minecraft:cave_extra_underground", 1),
    ("noise cave", lambda cause: cause.startswith("noise:"), 1),
]
# Strongholds kept whatever their air: each was once a disagreement with the game.
PINNED = [
    (3242388319148876581, 71, "large dripstone before the stronghold"),
    (-6285259449865795759, 106, "spider corridor shared by two chunks"),
    (-6285259449865795759, 125, "spider corridor shared by two chunks"),
    (-3243444712462833794, 40, "monster room beside earlier stronghold writes"),
]


def trim(record):
    portal = record["portal"]
    chunks = []
    for chunk in record["chunks"]:
        pieces = []
        for occurrence in chunk["occurrences"]:
            for piece in occurrence["pieces"]:
                if piece["idx"] < portal:
                    cells = [
                        {k: cell[k] for k in ("x", "y", "z", "cause")}
                        for cell in piece["air_cells"]
                    ]
                    pieces.append({"idx": piece["idx"], "air_cells": cells})
        chunks.append(
            {"cx": chunk["cx"], "cz": chunk["cz"], "occurrences": [{"pieces": pieces}]}
        )
    return {
        "seed": record["seed"],
        "index": record["index"],
        "start": record["start"],
        "portal": portal,
        "pieces": [{"id": p["id"], "bb": p["bb"]} for p in record["pieces"]],
        "chunks": chunks,
    }


def causes(record):
    for chunk in record["chunks"]:
        for occurrence in chunk["occurrences"]:
            for piece in occurrence["pieces"]:
                if piece["idx"] < record["portal"]:
                    for cell in piece["air_cells"]:
                        yield cell["cause"]


def main(out_path, dumps):
    records = []
    for path in dumps:
        with open(path) as f:
            for line in f:
                try:
                    record = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if "error" in record or "chunks" not in record:
                    continue
                trimmed = trim(record)
                records.append((len(json.dumps(trimmed)), record, trimmed))
    records.sort(key=lambda r: r[0])
    keep = {}
    for seed, index, name in PINNED:
        for size, record, trimmed in records:
            if (record["seed"], record["index"]) == (seed, index):
                keep[(seed, index)] = (name, size, trimmed)
                break
    for name, test, count in WANT:
        found = 0
        for size, record, trimmed in records:
            key = (record["seed"], record["index"])
            if key in keep:
                continue
            if any(test(cause) for cause in causes(record)):
                keep[key] = (name, size, trimmed)
                found += 1
                if found >= count:
                    break
    second = 0
    for size, record, trimmed in records:
        key = (record["seed"], record["index"])
        if key in keep or len(record["chunks"]) < 2:
            continue
        if all(
            any(True for _ in causes({"portal": record["portal"], "chunks": [chunk]}))
            for chunk in record["chunks"][:2]
        ):
            keep[key] = ("two chunks with air", size, trimmed)
            second += 1
            if second >= 2:
                break
    with open(out_path, "w") as out:
        for _, _, trimmed in keep.values():
            out.write(json.dumps(trimmed, separators=(",", ":")) + "\n")
    for key, (name, size, _) in keep.items():
        print(key, name, size)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
