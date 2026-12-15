"""Captures the RustShell Files screenshots used by the README and its reels.

Starts a throw-away `rustshell.exe --files-only=<demo>` process, drives the
window with real mouse/keyboard input (SendInput) and grabs the on-screen
frame with BitBlt. Every screenshot is cropped to the visible DWM frame
(without the invisible resize border) and given transparent rounded corners.

The demo folder is created by `make_demo_folder()` — folders, a few generated
images, copies of this repository's source files and two ZIP archives (the
large one is what makes the extraction progress bar visible long enough to
photograph).

Requirements:
  * a release build at target\\release\\rustshell.exe
  * Pillow (pip install pillow)
  * an interactive desktop (1920x1080 primary monitor); the window is brought
    to the foreground while the shots are taken

Usage:
  python tools/files-shots.py            # create demo folder + capture everything
  python tools/files-shots.py demo       # only (re)create the demo folder
"""

import ctypes
import ctypes.wintypes as wt
import os
import random
import shutil
import subprocess
import sys
import time
import zipfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
MEDIA = ROOT / "docs" / "media"
EXE = ROOT / "target" / "release" / "rustshell.exe"
DEMO = Path(r"C:\Users\amirm\RustShellDemo")
TEMP = Path(os.environ.get("TEMP", "."))
SCRATCH = TEMP / "rustshell-files-shots"

user32 = ctypes.windll.user32
user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))

# ---------------------------------------------------------------------------
# demo folder
# ---------------------------------------------------------------------------
def gradient(size, c0, c1, c2):
    w, h = size
    im = Image.new("RGB", size)
    px = im.load()
    for y in range(h):
        t = y / (h - 1)
        for x in range(w):
            s = x / (w - 1)
            r = int(c0[0] * (1 - t) + c1[0] * t + (c2[0] - c1[0]) * s * 0.35 * t)
            g = int(c0[1] * (1 - t) + c1[1] * t + (c2[1] - c1[1]) * s * 0.35 * t)
            b = int(c0[2] * (1 - t) + c1[2] * t + (c2[2] - c1[2]) * s * 0.35 * t)
            px[x, y] = (max(0, min(255, r)), max(0, min(255, g)), max(0, min(255, b)))
    return im


def make_art(path, c0, c1, accent, seed):
    rng = random.Random(seed)
    im = gradient((960, 600), c0, c1, accent)
    draw = ImageDraw.Draw(im, "RGBA")
    for _ in range(7):
        x, y = rng.randint(80, 880), rng.randint(60, 540)
        r = rng.randint(40, 170)
        draw.ellipse([x - r, y - r, x + r, y + r], fill=accent + (rng.randint(30, 80),))
    draw.rectangle([0, 520, 960, 600], fill=(10, 10, 14, 150))
    im = im.filter(ImageFilter.GaussianBlur(0.6))
    im.save(path, optimize=True)


def make_demo_folder():
    if DEMO.exists():
        shutil.rmtree(DEMO)
    for folder in ["Photos", "Documents", "RustShell", "RustShell/src", "Archive", "Inbox"]:
        (DEMO / folder).mkdir(parents=True, exist_ok=True)

    make_art(DEMO / "Photos" / "aurora.png", (8, 24, 42), (10, 96, 92), (60, 220, 180), 1)
    make_art(DEMO / "Photos" / "ember.png", (26, 8, 18), (150, 38, 30), (255, 150, 60), 2)
    make_art(DEMO / "Photos" / "midnight.png", (10, 10, 30), (36, 28, 88), (140, 110, 255), 3)
    make_art(DEMO / "Photos" / "paper-lanterns.png", (30, 20, 10), (130, 90, 40), (255, 210, 120), 4)

    for name in ["taskbar.rs", "files.rs", "launcher.rs", "menu.rs", "previews.rs", "gfx.rs", "tray.rs"]:
        shutil.copyfile(ROOT / "src" / name, DEMO / "RustShell" / "src" / name)
    for name in ["Cargo.toml", "Cargo.lock", "README.md", ".gitignore"]:
        if (ROOT / name).exists():
            shutil.copyfile(ROOT / name, DEMO / "RustShell" / name)
    for name in ["make-media.py", "make-motion.py", "fastgrab.py"]:
        shutil.copyfile(ROOT / "tools" / name, DEMO / "RustShell" / name)

    (DEMO / "README.md").write_text("# RustShell workspace\n\nDemo folder used to capture the file manager media.\n", encoding="utf-8")
    (DEMO / "CHANGELOG.md").write_text("# Changelog\n\n## 0.1\n\n- File manager, ZIP reader, own Recycle Bin.\n" * 2, encoding="utf-8")
    (DEMO / "LICENSE").write_text("RustShell is a personal portfolio project.\n" * 3, encoding="utf-8")
    (DEMO / "design-spec.md").write_text("# Design tokens\n\nCanvas #0E0E10, accent #D0000C, Segoe UI.\n" * 3, encoding="utf-8")
    (DEMO / "roadmap.md").write_text("# Roadmap\n\n- Taskbar\n- Start menu\n- File manager\n- Shell integration\n" * 2, encoding="utf-8")
    (DEMO / "todo.txt").write_text("capture media\nwrite tests\nship it\n", encoding="utf-8")
    (DEMO / "Backups").mkdir(exist_ok=True)
    (DEMO / "Backups" / "old-notes.txt").write_text("backup\n" * 20, encoding="utf-8")
    (DEMO / "Design").mkdir(exist_ok=True)
    (DEMO / "Design" / "palette.txt").write_text("canvas #0E0E10\naccent #D0000C\ntext #F4F4F6\n" * 4, encoding="utf-8")
    with zipfile.ZipFile(DEMO / "release-0.2.zip", "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("README.txt", "RustShell 0.2 preview\n" * 16)
        archive.writestr("VERSION", "0.2.0-dev\n")
    (DEMO / "Documents" / "Release notes.md").write_text(
        "# RustShell 0.1\n\n- File manager tabs, dual pane, previews\n- Own Recycle Bin, undo, operation queue\n"
        "- Built-in ZIP reader\n" * 3, encoding="utf-8")
    (DEMO / "Documents" / "Architecture.txt").write_text(
        "One process. Direct2D + DirectWrite.\nNo WebView, no Electron, no helper processes.\n" * 6, encoding="utf-8")
    (DEMO / "Documents" / "Roadmap.md").write_text(
        "# Roadmap\n\n1. Taskbar\n2. Start\n3. File manager\n4. Shell integration\n" * 2, encoding="utf-8")
    (DEMO / "Inbox" / "meeting-notes.txt").write_text("Motion pass: mark, wordmark, cards.\n" * 8, encoding="utf-8")
    (DEMO / "Inbox" / "payload.json").write_text(
        '{"name": "rustshell", "version": "0.1.0", "renderer": "direct2d"}\n' * 6, encoding="utf-8")
    (DEMO / "Inbox" / "capture.ps1").write_text(
        "param([int]$X, [int]$Y)\n# synthetic click helper\n" * 4, encoding="utf-8")

    with zipfile.ZipFile(DEMO / "Archive" / "rustshell-src.zip", "w", zipfile.ZIP_DEFLATED) as archive:
        for rel in ["RustShell/Cargo.toml", "RustShell/README.md"] + [
            f"RustShell/src/{name}" for name in ["taskbar.rs", "files.rs", "launcher.rs", "menu.rs"]
        ]:
            archive.write(DEMO / rel, rel.replace("RustShell/", ""))
        archive.writestr("docs/notes.txt", "zip payload\n" * 40)
        archive.writestr("assets/readme.txt", "another entry\n" * 20)
    with zipfile.ZipFile(DEMO / "release-0.1.zip", "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("README.txt", "RustShell 0.1 release\n" * 20)
        archive.writestr("VERSION", "0.1.0\n")
        archive.writestr("MANIFEST.txt", "".join(f"file-{i:03d}.dat\n" for i in range(40)))
    rng = random.Random(7)
    with zipfile.ZipFile(DEMO / "Archive" / "large-backup.zip", "w", zipfile.ZIP_DEFLATED, compresslevel=1) as archive:
        for name in ["backup/disk-image-1.bin", "backup/disk-image-2.bin"]:
            archive.writestr(name, rng.randbytes(24 * 1024 * 1024))
        for i in range(900):
            body = "".join(rng.choice("abcdefghijklmnopqrstuvwxyz0123456789 \n") for _ in range(400)).encode()
            archive.writestr(f"notes/note-{i:04d}.txt", body)
    print(f"demo folder: {DEMO}")


# ---------------------------------------------------------------------------
# input
# ---------------------------------------------------------------------------
INPUT_MOUSE = 0
INPUT_KEYBOARD = 1
KEYEVENTF_KEYUP = 0x0002
KEYEVENTF_UNICODE = 0x0004
MOUSEEVENTF_MOVE = 0x0001
MOUSEEVENTF_ABSOLUTE = 0x8000
MOUSEEVENTF_LEFTDOWN = 0x0002
MOUSEEVENTF_LEFTUP = 0x0004
MOUSEEVENTF_RIGHTDOWN = 0x0008
MOUSEEVENTF_RIGHTUP = 0x0010
VK = {"ctrl": 0x11, "shift": 0x10, "alt": 0x12, "enter": 0x0D, "escape": 0x1B, "tab": 0x09,
      "delete": 0x2E, "f2": 0x71, "f5": 0x74, "up": 0x26, "down": 0x28}
VK_OEM_5 = 0xDC  # backslash on a US layout: Ctrl+\ toggles the dual pane


class MOUSEINPUT(ctypes.Structure):
    _fields_ = [("dx", ctypes.c_long), ("dy", ctypes.c_long), ("mouseData", wt.DWORD),
                ("dwFlags", wt.DWORD), ("time", wt.DWORD), ("dwExtraInfo", ctypes.c_void_p)]


class KEYBDINPUT(ctypes.Structure):
    _fields_ = [("wVk", wt.WORD), ("wScan", wt.WORD), ("dwFlags", wt.DWORD),
                ("time", wt.DWORD), ("dwExtraInfo", ctypes.c_void_p)]


class _INPUTunion(ctypes.Union):
    _fields_ = [("mi", MOUSEINPUT), ("ki", KEYBDINPUT)]


class INPUT(ctypes.Structure):
    _fields_ = [("type", wt.DWORD), ("u", _INPUTunion)]


def _send(inp):
    user32.SendInput(1, ctypes.byref(inp), ctypes.sizeof(INPUT))


def move(x, y):
    sw, sh = user32.GetSystemMetrics(0), user32.GetSystemMetrics(1)
    _send(INPUT(type=INPUT_MOUSE, u=_INPUTunion(mi=MOUSEINPUT(
        int(x * 65535 / (sw - 1)), int(y * 65535 / (sh - 1)), 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, 0, None))))


def mouse_click(x, y, right=False, hold=0.05):
    move(x, y)
    time.sleep(0.08)
    down = MOUSEEVENTF_RIGHTDOWN if right else MOUSEEVENTF_LEFTDOWN
    up = MOUSEEVENTF_RIGHTUP if right else MOUSEEVENTF_LEFTUP
    _send(INPUT(type=INPUT_MOUSE, u=_INPUTunion(mi=MOUSEINPUT(0, 0, 0, down, 0, None))))
    time.sleep(hold)
    _send(INPUT(type=INPUT_MOUSE, u=_INPUTunion(mi=MOUSEINPUT(0, 0, 0, up, 0, None))))


def key(vk, up=False):
    _send(INPUT(type=INPUT_KEYBOARD, u=_INPUTunion(ki=KEYBDINPUT(vk, 0, KEYEVENTF_KEYUP if up else 0, 0, None))))


def press(vk, mods=()):
    for mod in mods:
        key(VK[mod] if isinstance(mod, str) else mod)
        time.sleep(0.02)
    key(vk)
    time.sleep(0.03)
    key(vk, True)
    for mod in reversed(mods):
        key(VK[mod] if isinstance(mod, str) else mod, True)
        time.sleep(0.02)


def type_text(text):
    for ch in text:
        for flag in (KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP):
            _send(INPUT(type=INPUT_KEYBOARD, u=_INPUTunion(ki=KEYBDINPUT(0, ord(ch), flag, 0, None))))
        time.sleep(0.012)


ENUM_PROC = ctypes.WINFUNCTYPE(ctypes.c_bool, wt.HWND, wt.LPARAM)


def find_window(class_name):
    found = []

    def visit(hwnd, _):
        cls = ctypes.create_unicode_buffer(256)
        user32.GetClassNameW(hwnd, cls, 256)
        if cls.value == class_name and user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True

    user32.EnumWindows(ENUM_PROC(visit), 0)
    return found[0] if found else None


def find_windows(class_name):
    found = []

    def visit(hwnd, _):
        cls = ctypes.create_unicode_buffer(256)
        user32.GetClassNameW(hwnd, cls, 256)
        if cls.value == class_name and user32.IsWindowVisible(hwnd):
            found.append(hwnd)
        return True

    user32.EnumWindows(ENUM_PROC(visit), 0)
    return found


def window_rect(hwnd):
    rect = wt.RECT()
    user32.GetWindowRect(hwnd, ctypes.byref(rect))
    return rect.left, rect.top, rect.right, rect.bottom


def window_pid(hwnd):
    pid = wt.DWORD()
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    return pid.value


def grab(bbox):
    """BitBlt a screen region (left, top, right, bottom) into a PIL image."""
    left, top, right, bottom = bbox
    width, height = right - left, bottom - top
    screen_dc = user32.GetDC(0)
    mem_dc = ctypes.windll.gdi32.CreateCompatibleDC(screen_dc)
    bits = ctypes.c_void_p()
    header = ctypes.create_string_buffer(40)
    ctypes.memmove(header, ctypes.byref(wt.DWORD(40)), 4)
    ctypes.memmove(ctypes.byref(header, 4), ctypes.byref(ctypes.c_long(width)), 4)
    ctypes.memmove(ctypes.byref(header, 8), ctypes.byref(ctypes.c_long(-height)), 4)
    ctypes.memmove(ctypes.byref(header, 12), ctypes.byref(wt.WORD(1)), 2)
    ctypes.memmove(ctypes.byref(header, 14), ctypes.byref(wt.WORD(32)), 2)
    bitmap = ctypes.windll.gdi32.CreateDIBSection(mem_dc, header, 0, ctypes.byref(bits), None, 0)
    ctypes.windll.gdi32.SelectObject(mem_dc, bitmap)
    ctypes.windll.gdi32.BitBlt(mem_dc, 0, 0, width, height, screen_dc, left, top, 0x00CC0020)
    raw = (ctypes.c_ubyte * (width * height * 4))()
    ctypes.memmove(raw, bits, width * height * 4)
    image = Image.frombuffer("RGB", (width, height), bytes(raw), "raw", "BGRX", 0, 1).copy()
    ctypes.windll.gdi32.DeleteObject(bitmap)
    ctypes.windll.gdi32.DeleteDC(mem_dc)
    user32.ReleaseDC(0, screen_dc)
    return image


def rounded_corners(image, radius=9):
    """RGBA copy with the DWM window's rounded corners cut out."""
    rgba = image.convert("RGBA")
    mask = Image.new("L", rgba.size, 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, rgba.width - 1, rgba.height - 1], radius, fill=255)
    rgba.putalpha(mask)
    return rgba


# ---------------------------------------------------------------------------
# window driver
# ---------------------------------------------------------------------------
class FilesWindow:
    def __init__(self, hwnd):
        self.hwnd = hwnd
        self.focus()

    def focus(self):
        user32.ShowWindow(self.hwnd, 9)
        key(VK["alt"])
        key(VK["alt"], True)
        user32.SetForegroundWindow(self.hwnd)
        time.sleep(0.25)

    def metrics(self):
        rc = wt.RECT()
        user32.GetWindowRect(self.hwnd, ctypes.byref(rc))
        cl = wt.RECT()
        user32.GetClientRect(self.hwnd, ctypes.byref(cl))
        origin = wt.POINT(0, 0)
        user32.ClientToScreen(self.hwnd, ctypes.byref(origin))
        return {
            "outer": (rc.left, rc.top, rc.right, rc.bottom),
            "origin": (origin.x, origin.y),
            "client": (cl.right, cl.bottom),
            "dpi": user32.GetDpiForWindow(self.hwnd),
        }

    # --- coordinates -----------------------------------------------------
    def screen(self, x, y):
        m = self.metrics()
        scale = m["dpi"] / 96.0
        return m["origin"][0] + x * scale, m["origin"][1] + y * scale

    def frame_rect(self):
        """Visible DWM frame on screen: 8 px invisible border removed, caption kept."""
        m = self.metrics()
        scale = m["dpi"] / 96.0
        caption = m["origin"][1] - m["outer"][1] - 8  # 8 px top invisible border + 23 px caption
        left = m["outer"][0] + 8
        top = m["outer"][1] + 8
        width = int(m["client"][0] * scale)
        height = int(m["client"][1] * scale) + caption
        return left, top, left + width, top + height

    def grab_frame(self):
        return grab(self.frame_rect())

    # --- actions ---------------------------------------------------------
    def click(self, x, y, right=False):
        sx, sy = self.screen(x, y)
        mouse_click(sx, sy, right)

    def dblclick(self, x, y):
        sx, sy = self.screen(x, y)
        mouse_click(sx, sy)
        time.sleep(0.06)
        mouse_click(sx, sy)

    def row(self, index, x=350):
        self.click(x, 118 + index * 32 + 16)

    def tab(self, index, widths=(108.0, 108.0, 132.0)):
        """Click tab `index`; the widths follow the shell's clamp of the title."""
        position = 8.0
        for i in range(index):
            position += widths[i] + 2.0
        self.click(position + widths[index] / 2.0, 64)

    def go(self, path, wait=0.9):
        press(ord("L"), ("ctrl",))
        time.sleep(0.22)
        press(ord("A"), ("ctrl",))
        time.sleep(0.06)
        type_text(str(path))
        time.sleep(0.10)
        press(VK["enter"])
        time.sleep(wait)


def save_shot(window, name, crop=None, rgba=True, out=MEDIA):
    image = window.grab_frame()
    if crop is not None:
        image = image.crop(crop)
    if rgba:
        image = rounded_corners(image)
    target = out / name
    image.save(target, "PNG", optimize=True)
    print(f"wrote {target.relative_to(ROOT)} ({image.width}x{image.height})")
    return image


def restart_files():
    for hwnd in find_windows("RustShellFiles"):
        subprocess.run(["taskkill", "/PID", str(window_pid(hwnd)), "/F"], capture_output=True)
    time.sleep(0.6)
    subprocess.Popen([str(EXE), f"--files-only={DEMO}"], cwd=str(ROOT))
    deadline = time.time() + 8.0
    while time.time() < deadline:
        hwnd = find_window("RustShellFiles")
        if hwnd:
            time.sleep(0.8)
            return FilesWindow(hwnd)
        time.sleep(0.15)
    raise SystemExit("RustShellFiles window did not appear")


def wait_menu(timeout=2.0):
    deadline = time.time() + timeout
    while time.time() < deadline:
        for hwnd in find_windows("RustShellMenu"):
            rect = window_rect(hwnd)
            if rect[2] - rect[0] > 20:
                return hwnd
        time.sleep(0.05)
    return None


# ---------------------------------------------------------------------------
# capture run
# ---------------------------------------------------------------------------
def capture():
    SCRATCH.mkdir(parents=True, exist_ok=True)
    MEDIA.mkdir(parents=True, exist_ok=True)
    make_demo_folder()
    w = restart_files()

    # 01 — Photos with the image preview (aurora, then ember for the reel)
    w.go(DEMO / "Photos")
    w.row(0)
    time.sleep(1.1)
    save_shot(w, "files-photos.png")
    w.row(1)
    time.sleep(1.0)
    save_shot(w, "files-photos-ember.png")

    # 02 — source folder with the text preview pane
    w.go(DEMO / "RustShell" / "src")
    w.row(5)  # taskbar.rs
    time.sleep(1.1)
    save_shot(w, "files-code.png")

    # 03 — three tabs, Photos active with a preview
    press(ord("T"), ("ctrl",))
    time.sleep(0.5)
    w.go(DEMO / "Photos")
    press(ord("T"), ("ctrl",))
    time.sleep(0.5)
    w.go(DEMO / "Documents")
    w.tab(1)
    time.sleep(0.5)
    w.row(0)
    time.sleep(1.0)
    save_shot(w, "files-tabs.png")
    w.tab(2)  # Documents tab active
    time.sleep(0.7)
    save_shot(w, "files-tabs-docs.png")
    w.tab(1)
    time.sleep(0.4)

    # 04 — dual pane: left photos, right sources, preview off for wide panes
    press(VK_OEM_5, ("ctrl",))
    time.sleep(0.8)
    press(ord("P"), ("ctrl",))
    time.sleep(0.4)
    w.click(950, 300)                  # activate the right pane
    w.go(DEMO / "RustShell" / "src")
    w.row(5, x=950)                    # taskbar.rs selected in the right pane
    time.sleep(0.4)
    w.row(2)                           # midnight.png in the left pane (activates it)
    time.sleep(1.0)
    save_shot(w, "files-dual.png")
    w.row(5, x=800)                    # click the right pane: it becomes active
    time.sleep(0.8)
    save_shot(w, "files-dual-right.png")

    # 05 — context menu on the release archive in the demo root
    press(VK_OEM_5, ("ctrl",))
    time.sleep(0.7)
    press(ord("P"), ("ctrl",))
    time.sleep(0.4)
    w.go(DEMO)
    time.sleep(0.4)
    save_shot(w, "files-root.png")
    w.click(350, 118 + 11 * 32 + 16, right=True)  # release-0.1.zip (11th row)
    menu = wait_menu()
    time.sleep(0.5)
    if menu:
        frame = w.frame_rect()
        menu_rect = window_rect(menu)
        grab(menu_rect).save(SCRATCH / "menu-window.png")
        (SCRATCH / "menu.json").write_text(
            f"{frame[0]} {frame[1]} {menu_rect[0]} {menu_rect[1]}", encoding="utf-8")
        print("menu at", menu_rect, "frame at", frame)
    save_shot(w, "files-menu.png")
    press(VK["escape"])
    time.sleep(0.5)

    # 06 — recursive search from the root ("rs" finds every .rs file under src)
    press(ord("F"), ("ctrl",))
    time.sleep(0.25)
    type_text("rs")
    time.sleep(0.35)
    press(VK["enter"])
    time.sleep(1.8)
    save_shot(w, "files-search.png")
    press(VK["escape"])
    time.sleep(0.6)

    # 07 — delete to our own Recycle Bin, then look inside it
    w.go(DEMO / "Inbox")
    w.row(1)  # meeting-notes.txt
    time.sleep(0.3)
    press(VK["delete"])
    time.sleep(1.0)
    save_shot(w, "files-deleted.png")
    w.click(100, 339)  # sidebar: Recycle Bin
    time.sleep(1.0)
    save_shot(w, "files-trash.png")
    press(ord("Z"), ("ctrl",))  # undo the delete, puts the file back
    time.sleep(0.8)

    # 08 — extract the large archive and catch the running progress bar
    w.go(DEMO / "Archive")
    press(VK["escape"])  # drop the status note left by the undo above
    time.sleep(0.2)
    w.row(0)  # large-backup.zip
    time.sleep(0.3)
    press(ord("E"), ("ctrl",))
    started = time.time()
    m = w.metrics()
    scale = m["dpi"] / 96.0
    status_box = (
        int(m["origin"][0]),
        int(m["origin"][1] + (m["client"][1] - 28) * scale),
        int(m["origin"][0] + m["client"][0] * scale),
        int(m["origin"][1] + m["client"][1] * scale),
    )

    def busy(image):
        # the thin progress track at the top of the status bar fills with accent
        pixels = image.convert("RGB")
        for y in range(0, 4):
            for x in range(0, image.width, 8):
                r, g, b = pixels.getpixel((x, y))
                if r > 140 and g < 80 and b < 90:
                    return True
        return False

    saved_live = False
    while time.time() - started < 2.4:
        strip = grab(status_box)
        if busy(strip) and not saved_live:
            strip.save(SCRATCH / "extract-status.png")
            w.grab_frame().save(SCRATCH / "extract-live.png")
            saved_live = True
            print(f"live extraction frame at {(time.time() - started) * 1000:.0f} ms")
        time.sleep(0.008)
    time.sleep(0.6)
    save_shot(w, "files-extract.png")
    if saved_live:
        live = rounded_corners(Image.open(SCRATCH / "extract-live.png").convert("RGB"))
        live.save(MEDIA / "files-extracting.png", "PNG", optimize=True)
        print("wrote docs/media/files-extracting.png")

    subprocess.run(["taskkill", "/PID", str(window_pid(w.hwnd)), "/F"], capture_output=True)
    print("capture done")


def main():
    args = sys.argv[1:]
    if args and args[0] == "demo":
        make_demo_folder()
        return
    if not DEMO.exists() or not (DEMO / "Archive" / "large-backup.zip").exists():
        make_demo_folder()
    capture()


if __name__ == "__main__":
    main()
