#!/usr/bin/env python3
"""Regenerate MEAIS Lumislice lockups and splash with fontTools and uharfbuzz."""

from io import BytesIO
from pathlib import Path
import re
import shutil
import subprocess

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont
import uharfbuzz as hb

ROOT = Path(__file__).resolve().parents[1]
BRANDING = ROOT / "assets" / "branding"
FONT_PATH = Path(
    "/usr/share/fonts/truetype/sand-box/google/Montserrat/"
    "Montserrat-VariableFont_wght.ttf"
)
RESVG = Path.home() / ".cargo" / "bin" / "resvg"
WORDMARK = "MEAIS Lumislice"
WORDMARK_SCALE = 92 / 700
WORDMARK_X = 259.68
WORDMARK_BASELINE = 186.24
VIEW_HEIGHT = 280.48
RIGHT_MARGIN = 33.58
PNG_SIZE = (1839, 561)


def outline_text(text, scale):
    ttfont = TTFont(FONT_PATH)
    instantiateVariableFont(ttfont, {"wght": 500}, inplace=True)
    font_data = BytesIO()
    ttfont.save(font_data)
    face = hb.Face(font_data.getvalue())
    hb_font = hb.Font(face)
    hb_font.scale = (face.upem, face.upem)
    buffer = hb.Buffer()
    buffer.add_str(text)
    buffer.guess_segment_properties()
    hb.shape(hb_font, buffer)

    glyph_set = ttfont.getGlyphSet()
    glyph_order = ttfont.getGlyphOrder()
    pen = SVGPathPen(glyph_set)
    cursor_x = 0
    cursor_y = 0
    for info, position in zip(buffer.glyph_infos, buffer.glyph_positions):
        glyph_name = glyph_order[info.codepoint]
        transform = (
            scale,
            0,
            0,
            -scale,
            (cursor_x + position.x_offset) * scale,
            (cursor_y + position.y_offset) * scale,
        )
        glyph_set[glyph_name].draw(TransformPen(pen, transform))
        cursor_x += position.x_advance
        cursor_y += position.y_advance
    return pen.getCommands(), cursor_x * scale


def lockup_source(mark, wordmark_path, fill, view_width, png_canvas=False):
    if png_canvas:
        width, height = PNG_SIZE
        raster_view_height = view_width * height / width
        view_y = (VIEW_HEIGHT - raster_view_height) / 2
        view_box = f"0 {view_y:.6f} {view_width:.6f} {raster_view_height:.6f}"
    else:
        width, height = round(view_width * 2), 561
        view_box = f"0 0 {view_width:.2f} {VIEW_HEIGHT}"
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" '
        f'height="{height}" viewBox="{view_box}">\n'
        f"{mark}\n"
        f'<path d="{wordmark_path}" fill="{fill}" '
        f'transform="translate({WORDMARK_X},{WORDMARK_BASELINE})"/>\n'
        "</svg>\n"
    )


def rasterize(source, output, width, height):
    subprocess.run(
        [
            str(RESVG),
            "--width",
            str(width),
            "--height",
            str(height),
            "--resources-dir",
            str(BRANDING),
            "-",
            str(output),
        ],
        input=source,
        text=True,
        check=True,
    )


def main():
    dark_path = BRANDING / "lumislice-lockup-dark.svg"
    light_path = BRANDING / "lumislice-lockup-light.svg"
    mark_pattern = re.compile(
        r'<g transform="translate\(-6\.16,12\.24\) scale\(0\.92\)">.*?</g>',
        re.DOTALL,
    )
    dark_mark = mark_pattern.search(dark_path.read_text()).group(0)
    light_mark = mark_pattern.search(light_path.read_text()).group(0)
    wordmark_path, wordmark_advance = outline_text(WORDMARK, WORDMARK_SCALE)
    view_width = WORDMARK_X + wordmark_advance + RIGHT_MARGIN

    variants = {
        "lumislice-lockup-dark": (dark_mark, "#F1EADC"),
        "lumislice-lockup-light": (light_mark, "#2C1538"),
        "lumislice-lockup": (dark_mark, "#F1EADC"),
    }
    for name, (mark, fill) in variants.items():
        source = lockup_source(mark, wordmark_path, fill, view_width)
        svg_path = BRANDING / f"{name}.svg"
        svg_path.write_text(source)
        rasterize(
            lockup_source(mark, wordmark_path, fill, view_width, png_canvas=True),
            BRANDING / f"{name}.png",
            *PNG_SIZE,
        )

    shutil.copyfile(dark_path, ROOT / "site" / "img" / "lumislice-lockup-dark.svg")

    content_left = 17.76
    content_top = 36.16
    content_bottom = 240.40
    content_right = view_width - RIGHT_MARGIN
    splash_scale = 1080 / (content_right - content_left)
    splash_x = 640 - (content_left + content_right) / 2 * splash_scale
    splash_y = 335 - (content_top + content_bottom) / 2 * splash_scale
    version_path, version_advance = outline_text("0.1.0", 0.036)
    version_x = 640 - version_advance / 2
    splash = (
        '<svg xmlns="http://www.w3.org/2000/svg" width="1280" height="720" '
        'viewBox="0 0 1280 720">\n'
        '<rect width="1280" height="720" fill="#1A0F22"/>\n'
        f'<g transform="translate({splash_x:.4f},{splash_y:.4f}) scale({splash_scale:.8f})">\n'
        f"{dark_mark}\n"
        f'<path d="{wordmark_path}" fill="#F1EADC" '
        f'transform="translate({WORDMARK_X},{WORDMARK_BASELINE})"/>\n'
        "</g>\n"
        f'<path d="{version_path}" fill="#F2B233" '
        f'transform="translate({version_x:.4f},526)"/>\n'
        "</svg>\n"
    )
    rasterize(splash, BRANDING / "lumislice-splash-en-1280x720.png", 1280, 720)


if __name__ == "__main__":
    main()
