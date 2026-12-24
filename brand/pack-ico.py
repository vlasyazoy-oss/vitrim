"""Собирает src-tauri/icons/icon.ico из отдельных кадров: python3 brand/pack-ico.py <папка с ico-*.png>
32 px идёт первым — Tauri берёт первый кадр для окна и трея."""
import io, struct, sys
from PIL import Image

src = sys.argv[1]
frames = []
for s in [32, 16, 20, 24, 40, 48, 64, 128, 256]:
    im = Image.open(f"{src}/ico-{s}.png").convert("RGBA")
    b = io.BytesIO()
    im.save(b, "ICO", sizes=[(s, s)], bitmap_format="png" if s == 256 else "bmp")
    d = b.getvalue()
    size, off = struct.unpack("<II", d[14:22])
    frames.append((s, d[off:off + size]))

off = 6 + 16 * len(frames)
head, body = struct.pack("<HHH", 0, 1, len(frames)), b""
for s, d in frames:
    head += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(d), off)
    off += len(d)
    body += d
open("src-tauri/icons/icon.ico", "wb").write(head + body)
for name, s in (("32x32", 32), ("64x64", 64), ("128x128", 128), ("128x128@2x", 256)):
    Image.open(f"{src}/ico-{s}.png").convert("RGBA").save(f"src-tauri/icons/{name}.png")
