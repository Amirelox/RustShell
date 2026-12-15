"""Motion design reel for RustShell — the animated ident in the README.

This is not a screen recording. It is a designed motion piece built from the
same ingredients the shell is drawn with: the measured Windows 11 palette
(`#0E0E10` canvas, `#202020` bar, `#D0000C` accent), Segoe UI and Cascadia Mono
typography, the four-square Start mark as an animated shape, and real product
screenshots from `docs/media/` used as floating cards.

Storyboard (16.1 s, 1280x720, 25 fps, 256-colour GIF):
  intro      the mark assembles, the wordmark rises letter by letter
  01 taskbar magnified bar card, a hover pill glides across the buttons
  02 start   Home -> All apps -> Categories, clicked with a cursor
  03 windows previews card, close button and End task clicked with a cursor
  04 control notification panel and Quick Settings cards
  outro      the mark returns, tagline and link, fade back to the loop point

Motion language (also documented in the README):
  * entrances: 240-660 ms, cubic ease-out, cards slightly spring past the rest
  * text: 300-440 ms rise of 22-34 px with opacity, 60-75 ms stagger per line
  * exits: 400 ms ease-in-out drift up 18-22 px while fading
  * accent: the red is used for rules, the mark, the active chapter dash and
    the taskbar hover indicator — nothing else
  * reduced motion: the reel itself is the motion showcase; the shell honours
    SPI_GETCLIENTAREAANIMATION at runtime (src/anim.rs)

Everything is rendered at 2x and downsampled with Lanczos for clean edges,
then quantised to one global palette so the GIF stays crisp and small.

Requirements: Pillow (pip install pillow). No shell process is needed — every
screenshot comes from docs/media/.

Usage:
  python tools/make-motion.py                 # render + encode docs/media/motion.gif
  python tools/make-motion.py preview [t ...] # contact sheet of key frames (seconds)
  python tools/make-motion.py render          # PNG frames into %TEMP%
  python tools/make-motion.py encode          # frames -> GIF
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
OUT = MEDIA / "motion.gif"
FRAMES = Path(os.environ.get("TEMP", ".")) / "rustshell-motion-frames"

W, H = 1280, 720
SS = 2  # supersampling factor
SW, SH = W * SS, H * SS
FPS = 25

# Palette sampled from the shell itself (taskbar.png / quick-settings.png).
BG = (14, 14, 16)
TEXT = (244, 244, 246)
SOFT = (212, 212, 222)
MUTED = (164, 164, 176)
FAINT = (104, 104, 118)
STROKE = (38, 38, 44)
ACCENT = (208, 0, 12)
ACCENT_HI = (244, 72, 82)
DASH_OFF = (58, 58, 66)

FONT_DIR = Path(r"C:\Windows\Fonts")
FONT_FILES = {
    "semibold": "seguisb.ttf",
    "regular": "segoeui.ttf",
    "mono": "CascadiaMono.ttf",
}

# Timeline, seconds.
INTRO_END = 2.80
SPANS = [(2.80, 5.56), (5.56, 9.00), (9.00, 11.72), (11.72, 13.96)]
OUTRO_START = 13.96
TOTAL = OUTRO_START + 2.16
FRAME_COUNT = round(TOTAL * FPS)

CHAPTERS = [
    (
        "01 — TASKBAR",
        ["One bar.", "Every screen."],
        [
            "An AppBar on every monitor, buttons grouped by app,",
            "live previews, a real End task — and it hides for",
            "fullscreen apps and auto-hides at the edge.",
        ],
    ),
    (
        "02 — START MENU",
        ["Start, without", "the wait."],
        [
            "Home, All apps and Categories. Pinned tiles, recents,",
            "instant search — preloaded at launch, so the first",
            "open is already there.",
        ],
    ),
    (
        "03 — WINDOWS",
        ["Switch without", "guessing."],
        [
            "Live DWM thumbnails and a close button on each card,",
            "recent documents in the task menu, and End task when",
            "closing is not enough.",
        ],
    ),
    (
        "04 — CONTROL",
        ["Everything", "at hand."],
        [
            "Quick Settings with 3×2 pages and real sliders,",
            "notifications with a calendar and a Focus timer —",
            "all drawn by the same Direct2D code.",
        ],
    ),
]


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
    path = FONT_DIR / FONT_FILES[kind]
    return ImageFont.truetype(str(path), round(size * SS))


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
    "card_label": load_font("mono", 10.5),
}


# ---------------------------------------------------------------------------
# canvas primitives (all coordinates are final px, multiplied by SS here)
# ---------------------------------------------------------------------------
def paste_mask(canvas, color, mask, xi, yi, alpha=1.0):
    """Pastes `color` through an internal-resolution mask at (xi, yi) internal."""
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
    """Pastes an internal-resolution RGBA sprite with its top-left at final (x, y)."""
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
        [0, 0, w - 1, h - 1],
        round(radius * SS),
        outline=255,
        width=max(1, round(width * SS)),
    )
    paste_mask(canvas, color, mask, x0, y0, alpha)


def circle_mask(radius, ring_width=None):
    d = max(2, int(round(radius * SS * 2)) + 2)
    mask = Image.new("L", (d, d), 0)
    box = [0, 0, d - 1, d - 1]
    draw = ImageDraw.Draw(mask)
    if ring_width is None:
        draw.ellipse(box, fill=255)
    else:
        draw.ellipse(box, outline=255, width=max(1, round(ring_width * SS)))
    return mask


def paste_circle(canvas, cx, cy, radius, color, alpha=1.0):
    if alpha <= 0.004:
        return
    mask = circle_mask(radius)
    paste_mask(
        canvas,
        color,
        mask,
        int(round(cx * SS - mask.width / 2)),
        int(round(cy * SS - mask.height / 2)),
        alpha,
    )


def paste_ring_circle(canvas, cx, cy, radius, color, alpha, width):
    if alpha <= 0.004:
        return
    mask = circle_mask(radius, width)
    paste_mask(
        canvas,
        color,
        mask,
        int(round(cx * SS - mask.width / 2)),
        int(round(cy * SS - mask.height / 2)),
        alpha,
    )


SHADOWS = {}


def paste_shadow(canvas, x, y, w, h, radius, alpha, blur=22, offset_y=10):
    """Soft drop shadow for a rounded card (cached mask per card size)."""
    if alpha <= 0.004:
        return
    key = (round(w, 1), round(h, 1), round(radius, 1), blur)
    if key not in SHADOWS:
        margin = 60
        size = (
            int(round((w + 2 * margin) * SS)),
            int(round((h + 2 * margin) * SS)),
        )
        mask = Image.new("L", size, 0)
        ImageDraw.Draw(mask).rounded_rectangle(
            [margin * SS, margin * SS, (margin + w) * SS, (margin + h) * SS],
            round(radius * SS),
            fill=255,
        )
        mask = mask.filter(ImageFilter.GaussianBlur(blur * SS * 0.5))
        SHADOWS[key] = (mask, margin)
    mask, margin = SHADOWS[key]
    paste_mask(
        canvas,
        (0, 0, 0),
        mask,
        int(round((x - margin) * SS)),
        int(round((y - margin + offset_y) * SS)),
        alpha,
    )


def draw_text(canvas, x, y, text, font, color, alpha=1.0, anchor="la", tracking=0.0):
    """Draws text at final (x, y) with optional opacity and letter tracking."""
    alpha = clamp01(alpha)
    if alpha <= 0.004 or not text:
        return
    if tracking == 0.0 and alpha >= 0.996:
        ImageDraw.Draw(canvas).text(
            (round(x * SS), round(y * SS)), text, font=font, fill=color, anchor=anchor
        )
        return
    px, py = x * SS, y * SS
    pad = 4
    if tracking == 0.0:
        left, top, right, bottom = font.getbbox(text, anchor=anchor)
        w, h = right - left + pad * 2, bottom - top + pad * 2
        mask = Image.new("L", (w, h), 0)
        ImageDraw.Draw(mask).text(
            (pad - left, pad - top), text, font=font, fill=255, anchor=anchor
        )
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
    """The four-square Start mark. `per_square` holds (dx, dy, scale, alpha)."""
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
    """Pointer dot used in the interaction beats, with an optional click ripple."""
    if alpha <= 0.004:
        return
    if click_age is not None and 0.0 <= click_age <= 0.38:
        p = click_age / 0.38
        e = ease_out_cubic(p)
        paste_ring_circle(canvas, cx, cy, 9.0 + e * 21.0, (255, 255, 255), (1.0 - p) * 0.6 * alpha, 1.7)
    paste_circle(canvas, cx, cy, 13.0, (255, 255, 255), 0.13 * alpha)
    paste_circle(canvas, cx, cy, 6.0, (250, 250, 252), alpha)


def word_letters(canvas, cx, y_top, text, font, color, t, start, step, dur, rise, out_a, out_dy):
    """Rises the wordmark letter by letter, centered on `cx`."""
    total = font.getlength(text) / SS
    x = cx - total / 2.0
    for i, ch in enumerate(text):
        adv = font.getlength(ch) / SS
        p = ease_out_cubic((t - (start + i * step)) / dur)
        alpha = p * out_a
        if alpha > 0.004:
            draw_text(canvas, x, y_top + (1.0 - p) * rise + out_dy, ch, font, color, alpha, anchor="la")
        x += adv


# ---------------------------------------------------------------------------
# static background: flat canvas, two accent glows, a dot grid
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
# assets: real product screenshots as floating cards
# ---------------------------------------------------------------------------
def content_bands(arr):
    """Splits a composed screenshot into its stacked panels (panel + bar)."""
    mask = arr.max(axis=2) > 30
    rows = mask.sum(axis=1)
    bands = []
    start = None
    for y, count in enumerate(rows):
        if count > 4 and start is None:
            start = y
        elif count <= 4 and start is not None:
            bands.append((start, y))
            start = None
    if start is not None:
        bands.append((start, len(rows)))
    out = []
    for y0, y1 in bands:
        if y1 - y0 < 8:
            continue
        cols = mask[y0:y1].sum(axis=0)
        xs = np.where(cols > 0)[0]
        out.append((int(xs[0]), y0, int(xs[-1]) + 1, y1))
    return out


def panel_sprite(name, scale):
    """Largest panel of a docs/media screenshot as an RGBA sprite at internal res."""
    img = Image.open(MEDIA / name).convert("RGB")
    bands = content_bands(np.asarray(img))
    x0, y0, x1, y1 = max(bands, key=lambda b: (b[3] - b[1]) * (b[2] - b[0]))
    crop = img.crop((x0, y0, x1, y1))
    tw, th = round(crop.width * scale * SS), round(crop.height * scale * SS)
    resized = crop.resize((tw, th), Image.LANCZOS)
    mask = Image.new("L", (tw, th), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [0, 0, tw - 1, th - 1], round(11 * scale * SS), fill=255
    )
    resized.putalpha(mask)
    return resized


def bar_inner():
    img = Image.open(MEDIA / "taskbar.png").convert("RGB")
    return img.crop((24, 24, 1944, 72))  # the 1920x48 bar inside the hero card


BAR_W = 1152.0
BAR_H = 28.8
BAR_X = 64.0
BAR_Y = 648.0


def bar_sprite():
    crop = bar_inner()
    tw, th = round(BAR_W * SS), round(BAR_H * SS)
    resized = crop.resize((tw, th), Image.LANCZOS)
    mask = Image.new("L", (tw, th), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [0, 0, tw - 1, th - 1], round(8 * (BAR_W / 1920.0) * SS), fill=255
    )
    resized.putalpha(mask)
    return resized


def detail_card(label, x0, x1):
    """A magnified slice of the real taskbar inside a floating card."""
    inner = bar_inner()
    strip_w = 557.0
    crop = inner.crop((x0, 0, x1, 48))
    scale = strip_w / float(x1 - x0)
    strip_h = 48.0 * scale
    pad = 18.0
    label_h = 15.0
    top_pad = 13.0
    gap = 8.0
    bottom_pad = 15.0
    card_w = strip_w + pad * 2.0
    card_h = top_pad + label_h + gap + strip_h + bottom_pad
    cw, ch = round(card_w * SS), round(card_h * SS)
    card = Image.new("RGBA", (cw, ch), (0, 0, 0, 0))
    bg_mask = Image.new("L", (cw, ch), 0)
    ImageDraw.Draw(bg_mask).rounded_rectangle([0, 0, cw - 1, ch - 1], round(14 * SS), fill=255)
    card = Image.composite(Image.new("RGBA", (cw, ch), (22, 22, 25, 255)), card, bg_mask)
    ring = Image.new("L", (cw, ch), 0)
    ImageDraw.Draw(ring).rounded_rectangle(
        [0, 0, cw - 1, ch - 1], round(14 * SS), outline=255, width=round(1 * SS)
    )
    card = Image.composite(Image.new("RGBA", (cw, ch), (44, 44, 51, 255)), card, ring)
    ImageDraw.Draw(card).text(
        (round(pad * SS), round(top_pad * SS)), label, font=F["card_label"], fill=FAINT, anchor="la"
    )
    strip_y = top_pad + label_h + gap
    tw, th = round(strip_w * SS), round(strip_h * SS)
    strip = crop.resize((tw, th), Image.LANCZOS).convert("RGBA")
    smask = Image.new("L", (tw, th), 0)
    ImageDraw.Draw(smask).rounded_rectangle([0, 0, tw - 1, th - 1], round(6 * SS), fill=255)
    strip.putalpha(smask)
    card.alpha_composite(strip, (round(pad * SS), round(strip_y * SS)))
    geometry = {
        "w": card_w,
        "h": card_h,
        "pad": pad,
        "strip_y": strip_y,
        "strip_h": strip_h,
        "scale": scale,
        "x0": x0,
    }
    return card, geometry


def hover_masks(card, geo, count=5):
    """One L mask per app button for the hover pill.

    The pill is the bar's own hover colour (46, 46, 47) applied only to pixels
    that are the bar background, so the app icon and its indicator drawn in
    the screenshot stay visible above the highlight instead of being covered.
    """
    cw, ch = card.size
    strip_x = round(geo["pad"] * SS)
    strip_y = round(geo["strip_y"] * SS)
    strip_w = round(557.0 * SS)
    strip_h = round(geo["strip_h"] * SS)
    strip = card.crop((strip_x, strip_y, strip_x + strip_w, strip_y + strip_h)).convert("RGB")
    arr = np.asarray(strip).astype(np.int16)
    bg_like = (np.abs(arr - 32).max(axis=2) <= 6).astype(np.uint8) * 255
    bg_mask = Image.fromarray(bg_like, "L")
    scale = geo["scale"]
    masks = []
    for i in range(count):
        centre = ((168.0 - geo["x0"]) + 44.0 * i) * scale
        pill = Image.new("L", (strip_w, strip_h), 0)
        ImageDraw.Draw(pill).rounded_rectangle(
            [
                round((centre - 21.0 * scale) * SS),
                round(4.0 * scale * SS),
                round((centre + 21.0 * scale) * SS),
                round(44.0 * scale * SS),
            ],
            round(5.0 * scale * SS),
            fill=255,
        )
        full = Image.new("L", (cw, ch), 0)
        full.paste(ImageChops.multiply(pill, bg_mask), (strip_x, strip_y))
        masks.append(full)
    return masks


SPRITES = {}


def build_sprites():
    SPRITES["bar"] = bar_sprite()
    SPRITES["start"] = [
        panel_sprite(name, 0.56)
        for name in ("start-home.png", "start-all-apps.png", "start-categories.png")
    ]
    SPRITES["previews"] = panel_sprite("previews.png", 1.0)
    SPRITES["menu"] = panel_sprite("context-menu.png", 1.0)
    SPRITES["notifications"] = panel_sprite("notifications.png", 0.58)
    SPRITES["quick"] = panel_sprite("quick-settings.png", 0.70)
    card_a, geo_a = detail_card("TASKBAR  ·  GROUPED BY APP", 128, 384)
    card_b, geo_b = detail_card("TRAY  ·  CLOCK  ·  QUICK SETTINGS", 1680, 1918)
    SPRITES["card_a"], SPRITES["card_b"] = card_a, card_b
    SPRITES["geo_a"], SPRITES["geo_b"] = geo_a, geo_b
    SPRITES["hover_a"] = hover_masks(card_a, geo_a)


# ---------------------------------------------------------------------------
# shared chrome: taskbar, header, chapter dashes
# ---------------------------------------------------------------------------
def draw_bar(canvas, t):
    bar = SPRITES["bar"]
    dy = 0.0
    alpha = 1.0
    if t < 2.02:
        return
    if t < 2.90:
        p = ease_out_expo((t - 2.02) / 0.86)
        dy = (1.0 - p) * 76.0
        alpha = clamp01((t - 2.02) / 0.28)
    bar_out = OUTRO_START + 1.48
    if t > bar_out:
        p = ease_in_cubic((t - bar_out) / 0.48)
        dy = p * 80.0
        alpha = 1.0 - clamp01((t - (bar_out + 0.38)) / 0.22)
    paste_shadow(canvas, BAR_X, BAR_Y + dy, BAR_W, BAR_H, 8.0, 0.55 * alpha, blur=18, offset_y=8)
    paste_sprite(canvas, bar, BAR_X, BAR_Y + dy, alpha)


def header_presence(t):
    if t < 2.66:
        return 0.0
    p_in = ease_out_cubic((t - 2.66) / 0.50)
    p_out = ease_in_out_cubic((t - OUTRO_START) / 0.36)
    return p_in * (1.0 - p_out)


def draw_header(canvas, t):
    p = header_presence(t)
    if p <= 0.004:
        return
    per = [(0.0, 0.0, 1.0, p)] * 4
    draw_mark(canvas, 81.0, 50.0, 7.0, 2.0, per)
    draw_text(canvas, 100.0, 39.0, "RustShell", F["hdr"], TEXT, p, anchor="la")
    draw_text(canvas, 1208.0, 42.0, "MOTION REEL", F["hdr_tag"], FAINT, p, anchor="ra", tracking=2.2)
    grow = ease_out_cubic((t - 2.66) / 0.70)
    x1 = 72.0 + 1136.0 * grow
    if x1 > 73.0:
        paste_round_rect(canvas, (72.0, 84.0, x1, 85.0), 0.0, STROKE, p)


def chapter_index(t):
    for index, (start, end) in enumerate(SPANS):
        if start <= t < end:
            return index
    return None


def draw_chapter(canvas, t, index):
    p = header_presence(t)
    if p <= 0.004:
        return
    local = t - SPANS[index][0]
    k = ease_out_cubic(local / 0.44)
    widths = [20.0] * 4
    widths[index] = 20.0 + 24.0 * k
    if index > 0:
        widths[index - 1] = 20.0 + 24.0 * (1.0 - k)
    x = 72.0
    y = 620.0
    for j, w in enumerate(widths):
        color = ACCENT if j == index else DASH_OFF
        paste_round_rect(canvas, (x, y, x + w, y + 4.0), 2.0, color, p)
        x += w + 8.0


# ---------------------------------------------------------------------------
# chapter text column
# ---------------------------------------------------------------------------
def scene_text(canvas, t, out_start, out_dur, eyebrow, heading, body):
    def phase(t_in, d_in, rise):
        pin = ease_out_cubic((t - t_in) / d_in)
        pout = ease_in_out_cubic((t - out_start) / out_dur)
        return (1.0 - pin) * rise - pout * 20.0, pin * (1.0 - pout), pin

    # eyebrow with a small accent square bullet
    dy, a, pin = phase(0.06, 0.36, 10.0)
    if a > 0.004:
        slide = (1.0 - pin) * -10.0
        paste_round_rect(canvas, (72.0 + slide, 241.0 + dy, 79.0 + slide, 248.0 + dy), 2.0, ACCENT, a)
        draw_text(
            canvas, 90.0 + slide, 234.0 + dy, eyebrow, F["eyebrow"], ACCENT_HI, a,
            anchor="la", tracking=2.2,
        )

    for i, line in enumerate(heading):
        dy, a, _ = phase(0.12 + i * 0.075, 0.44, 32.0)
        if a > 0.004:
            draw_text(canvas, 72.0, 268.0 + i * 62.0 + dy, line, F["heading"], TEXT, a, anchor="la")

    for i, line in enumerate(body):
        dy, a, _ = phase(0.28 + i * 0.06, 0.44, 22.0)
        if a > 0.004:
            draw_text(canvas, 72.0, 430.0 + i * 30.5 + dy, line, F["body"], MUTED, a, anchor="la")


def reveal(t, t_in, d_in, t_out, d_out, rise=28.0, spring=1.1):
    """Card entrance: spring up + fade; exit: drift up + fade. Returns (dy, alpha)."""
    p = (t - t_in) / d_in
    a_in = ease_out_cubic(p / 0.55)
    pos = ease_out_back(p, spring)
    pout = ease_in_out_cubic((t - t_out) / d_out)
    return (1.0 - pos) * rise - pout * 18.0, a_in * (1.0 - pout)


# ---------------------------------------------------------------------------
# intro / outro
# ---------------------------------------------------------------------------
def draw_intro(canvas, t):
    p_out = ease_in_out_cubic((t - 2.28) / 0.42)
    a_out = 1.0 - p_out
    if a_out <= 0.004:
        return
    dy_out = -22.0 * p_out

    p = ease_out_cubic((t - 0.14) / 0.60)
    draw_text(
        canvas, 640.0, 106.0 + (1.0 - p) * 8.0 + dy_out, "RUSTSHELL  ·  MOTION REEL",
        F["tag"], FAINT, p * a_out, anchor="ma", tracking=4.0,
    )

    cx, cy = 640.0, 250.0
    per = []
    corners = ((-1, -1), (1, -1), (-1, 1), (1, 1))
    for i, (sx, sy) in enumerate(corners):
        t0 = 0.18 + i * 0.035
        # Position converges without overshoot (the squares are only 8 px
        # apart, so a spring in position would slam them into one blob);
        # the spring lives in the scale instead, which reads as a pop.
        pos = ease_out_cubic((t - t0) / 0.62)
        pop = ease_out_back((t - t0) / 0.74, 1.7)
        a = ease_out_cubic((t - t0) / 0.26)
        off = (1.0 - pos) * 122.0
        per.append((sx * off, sy * off + dy_out, 0.35 + 0.65 * pop, a * a_out))
    draw_mark(canvas, cx, cy, 34.0, 8.0, per)

    for k, delay in enumerate((0.0, 0.16)):
        pp = clamp01((t - (1.12 + delay)) / 0.68)
        if 0.0 < pp < 1.0:
            e = ease_out_cubic(pp)
            half = 38.0 + e * 100.0
            alpha = (1.0 - pp) ** 1.5 * 0.5 * a_out
            paste_round_ring(
                canvas,
                (cx - half, cy - half + dy_out, cx + half, cy + half + dy_out),
                14.0 + e * 10.0,
                ACCENT,
                alpha,
                2.0,
            )

    word_letters(canvas, 640.0, 326.0, "RustShell", F["wordmark"], TEXT, t, 1.00, 0.035, 0.36, 36.0, a_out, dy_out)

    p = ease_out_cubic((t - 1.34) / 0.52)
    if p > 0.004:
        w = 176.0 * p
        paste_round_rect(canvas, (640.0 - w / 2.0, 456.0 + dy_out, 640.0 + w / 2.0, 459.0 + dy_out), 1.5, ACCENT, a_out)

    p = ease_out_cubic((t - 1.52) / 0.46)
    if p * a_out > 0.004:
        draw_text(
            canvas, 640.0, 480.0 + (1.0 - p) * 18.0 + dy_out,
            "A native Windows 11 shell written in Rust", F["sub"], SOFT, p * a_out, anchor="ma",
        )

    p = ease_out_cubic((t - 1.68) / 0.42)
    if p * a_out > 0.004:
        draw_text(
            canvas, 640.0, 536.0 + (1.0 - p) * 12.0 + dy_out,
            "DIRECT2D  ·  DIRECTWRITE  ·  NO WEBVIEW", F["tag"], FAINT, p * a_out,
            anchor="ma", tracking=3.0,
        )


def draw_outro(canvas, t):
    p_out = ease_in_out_cubic((t - 1.66) / 0.42)
    a_out = 1.0 - p_out
    if a_out <= 0.004:
        return
    dy_out = -20.0 * p_out
    cx = 640.0

    per = []
    corners = ((-1, -1), (1, -1), (-1, 1), (1, 1))
    for i, (sx, sy) in enumerate(corners):
        t0 = 0.14 + i * 0.03
        pos = ease_out_cubic((t - t0) / 0.58)
        pop = ease_out_back((t - t0) / 0.70, 1.7)
        a = ease_out_cubic((t - t0) / 0.24)
        off = (1.0 - pos) * 96.0
        per.append((sx * off, sy * off + dy_out, 0.4 + 0.6 * pop, a * a_out))
    draw_mark(canvas, cx, 248.0, 30.0, 7.0, per)

    word_letters(canvas, cx, 316.0, "RustShell", F["wordmark_s"], TEXT, t, 0.38, 0.03, 0.34, 32.0, a_out, dy_out)

    p = ease_out_cubic((t - 0.72) / 0.46)
    if p > 0.004:
        w = 140.0 * p
        paste_round_rect(canvas, (cx - w / 2.0, 430.0 + dy_out, cx + w / 2.0, 433.0 + dy_out), 1.5, ACCENT, a_out)

    p = ease_out_cubic((t - 0.84) / 0.42)
    if p * a_out > 0.004:
        draw_text(
            canvas, cx, 454.0 + (1.0 - p) * 16.0 + dy_out,
            "A native Windows 11 shell written in Rust", F["sub_s"], SOFT, p * a_out, anchor="ma",
        )

    p = ease_out_cubic((t - 0.96) / 0.42)
    if p * a_out > 0.004:
        draw_text(
            canvas, cx, 504.0 + (1.0 - p) * 14.0 + dy_out,
            "github.com/Amirelox/RustShell", F["link"], ACCENT_HI, p * a_out, anchor="ma", tracking=1.2,
        )


# ---------------------------------------------------------------------------
# scene 01 — taskbar
# ---------------------------------------------------------------------------
CARD_A_POS = (598.0, 252.0)
CARD_B_POS = (598.0, 428.0)
HOVER_GLIDES = [(0.86, 1.10, 2, 3), (1.32, 1.56, 3, 4), (1.78, 2.00, 4, 2)]


def hover_index(t):
    index = 2.0
    for t0, t1, a, b in HOVER_GLIDES:
        if t >= t1:
            index = float(b)
        elif t >= t0:
            return a + (b - a) * ease_in_out_cubic((t - t0) / (t1 - t0))
    return index


def scene_taskbar(canvas, t, dur):
    out_start = dur - 0.40
    scene_text(canvas, t, out_start, 0.40, *CHAPTERS[0])

    geo = SPRITES["geo_a"]
    card_a = SPRITES["card_a"]
    ax, ay = CARD_A_POS
    dy, a = reveal(t, 0.10, 0.56, out_start, 0.40, rise=34.0)
    paste_shadow(canvas, ax, ay + dy, geo["w"], geo["h"], 14.0, 0.6 * a)
    paste_sprite(canvas, card_a, ax, ay + dy, a)

    scale = geo["scale"]
    strip_x = ax + geo["pad"]
    strip_y = ay + geo["strip_y"] + dy
    strip_h = geo["strip_h"]
    pin = ease_out_cubic((t - 0.52) / 0.20)
    pa = pin * a
    if pa > 0.004:
        index = hover_index(t)
        lo = int(math.floor(index + 1e-6))
        frac = index - lo
        weights = {lo: 1.0} if frac <= 1e-3 else {lo: 1.0 - frac, lo + 1: frac}
        xi = int(round(ax * SS))
        yi = int(round((ay + dy) * SS))
        for button, weight in weights.items():
            if weight > 0.004:
                paste_mask(canvas, (46, 46, 47), SPRITES["hover_a"][button], xi, yi, pa * weight)
        centre = strip_x + ((168.0 - geo["x0"]) + 44.0 * index) * scale
        draw_cursor(canvas, centre + 11.0, strip_y + strip_h / 2.0 + 9.0, pa)

    geo_b = SPRITES["geo_b"]
    card_b = SPRITES["card_b"]
    bx, by = CARD_B_POS
    dy, a = reveal(t, 0.26, 0.56, out_start, 0.40, rise=34.0)
    paste_shadow(canvas, bx, by + dy, geo_b["w"], geo_b["h"], 14.0, 0.6 * a)
    paste_sprite(canvas, card_b, bx, by + dy, a)


# ---------------------------------------------------------------------------
# scene 02 — Start menu with tab switches
# ---------------------------------------------------------------------------
START_POS = (890.0, 140.0)
START_SWITCHES = [(1.02, 1), (1.80, 2)]
START_SWITCH_DUR = 0.42
START_CLICKS = (1.00, 1.78)


def scene_start(canvas, t, dur):
    out_start = dur - 0.44
    scene_text(canvas, t, out_start, 0.44, *CHAPTERS[1])

    panels = SPRITES["start"]
    fw = panels[0].width / SS
    fh = panels[0].height / SS
    cx, top = START_POS
    left = cx - fw / 2.0

    pin = ease_out_back((t - 0.14) / 0.66, 0.9)
    a_in = ease_out_cubic((t - 0.14) / 0.36)
    pout = ease_in_out_cubic((t - out_start) / 0.44)
    dy = (1.0 - pin) * 170.0 + pout * 100.0
    base_a = a_in * (1.0 - pout)

    state = 0
    transition = None
    for start, index in START_SWITCHES:
        if t >= start + START_SWITCH_DUR:
            state = index
        elif t >= start:
            transition = (state, index, (t - start) / START_SWITCH_DUR)
            break

    def draw_panel(sprite, dx, alpha):
        aa = base_a * alpha
        if aa <= 0.004:
            return
        paste_shadow(canvas, left + dx, top + dy, fw, fh, 12.0, 0.65 * aa, blur=28, offset_y=14)
        paste_sprite(canvas, sprite, left + dx, top + dy, aa)

    if transition is None:
        draw_panel(panels[state], 0.0, 1.0)
    else:
        out_state, in_state, p = transition
        # The outgoing page fades early and the incoming one is opaque by the
        # time it reaches the middle, so the two never blend into a ghost.
        out_alpha = max(0.0, 1.0 - p * 1.9)
        in_alpha = min(1.0, p * 2.6)
        draw_panel(panels[out_state], -40.0 * ease_in_out_cubic(p), out_alpha)
        draw_panel(panels[in_state], 44.0 * (1.0 - ease_out_cubic(p)), in_alpha)

    # cursor clicks the All apps tab, then Categories
    cursor_a = ease_out_cubic((t - 0.52) / 0.22) * (1.0 - pout)
    if cursor_a > 0.004:
        park = (1062.0, 430.0)
        tab_all = (left + 361.5, top + 14.5)
        tab_cat = (left + 419.7, top + 14.5)
        if t < 0.66:
            pos = park
        elif t < 0.94:
            pos = lerp2(park, tab_all, ease_in_out_cubic((t - 0.66) / 0.28))
        elif t < 1.44:
            pos = tab_all
        elif t < 1.72:
            pos = lerp2(tab_all, tab_cat, ease_in_out_cubic((t - 1.44) / 0.28))
        else:
            pos = tab_cat
        click_age = None
        for click in START_CLICKS:
            if 0.0 <= t - click <= 0.38:
                click_age = t - click
        draw_cursor(canvas, pos[0], pos[1], cursor_a, click_age)


# ---------------------------------------------------------------------------
# scene 03 — previews and the task menu
# ---------------------------------------------------------------------------
PREVIEWS_POS = (690.0, 166.0)
MENU_POS = (902.0, 348.0)
MENU_CLOSE_LOCAL = (199.0, 19.0)   # the x button on the first preview card
MENU_ENDTASK_LOCAL = (78.0, 207.0)  # the End task row
WINDOWS_CLICKS = (0.98, 1.64)


def scene_windows(canvas, t, dur):
    out_start = dur - 0.40
    scene_text(canvas, t, out_start, 0.40, *CHAPTERS[2])

    previews = SPRITES["previews"]
    pw = previews.width / SS
    ph = previews.height / SS
    px, py = PREVIEWS_POS
    dy, a = reveal(t, 0.10, 0.52, out_start, 0.40, rise=34.0)
    paste_shadow(canvas, px, py + dy, pw, ph, 11.0, 0.6 * a)
    paste_sprite(canvas, previews, px, py + dy, a)

    menu = SPRITES["menu"]
    mw = menu.width / SS
    mh = menu.height / SS
    mx, my = MENU_POS
    dy2, a2 = reveal(t, 0.40, 0.58, out_start, 0.40, rise=26.0)
    dx2 = (1.0 - ease_out_cubic((t - 0.40) / 0.50)) * 34.0
    paste_shadow(canvas, mx + dx2, my + dy2, mw, mh, 11.0, 0.6 * a2)
    paste_sprite(canvas, menu, mx + dx2, my + dy2, a2)

    pout = ease_in_out_cubic((t - out_start) / 0.40)
    cursor_a = ease_out_cubic((t - 0.52) / 0.22) * (1.0 - pout)
    if cursor_a > 0.004:
        park = (1078.0, 118.0)
        target1 = (px + MENU_CLOSE_LOCAL[0], py + MENU_CLOSE_LOCAL[1])
        target2 = (mx + MENU_ENDTASK_LOCAL[0], my + MENU_ENDTASK_LOCAL[1])
        if t < 0.62:
            pos = park
        elif t < 0.92:
            pos = lerp2(park, target1, ease_in_out_cubic((t - 0.62) / 0.30))
        elif t < 1.22:
            pos = target1
        elif t < 1.56:
            pos = lerp2(target1, target2, ease_in_out_cubic((t - 1.22) / 0.34))
        else:
            pos = target2
        click_age = None
        for click in WINDOWS_CLICKS:
            if 0.0 <= t - click <= 0.38:
                click_age = t - click
        draw_cursor(canvas, pos[0], pos[1], cursor_a, click_age)


# ---------------------------------------------------------------------------
# scene 04 — notifications and Quick Settings
# ---------------------------------------------------------------------------
NOTIF_POS = (580.0, 162.0)
QUICK_POS = (956.0, 300.0)


def scene_control(canvas, t, dur):
    out_start = dur - 0.40
    scene_text(canvas, t, out_start, 0.40, *CHAPTERS[3])

    notif = SPRITES["notifications"]
    nw, nh = notif.width / SS, notif.height / SS
    nx, ny = NOTIF_POS
    dy, a = reveal(t, 0.10, 0.52, out_start, 0.40, rise=34.0)
    paste_shadow(canvas, nx, ny + dy, nw, nh, 11.0, 0.6 * a)
    paste_sprite(canvas, notif, nx, ny + dy, a)

    quick = SPRITES["quick"]
    qw, qh = quick.width / SS, quick.height / SS
    qx, qy = QUICK_POS
    dy2, a2 = reveal(t, 0.34, 0.56, out_start, 0.40, rise=28.0)
    dx2 = (1.0 - ease_out_cubic((t - 0.34) / 0.50)) * 34.0
    paste_shadow(canvas, qx + dx2, qy + dy2, qw, qh, 11.0, 0.6 * a2)
    paste_sprite(canvas, quick, qx + dx2, qy + dy2, a2)


SCENE_FUNCS = [scene_taskbar, scene_start, scene_windows, scene_control]


# ---------------------------------------------------------------------------
# frame compositor
# ---------------------------------------------------------------------------
def render_frame(frame_index):
    t = frame_index / FPS
    canvas = BG_INTERNAL.copy()
    draw_bar(canvas, t)
    if t < INTRO_END:
        draw_intro(canvas, t)
    elif t < OUTRO_START:
        for index, (start, end) in enumerate(SPANS):
            if start <= t < end:
                SCENE_FUNCS[index](canvas, t - start, end - start)
                break
        index = chapter_index(t)
        if index is not None:
            draw_chapter(canvas, t, index)
    else:
        draw_outro(canvas, t - OUTRO_START)
    draw_header(canvas, t)
    return canvas.resize((W, H), Image.LANCZOS)


# ---------------------------------------------------------------------------
# encoding
# ---------------------------------------------------------------------------
def build_palette(files, colors=256):
    """One hybrid global palette sampled from the reel itself.

    Subsamples with NEAREST keep exact source colours. Half of the palette is
    a MEDIANCUT quantisation of the reel (it spends its entries on the dark
    gradient, the card greys and the text antialiasing — everything the
    picture is mostly made of), the other half is MAXCOVERAGE (it spends its
    entries on the widest colour range: icon blues, oranges and greens).
    Dithering is deliberately off: the GIF writer stores frame deltas, and
    error-diffusion noise over a nearly full-frame delta turns a 4 MB file
    into 44 MB.
    """
    step = max(1, len(files) // 24)
    sample = files[::step][:24]
    cols = 4
    rows = (len(sample) + cols - 1) // cols
    sheet = Image.new("RGB", (cols * 640, rows * 360), BG)
    for i, path in enumerate(sample):
        tile = Image.open(path).convert("RGB").resize((640, 360), Image.NEAREST)
        sheet.paste(tile, ((i % cols) * 640, (i // cols) * 360))
    half = colors // 2
    parts = (
        sheet.quantize(colors=half, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE),
        sheet.quantize(colors=colors - half, method=Image.Quantize.MAXCOVERAGE, dither=Image.Dither.NONE),
    )
    merged = []
    seen = set()
    for image, count in zip(parts, (half, colors - half)):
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


def encode_gif(frames_dir, out_path, colors=256, dither=Image.Dither.NONE):
    files = sorted(frames_dir.glob("frame_*.png"))
    if not files:
        raise SystemExit(f"no frames in {frames_dir} - run 'render' first")
    palette = build_palette(files, colors)
    frames = []
    for path in files:
        image = Image.open(path).convert("RGB")
        frames.append(image.quantize(palette=palette, dither=dither))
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
def init():
    global BG_INTERNAL
    BG_INTERNAL = build_background()
    build_sprites()


PREVIEW_TIMES = [0.5, 1.2, 1.9, 2.5, 3.4, 4.4, 5.2, 6.3, 7.0, 7.9, 9.4, 10.6, 11.4, 12.3, 13.3, 14.1, 14.9, 15.7]


def preview(times):
    out_dir = Path(os.environ.get("TEMP", ".")) / "rustshell-motion-preview"
    out_dir.mkdir(parents=True, exist_ok=True)
    for old in out_dir.glob("*.png"):
        old.unlink()
    cols, rows = 3, (len(times) + 2) // 3
    cell_w, cell_h = 640, 360
    sheet = Image.new("RGB", (cols * cell_w, rows * cell_h), (0, 0, 0))
    for i, t in enumerate(times):
        started = time.time()
        image = render_frame(round(t * FPS))
        took = time.time() - started
        image.save(out_dir / f"t{t:05.2f}.png")
        sheet.paste(image.resize((cell_w, cell_h), Image.BILINEAR), ((i % cols) * cell_w, (i // cols) * cell_h))
        print(f"t={t:5.2f}s frame={round(t * FPS):4d} rendered in {took * 1000:.0f} ms")
    sheet_path = out_dir / "sheet.png"
    sheet.save(sheet_path)
    print("contact sheet:", sheet_path)
    for i, (_, heading, body) in enumerate(CHAPTERS):
        widest = max(F["body"].getlength(line) / SS for line in body)
        print(f"chapter {i + 1}: widest body line {widest:.0f} px; heading {max(F['heading'].getlength(h)/SS for h in heading):.0f} px")


def render():
    if FRAMES.exists():
        shutil.rmtree(FRAMES)
    FRAMES.mkdir(parents=True)
    started = time.time()
    for index in range(FRAME_COUNT):
        image = render_frame(index)
        image.save(FRAMES / f"frame_{index:04d}.png")
        if index % 25 == 0 or index == FRAME_COUNT - 1:
            elapsed = time.time() - started
            print(f"frame {index + 1}/{FRAME_COUNT}  {elapsed:6.1f}s", flush=True)
    print(f"rendered {FRAME_COUNT} frames in {time.time() - started:.1f}s")


def main():
    args = sys.argv[1:]
    keep = "--keep" in args
    args = [value for value in args if value != "--keep"]
    command = args[0] if args else "all"
    init()
    if command == "preview":
        times = [float(value) for value in args[1:]] or PREVIEW_TIMES
        preview(times)
        return
    if command in ("render", "all"):
        render()
    if command in ("encode", "all"):
        started = time.time()
        encode_gif(FRAMES, OUT)
        size = OUT.stat().st_size
        print(f"wrote {OUT.relative_to(ROOT)} ({size / 1e6:.2f} MB) in {time.time() - started:.1f}s")
        if not keep:
            shutil.rmtree(FRAMES, ignore_errors=True)


if __name__ == "__main__":
    main()
