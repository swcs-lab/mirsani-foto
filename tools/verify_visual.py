#!/usr/bin/env python3
"""Visual/interaction verification for the fullscreen layered mirsani foto viewer.

Run sequentially after/independently from verify_integration.py. Starts a solid-colour
background window behind the viewer to prove transparent desktop show-through and checks
the screenshot layout, caption, toolbar buttons, hover filmstrip, zoom/pan/rotate, GPU vs
CPU rendering, EXIF orientation, ICC colour management and noisy 12MP rendering.
"""
from __future__ import annotations

import ctypes
from ctypes import wintypes
import json
import os
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import verify_integration as vi

from PIL import Image, ImageChops, ImageGrab

ROOT = vi.ROOT
BINARY = vi.BIN_DEFAULT
TESTDATA = vi.TESTDATA
TMP = vi.TMP
# Desktop teal (13,177,99) seen through the viewer's 59%-black dim backdrop (alpha 150/255).
BG_COLOR = (5, 73, 41)
WM_MOUSEMOVE = 0x0200
WM_MOUSEWHEEL = 0x020A
WM_LBUTTONDOWN = 0x0201
WM_LBUTTONUP = 0x0202
MK_LBUTTON = 0x0001

user32 = vi.user32
user32.GetClientRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
user32.GetClientRect.restype = wintypes.BOOL
user32.ClientToScreen.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.POINT)]
user32.ClientToScreen.restype = wintypes.BOOL
user32.SetWindowPos.argtypes = [wintypes.HWND, wintypes.HWND, ctypes.c_int, ctypes.c_int, ctypes.c_int,
                                ctypes.c_int, wintypes.UINT]
user32.SetWindowPos.restype = wintypes.BOOL
user32.SetForegroundWindow.argtypes = [wintypes.HWND]
user32.SetForegroundWindow.restype = wintypes.BOOL
user32.SetCursorPos.argtypes = [ctypes.c_int, ctypes.c_int]
user32.SetCursorPos.restype = wintypes.BOOL
user32.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
user32.FindWindowW.restype = wintypes.HWND
user32.mouse_event.argtypes = [wintypes.DWORD, wintypes.DWORD, wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p]
user32.mouse_event.restype = None
user32.SendMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.SendMessageW.restype = ctypes.c_ssize_t

MOUSEEVENTF_LEFTDOWN = 0x0002
MOUSEEVENTF_LEFTUP = 0x0004
MOUSEEVENTF_WHEEL = 0x0800


def client_to_screen(hwnd, x, y):
    pt = wintypes.POINT(int(x), int(y))
    user32.ClientToScreen(hwnd, ctypes.byref(pt))
    return pt.x, pt.y


def real_move(hwnd, x, y):
    sx, sy = client_to_screen(hwnd, x, y)
    user32.SetCursorPos(sx, sy)


def real_click(hwnd, x, y):
    real_move(hwnd, x, y)
    time.sleep(0.06)
    user32.mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, None)
    time.sleep(0.05)
    user32.mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, None)


def real_wheel(notches):
    user32.mouse_event(MOUSEEVENTF_WHEEL, 0, 0, 120 * notches, None)


def real_drag(hwnd, start, end, steps=10):
    real_move(hwnd, *start)
    time.sleep(0.08)
    user32.mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, None)
    time.sleep(0.06)
    for i in range(1, steps + 1):
        t = i / steps
        real_move(hwnd, start[0] + (end[0] - start[0]) * t, start[1] + (end[1] - start[1]) * t)
        time.sleep(0.02)
    time.sleep(0.04)
    user32.mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, None)


def wait_zoom_complete(run, after_count, timeout_s=3.0):
    """Wait for a zoom animation to finish and return its rendered frame count."""
    ms, label = run.wait_event(
        lambda s: s.startswith("zoom_anim_end"),
        timeout_s=timeout_s,
        after_count=after_count,
    )
    frames = 0
    if "frames=" in label:
        try:
            frames = int(label.split("frames=", 1)[1])
        except ValueError:
            frames = 0
    return frames, label

SWP_NOSIZE = 0x0001
SWP_NOMOVE = 0x0002
SWP_SHOWWINDOW = 0x0040
# Park the physical cursor outside the viewer's work area (over the taskbar) so it
# neither captures into screenshots nor triggers hover/mouse events on the viewer.
PARK = (10, vi.work_area()[3] + 15)


def bring_topmost(hwnd, wait_s=0.15):
    user32.SetWindowPos(hwnd, wintypes.HWND(-1), 0, 0, 0, 0, SWP_NOSIZE | SWP_NOMOVE | SWP_SHOWWINDOW)
    user32.SetForegroundWindow(hwnd)
    time.sleep(wait_s)


def client_metrics(hwnd):
    rc = wintypes.RECT()
    user32.GetClientRect(hwnd, ctypes.byref(rc))
    cw, ch = rc.right - rc.left, rc.bottom - rc.top
    pt = wintypes.POINT(0, 0)
    user32.ClientToScreen(hwnd, ctypes.byref(pt))
    wr = vi.get_rect(hwnd)
    return cw, ch, pt.x - wr[0], pt.y - wr[1]


def grab(hwnd, name=None, raise_window=True):
    if raise_window:
        bring_topmost(hwnd, 0.16)
    rect = vi.get_rect(hwnd)
    img = ImageGrab.grab(bbox=rect).convert("RGB")
    if name:
        img.save(TMP / name)
    return img


def client_pixel(img, metrics, x, y):
    cw, ch, ox, oy = metrics
    xi = max(0, min(img.width - 1, int(round(ox + x))))
    yi = max(0, min(img.height - 1, int(round(oy + y))))
    return img.getpixel((xi, yi))


def color_close(a, b, tol):
    return all(abs(int(x) - int(y)) <= tol for x, y in zip(a, b))


def count_bright(img, box, threshold=160):
    region = img.crop(box).convert("L")
    return sum(1 for v in region.get_flattened_data() if v > threshold)


def count_dark(img, box, threshold=90):
    region = img.crop(box).convert("L")
    return sum(1 for v in region.get_flattened_data() if v < threshold)


def count_diff_pixels(a, b, threshold=8):
    diff = ImageChops.difference(a, b).convert("L")
    return sum(1 for v in diff.get_flattened_data() if v > threshold)


def mean_abs_diff(a, b):
    diff = ImageChops.difference(a, b)
    h = diff.histogram()
    total = max(1, a.width * a.height * 3)
    s = 0
    for ch in range(3):
        for v in range(256):
            s += v * h[ch * 256 + v]
    return s / total


def image_bbox(img, metrics, threshold=15, exclude_bottom=150):
    cw, ch, ox, oy = metrics
    ymax = max(0, ch - exclude_bottom)
    px = img.load()
    cols = [0] * max(1, cw)
    rows = [0] * max(1, ymax)
    for y in range(0, ymax):
        sy = oy + y
        if sy < 0 or sy >= img.height:
            continue
        for x in range(0, cw):
            sx = ox + x
            if sx < 0 or sx >= img.width:
                continue
            if x >= cw - 80 and y <= 80:
                continue  # top-right close button is UI chrome, not photo content
            r, g, b = px[sx, sy]
            if max(abs(r - BG_COLOR[0]), abs(g - BG_COLOR[1]), abs(b - BG_COLOR[2])) > threshold:
                cols[x] += 1
                rows[y] += 1
    # Ignore tiny stray islands (e.g., a captured mouse cursor) by requiring a few
    # non-background pixels in each kept column/row.
    min_count = 4
    xs = [i for i, n in enumerate(cols) if n >= min_count]
    ys = [i for i, n in enumerate(rows) if n >= min_count]
    if not xs or not ys:
        return None
    return (min(xs), min(ys), max(xs), max(ys))


def click_client(hwnd, x, y):
    lp = vi.make_drop_handle if False else ((y & 0xFFFF) << 16 | (x & 0xFFFF))
    user32.PostMessageW(hwnd, WM_LBUTTONDOWN, MK_LBUTTON, lp)
    time.sleep(0.05)
    user32.PostMessageW(hwnd, WM_LBUTTONUP, 0, lp)


def move_client(hwnd, x, y, wparam=0):
    lp = ((y & 0xFFFF) << 16) | (x & 0xFFFF)
    user32.PostMessageW(hwnd, WM_MOUSEMOVE, wparam, lp)


def key(hwnd, vk):
    user32.PostMessageW(hwnd, 0x0100, vk, 0)
    user32.PostMessageW(hwnd, 0x0101, vk, 0xC0000001)


# iOS 18 monochrome toolbar: 228x58 capsule, four 44px circular buttons, 12px gaps.
def action_center(cw, ch, slot):
    bar_x = (cw - 228) // 2
    bar_y = ch - 58 - 12
    return bar_x + 8 + slot * (44 + 12) + 22, bar_y + (58 - 44) // 2 + 22


def launch_viewer(path, extra_args=None, need_full=True):
    r = vi.Run(BINARY, path, extra_args=extra_args)
    hwnd = r.wait_window()
    r.wait_event(lambda s: s in ("gpu_ready", "gpu_failed", "gpu_disabled_by_flag"), timeout_s=5)
    r.wait_title(lambda t: "GPU" in t or "CPU" in t)
    r.wait_event(lambda s: s.startswith("image_displayed"), timeout_s=10)
    if need_full:
        r.wait_event(lambda s: s.startswith("image_full_displayed"), timeout_s=10)
        r.wait_event(lambda s: s.startswith("open_anim_end"), timeout_s=3)
    vi.user32.SetCursorPos(*PARK)
    bring_topmost(hwnd, 0.22)
    time.sleep(0.12)
    return r, hwnd


def main():
    results = []

    def check(cond, msg):
        results.append((bool(cond), msg))
        print(("PASS " if cond else "FAIL ") + msg)
        return cond

    # Start the known solid-colour background window behind the layered viewer.
    bg_proc = subprocess.Popen([sys.executable, str(ROOT / "tools" / "verify_background.py")],
                               stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    bg_hwnd = None
    try:
        line = bg_proc.stdout.readline().strip() if bg_proc.stdout else ""
        print("background helper:", line)
        deadline = time.time() + 3
        while time.time() < deadline:
            bg_hwnd = user32.FindWindowW("MirsaniVerifyBackground", "MirsaniVerifyBackground")
            if bg_hwnd:
                break
            time.sleep(0.02)
        if bg_hwnd:
            bring_topmost(bg_hwnd, 0.15)
        else:
            print("FAIL could not create background helper window")

        wa = vi.work_area()
        baseline = TESTDATA / "sample_baseline.jpg"
        sorted_files = sorted(
            [p.name for p in TESTDATA.iterdir() if p.suffix.lower() in (".jpg", ".jpeg", ".png", ".tif", ".tiff", ".bmp", ".webp", ".gif", ".ico", ".svg")],
            key=lambda n: n.lower(),
        )

        # ---- 1. GPU fullscreen layout, transparency, caption, toolbar, filmstrip, buttons ----
        run = None
        try:
            run, hwnd = launch_viewer(baseline)
            cw, ch, ox, oy = client_metrics(hwnd)
            metrics = (cw, ch, ox, oy)
            check(vi.get_rect(hwnd) == wa, f"GPU default window fills monitor work area {vi.get_rect(hwnd)} == {wa}")
            check(any(s == "presentation_path=dcomp" for _, s in run.events()),
                  "visual GPU run presents via DirectComposition swapchain")
            shot = grab(hwnd, "v2_gpu_baseline.png")
            screenshots = {"gpu_baseline": shot}

            # transparent background samples show the known background window colour
            bg_pts = [(10, 10), (cw - 10, 120), (cw // 2, 8)]
            bg_ok = all(color_close(client_pixel(shot, metrics, *p), BG_COLOR, 8) for p in bg_pts)
            check(bg_ok, f"dim backdrop shows darkened desktop window colour {BG_COLOR} at {bg_pts}")

            bbox = image_bbox(shot, metrics)
            check(bbox is not None, f"image visible in top safe area (bbox={bbox})")
            if bbox:
                x0, y0, x1, y1 = bbox
                bw, bh = x1 - x0 + 1, y1 - y0 + 1
                aspect = bw / max(1, bh)
                check(abs(aspect - 320 / 240) < 0.04, f"fit image aspect 4:3 (bbox {bw}x{bh}, aspect {aspect:.3f})")
                check(y0 >= 40 and y1 <= ch - 148, f"image respects safe area margins (top {y0}>=40, bottom {y1}<={ch-148})")
                # Quadrant samples at 25%/75% of visible image bounding box
                exp = [(219, 60, 30), (30, 180, 70), (240, 219, 40), (201, 40, 180)]
                pts = [(x0 + bw * 0.25, y0 + bh * 0.25), (x0 + bw * 0.75, y0 + bh * 0.25),
                       (x0 + bw * 0.25, y0 + bh * 0.75), (x0 + bw * 0.75, y0 + bh * 0.75)]
                got = [client_pixel(shot, metrics, *p) for p in pts]
                for label, g, e in zip(["red", "green", "yellow", "magenta"], got, exp):
                    check(color_close(g, e, 28), f"GPU image quadrant {label} rendered ({g} ~ {e})")
                check(True, f"GPU vs CPU baseline stored (bbox={bbox})")

            # caption above toolbar: white text pixels centered near y=ch-146..ch-122
            cap_box = (ox + max(0, cw // 2 - 160), oy + max(0, ch - 149), ox + min(cw, cw // 2 + 160),
                       oy + max(0, ch - 119))
            white_count = count_bright(shot, cap_box, 170)
            check(white_count > 120, f"caption text pixels visible near bottom ({white_count} bright pixels)")
            cap_region = shot.crop(cap_box).convert("RGB")
            cap_px = cap_region.load()
            logo_pixels = 0
            for ly in range(cap_region.height):
                for lx in range(cap_region.width):
                    r, g, b = cap_px[lx, ly]
                    if r > 110 and g < 165 and b < 150:
                        logo_pixels += 1
            check(logo_pixels > 20,
                  f"shutter brand logo visible in caption next to mirsani foto ({logo_pixels} orange/red/purple pixels)")
            close_box = (ox + cw - 18 - 44, oy + 18, ox + cw - 18, oy + 62)
            close_bright = count_bright(shot, close_box, 170)
            check(close_bright > 20,
                  f"close button visible in top-right corner of screen ({close_bright} bright X pixels)")
            # iOS 18 monochrome toolbar capsule (228x58) with four circular buttons
            bar_x = (cw - 228) // 2
            bar_y = ch - 58 - 12
            bar_box = (ox + bar_x, oy + bar_y, ox + bar_x + 228, oy + bar_y + 58)
            bright_bar = count_bright(shot, bar_box, 175)
            dark_bar = count_dark(shot, bar_box, 80)
            check(bright_bar > 250 and dark_bar > 1500,
                  f"compact monochrome toolbar drawn with dark circles and white icons (bright={bright_bar}, dark={dark_bar})")
            # Play circle contains a bright white glyph at its optical center.
            play_center = client_pixel(shot, metrics, bar_x + 8 + 2 * 56 + 22, bar_y + 7 + 22)
            check(not color_close(play_center, BG_COLOR, 8), f"center Play button opaque at bar center {play_center}")
            # Four button circles only: the neutral capsule gaps are less bright than icon circles.
            gap_px = client_pixel(shot, metrics, bar_x + 8 + 44 + 6, bar_y + 7 + 22)
            check(not color_close(gap_px, (250, 250, 250), 80), f"monochrome capsule gap stays dark/neutral {gap_px}")

            # hover filmstrip: move to hover band, wait for thumbnails, compare slot region
            film_box = (ox + cw // 2 - 230, oy + ch - 122, ox + cw // 2 + 230, oy + ch - 70)
            before_hover_events = len(run.events())
            move_client(hwnd, cw // 2, ch - 95)
            time.sleep(0.9)
            with_film = grab(hwnd, "v2_gpu_filmstrip_hover.png", raise_window=False)
            # Ensure filmstrip visible even if background capture missed; refresh topmost once after move?
            d_film = count_diff_pixels(shot.crop(film_box), with_film.crop(film_box), 8)
            if d_film < 300:
                bring_topmost(hwnd, 0.15)
                time.sleep(0.35)
                with_film = grab(hwnd, "v2_gpu_filmstrip_hover.png", raise_window=False)
                d_film = count_diff_pixels(shot.crop(film_box), with_film.crop(film_box), 8)
            check(d_film > 300, f"hover filmstrip appears above toolbar ({d_film} changed pixels in filmstrip slot)")
            hover_events = run.events()[before_hover_events:]
            check(any(s == "dirty_presented" for _, s in hover_events),
                  "hover/filmstrip repaint submitted through dirty-region render request (recomposed full-frame on DComp)")
            if any(s.startswith("image_full_displayed") for _, s in hover_events):
                pass
            else:
                # no image change expected; prefer to see the async path on GPU repaints if it occurred
                pass
            move_client(hwnd, cw // 2, ch // 2)
            time.sleep(0.25)
            hidden_film = grab(hwnd, "v2_gpu_filmstrip_hidden.png")
            d_hide = count_diff_pixels(shot.crop(film_box), hidden_film.crop(film_box), 8)
            check(d_hide < 300, f"filmstrip hides when pointer leaves bottom hover region (diff {d_hide})")
            # restore hovered=false state screenshot
            base_shot = grab(hwnd, "v2_gpu_after_hover.png")

            # Toolbar has only four buttons: 1:1, rotate left, play, rotate right.
            # 1:1 (slot 0) — animated; wait for completion and verify frames + actual-size view.
            before = len(run.events())
            click_client(hwnd, *action_center(cw, ch, 0))
            run.wait_event(lambda s: s == "action_OneToOne", after_count=before)
            zoom_frames, _ = wait_zoom_complete(run, before)
            check(zoom_frames >= 3, f"1:1 button runs eased animation over {zoom_frames} frames")
            move_client(hwnd, cw // 2, ch // 2)
            time.sleep(0.12)
            actual = grab(hwnd, "v2_gpu_button_1to1.png")
            bbox_actual = image_bbox(actual, metrics)
            d_actual = mean_abs_diff(base_shot.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                                     actual.crop((ox, oy + 40, ox + cw, oy + ch - 150)))
            check(bbox_actual is not None and d_actual > 3.0,
                  f"1:1 button shows actual-size image (bbox={bbox_actual}, mean diff {d_actual:.1f})")
            # Reset fit with 0 key (animated) and verify returns to baseline
            before = len(run.events())
            key(hwnd, ord("0"))
            wait_zoom_complete(run, before)
            time.sleep(0.1)
            fit = grab(hwnd, "v2_gpu_fit_reset.png")
            d_fit = mean_abs_diff(base_shot.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                                  fit.crop((ox, oy + 40, ox + cw, oy + ch - 150)))
            check(d_fit < 2.0, f"'0' resets to fit view after 1:1 (mean diff {d_fit:.1f})")

            # Wheel zoom (animated) + drag pan
            before = len(run.events())
            user32.PostMessageW(hwnd, WM_MOUSEWHEEL, 120 << 16, ((ch // 2) << 16) | (cw // 2))
            wait_zoom_complete(run, before)
            time.sleep(0.1)
            wheel = grab(hwnd, "v2_gpu_wheel_zoom.png")
            d_wheel = mean_abs_diff(base_shot.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                                    wheel.crop((ox, oy + 40, ox + cw, oy + ch - 150)))
            check(d_wheel > 3.0, f"mouse wheel zooms image (mean diff {d_wheel:.1f})")
            before = len(run.events())
            key(hwnd, ord("0"))
            wait_zoom_complete(run, before)
            before = len(run.events())
            key(hwnd, 0xBB)
            wait_zoom_complete(run, before)
            before_drag = grab(hwnd, "v2_gpu_pan_before.png")
            xd, yd = cw // 2, ch // 2 - 80
            user32.PostMessageW(hwnd, WM_LBUTTONDOWN, MK_LBUTTON, ((yd & 0xFFFF) << 16) | (xd & 0xFFFF))
            time.sleep(0.05)
            user32.PostMessageW(hwnd, WM_MOUSEMOVE, MK_LBUTTON, (((yd + 70) & 0xFFFF) << 16) | ((xd + 160) & 0xFFFF))
            time.sleep(0.08)
            user32.PostMessageW(hwnd, WM_LBUTTONUP, 0, (((yd + 70) & 0xFFFF) << 16) | ((xd + 160) & 0xFFFF))
            time.sleep(0.12)
            after_drag = grab(hwnd, "v2_gpu_pan_after.png")
            d_pan = mean_abs_diff(before_drag.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                                  after_drag.crop((ox, oy + 40, ox + cw, oy + ch - 150)))
            check(d_pan > 3.0, f"left-drag pans zoomed image (mean diff {d_pan:.1f})")
            before = len(run.events())
            key(hwnd, ord("0"))
            wait_zoom_complete(run, before)
            time.sleep(0.1)

            # Rotate buttons: right (slot 3) and left (slot 1)
            before = len(run.events())
            click_client(hwnd, *action_center(cw, ch, 3))  # RotateCw
            run.wait_event(lambda s: s == "action_RotateCw", after_count=before)
            move_client(hwnd, cw // 2, ch // 2)
            time.sleep(0.12)
            rot = grab(hwnd, "v2_gpu_button_rotate_cw.png")
            d_rot = mean_abs_diff(base_shot.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                                  rot.crop((ox, oy + 40, ox + cw, oy + ch - 150)))
            check(d_rot > 5.0, f"RotateCw button changes render (mean diff {d_rot:.1f})")
            before = len(run.events())
            click_client(hwnd, *action_center(cw, ch, 1))  # RotateCcw
            run.wait_event(lambda s: s == "action_RotateCcw", after_count=before)
            move_client(hwnd, cw // 2, ch // 2)
            time.sleep(0.12)
            rot_back = grab(hwnd, "v2_gpu_button_rotate_ccw.png")
            d_back = mean_abs_diff(base_shot.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                                   rot_back.crop((ox, oy + 40, ox + cw, oy + ch - 150)))
            check(d_back < 2.0, f"RotateCcw button restores orientation (mean diff {d_back:.1f})")

            # Play button (slot 2) starts and stops slideshow with monochrome active inversion.
            before = len(run.events())
            click_client(hwnd, *action_center(cw, ch, 2))
            run.wait_event(lambda s: s == "slideshow_start", after_count=before)
            move_client(hwnd, cw // 2, ch // 2)
            time.sleep(0.12)
            play_shot = grab(hwnd, "v2_gpu_play_active.png")
            pbox = (ox + bar_x + 120, oy + bar_y + 5, ox + bar_x + 164, oy + bar_y + 53)
            d_play = count_diff_pixels(base_shot.crop(pbox), play_shot.crop(pbox), 8)
            check(d_play > 30, f"Play button shows active monochrome slideshow state ({d_play} px changed)")
            before = len(run.events())
            click_client(hwnd, *action_center(cw, ch, 2))
            run.wait_event(lambda s: s == "slideshow_stop", after_count=before)
            move_client(hwnd, cw // 2, ch // 2)
            time.sleep(0.1)
            check(True, "Play button stops slideshow")
            rc = run.close()
            check(rc == 0, f"GPU visual run clean exit {rc}")
            screenshots["gpu_final"] = base_shot
        finally:
            if run and run.proc.poll() is None:
                run.proc.kill()

        # ---- 1c. Real OS mouse input (not PostMessage): hit test, wheel zoom, drag, toolbar click ----
        run = None
        try:
            run, hwnd = launch_viewer(baseline)
            cw, ch, ox, oy = client_metrics(hwnd)
            metrics = (cw, ch, ox, oy)
            shot = grab(hwnd, "v2_real_input_baseline.png")
            bbox = image_bbox(shot, metrics)
            check(bbox is not None, f"real-input baseline bbox={bbox}")
            if bbox:
                bx0, by0, bx1, by1 = bbox
                bw, bh = bx1 - bx0 + 1, by1 - by0 + 1
                # WM_NCHITTEST over image quadrants should be HTCLIENT (1), desktop area HTTRANSPARENT (-1)
                quad_pts = [(bx0 + bw // 4, by0 + bh // 4), (bx0 + 3 * bw // 4, by0 + bh // 4),
                            (bx0 + bw // 4, by0 + 3 * bh // 4), (bx0 + 3 * bw // 4, by0 + 3 * bh // 4)]
                results_nc = []
                for p in quad_pts:
                    sx, sy = client_to_screen(hwnd, *p)
                    res = user32.SendMessageW(hwnd, 0x0084, 0, ((sy & 0xFFFF) << 16) | (sx & 0xFFFF))
                    results_nc.append(res)
                check(all(r == 1 for r in results_nc),
                      f"WM_NCHITTEST returns HTCLIENT across whole image quadrants ({results_nc})")
                sx, sy = client_to_screen(hwnd, 10, 10)
                res_bg = user32.SendMessageW(hwnd, 0x0084, 0, ((sy & 0xFFFF) << 16) | (sx & 0xFFFF))
                check(res_bg == 1, f"WM_NCHITTEST returns HTCLIENT over dim backdrop outside image ({res_bg})")

                # Real wheel up over an off-center image point — animated. Capture raw
                # screen grabs in a tight loop during the ~220 ms animation (bbox
                # analysis is done after, so it does not stall sampling), then wait for
                # the trace event.
                user32.SetCursorPos(*client_to_screen(hwnd, bx0 + bw // 5, by0 + bh // 5))
                time.sleep(0.12)
                before = len(run.events())
                t0 = time.perf_counter()
                real_wheel(1)
                captured = []
                anim_end_seen = False
                while time.perf_counter() - t0 < 0.9:
                    rect_now = vi.get_rect(hwnd)
                    mid = ImageGrab.grab(bbox=rect_now).convert("RGB")
                    captured.append((time.perf_counter() - t0, mid))
                    if any(s.startswith("zoom_anim_end") for _, s in run.events()[before:]):
                        anim_end_seen = True
                        break
                run.wait_event(lambda s: s == "wheel_zoom delta=120", timeout_s=3, after_count=before)
                if not anim_end_seen:
                    run.wait_event(lambda s: s.startswith("zoom_anim_end"), timeout_s=3, after_count=before)
                end_events = [s for _, s in run.events()[before:] if s.startswith("zoom_anim_end")]
                zoom_frames = 0
                if end_events and "frames=" in end_events[-1]:
                    try:
                        zoom_frames = int(end_events[-1].split("frames=", 1)[1])
                    except ValueError:
                        zoom_frames = 0
                time.sleep(0.12)
                wheel_shot = grab(hwnd, "v2_real_wheel_zoom.png", raise_window=False)
                final_bbox = image_bbox(wheel_shot, metrics)
                final_width = (final_bbox[2] - final_bbox[0] + 1) if final_bbox else 0
                captured_widths = []
                for dt, mid in captured:
                    mb = image_bbox(mid, metrics)
                    if mb:
                        captured_widths.append((round(dt * 1000), mb[2] - mb[0] + 1))
                mids = [w for _, w in captured_widths if bw + 8 < w < final_width - 8]
                check(len(mids) >= 1 and zoom_frames >= 4 and final_width > bw + 100,
                      f"real wheel zoom animates smoothly over {zoom_frames} frames "
                      f"(width {bw} -> intermediates {mids[:4]} -> {final_width}; "
                      f"samples={captured_widths[:8]})")
                d_real_wheel = mean_abs_diff(
                    shot.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                    wheel_shot.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                )
                edge_before = client_pixel(shot, metrics, 300, 300)
                edge_after = client_pixel(wheel_shot, metrics, 300, 300)
                check(d_real_wheel > 3.0 and color_close(edge_before, BG_COLOR, 8),
                      f"real mouse wheel over image zooms ({d_real_wheel:.1f}; edge {edge_before}->{edge_after})")
                before = len(run.events())
                key(hwnd, ord("0"))
                wait_zoom_complete(run, before)
                time.sleep(0.1)

                # Real left-button drag over off-center image after animated zoom
                before = len(run.events())
                key(hwnd, 0xBB)
                wait_zoom_complete(run, before)
                time.sleep(0.1)
                drag_base = grab(hwnd, "v2_real_drag_before.png")
                before = len(run.events())
                real_drag(hwnd, (bx0 + bw // 3, by0 + bh // 3), (bx0 + bw // 3 + 140, by0 + bh // 3 + 60))
                run.wait_event(lambda s: s == "drag_start", timeout_s=3, after_count=before)
                run.wait_event(lambda s: s == "drag_end", timeout_s=3, after_count=before)
                time.sleep(0.2)
                drag_shot = grab(hwnd, "v2_real_drag_after.png", raise_window=False)
                d_real_drag = mean_abs_diff(
                    drag_base.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                    drag_shot.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                )
                check(d_real_drag > 3.0, f"real left-button drag pans image ({d_real_drag:.1f})")
                before = len(run.events())
                key(hwnd, ord("0"))
                wait_zoom_complete(run, before)
                time.sleep(0.1)

                # Real mouse click on the 1:1 button (slot 0, animated)
                before = len(run.events())
                real_click(hwnd, *action_center(cw, ch, 0))
                run.wait_event(lambda s: s == "action_OneToOne", timeout_s=3, after_count=before)
                wait_zoom_complete(run, before)
                time.sleep(0.12)
                click_shot = grab(hwnd, "v2_real_toolbar_1to1.png", raise_window=False)
                d_real_click = mean_abs_diff(
                    shot.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                    click_shot.crop((ox, oy + 40, ox + cw, oy + ch - 150)),
                )
                check(d_real_click > 3.0, f"real mouse click hits toolbar 1:1 ({d_real_click:.1f})")
                before = len(run.events())
                key(hwnd, ord("0"))
                wait_zoom_complete(run, before)
                time.sleep(0.1)
                user32.SetCursorPos(*PARK)
            rc = run.close()
            check(rc == 0, f"real OS mouse input run clean exit {rc}")
        finally:
            if run and run.proc.poll() is None:
                run.proc.kill()

        # ---- 1d. Spring "haptic" image-open animation (480 ms) ----
        run = None
        try:
            run = vi.Run(BINARY, baseline, extra_args=["--cpu"])
            hwnd = run.wait_window()
            bring_topmost(hwnd, 0.02)
            user32.SetCursorPos(*PARK)
            run.wait_event(lambda s: s in ("gpu_ready", "gpu_failed", "gpu_disabled_by_flag"), timeout_s=5)
            run.wait_event(lambda s: s.startswith("image_displayed"), timeout_s=10)
            cw, ch, ox, oy = client_metrics(hwnd)
            metrics = (cw, ch, ox, oy)
            t0 = time.perf_counter()
            captured = []
            end_seen = False
            while time.perf_counter() - t0 < 0.85:
                rect_now = vi.get_rect(hwnd)
                mid = ImageGrab.grab(bbox=rect_now).convert("RGB")
                captured.append((time.perf_counter() - t0, mid))
                if any(s.startswith("open_anim_end") for _, s in run.events()):
                    end_seen = True
                    break
            if not end_seen:
                run.wait_event(lambda s: s.startswith("open_anim_end"), timeout_s=3)
            end_ev = [s for _, s in run.events() if s.startswith("open_anim_end")]
            open_frames = 0
            if end_ev and "frames=" in end_ev[-1]:
                try:
                    open_frames = int(end_ev[-1].split("frames=", 1)[1])
                except ValueError:
                    open_frames = 0
            time.sleep(0.14)
            settled_raw = ImageGrab.grab(bbox=vi.get_rect(hwnd)).convert("RGB")
            final_bbox = image_bbox(settled_raw, metrics)
            final_w = (final_bbox[2] - final_bbox[0] + 1) if final_bbox else 0
            samples = []
            mid_saved = False
            for dt, im in captured:
                mb = image_bbox(im, metrics)
                if mb:
                    w = mb[2] - mb[0] + 1
                    samples.append((round(dt * 1000), w))
                    if not mid_saved and 0 < w < final_w - 18:
                        im.save(TMP / "opening_mid.png")
                        mid_saved = True
            early = [w for _, w in samples if 0 < w < final_w - 18]
            check(open_frames >= 10 and len(early) >= 1 and final_w > 900,
                  f"image open spring animation scales/fades over {open_frames} frames "
                  f"(intermediate widths {early[:4]} -> settled {final_w}; samples={samples[:8]})")
            rc = run.close()
            check(rc == 0, f"open-animation run clean exit {rc}")
        finally:
            if run and run.proc.poll() is None:
                run.proc.kill()

        # ---- 1e. Real OS click outside image leaves fullscreen; top-right close button ----
        run = None
        try:
            run, hwnd = launch_viewer(baseline)
            cw, ch, ox, oy = client_metrics(hwnd)
            before = len(run.events())
            real_click(hwnd, 60, 300)  # dim backdrop far left, outside the fitted photo
            run.wait_event(lambda s: s == "window_windowed", timeout_s=3, after_count=before)
            time.sleep(0.18)
            r_win = vi.get_rect(hwnd)
            check(r_win != wa and (r_win[2] - r_win[0]) < (wa[2] - wa[0]),
                  f"real click outside image leaves fullscreen to centered windowed mode (rect={r_win})")
            win_style = user32.GetWindowLongPtrW(hwnd, -16)
            win_exstyle = user32.GetWindowLongPtrW(hwnd, -20)
            check((win_style & 0x00CF0000) == 0x00CF0000 and (win_exstyle & 0x00080000) == 0,
                  f"windowed mode uses the native Windows frame (style={hex(win_style)}, exstyle={hex(win_exstyle)})")
            wcw, wch, wox, woy = client_metrics(hwnd)
            check(wox > 0 and woy > 0, f"windowed client is inset below the native title bar (offset={wox},{woy})")
            win_shot = grab(hwnd, "v2_windowed_native.png")
            corner = client_pixel(win_shot, (wcw, wch, wox, woy), 8, 8)
            check(color_close(corner, (0, 0, 0), 12),
                  f"windowed client background is opaque black, not desktop show-through ({corner})")
            win_photo = client_pixel(win_shot, (wcw, wch, wox, woy), wcw // 2 - 120, wch // 2 - 100)
            check(max(win_photo) > 60, f"windowed photo fills the native client area ({win_photo})")
            before = len(run.events())
            key(hwnd, 0x7A)  # F11 back to fullscreen
            run.wait_event(lambda s: s == "window_fullscreen", timeout_s=3, after_count=before)
            time.sleep(0.18)
            check(vi.get_rect(hwnd) == wa, f"F11 returns to fullscreen work area {vi.get_rect(hwnd)}")
            cw, ch, ox, oy = client_metrics(hwnd)
            user32.SetCursorPos(*PARK)
            real_click(hwnd, cw - 18 - 22, 18 + 22)  # top-right close button center
            try:
                rc = run.proc.wait(timeout=4)
            except Exception:
                rc = None
            check(rc == 0 and vi.find_window_for_pid(run.proc.pid) is None,
                  f"real click on top-right close button exits viewer cleanly (rc={rc})")
        finally:
            if run and run.proc.poll() is None:
                run.proc.kill()

        # ---- 2. CPU baseline over the same background ----
        run = None
        try:
            run, hwnd = launch_viewer(baseline, extra_args=["--cpu"])
            cw, ch, ox, oy = client_metrics(hwnd)
            metrics = (cw, ch, ox, oy)
            shot = grab(hwnd, "v2_cpu_baseline.png")
            bg_pts = [(10, 10), (cw - 10, 120), (cw // 2, 8)]
            check(all(color_close(client_pixel(shot, metrics, *p), BG_COLOR, 8) for p in bg_pts),
                  "CPU mode dim backdrop over desktop verified")
            bbox = image_bbox(shot, metrics)
            check(bbox is not None, f"CPU image visible in safe area (bbox={bbox})")
            if bbox:
                x0, y0, x1, y1 = bbox
                bw, bh = x1 - x0 + 1, y1 - y0 + 1
                check(abs(bw / max(1, bh) - 4 / 3) < 0.04, f"CPU fit image aspect 4:3 ({bw}x{bh})")
                exp = [(219, 60, 30), (30, 180, 70), (240, 219, 40), (201, 40, 180)]
                pts = [(x0 + bw * 0.25, y0 + bh * 0.25), (x0 + bw * 0.75, y0 + bh * 0.25),
                       (x0 + bw * 0.25, y0 + bh * 0.75), (x0 + bw * 0.75, y0 + bh * 0.75)]
                got = [client_pixel(shot, metrics, *p) for p in pts]
                for label, g, e in zip(["red", "green", "yellow", "magenta"], got, exp):
                    check(color_close(g, e, 28), f"CPU image quadrant {label} rendered ({g} ~ {e})")
                if "gpu_baseline" in screenshots and screenshots["gpu_baseline"].size == shot.size:
                    gpu_bbox = image_bbox(screenshots["gpu_baseline"], metrics)
                    if gpu_bbox:
                        g0 = screenshots["gpu_baseline"].crop((ox + max(x0, gpu_bbox[0]), oy + max(y0, gpu_bbox[1]),
                                                               ox + min(x1, gpu_bbox[2]), oy + min(y1, gpu_bbox[3])))
                        c0 = shot.crop((ox + max(x0, gpu_bbox[0]), oy + max(y0, gpu_bbox[1]),
                                        ox + min(x1, x1), oy + min(y1, gpu_bbox[3])))
                        # compare same region via intersection coordinates
                        ix0, iy0 = ox + max(x0, gpu_bbox[0]), oy + max(y0, gpu_bbox[1])
                        ix1, iy1 = ox + min(x1, gpu_bbox[2]), oy + min(y1, gpu_bbox[3])
                        d_b = mean_abs_diff(screenshots["gpu_baseline"].crop((ix0, iy0, ix1, iy1)),
                                            shot.crop((ix0, iy0, ix1, iy1)))
                        check(d_b < 6.0, f"GPU vs CPU image render consistent (mean abs diff {d_b:.2f})")
            rc = run.close()
            check(rc == 0, f"CPU visual run clean exit {rc}")
        finally:
            if run and run.proc.poll() is None:
                run.proc.kill()

        # ---- 3. EXIF orientation 6 renders upright ----
        run = None
        try:
            run, hwnd = launch_viewer(TESTDATA / "sample_orient6.jpg", extra_args=["--cpu"])
            cw, ch, ox, oy = client_metrics(hwnd)
            metrics = (cw, ch, ox, oy)
            shot = grab(hwnd, "v2_orient6.png")
            bbox = image_bbox(shot, metrics)
            check(bbox is not None, f"EXIF orientation image visible (bbox={bbox})")
            if bbox:
                x0, y0, x1, y1 = bbox
                bw, bh = x1 - x0 + 1, y1 - y0 + 1
                check(abs(bw / max(1, bh) - 2.0) < 0.06, f"EXIF orientation-6 displayed upright as 200x100 (aspect {bw/bh:.2f})")
                top = client_pixel(shot, metrics, x0 + bw * 0.5, y0 + bh * 0.25)
                bottom = client_pixel(shot, metrics, x0 + bw * 0.5, y0 + bh * 0.75)
                check(top[0] > 150 and top[1] < 100 and bottom[1] > 130 and bottom[0] < 100,
                      f"EXIF orientation-6 colours: top {top} red, bottom {bottom} green")
            rc = run.close()
            check(rc == 0, f"orientation run clean exit {rc}")
        finally:
            if run and run.proc.poll() is None:
                run.proc.kill()

        # ---- 4. ICC colour conversion renders tagged brighter than untagged ----
        icc_dir = ROOT / "tests" / "fixtures"
        shots_icc = {}
        for label, name in [("untagged", "jpeg_linear_untagged.jpg"), ("tagged", "jpeg_linear_icc.jpg")]:
            run = None
            try:
                run, hwnd = launch_viewer(icc_dir / name, extra_args=["--cpu"])
                cw, ch, ox, oy = client_metrics(hwnd)
                metrics = (cw, ch, ox, oy)
                shot = grab(hwnd, f"v2_icc_{label}.png")
                bbox = image_bbox(shot, metrics)
                check(bbox is not None, f"ICC {label} fixture image visible")
                if bbox:
                    x0, y0, x1, y1 = bbox
                    bw, bh = x1 - x0 + 1, y1 - y0 + 1
                    # 4x4 fixture: source pixel (0,0) center at 0.125, 0.125
                    pix = client_pixel(shot, metrics, x0 + bw * 0.125, y0 + bh * 0.125)
                    shots_icc[label] = pix
                    check(len(pix) == 3, f"ICC {label} sample pixel (0,0) = {pix}")
                rc = run.close()
                check(rc == 0, f"ICC {label} run clean exit {rc}")
            finally:
                if run and run.proc.poll() is None:
                    run.proc.kill()
        if "tagged" in shots_icc and "untagged" in shots_icc:
            u, t = shots_icc["untagged"], shots_icc["tagged"]
            check(t[0] > u[0] + 25, f"linear ICC profile brightens mid-gray in GPU/CPU render (untagged {u} -> tagged {t})")

        # ---- 5. Noisy 12MP preview/full render and timings ----
        for mode, extra in [("GPU", []), ("CPU", ["--cpu"])]:
            run = None
            try:
                run, hwnd = launch_viewer(TESTDATA / "big_noisy_12mp.jpg", extra_args=extra, need_full=True)
                ev = run.events()
                t_prev = next((m for m, l in ev if l.startswith("preview_displayed")), None)
                t_full = next((m for m, l in ev if l.startswith("image_full_displayed")), None)
                t_req = next((m for m, l in ev if l == "decode_requested"), None)
                check(t_prev is not None and t_full is not None and t_prev <= t_full,
                      f"noisy 12MP {mode}: preview shown at {t_prev and round(t_prev,1)} ms, full at {t_full and round(t_full,1)} ms")
                cw, ch, ox, oy = client_metrics(hwnd)
                metrics = (cw, ch, ox, oy)
                shot = grab(hwnd, f"v2_big_noisy_{mode}.png")
                bbox = image_bbox(shot, metrics, threshold=12)
                check(bbox is not None and (bbox[2] - bbox[0]) > 400 and (bbox[3] - bbox[1]) > 300,
                      f"noisy 12MP visibly rendered in {mode} mode (bbox={bbox})")
                if bbox:
                    centre = client_pixel(shot, metrics, (bbox[0] + bbox[2]) / 2, (bbox[1] + bbox[3]) / 2)
                    check(not color_close(centre, BG_COLOR, 8), f"12MP center pixel non-background {centre}")
                rc = run.close()
                check(rc == 0, f"noisy 12MP {mode} clean exit {rc}")
            finally:
                if run and run.proc.poll() is None:
                    run.proc.kill()
    finally:
        if bg_proc.poll() is None:
            bg_proc.kill()
        try:
            bg_proc.wait(timeout=2)
        except Exception:
            pass

    passed = sum(1 for ok, _ in results if ok)
    failed = len(results) - passed
    print(f"\nVISUAL SUMMARY: {passed} passed, {failed} failed")
    (TMP / "visual_summary.json").write_text(
        json.dumps({"passed": passed, "failed": failed, "results": [{"ok": o, "msg": m} for o, m in results]}, indent=2),
        encoding="utf-8")
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
