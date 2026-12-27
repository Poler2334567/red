"""Draws the Red logo. Usage: python3 -I draw.py. Writes red.png and Red.icns here."""
import math, os, struct, subprocess, tempfile, zlib

OFF_WHITE, BLOOD, EMBER = (0xF2, 0xEE, 0xE8), (0x22, 0x07, 0x07), (0xA8, 0x1C, 0x20)


def segment(x, y, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    t = max(0.0, min(1.0, ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(x - ax - t * dx, y - ay - t * dy)


def letter(x, y):
    """Distance from the centre line of an R, in a -1..1 square with y pointing down."""
    bowl = abs(math.hypot(x - 0.06, y + 0.19) - 0.23) if x > 0.06 else 9.0
    return min(
        segment(x, y, -0.24, -0.42, -0.24, 0.42),
        segment(x, y, -0.24, -0.42, 0.06, -0.42),
        segment(x, y, -0.24, 0.04, 0.06, 0.04),
        segment(x, y, 0.04, 0.04, 0.28, 0.42),
        bowl,
    )


def tile(x, y, half=0.805, corner=0.37):
    """Distance outside the rounded square. Negative is inside."""
    qx, qy = abs(x) - half + corner, abs(y) - half + corner
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - corner


def over(top, alpha, below):
    return tuple(t * alpha + b * (1 - alpha) for t, b in zip(top, below))


def pixel(x, y, px):
    line = max(0.0, min(1.0, 0.5 - (letter(x, y) - 0.062) / px))
    d = tile(x, y)
    inside = max(0.0, min(1.0, 0.5 - d / px))
    if inside == 0.0:
        return (0, 0, 0, 0.0)
    shade = max(0.0, min(1.0, (0.8 - y) / 1.6))
    colour = over((0x07, 0x08, 0x0C), shade, (0, 0, 0))
    # Blood red light pooled under the letter and along the lower rim.
    colour = over(EMBER, 0.42 * math.exp(-(max(letter(x, y) - 0.05, 0.0) / 0.13)), colour)
    colour = over(EMBER, 0.55 * math.exp(d / 0.05) * max(0.0, y + 0.25), colour)
    colour = over(BLOOD, math.exp(-((d + 0.012) / 0.012) ** 2), colour)
    colour = over(OFF_WHITE, 0.30 * math.exp(-((d + 0.012) / 0.008) ** 2) * max(0.0, -y - 0.1), colour)
    return (*over(OFF_WHITE, line, colour), inside)


def png(path, size):
    px = 2.0 / size
    rows = bytearray()
    for j in range(size):
        rows.append(0)
        for i in range(size):
            r, g, b, a = pixel((i + 0.5) * px - 1, (j + 0.5) * px - 1, px)
            rows += bytes((round(r), round(g), round(b), round(a * 255)))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b""))


os.chdir(os.path.dirname(os.path.abspath(__file__)))
png("red.png", 1024)
with tempfile.TemporaryDirectory(suffix=".iconset") as d:
    for size in (16, 32, 128, 256, 512):
        for scale, tag in ((1, ""), (2, "@2x")):
            n = str(size * scale)
            subprocess.run(["sips", "-z", n, n, "red.png", "--out", f"{d}/icon_{size}x{size}{tag}.png"], check=True, capture_output=True)
    subprocess.run(["iconutil", "-c", "icns", d, "-o", "Red.icns"], check=True)
