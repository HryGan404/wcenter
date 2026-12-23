"""Regenerate Aperture assets with python3-gi-cairo, gir1.2-rsvg-2.0 and MinGW windres."""
import io
from pathlib import Path
import struct
import subprocess
import tempfile

import cairo
import gi

gi.require_version("Rsvg", "2.0")
from gi.repository import Rsvg

ROOT = Path(__file__).resolve().parents[1]
ICONS = ROOT / "packaging/icons"
SIZES = (16, 20, 24, 32, 40, 48, 64, 96, 128, 256)


def render(svg, size):
    surface = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    rect = Rsvg.Rectangle()
    rect.width = rect.height = size
    Rsvg.Handle.new_from_data(svg).render_document(cairo.Context(surface), rect)
    png = io.BytesIO()
    surface.write_to_png(png)
    return png.getvalue()


def ico(svg):
    directory = bytearray(struct.pack("<HHH", 0, 1, len(SIZES)))
    images = bytearray()
    for size in SIZES:
        png = render(svg, size)
        offset = 6 + 16 * len(SIZES) + len(images)
        directory.extend(struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0,
                                     1, 32, len(png), offset))
        images.extend(png)
    return directory + images


with tempfile.TemporaryDirectory() as tmp:
    folder = Path(tmp)
    source = (ROOT / "docs/assets/wcenter.svg").read_bytes()
    source = source.replace(b'width="128" height="128"', b'width="16" height="16"')
    # Explorer and the desktop launcher need one palette for both backgrounds.
    graphite = (b"#444444", b"#2d2d2d", b"#1b1b1b")
    palettes = [
        ("", (b"#969696", b"#808080", b"#696969")),
        ("-graphite", graphite),
        ("-white", (b"#fafafa", b"#e6e6e6", b"#cccccc")),
    ]
    rc = []
    for index, (suffix, palette) in enumerate(palettes, 1):
        svg = source
        for old, new in zip(graphite, palette):
            if old not in svg:
                raise ValueError(f"Missing graphite gradient stop {old!r}")
            svg = svg.replace(old, new)
        (ICONS / f"wcenter{suffix}-symbolic.svg").write_bytes(svg)
        (folder / f"{index}.ico").write_bytes(ico(svg))
        rc.append(f'{index} ICON "{index}.ico"\n')
    (folder / "icons.rc").write_text("".join(rc))
    subprocess.run(["x86_64-w64-mingw32-windres", "--preprocessor=cpp",
                    "icons.rc", "-O", "res", "-o", ROOT / "packaging/windows/icons.res"],
                   cwd=folder, check=True)
