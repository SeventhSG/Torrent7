"""Draws every raster Torrent7 ships: the window and tray icon, the Linux desktop icon and
the README icon.

The mark is a 7 whose stem turns into a download arrow, off-black on a rust tile. The
outline is the same polygon as the mark in crates/app/ui/icons.slint, on a 100 by 100 grid. Run
from the repository root:

    python build/make-assets.py
"""
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "crates" / "app" / "assets"

RUST_TOP = (214, 106, 56)
RUST_BOTTOM = (176, 76, 34)
INK = (17, 18, 21)
PAPER = (236, 237, 239)

# One outline: bar, stem, arrowhead.
MARK = [(25, 22), (75, 22), (75, 37), (53.5, 63), (62.5, 63), (46, 83),
        (29.5, 63), (38.5, 63), (60, 37), (25, 37)]

SS = 4  # supersampling, for clean edges at every size


def draw(size: int) -> Image.Image:
    return logo(size * SS, small=size <= 24).resize((size, size), Image.LANCZOS)


def logo(big: int, small: bool) -> Image.Image:
    tile = Image.new("RGBA", (big, big))
    g = ImageDraw.Draw(tile)
    for y in range(big):
        t = y / (big - 1)
        g.line([(0, y), (big, y)], fill=tuple(round(RUST_TOP[i] * (1 - t) + RUST_BOTTOM[i] * t) for i in range(3)) + (255,))

    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))
    mask = Image.new("L", (big, big), 0)
    # Tiny icons get squarer corners and a bigger mark, so the 7 stays legible.
    radius = 0.18 if small else 0.235
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, big - 1, big - 1), radius=big * radius, fill=255)
    img.paste(tile, (0, 0), mask)

    scale, offset = (1.12, -6) if small else (1.0, 0)
    pts = [((x * scale + offset) * big / 100, (y * scale + offset) * big / 100) for x, y in MARK]
    ImageDraw.Draw(img).polygon(pts, fill=INK)
    return img


def tray(badge=None) -> Image.Image:
    """The app's own logo, drawn as for small sizes. A dot means data is moving, pause bars
    mean slow mode."""
    big = 512
    img = logo(big, small=True)
    d = ImageDraw.Draw(img)
    if badge == "moving":
        d.ellipse((big - 210, big - 210, big - 1, big - 1), fill=INK)
        d.ellipse((big - 176, big - 176, big - 35, big - 35), fill=PAPER)
    elif badge == "slow":
        d.ellipse((big - 260, big - 260, big - 1, big - 1), fill=INK)
        d.rectangle((big - 190, big - 195, big - 148, big - 65), fill=PAPER)
        d.rectangle((big - 112, big - 195, big - 70, big - 65), fill=PAPER)
    return img.resize((64, 64), Image.LANCZOS)


def main() -> None:
    ASSETS.mkdir(parents=True, exist_ok=True)
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    frames = [draw(s) for s in sizes]
    frames[-1].save(ASSETS / "Torrent7.ico", sizes=[(s, s) for s in sizes], append_images=frames[:-1])
    draw(256).save(ASSETS / "Torrent7-256.png")
    draw(512).save(ROOT / "assets" / "icon-512.png")
    tray().save(ASSETS / "tray-idle.png")
    tray("moving").save(ASSETS / "tray-moving.png")
    tray("slow").save(ASSETS / "tray-slow.png")
    print("wrote", ASSETS / "Torrent7.ico", ASSETS / "Torrent7-256.png", ROOT / "assets" / "icon-512.png")


if __name__ == "__main__":
    main()
