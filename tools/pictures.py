#!/usr/bin/env python3
"""The pictures of the README, from what the app really draws. It needs Pillow and the DejaVu fonts.

    mkdir -p FRAMES/demo FRAMES/faces
    CAPSULE_DEMO=FRAMES/demo PILOT_FACES=FRAMES/faces cargo test -- --ignored demo_frames face_pictures
    python3 tools/pictures.py FRAMES
"""
import re
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

OUT = Path(__file__).resolve().parents[1] / 'docs/images'
FONT = '/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf'
SOFT = Image.Resampling.LANCZOS


def sky(width, height, clouds):
    """The background of the banner."""
    picture = Image.new('RGB', (width, height))
    draw = ImageDraw.Draw(picture)
    for y in range(height):
        t = y / height
        draw.line((0, y, width, y), tuple(round(a + (b - a) * t) for a, b in zip((168, 214, 250), (226, 247, 250))))
    layer = Image.new('RGBA', (2 * width, 2 * height))
    draw = ImageDraw.Draw(layer)
    for x, y, r in clouds:
        draw.ellipse([2 * (x - r), 2 * (y - r), 2 * (x + r), 2 * (y + r)], (249, 253, 253, 235))
    layer = layer.resize((width, height), SOFT)
    picture.paste(layer, (0, 0), layer)
    return picture


def demo(folder):
    width, height = 1080, 230
    back = sky(width, height, [(-30, 242, 96), (92, 264, 70), (190, 272, 52), (905, 270, 76), (1010, 248, 90), (1090, 230, 80)])
    frames, times = [], []
    for i, path in enumerate(sorted(folder.glob('*.rgba'))):
        size = tuple(int(n) for n in re.search(r'-(\d+)x(\d+)', path.name).groups())
        capsule = Image.frombytes('RGBa', size, path.read_bytes()).convert('RGBA')
        frame = back.copy()
        frame.paste(capsule, ((width - size[0]) // 2, (height - size[1]) // 2 - 6), capsule)
        time = round((i + 1) * 1000 / 24) - round(i * 1000 / 24)
        # Equal frames in a row are one longer frame.
        if frames and frame.tobytes() == frames[-1].tobytes():
            times[-1] += time
        else:
            frames.append(frame)
            times.append(time)
    frames[0].save(OUT / 'demo.webp', save_all=True, append_images=frames[1:], duration=times, loop=0, quality=88, method=6)


def faces(folder):
    paths = sorted(folder.glob('*.rgba'))
    step, height, side = 168, 236, 128
    width = step * len(paths) + 40
    picture = sky(width, height, [(-20, 270, 100), (110, 290, 80), (width - 130, 292, 86), (width, 260, 100)])
    draw, font = ImageDraw.Draw(picture), ImageFont.truetype(FONT, 22)
    for i, path in enumerate(paths):
        face = Image.frombytes('RGBA', (side, side), path.read_bytes())
        center = 20 + step * i + step // 2
        picture.paste(face, (center - side // 2, 34), face)
        draw.text((center, 194), path.stem.split('-')[1].capitalize(), '#07193d', font, 'mm')
    picture.save(OUT / 'pilot.png', optimize=True)


OUT.mkdir(parents=True, exist_ok=True)
demo(Path(sys.argv[1]) / 'demo')
faces(Path(sys.argv[1]) / 'faces')
for path in sorted(OUT.iterdir()):
    print(path.name, path.stat().st_size)
