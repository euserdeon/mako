"""Makes what the Finder reads from the renders of `build.py`.

    python pack.py <folder with hard.png, external.png, optical.png and server.png>

Each gets its shadow, fills the square and is written as 256 pixels a side of premultiplied BGRA to
`shell/finder-render/src/disks`. It needs Pillow and numpy.
"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter

SIDE = 256
OUT = Path(__file__).resolve().parents[2] / "shell/finder-render/src/disks"


def with_shadow(picture):
    left, top, right, bottom = picture.getchannel("A").getbbox()
    width, height = right - left, bottom - top
    room = round(width * 0.10)
    out = Image.new("RGBA", (width + room * 2, height + room * 2), (0, 0, 0, 0))
    disk = picture.crop((left, top, right, bottom))
    # The shape of the disk itself, a little lower and soft: close under it, wider away.
    shade = np.zeros((out.height, out.width), np.float32)
    for lower, soft, much in ((0.020, 0.010, 0.30), (0.042, 0.018, 0.26)):
        one = Image.new("L", out.size, 0)
        one.paste(disk.getchannel("A"), (room, room + round(width * lower)))
        shade = np.maximum(shade, np.asarray(one.filter(ImageFilter.GaussianBlur(width * soft))) * much)
    out.putalpha(Image.fromarray(shade.round().astype(np.uint8)))
    out.alpha_composite(disk, (room, room))
    return out, room


def pack(name, folder):
    picture, room = with_shadow(Image.open(folder / f"{name}.png").convert("RGBA"))
    # The disk, not its shadow, is as wide as the other icons are.
    scale = SIDE * 0.91 / (picture.width - room * 2)
    small = picture.resize((round(picture.width * scale), round(picture.height * scale)), Image.LANCZOS)
    square = Image.new("RGBA", (SIDE, SIDE), (0, 0, 0, 0))
    square.paste(small, ((SIDE - small.width) // 2, (SIDE - small.height) // 2))
    px = np.asarray(square).astype(np.uint32)
    alpha = px[..., 3:]
    colour = (px[..., 2::-1] * alpha + 127) // 255
    OUT.mkdir(exist_ok=True)
    (OUT / f"{name}.bgra").write_bytes(np.concatenate([colour, alpha], axis=2).astype(np.uint8).tobytes())


for disk in ("hard", "external", "optical", "server"):
    pack(disk, Path(sys.argv[1]))
