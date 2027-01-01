#!/usr/bin/env python3
"""Makes the app icon: a black rounded square, a white A shape, and an orange dot."""
import pathlib, struct, zlib

OUT = pathlib.Path(__file__).resolve().parent.parent / "src-tauri" / "icons"


def segment(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    t = max(0, min(1, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
    return ((px - ax - t * dx) ** 2 + (py - ay - t * dy) ** 2) ** 0.5


def color(x, y):
    qx, qy = max(abs(x - .5) - .24, 0), max(abs(y - .5) - .24, 0)
    if (qx * qx + qy * qy) ** .5 > .22:
        return (0, 0, 0, 0)
    if ((x - .5) ** 2 + (y - .66) ** 2) ** .5 < .065:
        return (217, 119, 87, 255)
    if min(segment(x, y, .27, .74, .5, .25), segment(x, y, .73, .74, .5, .25)) < .055:
        return (245, 245, 245, 255)
    return (17, 17, 19, 255)


def png(size, ss=3):
    rows = bytearray()
    for y in range(size):
        rows.append(0)
        for x in range(size):
            acc = [0, 0, 0, 0]
            for i in range(ss):
                for j in range(ss):
                    r, g, b, a = color((x + (i + .5) / ss) / size, (y + (j + .5) / ss) / size)
                    acc = [acc[0] + r * a, acc[1] + g * a, acc[2] + b * a, acc[3] + a]
            a = acc[3]
            rows += bytes([acc[0] // a, acc[1] // a, acc[2] // a, a // (ss * ss)]) if a else bytes(4)

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    head = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b"")


images = {s: png(s) for s in (16, 32, 48, 64, 128, 256, 512)}
OUT.mkdir(exist_ok=True)
(OUT / "32x32.png").write_bytes(images[32])
(OUT / "128x128.png").write_bytes(images[128])
(OUT / "icon.png").write_bytes(images[512])

sizes = [32, 16, 48, 64, 128, 256]
offset = 6 + 16 * len(sizes)
ico, blobs = struct.pack("<HHH", 0, 1, len(sizes)), b""
for s in sizes:
    ico += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(images[s]), offset + len(blobs))
    blobs += images[s]
(OUT / "icon.ico").write_bytes(ico + blobs)

body = b"".join(t + struct.pack(">I", len(images[s]) + 8) + images[s]
                for t, s in ((b"icp4", 16), (b"icp5", 32), (b"icp6", 64), (b"ic07", 128), (b"ic08", 256), (b"ic09", 512)))
(OUT / "icon.icns").write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)
