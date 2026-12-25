"""Draws what lwv-page wrote to standard output, as the app would, into a PNG (tests, without a TV).

    python render.py stream.bin out.png [scroll-y]        prints the events too

Needs numpy and Pillow. The scroll position defaults to the last one the page reported."""
import json, math, struct, sys
import numpy as np
from PIL import Image

sys.stdout.reconfigure(encoding="utf8")
W, H, ATLAS = 1920, 1080, 2048


def messages(b):
    at = 0
    while at + 8 <= len(b):
        kind, n = struct.unpack_from("<II", b, at)
        if at + 8 + n > len(b):
            print("(cut short)")
            return
        yield kind, b[at + 8 : at + 8 + n]
        at += 8 + n


def shifts(sticks, view):
    out = []
    for s in sticks:
        at, limit, inset, parent = s[0:4], s[4:8], s[8:12], s[12]
        up = out[parent] if 0 <= parent < len(out) else (0, 0)
        moved = []
        for i in (0, 1):
            a, size, frm, room, start, end = at[i] + up[i], at[i + 2], limit[i] + up[i], limit[i + 2], inset[i], inset[i + 2]
            d = 0
            if not math.isnan(end):
                d = min(d, max(view[i] + view[i + 2] - end - (a + size), min(frm - a, 0)))
            if not math.isnan(start):
                d = max(d, min(view[i] + start - a, max(frm + room - (a + size), 0)))
            moved.append(up[i] + d)
        out.append(moved)
    return out


def main(path, png, scroll=None):
    atlas, images, frame, view = np.zeros((ATLAS, ATLAS), np.float32), {}, None, {"x": 0, "y": 0}
    count = {}
    for kind, b in messages(open(path, "rb").read()):
        count[kind] = count.get(kind, 0) + 1
        if kind == 1:
            e = json.loads(b.decode("utf8", "replace"))
            if e["t"] == "view":
                view = e
            else:
                print(json.dumps(e, ensure_ascii=False)[:300])
        elif kind == 2:
            x, y, w, h = struct.unpack_from("<4I", b)
            if w:
                atlas[y : y + h, x : x + w] = np.frombuffer(b, np.uint8, w * h, 16).reshape(h, w) / 255
        elif kind == 3:
            i, w, h = struct.unpack_from("<3I", b)
            images[i] = np.frombuffer(b, np.uint8, w * h * 4, 12).reshape(h, w, 4).astype(np.float32) / 255
        elif kind == 4:
            for (i,) in struct.iter_unpack("<I", b):
                images.pop(i, None)
        elif kind == 5:
            frame = b
    print("view", json.dumps(view), "messages", count, "images", {i: p.shape[:2] for i, p in list(images.items())[:12]})
    if frame is None:
        return print("no frame")
    fw, fh, r, g, b_, a, ns, nq = struct.unpack_from("<2f4B2I", frame)
    print(f"document {fw:.0f} x {fh:.0f}, {ns} sticky, {nq} quads")
    sy = view["y"] if scroll is None else scroll
    out = np.empty((H, W, 3), np.float32)
    out[:] = np.array([r, g, b_], np.float32) / 255
    moved = shifts([struct.unpack_from("<12fi", frame, 20 + 52 * i) for i in range(ns)], (view["x"], sy, W, H))
    for i in range(nq):
        q = struct.unpack_from("<12f4BiI", frame, 20 + 52 * ns + 60 * i)
        x0, y0, x1, y1, u0, v0, u1, v1, hw, hh, rad, line = q[:12]
        col, anchor, img = np.array(q[12:16], np.float32) / 255, q[16], q[17]
        ox, oy = (0, 0) if anchor == -2 else (view["x"] - moved[anchor][0], sy - moved[anchor][1]) if anchor >= 0 else (view["x"], sy)
        ox, oy = round(ox), round(oy)
        px0, px1 = max(0, math.ceil(x0 - ox - 0.5)), min(W, math.ceil(x1 - ox - 0.5))
        py0, py1 = max(0, math.ceil(y0 - oy - 0.5)), min(H, math.ceil(y1 - oy - 0.5))
        if px0 >= px1 or py0 >= py1:
            continue
        X = (np.arange(px0, px1) + 0.5 + ox - x0) / (x1 - x0) * (u1 - u0) + u0
        Y = (np.arange(py0, py1) + 0.5 + oy - y0) / (y1 - y0) * (v1 - v0) + v0
        if line == -2:
            p = images.get(img)
            if p is None:
                print("picture", img, "is missing")
                continue
            s = p[np.clip((Y * p.shape[0]).astype(int), 0, p.shape[0] - 1)][:, np.clip((X * p.shape[1]).astype(int), 0, p.shape[1] - 1)]
            rgb, al = s[..., :3] * col[:3] * col[3], s[..., 3:] * col[3]
        else:
            if line == -1:
                c = atlas[np.clip(Y.astype(int), 0, ATLAS - 1)][:, np.clip(X.astype(int), 0, ATLAS - 1)]
            else:
                qx, qy = np.abs(X)[None, :] - hw + rad, np.abs(Y)[:, None] - hh + rad
                d = np.hypot(np.maximum(qx, 0), np.maximum(qy, 0)) + np.minimum(np.maximum(qx, qy), 0) - rad
                c = np.clip(0.5 - d, 0, 1)
                if line > 0:
                    c = c - np.clip(0.5 - d - line, 0, 1)
            al = c[..., None] * col[3]
            rgb = al * col[:3]
        at = out[py0:py1, px0:px1]
        out[py0:py1, px0:px1] = rgb + at * (1 - al)
    if "focus" in view:
        x, y, w, h = view["focus"]
        if not view.get("fixed"):
            x, y = x - view["x"], y - sy
        for t in range(3):
            for ys, xs in ((slice(max(0, y - 4 - t), max(0, y - 3 - t)), slice(max(0, x - 6), x + w + 6)), (slice(y + h + 3 + t, y + h + 4 + t), slice(max(0, x - 6), x + w + 6))):
                out[ys, xs] = (1, 0.42, 0.1)
    Image.fromarray((np.clip(out, 0, 1) * 255 + 0.5).astype(np.uint8)).save(png)


main(sys.argv[1], sys.argv[2], float(sys.argv[3]) if len(sys.argv) > 3 else None)
