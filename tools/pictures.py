#!/usr/bin/env python3
"""The pictures of the README, from what the app really draws. It needs Pillow and the DejaVu fonts.

    mkdir -p FRAMES/demo FRAMES/states
    CAPSULE_DEMO=FRAMES/demo DROP_STATES=FRAMES/states cargo test -- --ignored demo_frames state_pictures
    python3 tools/pictures.py FRAMES
"""
import re
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

OUT = Path(__file__).resolve().parents[1] / 'docs/images'
FONT = '/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf'
INK = '#0b0d12'
#: What each light says, in the order of the files.
SAYS = ['Ready', 'Listening', 'Thinking', 'Working', 'Done', 'Failed', 'Paused']


def paper(width, height):
    """A light desktop, so that what is white is seen on it."""
    picture = Image.new('RGB', (width, height))
    draw = ImageDraw.Draw(picture)
    for y in range(height):
        t = y / height
        draw.line((0, y, width, y), tuple(round(a + (b - a) * t) for a, b in zip((240, 244, 249), (217, 226, 237))))
    return picture


def demo(folder):
    width, height = 1080, 230
    back = paper(width, height)
    frames, times = [], []
    for i, path in enumerate(sorted(folder.glob('*.rgba'))):
        size = tuple(int(n) for n in re.search(r'-(\d+)x(\d+)', path.name).groups())
        capsule = Image.frombytes('RGBa', size, path.read_bytes()).convert('RGBA')
        frame = back.copy()
        frame.paste(capsule, ((width - size[0]) // 2, (height - size[1]) // 2), capsule)
        time = round((i + 1) * 1000 / 24) - round(i * 1000 / 24)
        # Equal frames in a row are one longer frame.
        if frames and frame.tobytes() == frames[-1].tobytes():
            times[-1] += time
        else:
            frames.append(frame)
            times.append(time)
    frames[0].save(OUT / 'demo.webp', save_all=True, append_images=frames[1:], duration=times, loop=0, quality=88, method=6)


def states(folder):
    paths = sorted(folder.glob('*.rgba'))
    step, height, side = 168, 236, 264
    picture = Image.new('RGB', (step * len(paths) + 40, height), 'white')
    draw, font = ImageDraw.Draw(picture), ImageFont.truetype(FONT, 21)
    for i, (path, says) in enumerate(zip(paths, SAYS, strict=True)):
        drop = Image.frombytes('RGBA', (side, side), path.read_bytes()).convert('RGBa').resize((176, 176), Image.Resampling.LANCZOS)
        center = 20 + step * i + step // 2
        picture.paste(drop.convert('RGBA'), (center - 88, 8), drop.convert('RGBA'))
        draw.text((center, 196), says, INK, font, 'mm')
    picture.save(OUT / 'states.png', optimize=True)


OUT.mkdir(parents=True, exist_ok=True)
demo(Path(sys.argv[1]) / 'demo')
states(Path(sys.argv[1]) / 'states')
for path in sorted(OUT.iterdir()):
    print(path.name, path.stat().st_size)
