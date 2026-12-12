#!/usr/bin/env python3
"""Cut a small committed fixture out of a feature oracle dump.

usage: feature_fixture.py OUT.jsonl DUMP.jsonl [DUMP.jsonl ...]

The dump comes from `run_oracle.sh run --feature-out FILE --feature-all --feature-margin 400
--feature-only <placed features>`. The fixture keeps, for each ported feature, the smallest
decoration record in which it placed something, so every kind of write is covered by real game
output while the file stays small.
"""

import json
import sys

WANT = [
    ("minecraft:amethyst_geode", 2),
    ("minecraft:monster_room_deep", 1),
    ("minecraft:monster_room", 1),
    ("minecraft:lake_lava_underground", 1),
]


def main(out_path, dumps):
    best = {name: [] for name, _ in WANT}
    for path in dumps:
        with open(path) as f:
            for line in f:
                size = len(line)
                try:
                    rec = json.loads(line)
                except json.JSONDecodeError:
                    continue
                for call in rec["calls"]:
                    if call["name"] in best and call["placed"] and len(call["writes"]) > 50:
                        best[call["name"]].append((size, line))
    keep = {}
    for name, count in WANT:
        for size, line in sorted(best[name], key=lambda t: t[0]):
            if len([k for k in keep.values() if k[0] == name]) >= count:
                break
            keep.setdefault(line, (name, size))
    with open(out_path, "w") as out:
        for line in keep:
            out.write(line if line.endswith("\n") else line + "\n")
    for line, (name, size) in keep.items():
        print(name, size)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
