import struct, zlib, os, glob, json, sys

class R:
    def __init__(self, b): self.b, self.i = b, 0
    def take(self, n):
        v = self.b[self.i:self.i+n]; self.i += n; return v
    def u(self, fmt):
        n = struct.calcsize(fmt); v = struct.unpack(fmt, self.take(n))[0]; return v

def read_payload(r, t):
    if t == 1: return r.u('>b')
    if t == 2: return r.u('>h')
    if t == 3: return r.u('>i')
    if t == 4: return r.u('>q')
    if t == 5: return r.u('>f')
    if t == 6: return r.u('>d')
    if t == 7: n = r.u('>i'); return list(struct.unpack(f'>{n}b', r.take(n)))
    if t == 8: n = r.u('>H'); return r.take(n).decode('utf8', 'replace')
    if t == 9:
        it = r.u('>b'); n = r.u('>i'); return [read_payload(r, it) for _ in range(n)]
    if t == 10:
        d = {}
        while True:
            tt = r.u('>b')
            if tt == 0: return d
            n = r.u('>H'); k = r.take(n).decode('utf8', 'replace')
            d[k] = read_payload(r, tt)
    if t == 11: n = r.u('>i'); return list(struct.unpack(f'>{n}i', r.take(n*4)))
    if t == 12: n = r.u('>i'); return list(struct.unpack(f'>{n}q', r.take(n*8)))
    raise ValueError(t)

def parse_nbt(b):
    r = R(b); t = r.u('>b'); n = r.u('>H'); r.take(n)
    return read_payload(r, t)

def chunks(region_path):
    data = open(region_path, 'rb').read()
    if len(data) < 8192: return
    for idx in range(1024):
        off = struct.unpack('>I', b'\0' + data[idx*4:idx*4+3])[0]
        if off == 0: continue
        p = off * 4096
        ln = struct.unpack('>i', data[p:p+4])[0]
        comp = data[p+4]
        raw = data[p+5:p+4+ln]
        if comp == 2: raw = zlib.decompress(raw)
        elif comp == 3: pass
        else: raise ValueError(f'compression {comp}')
        yield parse_nbt(raw)

def unpack_states(longs, palette_len):
    bits = max(4, (palette_len - 1).bit_length()) if palette_len > 1 else 0
    if bits == 0: return [0]*4096
    per = 64 // bits
    out = []
    mask = (1 << bits) - 1
    for l in longs:
        l &= (1 << 64) - 1
        for k in range(per):
            out.append((l >> (k*bits)) & mask)
    return out[:4096]

def frames_and_starts(world_dir, name='minecraft:end_portal_frame'):
    frames, starts = [], {}
    for rp in glob.glob(os.path.join(world_dir, 'region', 'r.*.mca')):
        for c in chunks(rp):
            cx, cz = c['xPos'], c['zPos']
            st = c.get('structures', {}).get('starts', {})
            if 'minecraft:stronghold' in st:
                s = st['minecraft:stronghold']
                starts[(s['ChunkX'], s['ChunkZ'])] = s
            for sec in c.get('sections', []):
                bs = sec.get('block_states')
                if not bs: continue
                pal = bs['palette']
                idxs = [i for i, p in enumerate(pal) if p['Name'] == name]
                if not idxs: continue
                vals = unpack_states(bs.get('data', []), len(pal))
                y0 = sec['Y'] * 16
                for i, v in enumerate(vals):
                    if v in idxs:
                        x = i & 15; z = (i >> 4) & 15; y = i >> 8
                        p = pal[v].get('Properties', {})
                        frames.append((cx*16 + x, y0 + y, cz*16 + z, p.get('eye') == 'true', p.get('facing')))
    return frames, starts

if __name__ == '__main__':
    fr, st = frames_and_starts(sys.argv[1])
    print(len(fr), 'frames;', len(st), 'stronghold starts')
    for f in sorted(fr): print(f)
    for k, s in st.items():
        print('start', k, 'children', len(s['Children']))
