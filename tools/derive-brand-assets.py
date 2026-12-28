#!/usr/bin/env python3
"""Derive the shipped web brand assets from the committed logo.

Source of truth: docs/branding/peacecraft3-logo.png (transparent
2146x733 gold wordmark/emblem). Everything the pages and launcher ship is cropped
or resized from it at build time by this script — no hand-picked
colours, no separate artwork:

  web/brand/favicon-32.png   32x32,  emblem crop on the launcher ink
  web/brand/favicon-180.png 180x180, same mark, apple-touch-icon size
  web/brand/social.png     1200x630, tight logo centred on the launcher ink
  web/brand/logo-720.png    720px wide header-logo derivative (PNG)
  crates/peacecraft3/art/launcher-logo.png  1440px wide native launcher logo

Palette constants below are the launcher's own tokens, duplicated in
web/index.html (:root --bg) and web/demo.html — keep the three in sync.
The emblem crop is the leftmost 1/6 of the tight logo bbox: the column
profile shows the emblem's horn/spike occupying the left edge while
the wordmark runs the rest of the width, so a square crop there stays
a recognisable mark at 32px without any invented glyph.

Run: python3 tools/derive-brand-assets.py [--check]
--check exits nonzero if the outputs on disk differ from a fresh
derivation (catches a stale logo or a hand-edited derivative).
Requires Pillow; the derivation is refused, never approximated, when
the source is missing or the save would be non-deterministic.
"""

import argparse
import io
import os
import sys
from pathlib import Path

try:
    from PIL import Image
except ImportError:  # png_bytes() and derive() refuse identically without Pillow
    Image = None  # type: ignore[assignment]

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "docs" / "branding" / "peacecraft3-logo.png"
OUT_DIR = ROOT / "web" / "brand"
LAUNCHER_LOGO = "launcher-logo.png"
INK = (6, 9, 12, 255)  # launcher --bg, web/index.html :root
EMBLEM_FRACTION = (1, 6)  # leftmost sixth of the tight bbox


def destination(name: str) -> Path:
    if name == LAUNCHER_LOGO:
        return ROOT / "crates" / "peacecraft3" / "art" / name
    return OUT_DIR / name


def png_bytes(image) -> bytes:
    """Smallest of the truecolor and 256-colour palette encodings.

    The gold wordmark's anti-aliased edges carry tens of thousands of
    near-identical colours, which inflate a truecolor PNG roughly
    fourfold for no visible gain (composited error stays ~1/255 per
    channel at display size). The palette encoding wins everywhere
    except the 32px favicon, where the truecolor form is smaller, so
    pick per derivative instead of forcing one encoding.
    """
    require_pillow()
    buf = io.BytesIO()
    image.save(buf, format="PNG", optimize=True)
    truecolor = buf.getvalue()
    palette = image.convert("RGBA").quantize(colors=256, method=Image.FASTOCTREE, dither=Image.NONE)
    buf = io.BytesIO()
    palette.save(buf, format="PNG", optimize=True)
    palette_bytes = buf.getvalue()
    return palette_bytes if len(palette_bytes) < len(truecolor) else truecolor


def require_pillow() -> None:
    if Image is None:
        raise SystemExit("derive-brand-assets: Pillow is required (pip install Pillow)")


def derive() -> dict[str, bytes]:
    require_pillow()
    if not SOURCE.is_file() or SOURCE.is_symlink():
        raise SystemExit(f"derive-brand-assets: missing logo source: {SOURCE}")
    logo = Image.open(SOURCE).convert("RGBA")
    bbox = logo.getbbox()
    if bbox is None:
        raise SystemExit("derive-brand-assets: logo has no opaque pixels")
    logo = logo.crop(bbox)
    width, height = logo.size

    cut = max(1, width * EMBLEM_FRACTION[0] // EMBLEM_FRACTION[1])
    emblem = logo.crop((0, 0, cut, height))
    e_bbox = emblem.getbbox()
    if e_bbox is None:
        raise SystemExit("derive-brand-assets: emblem crop is empty")
    emblem = emblem.crop(e_bbox)

    def square(size: int) -> bytes:
        canvas = Image.new("RGBA", (size, size), INK)
        scale = min(size / emblem.width, size / emblem.height) * 0.82
        fitted = emblem.copy()
        fitted.thumbnail((max(1, round(emblem.width * scale)),
                          max(1, round(emblem.height * scale))), Image.LANCZOS)
        canvas.alpha_composite(fitted, ((size - fitted.width) // 2,
                                        (size - fitted.height) // 2))
        return png_bytes(canvas)

    social = Image.new("RGBA", (1200, 630), INK)
    scale = min(1080 / width, 512 / height)
    fitted = logo.copy()
    fitted.thumbnail((round(width * scale), round(height * scale)), Image.LANCZOS)
    social.alpha_composite(fitted, ((1200 - fitted.width) // 2,
                                    (630 - fitted.height) // 2))
    social_bytes = png_bytes(social)

    header = logo.copy()
    header.thumbnail((720, 720), Image.LANCZOS)

    # The source has stray, nearly transparent pixels below the artwork; on a
    # layout they would read as a gap.
    launcher = logo.crop(logo.getchannel("A").point(lambda a: 255 if a > 32 else 0).getbbox())
    launcher.thumbnail((1440, 1440), Image.LANCZOS)

    return {
        "favicon-32.png": square(32),
        "favicon-180.png": square(180),
        "social.png": social_bytes,
        "logo-720.png": png_bytes(header),
        LAUNCHER_LOGO: png_bytes(launcher),
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true",
                        help="exit nonzero if on-disk outputs differ from a fresh derivation")
    args = parser.parse_args()
    derived = derive()
    if args.check:
        stale = [name for name, data in derived.items()
                 if not destination(name).is_file() or destination(name).read_bytes() != data]
        if stale:
            parser.exit(1, f"derive-brand-assets: stale/missing derivative(s): {', '.join(stale)}\n")
        print(f"brand assets current: {', '.join(sorted(derived))}")
        return
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    for name, data in derived.items():
        # Stage beside the destination, then rename over it: a bare
        # write_bytes truncates the previous derivative up front, so a
        # rerun killed mid-write leaves a partial PNG where a complete
        # one stood. The pid suffix keeps concurrent runs from sharing
        # a stage.
        target = destination(name)
        staging = target.parent / f".{name}.staging-{os.getpid()}"
        try:
            staging.write_bytes(data)
            os.replace(staging, target)
        except BaseException:
            staging.unlink(missing_ok=True)
            raise
        print(f"wrote {target} ({len(data)} bytes)")


if __name__ == "__main__":
    main()
