#!/usr/bin/env python3
"""Trace a concept silhouette (plain PBM, 1 = black) into body and headstock outlines in
millimetres, written as SVG paths with anchors. Used once per concept to make the vector assets;
the assets are then the source (the concepts were removed after M6).

The concept was thresholded and scaled to 1000 px tall first:
  magick concept.png -colorspace gray -resize x1000 -threshold 50% -compress none in.pbm
Arguments used: wren 648 16 110; kestrel 673 19 120; noctule 680 18 45 --headless;
tawny 864 16 140; vesper 889 20 60 --headless (scale length mm, fret at the neck joint, mm of body
past the bridge on the centre line).

Asset coordinates (millimetres): the instrument lies horizontally as in the plugin window, neck to
the left, bass side down. Body: origin at the bridge on the centre line. Headstock: origin at the
nut on the centre line.

usage: trace_concept.py in.pbm name scale_mm join_fret tail_mm out_dir [--headless]
"""
import math
import sys


def read_pbm(path):
    tok = open(path).read().split()
    assert tok[0] == "P1"
    w, h = int(tok[1]), int(tok[2])
    bits = "".join(tok[3:])
    return w, h, [[bits[y * w + x] == "1" for x in range(w)] for y in range(h)]


def largest_component(w, h, m):
    seen = [[False] * w for _ in range(h)]
    best = []
    for y0 in range(h):
        for x0 in range(w):
            if m[y0][x0] and not seen[y0][x0]:
                comp, stack = [], [(x0, y0)]
                seen[y0][x0] = True
                while stack:
                    x, y = stack.pop()
                    comp.append((x, y))
                    for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)):
                        u, v = x + dx, y + dy
                        if 0 <= u < w and 0 <= v < h and m[v][u] and not seen[v][u]:
                            seen[v][u] = True
                            stack.append((u, v))
                if len(comp) > len(best):
                    best = comp
    out = [[False] * w for _ in range(h)]
    for x, y in best:
        out[y][x] = True
    return out


def runs(row):
    r, x, w = [], 0, len(row)
    while x < w:
        if row[x]:
            s = x
            while x < w and row[x]:
                x += 1
            r.append((s, x - 1))
        else:
            x += 1
    return r


def trace(w, h, m):
    """Outer boundary (Moore neighbourhood), as pixel corner-ish points."""
    start = None
    for y in range(h):
        for x in range(w):
            if m[y][x]:
                start = (x, y)
                break
        if start:
            break
    nb = [(-1, 0), (-1, -1), (0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1)]
    get = lambda x, y: 0 <= x < w and 0 <= y < h and m[y][x]
    pts, cur, back = [start], start, 0  # came from the left
    for _ in range(200000):
        found = False
        for k in range(8):
            d = (back + 1 + k) % 8
            nx, ny = cur[0] + nb[d][0], cur[1] + nb[d][1]
            if get(nx, ny):
                back = (d + 4) % 8
                # the neighbour we came from, rotated: next search starts after it
                back = (d + 5) % 8 if d % 2 == 0 else (d + 6) % 8
                back = (back + 7) % 8
                cur = (nx, ny)
                found = True
                break
        if not found or cur == start:
            break
        pts.append(cur)
    return pts


def smooth(pts, k=2):
    n = len(pts)
    out = []
    for i in range(n):
        sx = sy = 0
        for j in range(-k, k + 1):
            sx += pts[(i + j) % n][0]
            sy += pts[(i + j) % n][1]
        out.append((sx / (2 * k + 1), sy / (2 * k + 1)))
    return out


def rdp(pts, eps):
    if len(pts) < 3:
        return pts
    a, b = pts[0], pts[-1]
    dx, dy = b[0] - a[0], b[1] - a[1]
    L = math.hypot(dx, dy) or 1e-9
    best, idx = 0.0, 0
    for i in range(1, len(pts) - 1):
        d = abs(dy * (pts[i][0] - a[0]) - dx * (pts[i][1] - a[1])) / L
        if d > best:
            best, idx = d, i
    if best > eps:
        return rdp(pts[: idx + 1], eps)[:-1] + rdp(pts[idx:], eps)
    return [a, b]


def closed_rdp(pts, eps):
    # split at the farthest point from the start so both halves are open polylines
    a = pts[0]
    far = max(range(len(pts)), key=lambda i: (pts[i][0] - a[0]) ** 2 + (pts[i][1] - a[1]) ** 2)
    p1 = rdp(pts[: far + 1], eps)
    p2 = rdp(pts[far:] + [pts[0]], eps)
    return p1[:-1] + p2[:-1]


def to_path(pts):
    """Closed Catmull-Rom spline through the points as cubic Beziers; tension lowered at sharp
    corners so feather tips stay pointed."""
    n = len(pts)
    f = lambda v: f"{v:.1f}"
    d = [f"M{f(pts[0][0])} {f(pts[0][1])}"]
    for i in range(n):
        p0, p1, p2, p3 = pts[i - 1], pts[i], pts[(i + 1) % n], pts[(i + 2) % n]

        def tang(a, b, c):
            ux, uy = b[0] - a[0], b[1] - a[1]
            vx, vy = c[0] - b[0], c[1] - b[1]
            lu, lv = math.hypot(ux, uy) or 1e-9, math.hypot(vx, vy) or 1e-9
            cos = (ux * vx + uy * vy) / (lu * lv)
            k = 0.0 if cos < 0.2 else 1.0 / 6.0  # sharp turn: corner
            return (c[0] - a[0]) * k, (c[1] - a[1]) * k

        t1, t2 = tang(p0, p1, p2), tang(p1, p2, p3)
        # Handles no longer than a third of the chord: no loops at sharp corners.
        chord = math.hypot(p2[0] - p1[0], p2[1] - p1[1])

        def clamp(t):
            m = math.hypot(*t)
            return t if m <= chord / 3 else (t[0] * chord / 3 / m, t[1] * chord / 3 / m)

        t1, t2 = clamp(t1), clamp(t2)
        c1 = (p1[0] + t1[0], p1[1] + t1[1])
        c2 = (p2[0] - t2[0], p2[1] - t2[1])
        d.append(f"C{f(c1[0])} {f(c1[1])} {f(c2[0])} {f(c2[1])} {f(p2[0])} {f(p2[1])}")
    return " ".join(d) + " Z"


def main():
    src, name, scale_mm, join_fret, tail_mm, out = sys.argv[1:7]
    headless = "--headless" in sys.argv
    scale_mm, join_fret, tail_mm = float(scale_mm), float(join_fret), float(tail_mm)
    w, h, m = read_pbm(src)
    m = largest_component(w, h, m)
    rows = [runs(m[y]) for y in range(h)]
    top = next(y for y in range(h) if rows[y])
    bottom = max(y for y in range(h) if rows[y])
    widths = [sum(b - a + 1 for a, b in r) for r in rows]
    # Neck: rows with one run, narrow. Its width is the median of those.
    single = [y for y in range(h) if len(rows[y]) == 1 and widths[y] < 0.16 * w]
    neck_w = sorted(widths[y] for y in single)[len(single) // 2]
    neck_rows = [y for y in single if abs(widths[y] - neck_w) <= 0.25 * neck_w]
    # Neck centre line (least squares x = a + b y) over the main neck rows.
    ys = neck_rows
    xs = [0.5 * (rows[y][0][0] + rows[y][0][1]) for y in ys]
    my, mx = sum(ys) / len(ys), sum(xs) / len(xs)
    b = sum((y - my) * (x - mx) for y, x in zip(ys, xs)) / sum((y - my) ** 2 for y in ys)
    a = mx - b * my
    cx = lambda y: a + b * y
    # Nut: the top of the straight neck (headless: the top of the silhouette).
    mid = sorted(neck_rows)[len(neck_rows) // 2]
    y = mid
    while y > top and widths[y - 1] <= 1.3 * neck_w and len(rows[y - 1]) == 1:
        y -= 1
    nut_y = top if headless else y
    # Body join: going down from the middle of the neck, the first row where the run that
    # holds the neck centre is much wider than the neck.
    y = mid
    while y < bottom:
        c = cx(y)
        run = next((r for r in rows[y] if r[0] <= c <= r[1]), None)
        if run and run[1] - run[0] + 1 > 1.6 * neck_w:
            break
        y += 1
    join_y = y
    # Neck direction (image), unit: from nut to body.
    L = math.hypot(b, 1.0)
    dx, dy = b / L, 1.0 / L
    # Tail: the lowest silhouette point near the centre line.
    tail_y = max(yy for yy in range(h) for (r0, r1) in rows[yy] if r0 <= cx(yy) <= r1)
    join_from_bridge_mm = scale_mm * 2 ** (-join_fret / 12)
    mm_per_px = (join_from_bridge_mm + tail_mm) / ((tail_y - join_y) / dy * 1.0)
    along = lambda x, y: ((x - cx(nut_y)) * dx + (y - nut_y) * dy)
    bridge_along_px = (join_y - nut_y) / dy + join_from_bridge_mm / mm_per_px
    nut_to_join_mm = (join_y - nut_y) / dy * mm_per_px
    # GUI frame: X along the neck, Y = image left -> down.
    def gui(x, y, origin_along):
        u = along(x, y) - origin_along
        px, py = x - cx(nut_y), y - nut_y
        v = -(px * dy - py * dx)  # image left (negative x) -> positive Y
        return (u * mm_per_px, v * mm_per_px)

    # Body mask: drop the neck strip above the join (and everything above the nut).
    body = [[False] * w for _ in range(h)]
    head = [[False] * w for _ in range(h)]
    for yy in range(h):
        neck = next((r for r in rows[yy] if r[0] <= cx(yy) + 2 and cx(yy) - 2 <= r[1]), None)
        for xx in range(w):
            if not m[yy][xx]:
                continue
            if yy < nut_y:
                head[yy][xx] = True
            elif yy >= join_y or not (neck and neck[0] <= xx <= neck[1]):
                body[yy][xx] = True
    body = largest_component(w, h, body)
    parts = {"body": body}
    if not headless:
        parts["headstock"] = largest_component(w, h, head)
    report = []
    for part, mask in parts.items():
        pts = trace(w, h, mask)
        pts = closed_rdp(smooth(pts, 2), 0.7)
        origin = bridge_along_px if part == "body" else 0.0
        g = [gui(x + 0.5, y + 0.5, origin) for x, y in pts]
        xs_, ys_ = [p[0] for p in g], [p[1] for p in g]
        bounds = (min(xs_), min(ys_), max(xs_), max(ys_))
        pad = 5
        vb = f"{bounds[0]-pad:.0f} {bounds[1]-pad:.0f} {bounds[2]-bounds[0]+2*pad:.0f} {bounds[3]-bounds[1]+2*pad:.0f}"
        anchor = ""
        if part == "body":
            anchor = f' data-neck-join-mm="{-join_from_bridge_mm:.1f}"'
        svg = (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" width="{bounds[2]-bounds[0]+2*pad:.0f}mm" '
            f'height="{bounds[3]-bounds[1]+2*pad:.0f}mm"{anchor}>\n'
            f"  <!-- {name} {part}: millimetres; origin at the "
            f"{'bridge' if part == 'body' else 'nut'} on the centre line, neck to the left, bass side down. -->\n"
            f'  <path id="outline" fill="#2b2f36" d="{to_path(g)}"/>\n</svg>\n'
        )
        open(f"{out}/{name}-{part}.svg" if part == "headstock" else f"{out}/{name}.svg", "w").write(svg)
        report.append(f"{part}: {len(g)} points, {bounds[2]-bounds[0]:.0f} x {bounds[3]-bounds[1]:.0f} mm")
    print(
        f"{name}: neck {neck_w}px, nut y {nut_y}, join y {join_y}, tail y {tail_y}, "
        f"{mm_per_px:.3f} mm/px, neck {neck_w*mm_per_px:.0f} mm wide, nut->join {nut_to_join_mm:.0f} mm "
        f"(real {scale_mm - join_from_bridge_mm:.0f}); " + "; ".join(report)
    )


if __name__ == "__main__":
    main()
