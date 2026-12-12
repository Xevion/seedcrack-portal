"""Generate ground-truth stronghold data from a real 1.21.11 server.

Needs MC_SERVER_DIR containing server.jar (Java 21+), eula.txt accepted, and a
server.properties with online-mode=false, enable-rcon=true, rcon.port=25598,
rcon.password=scratch, view-distance=3, simulation-distance=2, level-seed=0.

usage: gen_truth.py OUT_DIR SEED [SEED ...]
For each seed: boots a fresh world, locates the 3 ring-0 strongholds, force-generates the
area around each, then dumps per stronghold: start chunk, ordered pieces, portal frames.
"""
import json, math, os, re, shutil, subprocess, sys, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rcon import rcon
import anvil

SERVER = os.environ.get("MC_SERVER_DIR", "/tmp/mc-ground-truth")
JAVA = os.environ.get("JAVA", "java")


class JRandom:
    def __init__(self, seed):
        self.s = (seed ^ 0x5DEECE66D) & ((1 << 48) - 1)

    def next(self, bits):
        self.s = (self.s * 0x5DEECE66D + 0xB) & ((1 << 48) - 1)
        return self.s >> (48 - bits)

    def next_double(self):
        return ((self.next(26) << 27) + self.next(27)) * (1.0 / (1 << 53))


def ring0(seed):
    r = JRandom(seed)
    angle = r.next_double() * math.pi * 2
    out = []
    for _ in range(3):
        d = 4.0 * 32 + (r.next_double() - 0.5) * 32 * 2.5
        out.append((round(math.cos(angle) * d), round(math.sin(angle) * d)))
        angle += math.pi * 2 / 3
    return out


def write_props(seed):
    props = open(os.path.join(SERVER, "server.properties")).read()
    props = re.sub(r"level-seed=.*", f"level-seed={seed}", props)
    open(os.path.join(SERVER, "server.properties"), "w").write(props)


def run_seed(seed, out_dir):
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
        else:
            raise RuntimeError("server did not start")
        starts = []
        for (cx, cz) in ring0(seed):
            res = rcon([f"execute positioned {cx * 16 + 8} 64 {cz * 16 + 8} run locate structure minecraft:stronghold"])[0]
            m = re.search(r"\[(-?\d+), ~, (-?\d+)\]", res)
            if not m:
                raise RuntimeError(res)
            starts.append((int(m.group(1)) // 16, int(m.group(2)) // 16))
        starts = sorted(set(starts))
        cmds = []
        for (sx, sz) in starts:
            for dx in (-9, 0):
                for dz in (-9, 0):
                    x0, z0 = (sx + dx) * 16, (sz + dz) * 16
                    cmds.append(f"forceload add {x0} {z0} {x0 + 9 * 16 + 15} {z0 + 9 * 16 + 15}")
        rcon(cmds)
        time.sleep(25)
        rcon(["save-all flush"])
        frames, st = anvil.frames_and_starts(os.path.join(SERVER, "world"))
        result = []
        for key, s in sorted(st.items()):
            fr = [f for f in frames if abs(f[0] // 16 - key[0]) <= 12 and abs(f[2] // 16 - key[1]) <= 12]
            result.append({"start_chunk": list(key), "pieces": s["Children"], "frames": [list(f) for f in fr]})
        json.dump({"seed": seed, "strongholds": result}, open(os.path.join(out_dir, f"{seed}.json"), "w"))
        print(seed, "->", [(r["start_chunk"], len(r["pieces"]), len(r["frames"])) for r in result], flush=True)
        try:
            rcon(["stop"])
        except Exception:
            pass
        proc.wait(timeout=60)
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=30)


if __name__ == "__main__":
    out = sys.argv[1]
    os.makedirs(out, exist_ok=True)
    for sd in sys.argv[2:]:
        run_seed(int(sd), out)
