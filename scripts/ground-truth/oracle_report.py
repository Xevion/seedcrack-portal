"""Join the draw oracle's JSON lines with the Rust prediction and report mismatches and causes.

usage: oracle_report.py ORACLE_JSONL --predict PATH_TO_oracle_predict [--truth DIR] [--json OUT]

The predictor is `cargo run --release --example oracle_predict`; its path is passed in so a scratch
target dir can be used.
"""
import argparse
import collections
import json
import os
import re
import subprocess
import sys

SELECTOR_FREE = {"minecraft:shfc"}  # FillerCorridor draws nothing


def load(path):
    with open(path) as f:
        return [json.loads(line) for line in f if line.strip()]


def predict(binary, requests):
    text = "\n".join(json.dumps(r) for r in requests) + "\n"
    out = subprocess.run([binary], input=text, capture_output=True, text=True, check=True).stdout
    return [json.loads(line) for line in out.splitlines() if line.strip()]


def norm_cause(c):
    neighbor = c.endswith("@neighbor")
    c = c.removesuffix("@neighbor")
    if c.startswith("feature:"):
        body = c[len("feature:"):]
        if body.startswith("stronghold_self:"):
            name = "stronghold_self"
        else:
            m = re.match(r"ResourceKey\[minecraft:worldgen/(\w+) / ([\w:]+)\]", body)
            if m:
                kind = "structure" if m.group(1) == "structure" else "feature"
                name = f"{kind}:{m.group(2).removeprefix('minecraft:')}"
            else:
                name = f"feature:{body}"
        c = name
    elif c.startswith("carver:"):
        c = "carver:" + c[len("carver:"):].removeprefix("minecraft:")
    return c + ("@neighbor" if neighbor else "")


def frame_chunk_masks(rec):
    """{(cx, cz): mask} for the 12 eye rolls, from the frame positions the game placed."""
    frames = rec.get("frames")
    if not frames:
        return {}
    masks = collections.defaultdict(int)
    for l, f in enumerate(frames):
        masks[(f[0] >> 4, f[2] >> 4)] |= 1 << l
    return dict(masks)


def occ_for(rec, cx, cz):
    for c in rec["chunks"]:
        if c["cx"] == cx and c["cz"] == cz:
            return [o for o in c["occurrences"] if (o["sx"], o["sz"]) == tuple(rec["start"])]
    return []


def layout_matches(rec, pred):
    a = [(p["id"], tuple(p["bb"])) for p in rec["pieces"]]
    b = [(p["id"], tuple(p["bb"])) for p in pred["pieces"]]
    return a == b


def build_rows(records, preds_by_key):
    """One row per (stronghold, chunk holding at least one frame)."""
    rows = []
    for rec in records:
        if "error" in rec or "frames" not in rec:
            continue
        pred = preds_by_key[(rec["seed"], rec["index"])]
        masks = frame_chunk_masks(rec)
        layout_ok = layout_matches(rec, pred)
        pred_chunks = {(c["cx"], c["cz"]): c for c in pred["chunks"]}
        for (cx, cz), mask in sorted(masks.items()):
            occs = occ_for(rec, cx, cz)
            if len(occs) != 1:
                rows.append({"rec": rec, "cx": cx, "cz": cz, "skip": f"{len(occs)} occurrences"})
                continue
            occ = occs[0]
            portal = rec["portal"]
            ppiece = next(p for p in occ["pieces"] if p["idx"] == portal)
            actual = ppiece["eye_start"]
            earlier = [p for p in occ["pieces"] if p["idx"] < portal]
            air = sum(p["air_edge"] for p in earlier if p["id"] not in SELECTOR_FREE)
            eyes = {l: occ["frames"][l][3] for l in range(12) if mask >> l & 1}
            pc = pred_chunks.get((cx, cz))
            rows.append(
                {
                    "rec": rec,
                    "cx": cx,
                    "cz": cz,
                    "mask": mask,
                    "actual": actual,
                    "pred": pc["offset"] if pc else None,
                    "pred_mask": pc["mask"] if pc else None,
                    "air": air,
                    "earlier": earlier,
                    "eyes": eyes,
                    "layout_ok": layout_ok,
                    "portal_pre": actual - ppiece["begin"],
                    "count_ok": ppiece["eye_start_count"] == actual,
                    "entry_ok": occ["entry_ok"],
                    "carve_seen": occ["watch_carve_seen"],
                    "draws_ok": all(p["draws"] == p["draws_count"] and p["draws"] >= 0 for p in occ["pieces"]),
                    "shifted": rec["shifted"],
                }
            )
    return rows


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("oracle")
    ap.add_argument("--predict", required=True)
    ap.add_argument("--truth")
    ap.add_argument("--json")
    args = ap.parse_args()

    records = load(args.oracle)
    errors = [r for r in records if "error" in r]
    good = [r for r in records if "error" not in r and "frames" in r]
    reqs = [{"seed": r["seed"], "index": r["index"], "start": r["start"]} for r in good]
    preds = predict(args.predict, reqs)
    by_key = {(p["seed"], p["index"]): p for p in preds}

    rows = build_rows(good, by_key)
    # second pass: eye rolls of the Rust stream at the actual and the predicted offsets
    offs = collections.defaultdict(list)
    for r in rows:
        if "skip" in r:
            continue
        key = (r["rec"]["seed"], r["rec"]["index"])
        offs[key].append({"cx": r["cx"], "cz": r["cz"], "offset": r["actual"]})
        if r["pred"] is not None:
            offs[key].append({"cx": r["cx"], "cz": r["cz"], "offset": r["pred"]})
    reqs2 = [dict(q, offsets=offs[(q["seed"], q["index"])]) for q in reqs]
    rolls = {(p["seed"], p["index"]): p["rolls"] for p in predict(args.predict, reqs2)}
    for r in rows:
        if "skip" in r:
            continue
        key = (r["rec"]["seed"], r["rec"]["index"])
        table = {(x["cx"], x["cz"], x["offset"]): x["rolls"] for x in rolls[key]}
        for name, off in (("actual", r["actual"]), ("pred", r["pred"])):
            rl = table.get((r["cx"], r["cz"], off))
            r[f"rolls_{name}_ok"] = rl is not None and all(rl[l] == e for l, e in r["eyes"].items())

    summary = {}
    out = []

    def p(*a):
        out.append(" ".join(str(x) for x in a))

    skipped = [r for r in rows if "skip" in r]
    rows = [r for r in rows if "skip" not in r]
    p(f"strongholds: {len(records)} records, {len(errors)} errors, {len(good)} with frames")
    for e in errors[:5]:
        p("  error:", e["seed"], e["index"], e["error"])
    p(f"frame chunks: {len(rows)} ({len(skipped)} skipped for multiple/zero occurrences)")

    bad_layout = [r for r in rows if not r["layout_ok"]]
    p(f"layout differs from Rust at the real start chunk: {len(bad_layout)} chunks")
    rows = [r for r in rows if r["layout_ok"]]

    integrity = {
        "entry_state_ok": sum(r["entry_ok"] for r in rows),
        "getCount_agrees_with_state_steps": sum(r["count_ok"] for r in rows),
        "all_piece_draw_counts_agree": sum(r["draws_ok"] for r in rows),
        "portal_pre_eye_is_760": sum(r["portal_pre"] == 760 for r in rows),
        "carver_hook_saw_chunk": sum(r["carve_seen"] for r in rows),
    }
    p("integrity (of", len(rows), "chunks):", integrity)
    summary["integrity"] = integrity

    def stats(sel, label):
        n = len(sel)
        if not n:
            p(f"{label}: none")
            return
        mism = [r for r in sel if r["pred"] != r["actual"]]
        explained = [r for r in mism if r["pred"] - r["actual"] == r["air"]]
        eye_bad = [r for r in sel if not r["rolls_pred_ok"]]
        p(
            f"{label}: {n} chunks, {len(mism)} mismatch ({100 * len(mism) / n:.2f}%), "
            f"{len(explained)} of those pred-actual == air edge cells, "
            f"{len(eye_bad)} where the predicted offset's rolls differ from the real eyes"
        )
        return {"n": n, "mismatch": len(mism), "explained": len(explained), "eye_differs": len(eye_bad)}

    groups = {
        "all": rows,
        "unshifted": [r for r in rows if not r["shifted"]],
        "shifted": [r for r in rows if r["shifted"]],
        "bounded(pred>760)": [r for r in rows if r["pred"] > 760],
        "exact(pred==760)": [r for r in rows if r["pred"] == 760],
        "unshifted+bounded": [r for r in rows if not r["shifted"] and r["pred"] > 760],
        "unshifted+exact": [r for r in rows if not r["shifted"] and r["pred"] == 760],
        "shifted+bounded": [r for r in rows if r["shifted"] and r["pred"] > 760],
        "shifted+exact": [r for r in rows if r["shifted"] and r["pred"] == 760],
    }
    summary["groups"] = {}
    for k, sel in groups.items():
        summary["groups"][k] = stats(sel, k)

    # per-stronghold view (any frame chunk mismatching)
    by_sh = collections.defaultdict(list)
    for r in rows:
        by_sh[(r["rec"]["seed"], r["rec"]["index"])].append(r)
    for label, pick in (("all", lambda r: True), ("unshifted", lambda r: not r["shifted"])):
        shs = [v for v in by_sh.values() if pick(v[0])]
        bad = [v for v in shs if any(r["pred"] != r["actual"] for r in v)]
        p(f"strongholds ({label}): {len(shs)}, with a mismatching frame chunk: {len(bad)} ({100 * len(bad) / max(1, len(shs)):.2f}%)")

    # difference distribution
    diffs = collections.Counter(r["pred"] - r["actual"] for r in rows)
    p("pred - actual (all chunks):", dict(sorted(diffs.items())))
    udiffs = collections.Counter(r["pred"] - r["actual"] for r in rows if not r["shifted"])
    p("pred - actual (unshifted):", dict(sorted(udiffs.items())))
    summary["diff_hist"] = {str(k): v for k, v in sorted(diffs.items())}

    unexplained = [r for r in rows if r["pred"] - r["actual"] != r["air"]]
    p(f"chunks where pred - actual != air edge cells of earlier pieces: {len(unexplained)}")
    for r in unexplained[:10]:
        rec = r["rec"]
        p(f"  seed {rec['seed']} idx {rec['index']} chunk ({r['cx']},{r['cz']}) pred {r['pred']} actual {r['actual']} air {r['air']}")
    summary["unexplained"] = len(unexplained)

    # causes of air edge cells among earlier drawing pieces
    cause_cells = collections.Counter()
    cause_chunks = collections.Counter()
    cause_cells_unsh = collections.Counter()
    dy_hist = collections.Counter()
    ds_hist = collections.Counter()
    dy_by_cause = collections.defaultdict(list)
    sampled = 0
    for r in rows:
        seen = set()
        for pc in r["earlier"]:
            if pc["id"] in SELECTOR_FREE:
                continue
            for c, n in pc["air_by_cause"].items():
                nc = norm_cause(c)
                cause_cells[nc] += n
                if not r["shifted"]:
                    cause_cells_unsh[nc] += n
                seen.add(nc)
            for cell in pc["air_cells"]:
                sampled += 1
                dy_hist[cell["dy"]] += 1
                dy_by_cause[norm_cause(cell["cause"])].append(cell["dy"])
                if "ds" in cell:
                    ds_hist[cell["ds"]] += 1
        for nc in seen:
            cause_chunks[nc] += 1
    p("air edge cells by cause (all):", dict(cause_cells.most_common()))
    p("air edge cells by cause (unshifted):", dict(cause_cells_unsh.most_common()))
    p("mismatching chunks touched by cause:", dict(cause_chunks.most_common()))
    cross = {k: v for k, v in cause_cells.items() if k.endswith("@neighbor")}
    p("cross-chunk (neighbor feature) cells:", cross if cross else "none")
    p(f"air cell height above its piece floor (dy), {sampled} sampled cells (cap 200 per piece):")
    p("  dy histogram:", dict(sorted(dy_hist.items())))
    for c, v in sorted(dy_by_cause.items(), key=lambda kv: -len(kv[1])):
        v.sort()
        p(f"  dy for {c}: n={len(v)} min={v[0]} median={v[len(v) // 2]} max={v[-1]}")
    p("  ds (y minus top solid block at the carver stage) histogram:", dict(sorted(ds_hist.items())))
    summary["cause_cells"] = dict(cause_cells)
    summary["cause_cells_unshifted"] = dict(cause_cells_unsh)
    summary["dy_hist"] = {str(k): v for k, v in sorted(dy_hist.items())}

    # rolls vs recorded eyes at the actual offset
    p(
        "eye rolls of the Rust stream at the actual offset reproduce the game's eyes in",
        sum(r["rolls_actual_ok"] for r in rows),
        "of",
        len(rows),
        "chunks;",
        "at the predicted offset in",
        sum(r["rolls_pred_ok"] for r in rows),
    )

    # distribution of eye counts (sanity: 12-eye hits)
    final_ok = 0
    final_total = 0
    for rec in good:
        ff = rec.get("final_frames")
        if not ff:
            continue
        final_total += 1
        masks = frame_chunk_masks(rec)
        ok = True
        for l, f in enumerate(rec["frames"]):
            occs = occ_for(rec, f[0] >> 4, f[2] >> 4)
            if len(occs) != 1 or occs[0]["frames"][l][3] != ff[l][0] or not ff[l][1]:
                ok = False
        final_ok += ok
    p(f"hook-recorded frame eyes equal the finished chunks' blocks: {final_ok}/{final_total} strongholds")

    if args.truth:
        truth_gate(args.truth, good, by_key, rows, p, summary)

    print("\n".join(out))
    if args.json:
        with open(args.json, "w") as f:
            json.dump(summary, f, indent=1, default=str)


def truth_gate(directory, good, by_key, rows, p, summary):
    index = {(r["seed"], tuple(r["start"])): r for r in good}
    rows_by = collections.defaultdict(list)
    for r in rows:
        rows_by[(r["rec"]["seed"], tuple(r["rec"]["start"]))].append(r)
    n = layout_ok = frames_ok = missing = 0
    clean_chunks = clean_equal = 0
    for fn in sorted(os.listdir(directory)):
        if not fn.endswith(".json"):
            continue
        with open(os.path.join(directory, fn)) as f:
            doc = json.load(f)
        for sh in doc["strongholds"]:
            key = (doc["seed"], tuple(sh["start_chunk"]))
            rec = index.get(key)
            if rec is None:
                missing += 1
                continue
            n += 1
            tp = [(x["id"], tuple(x["BB"])) for x in sh["pieces"]]
            jp = [(x["id"], tuple(x["bb"])) for x in rec["pieces"]]
            layout_ok += tp == jp
            truth_eyes = {(f[0], f[1], f[2]): f[3] for f in sh["frames"]}
            ok = len(truth_eyes) == 12
            for l, f in enumerate(rec["frames"]):
                occs = occ_for(rec, f[0] >> 4, f[2] >> 4)
                if len(occs) != 1:
                    ok = False
                    continue
                if truth_eyes.get((f[0], f[1], f[2])) != occs[0]["frames"][l][3]:
                    ok = False
            frames_ok += ok
            for r in rows_by.get(key, []):
                if r["air"] == 0:
                    clean_chunks += 1
                    clean_equal += r["pred"] == r["actual"]
    p(
        f"GROUND TRUTH: {n} strongholds matched ({missing} missing); layout identical {layout_ok}/{n}; "
        f"all 12 frames and eyes identical {frames_ok}/{n}; chunks with no shell air: "
        f"{clean_equal}/{clean_chunks} have predicted offset == actual"
    )
    summary["truth_gate"] = {"n": n, "layout_ok": layout_ok, "frames_ok": frames_ok, "clean_chunks": clean_chunks, "clean_equal": clean_equal}


if __name__ == "__main__":
    sys.exit(main())
