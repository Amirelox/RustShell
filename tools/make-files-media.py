"""Motion-design media for RustShell Files and the file-engine benchmark.

Two pieces, one visual system — the same canvas, glow, typography, header,
chapter dashes and easing as tools/make-motion.py:

  docs/media/files.gif      the file manager reel (16.3 s)
      01 browse   real screenshots: Photos folder with the image preview, a
                  click on another row swaps the preview, then the text preview
      02 arrange  three tabs, a click on the Documents tab, Ctrl+\\ dual pane,
                  a click into the right pane moves the active outline
      03 find     the recursive search results with the pointer in the box
      04 operate  context menu on a ZIP, Extract here, the live progress bar,
                  the unpacked folder and the Recycle Bin
  docs/media/benchmark.gif  the speed difference between the engines (12.2 s)
      title       "Same disk. Different engine." — --bench payload summary
      chart       copy / move / delete / extract: RustShell's bar against the
                  Windows shell (tar.exe for extract), times counting up to the
                  measured values, speed-up badge popping per row
      memory      working set: RustShell Files 101 MB against explorer.exe
                  269 MB + 445 MB of helper processes
      outro       tagline, repository link, measured-on footnote

The numbers come from a real `rustshell.exe --bench` run (2026-12-15):

  case        RustShell   other engine   speed-up
  copy          781 ms      7.92 s         x10.14
  move            3 ms      445 ms       x147.31
  delete        431 ms      1.50 s         x3.48
  extract       838 ms      1.23 s         x1.46   (tar.exe)

Screenshots are captured by tools/files-shots.py. Everything renders at 2x and
downsamples with Lanczos; the GIF palette follows the main reel (MEDIANCUT plus
MAXCOVERAGE, no dithering) with an extra slice reserved for the smooth
background glow, and every pixel is mapped to its exact nearest palette entry
so frame deltas stay compressible.

Usage:
  python tools/make-files-media.py                # render + encode both GIFs
  python tools/make-files-media.py files|bench    # only one of the two
  python tools/make-files-media.py preview files 1.5 4.0 7.5
  python tools/make-files-media.py preview bench 1.2 4.5 8.5
"""

import math
import os
import shutil
import sys
import time
from pathlib import Path

import numpy as np
from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent
MEDIA = ROOT / "docs" / "media"
FILES_OUT = MEDIA / "files.gif"
BENCH_OUT = MEDIA / "benchmark.gif"
FRAMES_FILES = Path(os.environ.get("TEMP", ".")) / "rustshell-filesgif-frames"
FRAMES_BENCH = Path(os.environ.get("TEMP", ".")) / "rustshell-benchgif-frames"

W, H = 1280, 720
SS = 2
SW, SH = W * SS, H * SS
FPS = 25

BG = (14, 14, 16)
TEXT = (244, 244, 246)
SOFT = (212, 212, 222)
MUTED = (164, 164, 176)
CAPTION = (126, 126, 140)
FAINT = (104, 104, 118)
STROKE = (38, 38, 44)
ACCENT = (208, 0, 12)
ACCENT_HI = (244, 72, 82)
DASH_OFF = (58, 58, 66)
SHELL_BAR = (112, 112, 124)
HELPER_BAR = (74, 74, 86)

FONT_DIR = Path(r"C:\Windows\Fonts")
FONT_FILES = {"semibold": "seguisb.ttf", "regular": "segoeui.ttf", "mono": "CascadiaMono.ttf"}


# ---------------------------------------------------------------------------
# easing
# ---------------------------------------------------------------------------
def clamp01(value):
    return 0.0 if value < 0.0 else 1.0 if value > 1.0 else value


def ease_out_cubic(t):
    t = clamp01(t)
    return 1.0 - (1.0 - t) ** 3


def ease_in_cubic(t):
    t = clamp01(t)
    return t * t * t


def ease_in_out_cubic(t):
    t = clamp01(t)
    return 4.0 * t * t * t if t < 0.5 else 1.0 - (-2.0 * t + 2.0) ** 3 / 2.0


def ease_out_expo(t):
    t = clamp01(t)
    return 1.0 if t >= 1.0 else 1.0 - 2.0 ** (-10.0 * t)


def ease_out_back(t, s=1.70158):
    t = clamp01(t)
    c3 = s + 1.0
    return 1.0 + c3 * (t - 1.0) ** 3 + s * (t - 1.0) ** 2


def lerp(a, b, t):
    return a + (b - a) * t


def lerp2(p, q, t):
    return (lerp(p[0], q[0], t), lerp(p[1], q[1], t))


# ---------------------------------------------------------------------------
# fonts
# ---------------------------------------------------------------------------
def load_font(kind, size):
    return ImageFont.truetype(str(FONT_DIR / FONT_FILES[kind]), round(size * SS))


F = {
    "wordmark": load_font("semibold", 84),
    "wordmark_s": load_font("semibold", 72),
    "heading": load_font("semibold", 55),
    "eyebrow": load_font("mono", 13.5),
    "body": load_font("regular", 20),
    "sub": load_font("regular", 25),
    "sub_s": load_font("regular", 22),
    "tag": load_font("mono", 13),
    "link": load_font("mono", 16),
    "hdr": load_font("semibold", 18),
    "hdr_tag": load_font("mono", 12),
    "caption": load_font("mono", 12),
    "big": load_font("semibold", 74),
    "out_line": load_font("regular", 22),
    "out_word": load_font("semibold", 64),
    "legend": load_font("regular", 17),
    "chart_label": load_font("mono", 15.5),
    "chart_desc": load_font("regular", 14.5),
    "chart_value": load_font("mono", 14),
    "badge": load_font("semibold", 22),
    "badge_s": load_font("regular", 13.5),
    "mem_label": load_font("mono", 16),
    "mem_desc": load_font("regular", 15.5),
    "mem_value": load_font("mono", 14.5),
    "seg_label": load_font("mono", 12.5),
    "mem_badge": load_font("semibold", 30),
    "mem_heading": load_font("semibold", 44),
    "mem_body": load_font("regular", 18.5),
    "foot": load_font("mono", 11),
}


# ---------------------------------------------------------------------------
# canvas primitives (final px in, internal px out)
# ---------------------------------------------------------------------------
def paste_mask(canvas, color, mask, xi, yi, alpha=1.0):
    left = max(0, -xi)
    top = max(0, -yi)
    right = min(mask.width, SW - xi)
    bottom = min(mask.height, SH - yi)
    if right <= left or bottom <= top or alpha <= 0.004:
        return
    if left or top or right < mask.width or bottom < mask.height:
        mask = mask.crop((left, top, right, bottom))
    if alpha < 0.996:
        mask = mask.point([int(v * alpha) for v in range(256)])
    canvas.paste(color, (xi + left, yi + top), mask)


def paste_sprite(canvas, sprite, x, y, alpha=1.0):
    if alpha <= 0.004:
        return
    xi, yi = int(round(x * SS)), int(round(y * SS))
    alpha_ch = sprite.getchannel("A")
    rgba = sprite
    left = max(0, -xi)
    top = max(0, -yi)
    right = min(rgba.width, SW - xi)
    bottom = min(rgba.height, SH - yi)
    if right <= left or bottom <= top:
        return
    if left or top or right < rgba.width or bottom < rgba.height:
        rgba = rgba.crop((left, top, right, bottom))
        alpha_ch = alpha_ch.crop((left, top, right, bottom))
    if alpha < 0.996:
        alpha_ch = alpha_ch.point([int(v * alpha) for v in range(256)])
    canvas.paste(rgba, (xi + left, yi + top), alpha_ch)


def paste_round_rect(canvas, box, radius, color, alpha=1.0):
    if alpha <= 0.004:
        return
    x0, y0, x1, y1 = (int(round(v * SS)) for v in box)
    w, h = x1 - x0, y1 - y0
    if w <= 0 or h <= 0:
        return
    mask = Image.new("L", (w, h), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [0, 0, w - 1, h - 1], min(round(radius * SS), min(w, h) // 2), fill=255
    )
    paste_mask(canvas, color, mask, x0, y0, alpha)


def paste_round_ring(canvas, box, radius, color, alpha, width):
    if alpha <= 0.004:
        return
    x0, y0, x1, y1 = (int(round(v * SS)) for v in box)
    w, h = x1 - x0, y1 - y0
    if w <= 2 or h <= 2:
        return
    mask = Image.new("L", (w, h), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [0, 0, w - 1, h - 1], round(radius * SS), outline=255, width=max(1, round(width * SS))
    )
    paste_mask(canvas, color, mask, x0, y0, alpha)


def circle_mask(radius, ring_width=None):
    d = max(2, int(round(radius * SS * 2)) + 2)
    mask = Image.new("L", (d, d), 0)
    draw = ImageDraw.Draw(mask)
    box = [0, 0, d - 1, d - 1]
    if ring_width is None:
        draw.ellipse(box, fill=255)
    else:
        draw.ellipse(box, outline=255, width=max(1, round(ring_width * SS)))
    return mask


def paste_circle(canvas, cx, cy, radius, color, alpha=1.0):
    if alpha <= 0.004:
        return
    mask = circle_mask(radius)
    paste_mask(canvas, color, mask, int(round(cx * SS - mask.width / 2)), int(round(cy * SS - mask.height / 2)), alpha)


def paste_ring_circle(canvas, cx, cy, radius, color, alpha, width):
    if alpha <= 0.004:
        return
    mask = circle_mask(radius, width)
    paste_mask(canvas, color, mask, int(round(cx * SS - mask.width / 2)), int(round(cy * SS - mask.height / 2)), alpha)


def paste_stacked_bar(canvas, x, y, width, height, radius, segments, alpha=1.0):
    """A rounded bar split into coloured segments at exact widths (final px)."""
    width = max(2.0, width)
    if alpha <= 0.004:
        return
    xi, yi = int(round(x * SS)), int(round(y * SS))
    wi, hi = int(round(width * SS)), int(round(height * SS))
    if wi <= 0 or hi <= 0:
        return
    mask = Image.new("L", (wi, hi), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, wi - 1, hi - 1], round(radius * SS), fill=255)
    cursor = 0.0
    for seg_width, color in segments:
        if seg_width <= 0:
            continue
        left = max(0, int(round(cursor * SS)))
        right = min(wi, int(round((cursor + seg_width) * SS)))
        if right > left:
            paste_mask(canvas, color, mask.crop((left, 0, right, hi)), xi + left, yi, alpha)
        cursor += seg_width


SHADOWS = {}


def paste_shadow(canvas, x, y, w, h, radius, alpha, blur=22, offset_y=10):
    if alpha <= 0.004:
        return
    key = (round(w, 1), round(h, 1), round(radius, 1), blur)
    if key not in SHADOWS:
        margin = 60
        size = (int(round((w + 2 * margin) * SS)), int(round((h + 2 * margin) * SS)))
        mask = Image.new("L", size, 0)
        ImageDraw.Draw(mask).rounded_rectangle(
            [margin * SS, margin * SS, (margin + w) * SS, (margin + h) * SS],
            round(radius * SS),
            fill=255,
        )
        mask = mask.filter(ImageFilter.GaussianBlur(blur * SS * 0.5))
        SHADOWS[key] = (mask, margin)
    mask, margin = SHADOWS[key]
    paste_mask(canvas, (0, 0, 0), mask, int(round((x - margin) * SS)), int(round((y - margin + offset_y) * SS)), alpha)


def draw_text(canvas, x, y, text, font, color, alpha=1.0, anchor="la", tracking=0.0):
    alpha = clamp01(alpha)
    if alpha <= 0.004 or not text:
        return
    if tracking == 0.0 and alpha >= 0.996:
        ImageDraw.Draw(canvas).text((round(x * SS), round(y * SS)), text, font=font, fill=color, anchor=anchor)
        return
    px, py = x * SS, y * SS
    pad = 4
    if tracking == 0.0:
        left, top, right, bottom = font.getbbox(text, anchor=anchor)
        w, h = right - left + pad * 2, bottom - top + pad * 2
        mask = Image.new("L", (w, h), 0)
        ImageDraw.Draw(mask).text((pad - left, pad - top), text, font=font, fill=255, anchor=anchor)
        ox, oy = px + left - pad, py + top - pad
    else:
        vanchor = "l" + anchor[1]
        advances = [font.getlength(ch) + tracking * SS for ch in text]
        total = sum(advances) - tracking * SS
        if anchor[0] == "m":
            block_left = px - total / 2.0
        elif anchor[0] == "r":
            block_left = px - total
        else:
            block_left = px
        left, top, right, bottom = font.getbbox(text, anchor=vanchor)
        w = int(total) + pad * 2 + 16
        h = (bottom - top) + pad * 2
        mask = Image.new("L", (w, h), 0)
        draw = ImageDraw.Draw(mask)
        cx = pad
        for ch, adv in zip(text, advances):
            draw.text((cx, pad - top), ch, font=font, fill=255, anchor=vanchor)
            cx += adv
        ox, oy = block_left - pad, py + top - pad
    if alpha < 0.996:
        mask = mask.point([int(v * alpha) for v in range(256)])
    paste_mask(canvas, color, mask, int(round(ox)), int(round(oy)))


def draw_mark(canvas, cx, cy, size, gap, per_square):
    step = size + gap
    corners = ((-1, -1), (1, -1), (-1, 1), (1, 1))
    for (sx, sy), (ox, oy, sc, alpha) in zip(corners, per_square):
        if alpha <= 0.004 or sc <= 0.01:
            continue
        side = size * sc
        x = cx + sx * step / 2.0 + ox - side / 2.0
        y = cy + sy * step / 2.0 + oy - side / 2.0
        paste_round_rect(canvas, (x, y, x + side, y + side), 0.17 * side, ACCENT, alpha)


def draw_cursor(canvas, cx, cy, alpha=1.0, click_age=None):
    if alpha <= 0.004:
        return
    if click_age is not None and 0.0 <= click_age <= 0.38:
        p = click_age / 0.38
        e = ease_out_cubic(p)
        paste_ring_circle(canvas, cx, cy, 9.0 + e * 21.0, (255, 255, 255), (1.0 - p) * 0.6 * alpha, 1.7)
    paste_circle(canvas, cx, cy, 13.0, (255, 255, 255), 0.13 * alpha)
    paste_circle(canvas, cx, cy, 6.0, (250, 250, 252), alpha)


def word_letters(canvas, cx, y_top, text, font, color, t, start, step, dur, rise, out_a, out_dy):
    total = font.getlength(text) / SS
    x = cx - total / 2.0
    for i, ch in enumerate(text):
        adv = font.getlength(ch) / SS
        p = ease_out_cubic((t - (start + i * step)) / dur)
        alpha = p * out_a
        if alpha > 0.004:
            draw_text(canvas, x, y_top + (1.0 - p) * rise + out_dy, ch, font, color, alpha, anchor="la")
        x += adv


def draw_part(canvas, t, t_in, d_in, t_out, d_out, rise=26.0, spring=None):
    """Entrance (fade + rise, optional spring) and exit (drift up + fade)."""
    pin = ease_out_cubic((t - t_in) / d_in)
    pout = ease_in_out_cubic((t - t_out) / d_out)
    pos = ease_out_back((t - t_in) / d_in, spring) if spring else pin
    return (1.0 - pos) * rise - pout * 18.0, pin * (1.0 - pout)


# ---------------------------------------------------------------------------
# background: flat canvas, accent glows, dot grid
# ---------------------------------------------------------------------------
def build_background():
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    bg = np.empty((H, W, 3), np.float32)
    bg[:] = BG

    def glow(cx, cy, radius, color, strength):
        d2 = ((xx - cx) ** 2 + (yy - cy) ** 2) / (radius * radius)
        a = strength * np.exp(-d2 * 2.0)
        for channel in range(3):
            bg[..., channel] += color[channel] * a

    glow(985, 340, 540, (208, 0, 12), 0.075)
    glow(150, 650, 460, (58, 106, 255), 0.050)
    glow(640, 40, 420, (255, 255, 255), 0.014)
    base = Image.fromarray(np.clip(bg, 0, 255).astype(np.uint8), "RGB")
    base = base.resize((SW, SH), Image.BICUBIC)
    draw = ImageDraw.Draw(base)
    step = 32 * SS
    r = 1.0 * SS
    for y in range(16 * SS, SH, step):
        for x in range(16 * SS, SW, step):
            draw.ellipse([x - r, y - r, x + r, y + r], fill=(28, 28, 34))
    return base


BG_INTERNAL = None


# ---------------------------------------------------------------------------
# shared chrome
# ---------------------------------------------------------------------------
def draw_header(canvas, t, right_label, t_in, t_out):
    if t < t_in:
        return
    p = ease_out_cubic((t - t_in) / 0.50) * (1.0 - ease_in_out_cubic((t - t_out) / 0.36))
    if p <= 0.004:
        return
    per = [(0.0, 0.0, 1.0, p)] * 4
    draw_mark(canvas, 81.0, 50.0, 7.0, 2.0, per)
    draw_text(canvas, 100.0, 39.0, "RustShell", F["hdr"], TEXT, p, anchor="la")
    draw_text(canvas, 1208.0, 42.0, right_label, F["hdr_tag"], FAINT, p, anchor="ra", tracking=2.2)
    grow = ease_out_cubic((t - t_in) / 0.70)
    x1 = 72.0 + 1136.0 * grow
    if x1 > 73.0:
        paste_round_rect(canvas, (72.0, 84.0, x1, 85.0), 0.0, STROKE, p)


def draw_chapter(canvas, t, index, spans, presence):
    if presence <= 0.004:
        return
    local = t - spans[index][0]
    k = ease_out_cubic(local / 0.44)
    widths = [20.0] * len(spans)
    widths[index] = 20.0 + 24.0 * k
    if index > 0:
        widths[index - 1] = 20.0 + 24.0 * (1.0 - k)
    x = 72.0
    y = 620.0
    for j, w in enumerate(widths):
        color = ACCENT if j == index else DASH_OFF
        paste_round_rect(canvas, (x, y, x + w, y + 4.0), 2.0, color, presence)
        x += w + 8.0


def scene_text(canvas, t, out_start, out_dur, eyebrow, heading, body):
    def phase(t_in, d_in, rise):
        pin = ease_out_cubic((t - t_in) / d_in)
        pout = ease_in_out_cubic((t - out_start) / out_dur)
        return (1.0 - pin) * rise - pout * 20.0, pin * (1.0 - pout), pin

    dy, a, pin = phase(0.06, 0.36, 10.0)
    if a > 0.004:
        slide = (1.0 - pin) * -10.0
        paste_round_rect(canvas, (72.0 + slide, 241.0 + dy, 79.0 + slide, 248.0 + dy), 2.0, ACCENT, a)
        draw_text(canvas, 90.0 + slide, 234.0 + dy, eyebrow, F["eyebrow"], ACCENT_HI, a, anchor="la", tracking=2.2)
    for i, line in enumerate(heading):
        dy, a, _ = phase(0.12 + i * 0.075, 0.44, 32.0)
        if a > 0.004:
            draw_text(canvas, 72.0, 268.0 + i * 62.0 + dy, line, F["heading"], TEXT, a, anchor="la")
    for i, line in enumerate(body):
        dy, a, _ = phase(0.28 + i * 0.06, 0.44, 22.0)
        if a > 0.004:
            draw_text(canvas, 72.0, 430.0 + i * 30.5 + dy, line, F["body"], MUTED, a, anchor="la")


def cursor_pos(t, path):
    if t <= path[0][0]:
        return path[0][1]
    for i in range(len(path) - 1):
        t0, p0 = path[i]
        t1, p1 = path[i + 1]
        if t <= t1:
            p = ease_in_out_cubic((t - t0) / max(1e-6, t1 - t0))
            return lerp2(p0, p1, p)
    return path[-1][1]


def cursor_alpha(t, cursor, out_start, out_dur):
    appear = ease_out_cubic((t - cursor["appear"]) / 0.22)
    vanish = 1.0 - ease_in_out_cubic((t - cursor.get("vanish", 99.0)) / 0.22)
    return appear * vanish


# ---------------------------------------------------------------------------
# FILE MANAGER REEL
# ---------------------------------------------------------------------------
CARD_SRC_W, CARD_SRC_H = 1104, 704
CARD_SCALE = 0.47
CARD_W, CARD_H = CARD_SRC_W * CARD_SCALE, CARD_SRC_H * CARD_SCALE
CARD_LEFT = 645.0
CARD_TOP = 168.0
CAP_Y = 531.0

F_INTRO_END = 2.40
F_SPANS = [(2.40, 5.10), (5.10, 8.20), (8.20, 10.50), (10.50, 14.20)]
F_OUTRO_START = 14.20
F_OUTRO_LEN = 2.10
F_TOTAL = F_OUTRO_START + F_OUTRO_LEN
F_FRAME_COUNT = round(F_TOTAL * FPS)

FILES_CHAPTERS = [
    (
        "01 — BROWSE",
        ["Explorer's layout.", "None of the weight."],
        [
            "Command bar, sidebar tree, breadcrumbs, details list —",
            "plus thumbnails decoded off-thread and a live preview",
            "pane for images, text files, folders and metadata.",
        ],
    ),
    (
        "02 — ARRANGE",
        ["Two panes.", "Many tabs."],
        [
            "Ctrl+T opens tabs, Ctrl+\\ splits the window into two",
            "independent panes — each with its own tabs, history",
            "and selection. Click either side to make it active.",
        ],
    ),
    (
        "03 — FIND",
        ["Search that", "never blocks."],
        [
            "Typing filters the folder at once; Enter walks the tree",
            "in the background — relative paths, a live match count,",
            "cancellable at any moment.",
        ],
    ),
    (
        "04 — OPERATE",
        ["Right-click", "does the work."],
        [
            "Own copy engine, Recycle Bin and undo stack; ZIP",
            "archives unpacked in-process by a built-in DEFLATE",
            "decoder — no shell helpers.",
        ],
    ),
]

FILES_SPRITES = {}
FILES_SCENES = []


def shot_xy(sx, sy):
    """A pixel in a 1104x704 screenshot -> canvas coordinates inside the slot."""
    return (CARD_LEFT + sx * CARD_SCALE, CARD_TOP + sy * CARD_SCALE)


def load_shot(name):
    img = Image.open(MEDIA / name).convert("RGBA")
    return img.resize((round(CARD_W * SS), round(CARD_H * SS)), Image.LANCZOS)


def build_files_assets():
    for key, name in {
        "photos": "files-photos.png",
        "photos_ember": "files-photos-ember.png",
        "code": "files-code.png",
        "tabs": "files-tabs.png",
        "tabs_docs": "files-tabs-docs.png",
        "dual": "files-dual.png",
        "dual_right": "files-dual-right.png",
        "search": "files-search.png",
        "menu": "files-menu.png",
        "extracting": "files-extracting.png",
        "extract": "files-extract.png",
        "trash": "files-trash.png",
    }.items():
        FILES_SPRITES[key] = load_shot(name)

    FILES_SCENES.clear()
    FILES_SCENES.extend([
        {
            "dur": 2.70,
            "chapter": FILES_CHAPTERS[0],
            "beats": [
                {"t": 0.10, "dur": 0.50, "rise": 34.0, "key": "photos",
                 "caption": "Photos · aurora.png — 960 × 600 px, decoded off the UI thread"},
                {"t": 0.94, "dur": 0.22, "slide": 0.0, "key": "photos_ember",
                 "caption": "Photos · ember.png — the preview follows the selection"},
                {"t": 1.36, "dur": 0.26, "slide": 34.0, "key": "code",
                 "caption": "RustShell/src · taskbar.rs — text preview with wrapped excerpts"},
            ],
            "cursor": {
                "appear": 0.40,
                "vanish": 1.18,
                "path": [(0.40, (1006, 474)), (0.54, (1006, 474)), (0.84, shot_xy(250, 189))],
                "clicks": [0.90],
            },
        },
        {
            "dur": 3.10,
            "chapter": FILES_CHAPTERS[1],
            "beats": [
                {"t": 0.10, "dur": 0.50, "rise": 34.0, "key": "tabs",
                 "caption": "Three tabs · src, Photos, Documents — each keeps its own view"},
                {"t": 0.80, "dur": 0.22, "slide": 0.0, "key": "tabs_docs",
                 "caption": "Click Documents — the list, columns and status follow"},
                {"t": 1.52, "dur": 0.26, "slide": 34.0, "key": "dual",
                 "caption": "Ctrl+\\ · two panes, two tab strips, two selections"},
                {"t": 2.20, "dur": 0.22, "slide": 0.0, "key": "dual_right",
                 "caption": "Click the right pane — the active outline moves there"},
            ],
            "cursor": {
                "appear": 0.42,
                "path": [
                    (0.42, (1010, 470)), (0.52, (1010, 470)), (0.74, shot_xy(294, 87)),
                    (0.86, shot_xy(294, 87)), (1.26, (1118, 486)), (1.56, (1118, 486)),
                    (2.08, shot_xy(800, 317)),
                ],
                "clicks": [0.76, 2.14],
            },
        },
        {
            "dur": 2.30,
            "chapter": FILES_CHAPTERS[2],
            "beats": [
                {"t": 0.10, "dur": 0.50, "rise": 34.0, "key": "search",
                 "caption": "Search \"rs\" · 7 matches in 34 entries, scanned in the background"},
            ],
            "cursor": {
                "appear": 0.46,
                "path": [(0.46, (996, 472)), (0.58, (996, 472)), (0.90, shot_xy(981, 47))],
                "clicks": [0.96],
            },
            "caret": {"t": 0.96, "sx": 917.0, "sy": 39.0, "sh": 18.0},
        },
        {
            "dur": 3.70,
            "chapter": FILES_CHAPTERS[3],
            "beats": [
                {"t": 0.10, "dur": 0.50, "rise": 34.0, "key": "menu",
                 "caption": "Context menu on release-0.1.zip — Extract here"},
                {"t": 1.02, "dur": 0.24, "slide": 0.0, "key": "extracting",
                 "caption": "Built-in ZIP reader · Extract 99% · Cancel stays available"},
                {"t": 1.68, "dur": 0.24, "slide": 0.0, "key": "extract",
                 "caption": "902 items, 48.3 MB unpacked — Ctrl+Z removes them again"},
                {"t": 2.42, "dur": 0.26, "slide": 34.0, "key": "trash",
                 "caption": "Delete goes to our own Recycle Bin — restore or Ctrl+Z undo"},
            ],
            "cursor": {
                "appear": 0.44,
                "vanish": 1.12,
                "path": [(0.44, (1008, 474)), (0.56, (1008, 474)), (0.90, shot_xy(445, 279))],
                "clicks": [0.96],
            },
        },
    ])


def beat_state(t, beats, index):
    """(alpha, dx, dy) for card `index` in a slot, or None when invisible.

    A beat with `slide` moves in on top of the previous card (which stays
    opaque underneath until it is covered), so stacking two screenshots never
    shows a double exposure. A beat with `slide: 0` is a fast in-place swap:
    both ramps reach their end within a frame or two.
    """
    beat = beats[index]
    start = beat.get("t", 0.0)
    if t < start:
        return None
    dur = beat.get("dur", 0.30)
    raw = (t - start) / dur
    p_in = ease_out_cubic(raw)
    rise = beat.get("rise", 0.0)
    slide = beat.get("slide", 0.0)
    nxt = beats[index + 1] if index + 1 < len(beats) else None
    out_raw = clamp01((t - nxt["t"]) / nxt.get("dur", 0.30)) if nxt else 0.0
    if nxt and nxt.get("slide", 0.0) > 0.0:
        alpha_out = 1.0
        drift = 0.0
    else:
        alpha_out = 1.0 - clamp01(out_raw * 3.2) if nxt else 1.0
        drift = -14.0 * ease_in_out_cubic(out_raw) if nxt else 0.0
    if rise:
        alpha_in = p_in
        pos = ease_out_back((t - start) / (dur + 0.16), 1.05)
        dy = (1.0 - pos) * rise
    else:
        alpha_in = clamp01(raw * 3.0)
        dy = 0.0
    alpha = alpha_in * alpha_out
    if alpha <= 0.004:
        return None
    dx = slide * (1.0 - p_in) + drift
    return alpha, dx, dy


def draw_slot_card(canvas, key, x, y, alpha):
    if alpha <= 0.004:
        return
    paste_shadow(canvas, x, y, CARD_W, CARD_H, 12.0, 0.62 * alpha, blur=28, offset_y=14)
    paste_sprite(canvas, FILES_SPRITES[key], x, y, alpha)


def draw_files_scene(canvas, t, scene):
    dur = scene["dur"]
    out_dur = 0.26
    out_start = dur - out_dur
    pout = ease_in_out_cubic((t - out_start) / out_dur)
    out_a = 1.0 - pout
    out_dy = -18.0 * pout

    scene_text(canvas, t, out_start, out_dur, *scene["chapter"])
    beats = scene["beats"]

    for i, beat in enumerate(beats):
        state = beat_state(t, beats, i)
        if state is None:
            continue
        alpha, dx, dy = state
        a = alpha * out_a
        if a <= 0.004:
            continue
        draw_slot_card(canvas, beat["key"], CARD_LEFT + dx, CARD_TOP + dy + out_dy, a)

    for i, beat in enumerate(beats):
        if t < beat["t"]:
            continue
        raw = (t - beat["t"]) / beat.get("dur", 0.30)
        cap_in = ease_out_cubic(raw) if beat.get("rise") else clamp01(raw * 3.0)
        cap_out = 1.0
        if i + 1 < len(beats):
            nxt = beats[i + 1]
            cap_out = 1.0 - clamp01((t - nxt["t"]) / nxt.get("dur", 0.30) * 3.2)
        a = clamp01(cap_in * cap_out) * out_a
        if a <= 0.004:
            continue
        paste_round_rect(canvas, (CARD_LEFT, CAP_Y + 5.0 + out_dy, CARD_LEFT + 5.0, CAP_Y + 10.0 + out_dy), 1.2, ACCENT, a)
        draw_text(canvas, CARD_LEFT + 14.0, CAP_Y + out_dy, beat["caption"], F["caption"], CAPTION, a, anchor="la", tracking=1.0)

    caret = scene.get("caret")
    if caret and t >= caret["t"]:
        cx = CARD_LEFT + caret["sx"] * CARD_SCALE
        top = CARD_TOP + caret["sy"] * CARD_SCALE + out_dy
        bottom = CARD_TOP + (caret["sy"] + caret["sh"]) * CARD_SCALE + out_dy
        if int((t - caret["t"]) * 4.0) % 2 == 0:
            paste_round_rect(canvas, (cx, top, cx + 1.8, bottom), 0.9, TEXT, 0.95 * out_a)

    cursor = scene.get("cursor")
    if cursor:
        a_cur = cursor_alpha(t, cursor, out_start, out_dur) * out_a
        if a_cur > 0.004:
            x, y = cursor_pos(t, cursor["path"])
            click_age = None
            for click in cursor.get("clicks", []):
                if 0.0 <= t - click <= 0.38:
                    click_age = t - click
            draw_cursor(canvas, x, y + out_dy, a_cur, click_age)


def files_header_presence(t):
    if t < 2.32:
        return 0.0
    return ease_out_cubic((t - 2.32) / 0.50) * (1.0 - ease_in_out_cubic((t - F_OUTRO_START) / 0.36))


def draw_files_intro(canvas, t):
    p_out = ease_in_out_cubic((t - 1.86) / 0.46)
    a_out = 1.0 - p_out
    if a_out <= 0.004:
        return
    dy_out = -22.0 * p_out

    p = ease_out_cubic((t - 0.10) / 0.55)
    draw_text(canvas, 640.0, 106.0 + (1.0 - p) * 8.0 + dy_out, "RUSTSHELL FILES  ·  MOTION REEL",
              F["tag"], FAINT, p * a_out, anchor="ma", tracking=4.0)

    cx, cy = 640.0, 248.0
    per = []
    corners = ((-1, -1), (1, -1), (-1, 1), (1, 1))
    for i, (sx, sy) in enumerate(corners):
        t0 = 0.14 + i * 0.035
        pos = ease_out_cubic((t - t0) / 0.60)
        pop = ease_out_back((t - t0) / 0.72, 1.7)
        a = ease_out_cubic((t - t0) / 0.24)
        off = (1.0 - pos) * 122.0
        per.append((sx * off, sy * off + dy_out, 0.35 + 0.65 * pop, a * a_out))
    draw_mark(canvas, cx, cy, 34.0, 8.0, per)

    for delay in (0.0, 0.16):
        pp = clamp01((t - (1.02 + delay)) / 0.66)
        if 0.0 < pp < 1.0:
            e = ease_out_cubic(pp)
            half = 38.0 + e * 98.0
            alpha = (1.0 - pp) ** 1.5 * 0.5 * a_out
            paste_round_ring(canvas, (cx - half, cy - half + dy_out, cx + half, cy + half + dy_out),
                             14.0 + e * 10.0, ACCENT, alpha, 2.0)

    word_letters(canvas, 640.0, 326.0, "RustShell Files", F["wordmark"], TEXT, t, 0.86, 0.026, 0.34, 36.0, a_out, dy_out)

    p = ease_out_cubic((t - 1.22) / 0.46)
    if p > 0.004:
        w = 176.0 * p
        paste_round_rect(canvas, (640.0 - w / 2.0, 456.0 + dy_out, 640.0 + w / 2.0, 459.0 + dy_out), 1.5, ACCENT, a_out)

    p = ease_out_cubic((t - 1.34) / 0.44)
    if p * a_out > 0.004:
        draw_text(canvas, 640.0, 480.0 + (1.0 - p) * 18.0 + dy_out,
                  "Explorer's layout, none of the weight", F["sub"], SOFT, p * a_out, anchor="ma")

    p = ease_out_cubic((t - 1.44) / 0.38)
    if p * a_out > 0.004:
        draw_text(canvas, 640.0, 536.0 + (1.0 - p) * 12.0 + dy_out,
                  "TABS  ·  DUAL PANE  ·  PREVIEWS  ·  RECYCLE BIN  ·  BUILT-IN ZIP",
                  F["tag"], FAINT, p * a_out, anchor="ma", tracking=3.0)


def draw_files_outro(canvas, t):
    p_out = ease_in_out_cubic((t - 1.62) / 0.42)
    a_out = 1.0 - p_out
    if a_out <= 0.004:
        return
    dy_out = -20.0 * p_out
    cx = 640.0

    per = []
    corners = ((-1, -1), (1, -1), (-1, 1), (1, 1))
    for i, (sx, sy) in enumerate(corners):
        t0 = 0.12 + i * 0.03
        pos = ease_out_cubic((t - t0) / 0.56)
        pop = ease_out_back((t - t0) / 0.68, 1.7)
        a = ease_out_cubic((t - t0) / 0.24)
        off = (1.0 - pos) * 96.0
        per.append((sx * off, sy * off + dy_out, 0.4 + 0.6 * pop, a * a_out))
    draw_mark(canvas, cx, 248.0, 30.0, 7.0, per)

    word_letters(canvas, cx, 316.0, "RustShell Files", F["wordmark_s"], TEXT, t, 0.34, 0.024, 0.32, 32.0, a_out, dy_out)

    p = ease_out_cubic((t - 0.66) / 0.46)
    if p > 0.004:
        w = 140.0 * p
        paste_round_rect(canvas, (cx - w / 2.0, 430.0 + dy_out, cx + w / 2.0, 433.0 + dy_out), 1.5, ACCENT, a_out)

    p = ease_out_cubic((t - 0.78) / 0.42)
    if p * a_out > 0.004:
        draw_text(canvas, cx, 454.0 + (1.0 - p) * 16.0 + dy_out,
                  "Explorer's layout, none of the weight", F["sub_s"], SOFT, p * a_out, anchor="ma")

    p = ease_out_cubic((t - 0.90) / 0.42)
    if p * a_out > 0.004:
        draw_text(canvas, cx, 504.0 + (1.0 - p) * 14.0 + dy_out,
                  "github.com/Amirelox/RustShell", F["link"], ACCENT_HI, p * a_out, anchor="ma", tracking=1.2)


def files_frame_index(t):
    for index, (start, end) in enumerate(F_SPANS):
        if start <= t < end:
            return index
    return None


def render_files_frame(frame_index):
    t = frame_index / FPS
    canvas = BG_INTERNAL.copy()
    if t < F_INTRO_END:
        draw_files_intro(canvas, t)
    elif t < F_OUTRO_START:
        for index, (start, end) in enumerate(F_SPANS):
            if start <= t < end:
                draw_files_scene(canvas, t - start, FILES_SCENES[index])
                break
        index = files_frame_index(t)
        if index is not None:
            draw_chapter(canvas, t, index, F_SPANS, files_header_presence(t))
    else:
        draw_files_outro(canvas, t - F_OUTRO_START)
    draw_header(canvas, t, "FILES  ·  MOTION REEL", 2.32, F_OUTRO_START)
    return canvas.resize((W, H), Image.LANCZOS)


# ---------------------------------------------------------------------------
# BENCHMARK REEL
# ---------------------------------------------------------------------------
BENCH_TITLE_END = 2.50
BENCH_CHART = (2.50, 6.80)
BENCH_MEM = (6.80, 10.30)
BENCH_OUTRO_START = 10.30
BENCH_OUTRO_LEN = 1.90
BENCH_TOTAL = BENCH_OUTRO_START + BENCH_OUTRO_LEN
BENCH_FRAME_COUNT = round(BENCH_TOTAL * FPS)

# Measured by `rustshell.exe --bench` on 2026-12-15.
BENCH_ROWS = [
    {"label": "COPY", "desc": "165.9 MB payload · 1 509 items", "rs_ms": 781.0, "other_ms": 7920.0,
     "ratio": 10.14, "badge": "×10.1"},
    {"label": "MOVE", "desc": "same volume — a rename", "rs_ms": 3.0, "other_ms": 445.0,
     "ratio": 147.31, "badge": "×147"},
    {"label": "DELETE", "desc": "recursive · 1 509 items", "rs_ms": 431.0, "other_ms": 1500.0,
     "ratio": 3.48, "badge": "×3.48"},
    {"label": "EXTRACT", "desc": "165 MB archive · versus tar.exe", "rs_ms": 838.0, "other_ms": 1230.0,
     "ratio": 1.46, "badge": "×1.46"},
]

BENCH_BAR_X = 300.0
BENCH_BAR_W = 640.0
BENCH_ROW_Y = 222.0
BENCH_ROW_STEP = 96.0
BENCH_ROW_DELAY = 0.42
BENCH_GROW = 0.85

MEM_BAR_X = 72.0
MEM_BAR_W = 780.0
MEM_RS = 101.0
MEM_SHELL = 269.0
MEM_HELPERS = 445.0
MEM_TOTAL = MEM_SHELL + MEM_HELPERS  # 714 MB
MEM_RATIO = MEM_TOTAL / MEM_RS


def fmt_ms(ms):
    if ms < 1000.0:
        return f"{int(round(ms))} ms"
    return f"{ms / 1000.0:.2f} s"


def fmt_ratio(ratio, progress):
    value = ratio * progress
    if ratio >= 100.0:
        return f"×{value:.0f}"
    if ratio >= 10.0:
        return f"×{value:.1f}"
    return f"×{value:.2f}"


def draw_bench_title(canvas, t):
    p_out = ease_in_out_cubic((t - 1.98) / 0.46)
    a_out = 1.0 - p_out
    if a_out <= 0.004:
        return
    dy_out = -22.0 * p_out

    p = ease_out_cubic((t - 0.14) / 0.55)
    draw_text(canvas, 640.0, 124.0 + (1.0 - p) * 8.0 + dy_out, "RUSTSHELL  ·  FILE ENGINE BENCHMARK",
              F["tag"], FAINT, p * a_out, anchor="ma", tracking=4.0)

    for i, line in enumerate(["Same disk.", "Different engine."]):
        p = ease_out_cubic((t - (0.26 + i * 0.12)) / 0.48)
        draw_text(canvas, 640.0, 198.0 + i * 86.0 + (1.0 - p) * 40.0 + dy_out, line, F["big"], TEXT, p * a_out, anchor="ma")

    p = ease_out_cubic((t - 0.78) / 0.48)
    if p > 0.004:
        w = 180.0 * p
        paste_round_rect(canvas, (640.0 - w / 2.0, 400.0 + dy_out, 640.0 + w / 2.0, 403.0 + dy_out), 1.5, ACCENT, a_out)

    p = ease_out_cubic((t - 0.90) / 0.44)
    if p * a_out > 0.004:
        draw_text(canvas, 640.0, 426.0 + (1.0 - p) * 18.0 + dy_out,
                  "RustShell's own file engine versus SHFileOperation — the one File Explorer uses.",
                  F["sub_s"], SOFT, p * a_out, anchor="ma")

    p = ease_out_cubic((t - 1.04) / 0.42)
    if p * a_out > 0.004:
        draw_text(canvas, 640.0, 484.0 + (1.0 - p) * 12.0 + dy_out,
                  "165.9 MB PAYLOAD  ·  1 509 ITEMS  ·  MEDIAN OF 3 RUNS + WARM-UP",
                  F["tag"], FAINT, p * a_out, anchor="ma", tracking=2.6)


def draw_bench_chart(canvas, t, dur):
    out_dur = 0.45
    out_start = dur - out_dur
    pout = ease_in_out_cubic((t - out_start) / out_dur)
    out_a = 1.0 - pout
    out_dy = -18.0 * pout
    head_in = ease_out_cubic((t - 0.04) / 0.40) * out_a
    if head_in <= 0.004:
        return

    # section label and legend
    paste_round_rect(canvas, (72.0, 124.0 + out_dy, 79.0, 131.0 + out_dy), 2.0, ACCENT, head_in)
    draw_text(canvas, 90.0, 117.0 + out_dy, "FILE OPERATIONS", F["eyebrow"], ACCENT_HI, head_in, anchor="la", tracking=2.2)
    draw_text(canvas, 1208.0, 121.0 + out_dy, "LOWER IS BETTER  ·  MEDIAN OF 3 RUNS", F["hdr_tag"], FAINT, head_in,
              anchor="ra", tracking=1.8)

    lx = 72.0
    ly = 172.0 + out_dy
    paste_round_rect(canvas, (lx, ly - 6.0, lx + 9.0, ly + 3.0), 2.5, ACCENT, head_in)
    draw_text(canvas, lx + 16.0, ly - 10.0, "RustShell", F["legend"], TEXT, head_in, anchor="la")
    w1 = F["legend"].getlength("RustShell") / SS
    gx = lx + 16.0 + w1 + 34.0
    paste_round_rect(canvas, (gx, ly - 6.0, gx + 9.0, ly + 3.0), 2.5, SHELL_BAR, head_in)
    draw_text(canvas, gx + 16.0, ly - 10.0, "Windows shell  ·  tar.exe for extract", F["legend"], MUTED, head_in, anchor="la")

    for index, row in enumerate(BENCH_ROWS):
        ry = BENCH_ROW_Y + index * BENCH_ROW_STEP + out_dy
        label_in = ease_out_cubic((t - (0.10 + index * 0.06)) / 0.34) * out_a
        if label_in > 0.004:
            draw_text(canvas, 72.0, ry, row["label"], F["chart_label"], TEXT, label_in, anchor="la", tracking=2.0)
            draw_text(canvas, 72.0, ry + 24.0, row["desc"], F["chart_desc"], MUTED, label_in, anchor="la")

        start = 0.35 + index * BENCH_ROW_DELAY
        p = ease_out_cubic((t - start) / BENCH_GROW)
        if p <= 0.0:
            continue
        a = out_a
        # RustShell bar
        frac = row["rs_ms"] / row["other_ms"]
        w_rs = max(4.0, BENCH_BAR_W * frac * p)
        paste_round_rect(canvas, (BENCH_BAR_X, ry, BENCH_BAR_X + w_rs, ry + 16.0), 8.0, ACCENT, a)
        # other engine bar
        w_other = BENCH_BAR_W * p
        paste_round_rect(canvas, (BENCH_BAR_X, ry + 24.0, BENCH_BAR_X + w_other, ry + 40.0), 8.0, SHELL_BAR, a)

        # values counting up with the bars
        rs_alpha = ease_out_cubic(p * 2.5) * a
        if p >= 0.999:
            rs_text = fmt_ms(row["rs_ms"])
            other_text = fmt_ms(row["other_ms"])
        else:
            rs_text = fmt_ms(row["rs_ms"] * p)
            other_text = fmt_ms(row["other_ms"] * p)
        draw_text(canvas, BENCH_BAR_X + w_rs + 10.0, ry + 8.0, rs_text, F["chart_value"], TEXT, rs_alpha, anchor="lm")
        draw_text(canvas, BENCH_BAR_X + w_other + 10.0, ry + 32.0, other_text, F["chart_value"], MUTED, rs_alpha, anchor="lm")

        # speed-up badge popping after the bars settle
        pb = ease_out_cubic((t - (start + BENCH_GROW - 0.03)) / 0.34)
        if pb > 0.004:
            badge_text = row["badge"] if pb >= 0.999 else fmt_ratio(row["ratio"], pb)
            lift = (1.0 - ease_out_back(clamp01(pb), 1.6)) * 8.0
            draw_text(canvas, 1208.0, ry - 6.0 + lift, badge_text, F["badge"], ACCENT_HI, clamp01(pb * 1.6) * a,
                      anchor="ra")
            draw_text(canvas, 1208.0, ry + 26.0 + lift, "faster", F["badge_s"], MUTED, clamp01(pb * 1.6) * a, anchor="ra")


def draw_bench_memory(canvas, t, dur):
    out_dur = 0.45
    out_start = dur - out_dur
    pout = ease_in_out_cubic((t - out_start) / out_dur)
    out_a = 1.0 - pout
    out_dy = -18.0 * pout

    head_in = ease_out_cubic((t - 0.04) / 0.40) * out_a
    if head_in <= 0.004:
        return
    paste_round_rect(canvas, (72.0, 124.0 + out_dy, 79.0, 131.0 + out_dy), 2.0, ACCENT, head_in)
    draw_text(canvas, 90.0, 117.0 + out_dy, "MEMORY  ·  WORKING SET", F["eyebrow"], ACCENT_HI, head_in, anchor="la", tracking=2.2)
    draw_text(canvas, 1208.0, 121.0 + out_dy, "ONE PROCESS VS THE SHELL AND ITS HELPERS", F["hdr_tag"], FAINT, head_in,
              anchor="ra", tracking=1.8)

    p = ease_out_cubic((t - 0.12) / 0.44)
    draw_text(canvas, 72.0, 154.0 + (1.0 - p) * 26.0 + out_dy, "And the footprint.", F["mem_heading"], TEXT, p * out_a, anchor="la")
    for i, line in enumerate([
        "RustShell Files is one Direct2D process. Explorer's file window cannot be",
        "separated from the shell — and the shell drags four helper processes along.",
    ]):
        p = ease_out_cubic((t - (0.22 + i * 0.06)) / 0.44)
        if p * out_a > 0.004:
            draw_text(canvas, 72.0, 220.0 + i * 27.0 + (1.0 - p) * 16.0 + out_dy, line, F["mem_body"], MUTED, p * out_a, anchor="la")

    # Row A — RustShell Files
    pa = ease_out_cubic((t - 0.34) / 0.75)
    ya = 322.0 + out_dy
    if pa > 0.0:
        draw_text(canvas, 72.0, ya, "RUSTSHELL FILES", F["mem_label"], TEXT, out_a, anchor="la", tracking=2.0)
        label_w = F["mem_label"].getlength("RUSTSHELL FILES") / SS + 2.0 * 14
        draw_text(canvas, 72.0 + label_w + 18.0, ya + 2.0, "tabs · dual pane · previews · own Recycle Bin · built-in ZIP",
                  F["mem_desc"], MUTED, out_a, anchor="la")
        w_a = MEM_BAR_W * (MEM_RS / MEM_TOTAL) * pa
        paste_round_rect(canvas, (MEM_BAR_X, ya + 32.0, MEM_BAR_X + w_a, ya + 54.0), 11.0, ACCENT, out_a)
        value = "101 MB" if pa >= 0.999 else f"{int(round(MEM_RS * pa))} MB"
        draw_text(canvas, MEM_BAR_X + w_a + 12.0, ya + 43.0, value, F["mem_value"], TEXT, ease_out_cubic(pa * 2.5) * out_a, anchor="lm")

    # Row B — explorer.exe + its helpers, stacked
    pb = ease_out_cubic((t - 0.62) / 0.80)
    yb = 428.0 + out_dy
    if pb > 0.0:
        draw_text(canvas, 72.0, yb, "EXPLORER.EXE + 4 HELPERS", F["mem_label"], TEXT, out_a, anchor="la", tracking=2.0)
        label_w = F["mem_label"].getlength("EXPLORER.EXE + 4 HELPERS") / SS + 2.0 * 24
        draw_text(canvas, 72.0 + label_w + 18.0, yb + 2.0, "the shell + SearchHost, StartMenuExperienceHost, ShellHost, TextInputHost",
                  F["mem_desc"], MUTED, out_a, anchor="la")
        w_shell = MEM_BAR_W * (MEM_SHELL / MEM_TOTAL) * pb
        w_helpers = MEM_BAR_W * (MEM_HELPERS / MEM_TOTAL) * pb
        paste_stacked_bar(canvas, MEM_BAR_X, yb + 32.0, w_shell + w_helpers, 22.0, 11.0,
                          [(w_shell, SHELL_BAR), (w_helpers, HELPER_BAR)], out_a)
        seg_alpha = clamp01((pb - 0.25) / 0.45) * out_a
        if seg_alpha > 0.004:
            draw_text(canvas, MEM_BAR_X + w_shell / 2.0, yb + 43.0, "269 MB", F["seg_label"], (248, 248, 250), seg_alpha, anchor="mm")
            draw_text(canvas, MEM_BAR_X + w_shell + w_helpers / 2.0, yb + 43.0, "+445 MB helpers", F["seg_label"], (222, 222, 232), seg_alpha, anchor="mm")
        value = "714 MB" if pb >= 0.999 else f"{int(round(MEM_TOTAL * pb))} MB"
        draw_text(canvas, MEM_BAR_X + w_shell + w_helpers + 12.0, yb + 43.0, value, F["mem_value"], MUTED, ease_out_cubic(pb * 2.5) * out_a, anchor="lm")

    # footprint badge
    pg = ease_out_cubic((t - 1.42) / 0.36)
    if pg > 0.004:
        text = "×7.1" if pg >= 0.999 else fmt_ratio(MEM_RATIO, pg)
        lift = (1.0 - ease_out_back(clamp01(pg), 1.6)) * 8.0
        draw_text(canvas, 1208.0, 356.0 + lift + out_dy, text, F["mem_badge"], ACCENT_HI, clamp01(pg * 1.6) * out_a, anchor="ra")
        draw_text(canvas, 1208.0, 398.0 + lift + out_dy, "smaller footprint", F["badge_s"], MUTED, clamp01(pg * 1.6) * out_a, anchor="ra")

    pn = ease_out_cubic((t - 1.56) / 0.44)
    if pn * out_a > 0.004:
        draw_text(canvas, 72.0, 556.0 + (1.0 - pn) * 10.0 + out_dy,
                  "101 MB IS THE WHOLE FILE MANAGER  ·  19 THREADS  ·  ~470 HANDLES  ·  269 MB IS THE WHOLE SHELL",
                  F["foot"], FAINT, pn * out_a, anchor="la", tracking=1.6)


def draw_bench_outro(canvas, t):
    p_out = ease_in_out_cubic((t - 1.42) / 0.42)
    a_out = 1.0 - p_out
    if a_out <= 0.004:
        return
    dy_out = -20.0 * p_out
    cx = 640.0

    per = []
    corners = ((-1, -1), (1, -1), (-1, 1), (1, 1))
    for i, (sx, sy) in enumerate(corners):
        t0 = 0.08 + i * 0.03
        pos = ease_out_cubic((t - t0) / 0.54)
        pop = ease_out_back((t - t0) / 0.66, 1.7)
        a = ease_out_cubic((t - t0) / 0.24)
        off = (1.0 - pos) * 90.0
        per.append((sx * off, sy * off + dy_out, 0.4 + 0.6 * pop, a * a_out))
    draw_mark(canvas, cx, 204.0, 26.0, 6.0, per)

    word_letters(canvas, cx, 270.0, "RustShell", F["out_word"], TEXT, t, 0.26, 0.026, 0.30, 30.0, a_out, dy_out)

    p = ease_out_cubic((t - 0.54) / 0.44)
    if p > 0.004:
        w = 132.0 * p
        paste_round_rect(canvas, (cx - w / 2.0, 372.0 + dy_out, cx + w / 2.0, 375.0 + dy_out), 1.5, ACCENT, a_out)

    p = ease_out_cubic((t - 0.64) / 0.42)
    if p * a_out > 0.004:
        draw_text(canvas, cx, 394.0 + (1.0 - p) * 16.0 + dy_out,
                  "Copy. Move. Delete. Extract. All our own code.", F["out_line"], SOFT, p * a_out, anchor="ma")

    p = ease_out_cubic((t - 0.76) / 0.42)
    if p * a_out > 0.004:
        draw_text(canvas, cx, 442.0 + (1.0 - p) * 14.0 + dy_out,
                  "github.com/Amirelox/RustShell", F["link"], ACCENT_HI, p * a_out, anchor="ma", tracking=1.2)

    p = ease_out_cubic((t - 0.88) / 0.42)
    if p * a_out > 0.004:
        draw_text(canvas, cx, 556.0 + (1.0 - p) * 10.0 + dy_out,
                  "MEASURED 2026-12-15  ·  TIMES VARY WITH DISK AND DEFENDER — COMPARE THE RATIOS",
                  F["foot"], FAINT, p * a_out, anchor="ma", tracking=1.6)


def render_bench_frame(frame_index):
    t = frame_index / FPS
    canvas = BG_INTERNAL.copy()
    if t < BENCH_TITLE_END:
        draw_bench_title(canvas, t)
    elif t < BENCH_CHART[1]:
        draw_bench_chart(canvas, t - BENCH_CHART[0], BENCH_CHART[1] - BENCH_CHART[0])
    elif t < BENCH_MEM[1]:
        draw_bench_memory(canvas, t - BENCH_MEM[0], BENCH_MEM[1] - BENCH_MEM[0])
    elif t < BENCH_TOTAL:
        draw_bench_outro(canvas, t - BENCH_OUTRO_START)
    draw_header(canvas, t, "BENCHMARK", 0.10, BENCH_OUTRO_START)
    return canvas.resize((W, H), Image.LANCZOS)


# ---------------------------------------------------------------------------
# encoding (same hybrid palette as tools/make-motion.py)
# ---------------------------------------------------------------------------
def build_palette(files, colors=256, bg_colors=None):
    step = max(1, len(files) // 24)
    sample = files[::step][:24]
    cols = 4
    rows = (len(sample) + cols - 1) // cols
    sheet = Image.new("RGB", (cols * 640, rows * 360), BG)
    for i, path in enumerate(sample):
        tile = Image.open(path).convert("RGB").resize((640, 360), Image.NEAREST)
        sheet.paste(tile, ((i % cols) * 640, (i // cols) * 360))

    if bg_colors is None:
        bg_colors = colors // 4
    n_bg = bg_colors if BG_INTERNAL is not None else 0
    rest = colors - n_bg
    n_mc = rest // 2
    n_max = rest - n_mc
    parts = []
    if n_bg:
        # The static background (glows + dot grid) gets its own slice of the
        # palette; without it the two glows posterise into visible rings.
        bg = BG_INTERNAL.resize((W, H), Image.LANCZOS)
        parts.append((bg.quantize(colors=n_bg, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE), n_bg))
    parts.append((sheet.quantize(colors=n_mc, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE), n_mc))
    parts.append((sheet.quantize(colors=n_max, method=Image.Quantize.MAXCOVERAGE, dither=Image.Dither.NONE), n_max))
    merged = []
    seen = set()
    for image, count in parts:
        values = image.getpalette()[: count * 3]
        for i in range(0, len(values), 3):
            rgb = (values[i], values[i + 1], values[i + 2])
            if rgb not in seen:
                seen.add(rgb)
                merged.append(rgb)
    while len(merged) < colors:
        merged.append((0, 0, 0))
    flat = [channel for rgb in merged[:colors] for channel in rgb]
    palette = Image.new("P", (1, 1))
    palette.putpalette(flat + [0] * (768 - len(flat)))
    return palette


def map_to_palette(image, pal_rgb, pal_flat):
    """Exact nearest-colour mapping. Pillow's own palette conversion is
    approximate and skips adjacent tones on the smooth background glow, which
    shows up as contour rings; per-frame unique colours are few, so brute force
    is cheap and deterministic."""
    pixels = np.asarray(image.convert("RGB"), dtype=np.int32)
    packed = (pixels[..., 0] << 16) | (pixels[..., 1] << 8) | pixels[..., 2]
    uniq, inv = np.unique(packed.ravel(), return_inverse=True)
    colours = np.stack([(uniq >> 16) & 255, (uniq >> 8) & 255, uniq & 255], axis=1)
    lut = np.empty(len(colours), dtype=np.uint8)
    for start in range(0, len(colours), 4096):
        block = colours[start:start + 4096].astype(np.int32)
        dist = ((block[:, None, :] - pal_rgb[None, :, :]) ** 2).sum(axis=2)
        lut[start:start + 4096] = dist.argmin(axis=1)
    height, width = pixels.shape[:2]
    indexed = lut[inv].reshape(height, width)
    result = Image.frombytes("P", (width, height), indexed.tobytes())
    result.putpalette(pal_flat)
    return result


def encode_gif(frames_dir, out_path, colors=256):
    files = sorted(frames_dir.glob("frame_*.png"))
    if not files:
        raise SystemExit(f"no frames in {frames_dir} - run 'render' first")
    palette = build_palette(files, colors)
    pal_flat = palette.getpalette()
    pal_rgb = np.array(pal_flat[: colors * 3], dtype=np.int32).reshape(-1, 3)
    frames = []
    for path in files:
        image = Image.open(path).convert("RGB")
        frames.append(map_to_palette(image, pal_rgb, pal_flat))
    frames[0].save(
        out_path,
        save_all=True,
        append_images=frames[1:],
        duration=round(1000 / FPS),
        loop=0,
        optimize=True,
    )
    return out_path


# ---------------------------------------------------------------------------
# entry points
# ---------------------------------------------------------------------------
ITEMS = {
    "files": {
        "frames": FRAMES_FILES,
        "out": FILES_OUT,
        "count": F_FRAME_COUNT,
        "render": render_files_frame,
        "prepare": build_files_assets,
        "colors": 224,
        "times": [0.5, 1.5, 2.1, 3.2, 4.6, 6.3, 7.4, 8.9, 9.7, 11.4, 12.1, 13.3, 15.2, 16.0],
    },
    "bench": {
        "frames": FRAMES_BENCH,
        "out": BENCH_OUT,
        "count": BENCH_FRAME_COUNT,
        "render": render_bench_frame,
        "prepare": lambda: None,
        "colors": 224,
        "times": [0.8, 1.8, 3.4, 4.6, 5.4, 6.2, 7.6, 8.6, 9.6, 11.2, 11.8],
    },
}


def init():
    global BG_INTERNAL
    if BG_INTERNAL is None:
        BG_INTERNAL = build_background()


def preview(which, times):
    init()
    item = ITEMS[which]
    item["prepare"]()
    out_dir = Path(os.environ.get("TEMP", ".")) / "rustshell-filesmedia-preview"
    out_dir.mkdir(parents=True, exist_ok=True)
    for old in out_dir.glob(f"{which}_*.png"):
        old.unlink()
    cols = 3
    rows = (len(times) + cols - 1) // cols
    sheet = Image.new("RGB", (cols * 640, rows * 360), (0, 0, 0))
    for i, t in enumerate(times):
        started = time.time()
        image = item["render"](round(t * FPS))
        took = time.time() - started
        image.save(out_dir / f"{which}_t{t:05.2f}.png")
        sheet.paste(image.resize((640, 360), Image.BILINEAR), ((i % cols) * 640, (i // cols) * 360))
        print(f"{which} t={t:5.2f}s frame={round(t * FPS):4d} rendered in {took * 1000:.0f} ms")
    sheet_path = out_dir / f"{which}_sheet.png"
    sheet.save(sheet_path)
    print("contact sheet:", sheet_path)
    if which == "files":
        for i, _, body in FILES_CHAPTERS:
            widest = max(F["body"].getlength(line) / SS for line in body)
            print(f"chapter {i}: widest body line {widest:.0f} px")
        for name, font in (("wordmark", "wordmark"), ("outro", "wordmark_s")):
            print(f"{name} width {F[font].getlength('RustShell Files') / SS:.0f} px")
        captions = [beat["caption"] for scene in FILES_SCENES for beat in scene["beats"]]
        widest = max(captions, key=lambda text: F["caption"].getlength(text))
        print(f"caption budget {1208 - (CARD_LEFT + 14):.0f} px; widest {F['caption'].getlength(widest) / SS + len(widest) * 1.0:.0f} px: {widest}")


def render(which):
    init()
    item = ITEMS[which]
    item["prepare"]()
    frames_dir = item["frames"]
    if frames_dir.exists():
        shutil.rmtree(frames_dir)
    frames_dir.mkdir(parents=True)
    started = time.time()
    for index in range(item["count"]):
        image = item["render"](index)
        image.save(frames_dir / f"frame_{index:04d}.png")
        if index % 25 == 0 or index == item["count"] - 1:
            print(f"{which}: frame {index + 1}/{item['count']}  {time.time() - started:6.1f}s", flush=True)
    print(f"{which}: rendered {item['count']} frames in {time.time() - started:.1f}s")


def encode(which):
    init()
    item = ITEMS[which]
    started = time.time()
    encode_gif(item["frames"], item["out"], colors=item.get("colors", 256))
    size = item["out"].stat().st_size
    print(f"wrote {item['out'].relative_to(ROOT)} ({size / 1e6:.2f} MB) in {time.time() - started:.1f}s")


def main():
    args = [value for value in sys.argv[1:] if value != "--keep"]
    keep = "--keep" in sys.argv[1:]
    command = args[0] if args else "all"
    if command == "preview":
        which = args[1] if len(args) > 1 else "files"
        times = [float(value) for value in args[2:]] or ITEMS[which]["times"]
        preview(which, times)
        return
    if command in ("render", "encode"):
        which = args[1] if len(args) > 1 else "files"
        if command == "render":
            render(which)
        else:
            encode(which)
        return
    targets = ["files", "bench"] if command == "all" else [command]
    for which in targets:
        if which not in ITEMS:
            raise SystemExit(f"unknown target {which!r}; use files, bench or all")
        render(which)
        encode(which)
        if not keep:
            shutil.rmtree(ITEMS[which]["frames"], ignore_errors=True)


if __name__ == "__main__":
    main()
