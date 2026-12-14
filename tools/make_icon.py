"""Draw the app icon (pure stdlib) -> assets/icon-1024.png. Run: python3 -I tools/make_icon.py"""
import math, struct, zlib, sys

N = 1024

def sd_rrect(px, py, cx, cy, hw, hh, r):
    qx, qy = abs(px - cx) - hw + r, abs(py - cy) - hh + r
    return math.hypot(max(qx, 0), max(qy, 0)) + min(max(qx, qy), 0) - r

def seg_dist(px, py, a, b):
    ax, ay = a; bx, by = b
    dx, dy = bx - ax, by - ay
    t = max(0, min(1, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(px - ax - t * dx, py - ay - t * dy)

def sd_poly(px, py, pts):
    d = min(seg_dist(px, py, pts[i], pts[(i + 1) % len(pts)]) for i in range(len(pts)))
    inside = False
    for i in range(len(pts)):
        (x1, y1), (x2, y2) = pts[i], pts[(i + 1) % len(pts)]
        if (y1 > py) != (y2 > py) and px < (x2 - x1) * (py - y1) / (y2 - y1) + x1:
            inside = not inside
    return -d if inside else d

def cov(d):  # signed distance (px) -> antialiased coverage
    return max(0.0, min(1.0, 0.5 - d))

def over(dst, src, a):
    return tuple(d * (1 - a) + s * a for d, s in zip(dst, src))

_A = [(640, 560), (640, 880), (718, 806), (770, 920), (828, 894), (776, 782), (880, 782)]
ARROW = [(600 + (x - 640) * 0.82, 520 + (y - 560) * 0.82) for x, y in _A]
TOP, BOT = (38, 99, 235), (20, 184, 166)   # gradient blue -> teal
WHITE, INK = (255, 255, 255), (15, 23, 42)

rows = []
for y in range(N):
    row = bytearray([0])
    py = y + 0.5
    for x in range(N):
        px = x + 0.5
        a_bg = cov(sd_rrect(px, py, 512, 512, 412, 412, 185))  # macOS-style margin
        if a_bg == 0:
            row += b"\0\0\0\0"; continue
        t = (px + py) / (2 * N)
        c = tuple(TOP[i] + (BOT[i] - TOP[i]) * t for i in range(3))
        # monitor: white bezel with dark screen, stand, base
        c = over(c, WHITE, cov(sd_rrect(px, py, 512, 450, 270, 190, 40)))
        c = over(c, INK, cov(sd_rrect(px, py, 512, 450, 236, 156, 18)) * 0.9)
        c = over(c, WHITE, cov(sd_rrect(px, py, 512, 700, 40, 50, 6)))
        c = over(c, WHITE, cov(sd_rrect(px, py, 512, 758, 130, 20, 20)))
        # cursor arrow: ink outline then white fill
        d = sd_poly(px, py, ARROW)
        c = over(c, INK, cov(d - 14))
        c = over(c, WHITE, cov(d))
        row += bytes([round(c[0]), round(c[1]), round(c[2]), round(255 * a_bg)])
    rows.append(bytes(row))

def chunk(t, d):
    return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", N, N, 8, 6, 0, 0, 0)) \
    + chunk(b"IDAT", zlib.compress(b"".join(rows), 9)) + chunk(b"IEND", b"")
open("assets/icon-1024.png", "wb").write(png)
print("ok", len(png))
