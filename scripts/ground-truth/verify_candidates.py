"""Check scan candidates against a real 1.21.11 server.

usage: verify_candidates.py CANDIDATES_FILE [MAX]
Lines look like: `<seed> stronghold=I start_chunk=X,Z eyes=N frames=x,y,z;x,y,z;...`
For each candidate the world is booted, the stronghold nearest the ring position is located
(a biome-shifted stronghold has a different layout, so it is skipped), the area around the
predicted portal is generated, and every predicted frame must hold an eye.
Same environment as gen_truth.py (MC_SERVER_DIR, JAVA).
"""
import os, re, shutil, subprocess, sys, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rcon import rcon
import anvil
from gen_truth import SERVER, JAVA, write_props


def parse(line):
    m = re.match(r"(-?\d+) stronghold=(\d+) start_chunk=(-?\d+),(-?\d+) eyes=(\d+) frames=(\S+)", line)
    seed, idx, cx, cz, eyes, frames = m.groups()
    pts = [tuple(int(v) for v in f.split(",")) for f in frames.split(";")]
    return int(seed), int(idx), int(cx), int(cz), int(eyes), pts


def check(line):
    seed, idx, cx, cz, eyes, pts = parse(line)
    shutil.rmtree(os.path.join(SERVER, "world"), ignore_errors=True)
    write_props(seed)
    log = open(os.path.join(SERVER, "run.log"), "w")
    proc = subprocess.Popen([JAVA, "-Xmx3G", "-jar", "server.jar", "nogui"], cwd=SERVER,
                            stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    try:
        for _ in range(120):
            time.sleep(1)
            if "RCON running" in open(os.path.join(SERVER, "run.log")).read():
                break
        res = rcon([f"execute positioned {cx * 16 + 8} 64 {cz * 16 + 8} run locate structure minecraft:stronghold"])[0]
        m = re.search(r"\[(-?\d+), ~, (-?\d+)\]", res)
        if not m:
            return "no-locate"
        if (int(m.group(1)) // 16, int(m.group(2)) // 16) != (cx, cz):
            return "shifted"
        fx, fz = pts[0][0] // 16, pts[0][2] // 16
        x0, z0 = (fx - 2) * 16, (fz - 2) * 16
        rcon([f"forceload add {x0} {z0} {x0 + 79} {z0 + 79}"])
        time.sleep(8)
        rcon(["save-all flush"])
        frames, _ = anvil.frames_and_starts(os.path.join(SERVER, "world"))
        world = {(f[0], f[1], f[2]): f[3] for f in frames}
        missing = [p for p in pts if p not in world]
        if missing:
            return f"layout-mismatch (frames absent: {len(missing)}/{len(pts)}; world has {len(frames)} frames)"
        no_eye = [p for p in pts if not world[p]]
        return "MATCH" if not no_eye else f"eye-mismatch ({len(no_eye)}/{len(pts)} frames without eye)"
    finally:
        try:
            rcon(["stop"])
        except Exception:
            pass
        try:
            proc.wait(timeout=60)
        except Exception:
            proc.terminate()


if __name__ == "__main__":
    lines = [l for l in open(sys.argv[1]).read().splitlines() if l.strip()]
    limit = int(sys.argv[2]) if len(sys.argv) > 2 else len(lines)
    tally = {}
    for line in lines[:limit]:
        r = check(line)
        key = r.split(" ")[0]
        tally[key] = tally.get(key, 0) + 1
        print(f"{line.split(' ')[0]} stronghold={line.split('stronghold=')[1].split(' ')[0]}: {r}", flush=True)
    print(tally)
