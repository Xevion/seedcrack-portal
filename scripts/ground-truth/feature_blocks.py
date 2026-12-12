"""Write src/features/block_table.rs from the oracle's block dump.

usage: feature_blocks.py BLOCKS_JSON OUT_RS

BLOCKS_JSON is `<file>.blocks.json`, written next to the feature index by
`run_oracle.sh run --dump-feature-index <file>`.
"""
import json
import sys


def normalize(state):
    inner = state.removeprefix("Block{")
    name, _, rest = inner.partition("}")
    return name + rest


def main():
    src, out = sys.argv[1], sys.argv[2]
    with open(src, encoding="utf-8") as f:
        states = json.load(f)
    lines = ["/// `(state, flags)` of every block the ports write, as the game reports them.", "const BLOCK_TABLE: &[(&str, u64)] = &["]
    for state, flags in states:
        lines.append(f'    ("{normalize(state)}", {flags}),')
    lines.append("];")
    with open(out, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
