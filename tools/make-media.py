"""Generates the README media: product screenshots and the demo GIF.

Drives the running RustShell through the real UI with synthetic mouse and
keyboard input, grabs each window's live rectangle with BitBlt
(tools/fastgrab.py) and composes it onto a clean dark card so the images read
well on both GitHub themes.

Requirements:
  * RustShell running on the 1920x1080 primary monitor (`--replace`), started
    with `RUSTSHELL_TRACE=1` so the app button positions can be read from the
    hover traces in %TEMP%\\rustshell.log; `--notify-demo` gives the
    notification center an entry to show.
  * Pillow (`pip install pillow`).
  * A clear desktop behind the bar for the GIF (the fallback is a warning, the
    screenshots themselves are composed from window rectangles only).

Usage:  python tools/make-media.py [stills] [gif]        (default: both)
"""

import ctypes
import os
import re
import sys
import threading
import time
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

sys.path.insert(0, str(Path(__file__).parent))
from fastgrab import Grabber, find_windows, grab, window  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
MEDIA = ROOT / "docs" / "media"
LOG = Path(os.environ.get("TEMP", ".")) / "rustshell.log"

user32 = ctypes.windll.user32

MOUSEEVENTF_LEFTDOWN = 0x0002
MOUSEEVENTF_LEFTUP = 0x0004
MOUSEEVENTF_RIGHTDOWN = 0x0008
MOUSEEVENTF_RIGHTUP = 0x0010
KEYEVENTF_KEYUP = 0x0002
VK_ESCAPE = 0x1B

CANVAS = (14, 14, 16)
BORDER = (46, 46, 52)

# launcher geometry, in DIPs relative to its window (src/launcher.rs)
LAUNCHER_WIDTH = 808.0
TAB_CENTRE_X = 544.0   # Home; All apps and Categories are 104 DIP further each
TAB_CENTRE_Y = 28.0
TILE_HOVER = (58.0, 124.0)     # inside the first pinned tile
CATEGORY_DEVELOPMENT = (604.0, 128.0)   # second card, first row


# --------------------------------------------------------------------------
# input
# --------------------------------------------------------------------------
def move(x, y, settle=0.15):
    user32.SetCursorPos(int(x), int(y))
    time.sleep(settle)


def click(x, y, right=False, settle=0.12):
    move(x, y, settle)
    down, up = (
        (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
        if right
        else (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
    )
    user32.mouse_event(down, 0, 0, 0, None)
    time.sleep(0.05)
    user32.mouse_event(up, 0, 0, 0, None)


def press_escape():
    user32.keybd_event(VK_ESCAPE, 0, 0, None)
    time.sleep(0.05)
    user32.keybd_event(VK_ESCAPE, 0, KEYEVENTF_KEYUP, None)
    time.sleep(0.12)


# --------------------------------------------------------------------------
# window state
# --------------------------------------------------------------------------
def primary_bar():
    bars = [info for info in find_windows("RustShellTaskbar") if info.visible]
    bars.sort(key=lambda info: info.rect[0])
    if not bars:
        raise SystemExit("RustShell is not running (no RustShellTaskbar window)")
    return bars[0]


def wait_visible(class_name, timeout=4.0, opaque=False):
    """Waits until the window is visible and, for flyouts, its fade-in alpha
    has reached full opacity, so a grab never catches a half-faded panel."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        info = window(class_name)
        if info and info.visible and (not opaque or not info.layered or info.alpha >= 250):
            return info
        time.sleep(0.03)
    raise SystemExit(f"{class_name} did not appear")


def wait_hidden(class_name, timeout=2.5):
    deadline = time.time() + timeout
    while time.time() < deadline:
        info = window(class_name)
        if info is None or not info.visible:
            return True
        time.sleep(0.03)
    return False


def park():
    """Closes any open flyout and parks the pointer away from the bar."""
    move(960, 480, 0.15)
    for _ in range(3):
        open_flyouts = [
            info
            for info in find_windows("RustShellLauncher")
            + find_windows("RustShellMenu")
            + find_windows("RustShellQuickSettings")
            + find_windows("RustShellNotifications")
            + find_windows("RustShellOverflow")
            if info.visible
        ]
        if not open_flyouts:
            break
        press_escape()
        time.sleep(0.35)
    time.sleep(0.35)


def close_flyout(class_name, fallback_point):
    press_escape()
    if not wait_hidden(class_name, 1.2):
        click(*fallback_point)
        wait_hidden(class_name, 1.5)


# --------------------------------------------------------------------------
# hover traces: which app button sits where
# --------------------------------------------------------------------------
def _log_offset():
    try:
        return LOG.stat().st_size
    except OSError:
        return 0


def _log_since(offset):
    try:
        with open(LOG, "rb") as handle:
            handle.seek(offset)
            return handle.read().decode("utf-8", "replace")
    except OSError:
        return ""


def slide_groups(bar, step=4, limit=760):
    """Slides along the bar and returns `{group index: button centre x}`.

    The button layout shifts with the set of open windows, so positions are
    read back from the shell's own hover traces (`taskbar: hover x,y -> Some(...)`),
    never hard-coded. Needs RUSTSHELL_TRACE=1."""
    left, top, right, bottom = bar.rect
    cy = (top + bottom) // 2
    before = _log_offset()
    last = None
    for x in range(left + 110, min(right, left + limit), step):
        user32.SetCursorPos(x, cy)
        time.sleep(0.03)
    time.sleep(0.25)
    text = _log_since(before)
    lefts = {}
    for match in re.finditer(r"taskbar: hover (\d+),(\d+) -> Some\(Group\((\d+)\)\)", text):
        x = int(match.group(1))
        group = int(match.group(3))
        lefts[group] = min(lefts.get(group, 1 << 30), x)
    if not lefts:
        raise SystemExit(
            "no hover traces in rustshell.log - start RustShell with RUSTSHELL_TRACE=1"
        )
    # A button is 44 DIP wide; the trace records the x where the pointer enters.
    return {group: left + x + 22 for group, x in lefts.items()}


# --------------------------------------------------------------------------
# composition
# --------------------------------------------------------------------------
def rounded_mask(size, radius):
    mask = Image.new("L", size, 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, size[0] - 1, size[1] - 1], radius, fill=255)
    return mask


def card(layers, out_path, pad=28, radius=10, shadow=True):
    """Composes `layers` — `[(image, x, y), ...]`, positions relative to a common
    origin — on a dark canvas with a soft shadow, rounded corners and a 1 px
    border. Nothing of the desktop leaks around the panels."""
    width = max(x + image.width for image, x, _ in layers)
    height = max(y + image.height for image, _, y in layers)

    canvas = Image.new("RGB", (width + pad * 2, height + pad * 2), CANVAS)

    if shadow:
        shadow_layer = Image.new("L", canvas.size, 0)
        draw = ImageDraw.Draw(shadow_layer)
        for image, x, y in layers:
            draw.rounded_rectangle(
                [pad + x, pad + y + 6, pad + x + image.width, pad + y + image.height + 6],
                radius,
                fill=170,
            )
        shadow_layer = shadow_layer.filter(ImageFilter.GaussianBlur(14))
        canvas = Image.composite(Image.new("RGB", canvas.size, (0, 0, 0)), canvas, shadow_layer)

    masks = {}
    for image, x, y in layers:
        key = image.size
        if key not in masks:
            masks[key] = rounded_mask(image.size, radius)
        canvas.paste(image, (pad + x, pad + y), masks[key])

    draw = ImageDraw.Draw(canvas)
    for image, x, y in layers:
        draw.rounded_rectangle(
            [pad + x - 1, pad + y - 1, pad + x + image.width, pad + y + image.height],
            radius + 1,
            outline=BORDER,
            width=1,
        )

    out_path.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(out_path, "PNG", optimize=True)
    print(f"wrote {out_path.relative_to(ROOT)} ({canvas.width}x{canvas.height})")


def compose_stacked(panel_rect, bar_rect, out_path):
    """A flyout window with the corresponding slice of the taskbar under it.

    Flyouts are rounded by DWM, so the pixels just inside a window rectangle's
    corners — and its 1 px antialiased edge — belong to whatever is behind the
    window. The grab is therefore inset by 2 px and re-rounded with a slightly
    larger mask (radius 12), so no desktop leaks into the card."""
    inset = 2
    panel = grab(
        (
            panel_rect[0] + inset,
            panel_rect[1] + inset,
            panel_rect[2] - inset,
            panel_rect[3] - inset,
        )
    )
    panel_w = panel.width + inset * 2
    slice_w = min(bar_rect[2] - bar_rect[0], panel_w + 32)
    bar_centre = (bar_rect[0] + bar_rect[2]) // 2
    panel_centre = panel_rect[0] + panel_w // 2
    if panel_centre <= bar_centre:
        left = max(bar_rect[0], min(panel_rect[0] - 16, bar_rect[2] - slice_w))
    else:
        left = bar_rect[2] - slice_w
    bar_slice = grab((left, bar_rect[1], left + slice_w, bar_rect[3]))
    top = min(panel_rect[1], bar_rect[1])
    card(
        [
            (panel, panel_rect[0] - left + inset, panel_rect[1] - top + inset),
            (bar_slice, 0, bar_rect[1] - top),
        ],
        out_path,
        radius=12,
    )


# --------------------------------------------------------------------------
# still screenshots
# --------------------------------------------------------------------------
def find_two_card_preview(bar, groups, cy, save_to=None):
    """Hovers each app button until a preview with two cards appears (the
    Notepad group); returns that button's x and window rectangle."""
    for x in sorted(groups.values()):
        move(x, cy, 0.06)
        deadline = time.time() + 1.6
        info = None
        while time.time() < deadline:
            info = window("RustShellPreviews")
            if info and info.visible:
                break
            time.sleep(0.04)
        if info and info.visible and info.width >= 380:
            time.sleep(0.25)
            info = window("RustShellPreviews")
            if save_to is not None:
                compose_stacked(info.rect, bar.rect, save_to)
            move(960, 480, 0.35)
            time.sleep(0.35)
            return x
        move(960, 480, 0.3)
        time.sleep(0.3)
    return None


def stills(bar, groups):
    left, top, right, bottom = bar.rect
    cy = (top + bottom) // 2
    start_x = left + 27
    first_group = groups[min(groups)]

    card([(grab(bar.rect), 0, 0)], MEDIA / "taskbar.png", pad=24, radius=8)

    # ---- Start menu ------------------------------------------------------
    click(start_x, cy)
    launcher = wait_visible("RustShellLauncher", opaque=True)
    time.sleep(0.3)
    scale = launcher.width / LAUNCHER_WIDTH
    lx, ly = launcher.rect[0], launcher.rect[1]

    compose_stacked(launcher.rect, bar.rect, MEDIA / "start-home.png")

    click(lx + int((TAB_CENTRE_X + 104) * scale), ly + int(TAB_CENTRE_Y * scale))
    time.sleep(0.6)
    compose_stacked(launcher.rect, bar.rect, MEDIA / "start-all-apps.png")

    click(lx + int((TAB_CENTRE_X + 208) * scale), ly + int(TAB_CENTRE_Y * scale))
    time.sleep(0.6)
    compose_stacked(launcher.rect, bar.rect, MEDIA / "start-categories.png")

    click(
        lx + int(CATEGORY_DEVELOPMENT[0] * scale),
        ly + int(CATEGORY_DEVELOPMENT[1] * scale),
    )
    time.sleep(0.6)
    compose_stacked(launcher.rect, bar.rect, MEDIA / "start-category.png")
    close_flyout("RustShellLauncher", (lx + 400, ly + 400))

    # ---- context menu ----------------------------------------------------
    click(first_group, cy, right=True)
    menu = wait_visible("RustShellMenu", opaque=True)
    time.sleep(0.25)
    compose_stacked(menu.rect, bar.rect, MEDIA / "context-menu.png")
    close_flyout("RustShellMenu", (960, 480))

    # ---- window previews -------------------------------------------------
    find_two_card_preview(bar, groups, cy, save_to=MEDIA / "previews.png")

    # ---- Quick Settings --------------------------------------------------
    qs_point = (right - 130, cy)
    click(*qs_point)
    quick = wait_visible("RustShellQuickSettings", opaque=True)
    time.sleep(0.25)
    compose_stacked(quick.rect, bar.rect, MEDIA / "quick-settings.png")
    close_flyout("RustShellQuickSettings", qs_point)

    # ---- notification center ---------------------------------------------
    clock_point = (right - 35, cy)
    click(*clock_point)
    notify = wait_visible("RustShellNotifications")
    time.sleep(0.3)
    compose_stacked(notify.rect, bar.rect, MEDIA / "notifications.png")
    close_flyout("RustShellNotifications", clock_point)


# --------------------------------------------------------------------------
# demo GIF
# --------------------------------------------------------------------------
GIF_REGION = (0, 248, 836, 1080)   # left part of the primary desktop, bar included
GIF_SCALE = 0.6
GIF_COLORS = 128


def desktop_is_clear():
    """True when nothing but the wallpaper shows above the bar in the GIF region."""
    image = grab(GIF_REGION)
    width, height = image.size
    neutral = 0
    total = 0
    for y in range(0, min(height, 760), 6):
        for x in range(0, width, 6):
            r, g, b = image.getpixel((x, y))
            total += 1
            if max(r, g, b) > 40 and abs(r - g) < 20 and abs(g - b) < 20:
                neutral += 1
    return neutral / total < 0.01


def record_demo(bar, groups, out_path):
    for _ in range(20):
        if desktop_is_clear():
            break
        time.sleep(0.25)
    else:
        print("warning: something is showing behind the bar; the GIF background will include it")

    left, top, right, bottom = bar.rect
    cy = (top + bottom) // 2
    start_x = left + 27
    first_group = groups[min(groups)]

    frames = []
    stop = threading.Event()

    def recorder():
        grabber = Grabber(GIF_REGION)
        size = (
            round((GIF_REGION[2] - GIF_REGION[0]) * GIF_SCALE),
            round((GIF_REGION[3] - GIF_REGION[1]) * GIF_SCALE),
        )
        previous = None
        try:
            while not stop.is_set():
                now = time.perf_counter()
                image = grabber.grab()
                raw = image.tobytes()
                if raw != previous:
                    previous = raw
                    frames.append((now, image.resize(size, Image.BILINEAR)))
        finally:
            grabber.close()

    def actions():
        time.sleep(0.5)
        # Start opens with the fade-in: the GIF shows the motion design itself.
        click(start_x, cy)
        launcher = wait_visible("RustShellLauncher", opaque=True)
        time.sleep(0.6)
        scale = launcher.width / LAUNCHER_WIDTH
        lx, ly = launcher.rect[0], launcher.rect[1]
        move(lx + int(TILE_HOVER[0] * scale), ly + int(TILE_HOVER[1] * scale), 0.18)
        time.sleep(0.55)
        click(lx + int((TAB_CENTRE_X + 104) * scale), ly + int(TAB_CENTRE_Y * scale))
        time.sleep(0.85)
        move(lx + int(300 * scale), ly + int(320 * scale), 0.15)
        time.sleep(0.45)
        click(lx + int((TAB_CENTRE_X + 208) * scale), ly + int(TAB_CENTRE_Y * scale))
        time.sleep(0.85)
        click(
            lx + int(CATEGORY_DEVELOPMENT[0] * scale),
            ly + int(CATEGORY_DEVELOPMENT[1] * scale),
        )
        time.sleep(0.75)
        move(lx + int(300 * scale), ly + int(360 * scale), 0.15)
        time.sleep(0.3)
        press_escape()
        time.sleep(0.7)
        # window previews
        move(first_group, cy, 0.1)
        wait_visible("RustShellPreviews", 1.6)
        time.sleep(0.75)
        move(960, 480, 0.45)
        time.sleep(0.5)
        # context menu
        click(first_group, cy, right=True)
        wait_visible("RustShellMenu", opaque=True)
        time.sleep(0.8)
        press_escape()
        time.sleep(0.45)
        stop.set()

    thread = threading.Thread(target=recorder, daemon=True)
    thread.start()
    actions()
    thread.join(5.0)

    if len(frames) < 2:
        raise SystemExit("the recorder captured no frames")

    images = []
    durations = []
    for index, (stamp, image) in enumerate(frames):
        if index + 1 < len(frames):
            delay = int(round((frames[index + 1][0] - stamp) * 100)) * 10
        else:
            delay = 700
        delay = max(30, min(2000, delay))
        images.append(image.quantize(colors=GIF_COLORS, dither=Image.FLOYDSTEINBERG))
        durations.append(delay)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    images[0].save(
        out_path,
        save_all=True,
        append_images=images[1:],
        duration=durations,
        loop=0,
        optimize=True,
        disposal=2,
    )
    size_mb = out_path.stat().st_size / (1024 * 1024)
    total = sum(durations) / 1000.0
    print(
        f"wrote {out_path.relative_to(ROOT)} "
        f"({images[0].width}x{images[0].height}, {len(images)} frames, {total:.1f} s, {size_mb:.2f} MB)"
    )


if __name__ == "__main__":
    args = sys.argv[1:] or ["stills", "gif"]
    park()
    bar = primary_bar()
    centre_y = (bar.rect[1] + bar.rect[3]) // 2
    groups = slide_groups(bar)
    move(960, 480, 0.25)
    print("app buttons:", {index: x for index, x in sorted(groups.items())})
    if "stills" in args:
        stills(bar, groups)
    if "gif" in args:
        park()
        record_demo(bar, groups, MEDIA / "demo.gif")
