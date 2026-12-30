#!/usr/bin/env python3
"""The RT-880 prototype's cable from a PC: Ferrite's link protocol v1 framing (COBS, CRC-16/CCITT-FALSE little-endian,
answers type | 0x80 with the same seq and a status byte first), for backups and checks. Read only.

  python tools/rt880_link.py PORT info
  python tools/rt880_link.py PORT dump-boot OUT.bin      # the stock bootloader, 0x08000000-0x080027FF (radio only)
  python tools/rt880_link.py PORT dump-spi OUT.880spi    # all 4 MB of the SPI flash: a full backup, some 8 minutes
  python tools/rt880_link.py PORT read ADDR LEN          # SPI flash bytes (hex out)
  python tools/rt880_link.py PORT fonts                  # whether it has its channel names' fonts
  python tools/rt880_link.py tcp:127.0.0.1:7300 info     # the simulator's cable

Requests: INFO (0x02), DATA_READ (0x61: op 0, address u32, length u8 up to 232; op 1, address u32, length u32: a CRC-32; op 0x80 alone: the fonts).
"""
import hashlib, os, socket, struct, sys, time, zlib

INFO, DATA_READ = 0x02, 0x61
READ_MAX = 232


def crc16(b):
    c = 0xFFFF
    for x in b:
        c ^= x << 8
        for _ in range(8):
            c = ((c << 1) ^ 0x1021) & 0xFFFF if c & 0x8000 else (c << 1) & 0xFFFF
    return c


def cobs_encode(b):
    out, block = bytearray(), bytearray()
    for x in b:
        if x == 0:
            out += bytes([len(block) + 1]) + block
            block = bytearray()
        else:
            block.append(x)
            if len(block) == 254:
                out += bytes([255]) + block
                block = bytearray()
    out += bytes([len(block) + 1]) + block
    return bytes(out)


def cobs_decode(b):
    out, i = bytearray(), 0
    while i < len(b):
        n = b[i]
        if n == 0 or i + n > len(b) + 0:
            return None
        out += b[i + 1:i + n]
        i += n
        if n < 255 and i < len(b):
            out.append(0)
    return bytes(out)


class Port:
    def __init__(self, spec):
        if spec.startswith("tcp:"):
            host, port = spec[4:].rsplit(":", 1)
            self.s = socket.create_connection((host, int(port)), timeout=2)
            self.serial = None
        else:
            import serial
            self.serial = serial.Serial(spec, 115200, timeout=0.2)
            self.s = None
        self.buf = b""

    def write(self, b):
        (self.s.sendall if self.s else self.serial.write)(b)

    def read(self):
        if self.s:
            try:
                return self.s.recv(4096)
            except socket.timeout:
                return b""
        # what is there, or the next byte: a read of 4096 waits its whole timeout for an answer of 20
        return self.serial.read(max(1, self.serial.in_waiting))

    def frame(self, timeout):
        end = time.time() + timeout
        while time.time() < end:
            if b"\x00" in self.buf:
                f, self.buf = self.buf.split(b"\x00", 1)
                if f:
                    return f
                continue
            self.buf += self.read()
        return None


class Link:
    def __init__(self, spec):
        self.p = Port(spec)
        self.seq = 0
        self.p.write(b"\x00")  # the link starts at a delimiter
        time.sleep(0.1)

    def ask(self, ty, payload=b"", timeout=3.0, tries=3):
        for _ in range(tries):
            self.seq = (self.seq + 1) & 0xFF
            body = bytes([ty, self.seq]) + payload
            body += struct.pack("<H", crc16(body))
            self.p.write(cobs_encode(body) + b"\x00")
            end = time.time() + timeout
            while time.time() < end:
                f = self.p.frame(end - time.time())
                if f is None:
                    break
                # text from a diagnostic build can run into a frame: try each start until one checks
                for k in range(len(f)):
                    d = cobs_decode(f[k:])
                    if d and len(d) >= 5 and crc16(d[:-2]) == struct.unpack("<H", d[-2:])[0]:
                        break
                else:
                    continue
                if d[0] == ty | 0x80 and d[1] == self.seq:
                    return d[2], d[3:-2]
        raise SystemExit(f"no answer to {ty:#04x}")

    def read(self, addr, n):
        st, b = self.ask(DATA_READ, struct.pack("<BIB", 0, addr, n))
        if st != 0 or len(b) != n:
            raise SystemExit(f"DATA_READ {addr:#010x}+{n}: status {st}, {len(b)} bytes")
        return b


def full(l, path, size=4 << 20, step=4096, say=print):
    """All of the SPI flash into a file, only read; each 4 KB checked by the radio's own CRC-32 of it. A few minutes."""
    if os.path.exists(path):
        raise SystemExit(f"{path} is already there")
    img = bytearray()
    while len(img) < size:
        a, b = len(img), b""
        while len(b) < step:
            b += l.read(a + len(b), min(READ_MAX, step - len(b)))
        if l.ask(DATA_READ, struct.pack("<BII", 1, a, step)) != (0, struct.pack("<I", zlib.crc32(b))):
            raise SystemExit(f"what was read at {a:#08x} isn't what the radio has there: nothing saved")
        img += b
        if len(img) % (size // 16) == 0:
            say(f"  {len(img) >> 10} KB of {size >> 10}")
    with open(path, "xb") as f:
        f.write(img)
    say(f"saved {path}: {len(img)} bytes, sha256 {hashlib.sha256(img).hexdigest()}. It has this radio's calibration in it: keep it, and keep it to yourself")


def main():
    spec, cmd = sys.argv[1], sys.argv[2]
    l = Link(spec)
    if cmd == "info":
        st, b = l.ask(INFO)
        print("status", st, "answer", b[:64])
        n = b[0] if b else 0
        print("version:", b[1:1 + n].decode(errors="replace"))
    elif cmd == "read":
        addr, n = int(sys.argv[3], 0), int(sys.argv[4], 0)
        out = bytearray()
        while len(out) < n:
            k = min(READ_MAX, n - len(out))
            out += l.read(addr + len(out), k)
        print(out.hex(" "))
    elif cmd == "fonts":
        st, b = l.ask(DATA_READ, b"\x80")
        if st != 0 or len(b) != 25:
            raise SystemExit("this firmware has them built in")
        good, at, room, build = struct.unpack("<BII16s", b)
        print("good" if good else "MISSING, or an older version's: names or frequencies are in a plain font", f"(at {at:#08x}, {room} bytes, for build {build.rstrip(bytes(1)).decode()})")
    elif cmd == "dump-spi":
        full(l, sys.argv[3])
    elif cmd == "dump-boot":
        base, size = 0x08000000, 0x2800
        img = bytearray()
        while len(img) < size:
            k = min(READ_MAX, size - len(img))
            img += l.read(base + len(img), k)
        again = bytearray()
        while len(again) < size:
            k = min(READ_MAX, size - len(again))
            again += l.read(base + len(again), k)
        if img != again:
            raise SystemExit("the bootloader read differently twice: nothing saved")
        sp, reset = struct.unpack_from("<II", img, 0)
        open(sys.argv[3], "wb").write(img)
        print(f"saved {sys.argv[3]}: {len(img)} bytes, sha256 {hashlib.sha256(img).hexdigest()}")
        print(f"its vector table: SP {sp:#010x}, reset {reset:#010x}")
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
