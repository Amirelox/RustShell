"""Fast screen region capture for the README media (screenshots and demo GIF).

Uses BitBlt straight into a DIB section and wraps the buffer as a PIL image, which
is several times quicker than PIL.ImageGrab â€” fast enough to record the flyout
fade-in (8 steps x 16 ms) at a usable frame rate.
"""

import ctypes
import ctypes.wintypes as wt
import time

from PIL import Image

user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32

SRCCOPY = 0x00CC0020
DIB_RGB_COLORS = 0
BI_RGB = 0

user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))


class BITMAPINFOHEADER(ctypes.Structure):
    _fields_ = [
        ("biSize", wt.DWORD),
        ("biWidth", wt.LONG),
        ("biHeight", wt.LONG),
        ("biPlanes", wt.WORD),
        ("biBitCount", wt.WORD),
        ("biCompression", wt.DWORD),
        ("biSizeImage", wt.DWORD),
        ("biXPelsPerMeter", wt.LONG),
        ("biYPelsPerMeter", wt.LONG),
        ("biClrUsed", wt.DWORD),
        ("biClrImportant", wt.DWORD),
    ]


class BITMAPINFO(ctypes.Structure):
    _fields_ = [("bmiHeader", BITMAPINFOHEADER), ("bmiColors", wt.DWORD * 3)]


class Grabber:
    """Captures `bbox` (left, top, right, bottom) from the primary screen."""

    def __init__(self, bbox):
        left, top, right, bottom = bbox
        self.left, self.top = left, top
        self.width, self.height = right - left, bottom - top
        self.screen_dc = user32.GetDC(0)
        self.mem_dc = gdi32.CreateCompatibleDC(self.screen_dc)
        info = BITMAPINFO()
        info.bmiHeader.biSize = ctypes.sizeof(BITMAPINFOHEADER)
        info.bmiHeader.biWidth = self.width
        info.bmiHeader.biHeight = -self.height  # top-down
        info.bmiHeader.biPlanes = 1
        info.bmiHeader.biBitCount = 32
        info.bmiHeader.biCompression = BI_RGB
        self.bits = ctypes.c_void_p()
        self.bitmap = gdi32.CreateDIBSection(
            self.mem_dc,
            ctypes.byref(info),
            DIB_RGB_COLORS,
            ctypes.byref(self.bits),
            None,
            0,
        )
        gdi32.SelectObject(self.mem_dc, self.bitmap)

    def grab(self):
        gdi32.BitBlt(
            self.mem_dc,
            0,
            0,
            self.width,
            self.height,
            self.screen_dc,
            self.left,
            self.top,
            SRCCOPY,
        )
        size = self.width * self.height * 4
        data = (ctypes.c_ubyte * size)()
        ctypes.memmove(data, self.bits, size)
        return Image.frombuffer(
            "RGB", (self.width, self.height), bytes(data), "raw", "BGRX", 0, 1
        ).copy()

    def close(self):
        gdi32.DeleteObject(self.bitmap)
        gdi32.DeleteDC(self.mem_dc)
        user32.ReleaseDC(0, self.screen_dc)


def grab(bbox):
    grabber = Grabber(bbox)
    try:
        return grabber.grab()
    finally:
        grabber.close()


# --------------------------------------------------------------------------
# window inspection: lets the media script follow the real window rectangles
# instead of hard-coding positions that shift with the app button layout
# --------------------------------------------------------------------------
GWL_EXSTYLE = -20
WS_EX_LAYERED = 0x00080000
LWA_ALPHA = 0x2

_EnumProc = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)


class WindowInfo:
    def __init__(self, hwnd, rect, visible, layered, alpha):
        self.hwnd = hwnd
        self.rect = rect  # (left, top, right, bottom)
        self.visible = visible
        self.layered = layered
        self.alpha = alpha

    @property
    def width(self):
        return self.rect[2] - self.rect[0]

    @property
    def height(self):
        return self.rect[3] - self.rect[1]

    def __repr__(self):
        return (
            f"Window({self.rect} visible={self.visible} layered={self.layered} alpha={self.alpha})"
        )


def find_windows(class_name):
    """All top-level windows of `class_name`, with rect, visibility and, for
    layered windows, the current LWA_ALPHA value (the flyout fade)."""
    found = []

    def visit(hwnd, _lparam):
        buffer = ctypes.create_unicode_buffer(256)
        user32.GetClassNameW(hwnd, buffer, 256)
        if buffer.value != class_name:
            return True
        rect = wt.RECT()
        user32.GetWindowRect(hwnd, ctypes.byref(rect))
        visible = bool(user32.IsWindowVisible(hwnd))
        style = user32.GetWindowLongW(hwnd, GWL_EXSTYLE) & 0xFFFFFFFF
        layered = bool(style & WS_EX_LAYERED)
        alpha = 255
        if layered:
            key = wt.DWORD()
            value = wt.BYTE()
            flags = wt.DWORD()
            if user32.GetLayeredWindowAttributes(
                hwnd, ctypes.byref(key), ctypes.byref(value), ctypes.byref(flags)
            ):
                alpha = value.value
        found.append(
            WindowInfo(
                hwnd,
                (rect.left, rect.top, rect.right, rect.bottom),
                visible,
                layered,
                alpha,
            )
        )
        return True

    user32.EnumWindows(_EnumProc(visit), 0)
    return found


def window(class_name):
    """The first window of `class_name` (preferring a visible one)."""
    windows = find_windows(class_name)
    for info in windows:
        if info.visible:
            return info
    return windows[0] if windows else None


if __name__ == "__main__":
    grabber = Grabber((0, 240, 860, 1080))
    started = time.time()
    count = 0
    while time.time() - started < 1.0:
        image = grabber.grab()
        count += 1
    print(f"grabs/s: {count}, size: {image.size}")
    image.save(r"C:\Users\amirm\AppData\Local\Temp\fastgrab-test.png")
    grabber.close()
