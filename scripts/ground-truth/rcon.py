import socket, struct, sys, time

def rcon(cmds, host="127.0.0.1", port=25598, password="scratch"):
    s = socket.create_connection((host, port), timeout=120)
    def send(i, t, body):
        data = struct.pack("<ii", i, t) + body.encode() + b"\x00\x00"
        s.sendall(struct.pack("<i", len(data)) + data)
    def recv():
        hdr = b""
        while len(hdr) < 4:
            hdr += s.recv(4 - len(hdr))
        (n,) = struct.unpack("<i", hdr)
        buf = b""
        while len(buf) < n:
            buf += s.recv(n - len(buf))
        return struct.unpack("<ii", buf[:8]), buf[8:-2].decode(errors="replace")
    send(1, 3, password)
    recv()
    out = []
    for c in cmds:
        send(2, 2, c)
        out.append(recv()[1])
    s.close()
    return out

if __name__ == "__main__":
    for c, o in zip(sys.argv[1:], rcon(sys.argv[1:])):
        print(f"> {c}\n{o}")
