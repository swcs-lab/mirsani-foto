#!/usr/bin/env python3
"""Fullscreen mirsani foto integration/verification harness.

Runs sequentially with verify_visual.py (single-instance mutex rejects a concurrent viewer).
Covers: layered fullscreen startup, GPU-default + CPU fallback, preview-first display on a
noisy 12MP JPEG, formats, corrupt input, navigation, slideshow crossfade timing, windowed
toggle, drag-drop, open dialog, directory argument, single instance and warm timings.
"""
from __future__ import annotations

import argparse
import ctypes
from ctypes import wintypes
import json
import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN_DEFAULT = ROOT / "target" / "release" / "mirsani_foto.exe"
TESTDATA = ROOT / "testdata"
TMP = Path(r"D:\tmp\opencode\mirsani_foto_verify")
TMP.mkdir(parents=True, exist_ok=True)

user32 = ctypes.windll.user32
kernel32 = ctypes.windll.kernel32

# explicit ctypes signatures (64-bit handles)
user32.WaitForInputIdle.argtypes = [wintypes.HANDLE, wintypes.DWORD]
user32.WaitForInputIdle.restype = wintypes.DWORD
user32.EnumWindows.argtypes = [ctypes.c_void_p, wintypes.LPARAM]
user32.EnumWindows.restype = wintypes.BOOL
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.IsWindowVisible.restype = wintypes.BOOL
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.GetWindowThreadProcessId.restype = wintypes.DWORD
user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetClassNameW.restype = ctypes.c_int
user32.GetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetWindowTextW.restype = ctypes.c_int
user32.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
user32.GetWindowRect.restype = wintypes.BOOL
user32.GetClientRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
user32.GetClientRect.restype = wintypes.BOOL
user32.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.PostMessageW.restype = wintypes.BOOL
user32.SendMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.SendMessageW.restype = ctypes.c_ssize_t
user32.SetForegroundWindow.argtypes = [wintypes.HWND]
user32.SetForegroundWindow.restype = wintypes.BOOL
user32.SetCursorPos.argtypes = [ctypes.c_int, ctypes.c_int]
user32.SetCursorPos.restype = wintypes.BOOL
user32.keybd_event.argtypes = [wintypes.BYTE, wintypes.BYTE, wintypes.DWORD, ctypes.c_void_p]
user32.keybd_event.restype = None
user32.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
user32.FindWindowW.restype = wintypes.HWND
user32.GetWindowLongPtrW.argtypes = [wintypes.HWND, ctypes.c_int]
user32.GetWindowLongPtrW.restype = ctypes.c_ssize_t
user32.SystemParametersInfoW.argtypes = [wintypes.UINT, wintypes.UINT, ctypes.c_void_p, wintypes.UINT]
user32.SystemParametersInfoW.restype = wintypes.BOOL
kernel32.GlobalAlloc.argtypes = [wintypes.UINT, ctypes.c_size_t]
kernel32.GlobalAlloc.restype = wintypes.HGLOBAL
kernel32.GlobalLock.argtypes = [wintypes.HGLOBAL]
kernel32.GlobalLock.restype = ctypes.c_void_p
kernel32.GlobalUnlock.argtypes = [wintypes.HGLOBAL]
kernel32.GlobalUnlock.restype = wintypes.BOOL

WM_CLOSE = 0x0010
WM_KEYDOWN = 0x0100
WM_KEYUP = 0x0101
WM_DROPFILES = 0x0233
VK_RIGHT = 0x27
VK_LEFT = 0x25
VK_SPACE = 0x20
VK_F11 = 0x7A
SPI_GETWORKAREA = 0x0030
GWL_STYLE = -16
GWL_EXSTYLE = -20
WS_OVERLAPPEDWINDOW = 0x00CF0000
WS_EX_LAYERED = 0x00080000
WS_EX_NOREDIRECTIONBITMAP = 0x00200000

EnumWindowsProc = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)


def work_area():
    rc = wintypes.RECT()
    ok = user32.SystemParametersInfoW(SPI_GETWORKAREA, 0, ctypes.byref(rc), 0)
    if not ok:
        return (0, 0, user32.GetSystemMetrics(0), user32.GetSystemMetrics(1))
    return (rc.left, rc.top, rc.right, rc.bottom)


def find_window_for_pid(pid: int) -> int | None:
    found = []

    def cb(hwnd, _lparam):
        if not user32.IsWindowVisible(hwnd):
            return True
        p = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(p))
        if p.value == pid:
            cls = ctypes.create_unicode_buffer(128)
            user32.GetClassNameW(hwnd, cls, 128)
            if cls.value == "MirsaniFotoWindow":
                found.append(hwnd)
                return False
        return True

    user32.EnumWindows(ctypes.cast(EnumWindowsProc(cb), ctypes.c_void_p), 0)
    return found[0] if found else None


def find_dialog_for_pid(pid: int) -> int | None:
    found = []

    def cb(hwnd, _lparam):
        p = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(p))
        if p.value == pid:
            cls = ctypes.create_unicode_buffer(128)
            user32.GetClassNameW(hwnd, cls, 128)
            if cls.value == "#32770" and user32.IsWindowVisible(hwnd):
                found.append(hwnd)
                return False
        return True

    user32.EnumWindows(ctypes.cast(EnumWindowsProc(cb), ctypes.c_void_p), 0)
    return found[0] if found else None


def get_title(hwnd: int) -> str:
    buf = ctypes.create_unicode_buffer(1024)
    user32.GetWindowTextW(hwnd, buf, 1024)
    return buf.value


def window_styles(hwnd: int) -> tuple[int, int]:
    return (
        user32.GetWindowLongPtrW(hwnd, GWL_STYLE),
        user32.GetWindowLongPtrW(hwnd, GWL_EXSTYLE),
    )


def get_rect(hwnd: int) -> tuple[int, int, int, int]:
    rc = wintypes.RECT()
    user32.GetWindowRect(hwnd, ctypes.byref(rc))
    return rc.left, rc.top, rc.right, rc.bottom


def get_client_rect(hwnd: int) -> tuple[int, int, int, int]:
    rc = wintypes.RECT()
    user32.GetClientRect(hwnd, ctypes.byref(rc))
    return rc.left, rc.top, rc.right, rc.bottom


class Run:
    def __init__(self, binary: Path, path: Path, extra_args=None, env_extra=None):
        self.log_path = TMP / f"startup_{os.getpid()}_{time.time_ns()}.log"
        if self.log_path.exists():
            self.log_path.unlink()
        env = os.environ.copy()
        env["PHOTOVIEWER_STARTUP_LOG"] = str(self.log_path)
        if env_extra:
            env.update(env_extra)
        if "PHOTOVIEWER_SETTINGS_PATH" not in env:
            # Isolate tests from the user's real settings unless a test supplies a shared path.
            env["PHOTOVIEWER_SETTINGS_PATH"] = str(TMP / f"settings_{os.getpid()}_{time.time_ns()}.conf")
        args = [str(binary), *(extra_args or []), str(path)]
        self.t0 = time.perf_counter()
        self.proc = subprocess.Popen(args, env=env)
        self.hwnd = None
        self.t_idle_ms = None
        self.t_window_ms = None

    def wait_window(self, timeout_ms=8000) -> int:
        handle = int(self.proc._handle)
        t0 = time.perf_counter()
        idle_ok = user32.WaitForInputIdle(wintypes.HANDLE(handle), timeout_ms)
        self.t_idle_ms = (time.perf_counter() - t0) * 1000.0
        deadline = time.perf_counter() + timeout_ms / 1000.0
        while time.perf_counter() < deadline:
            hwnd = find_window_for_pid(self.proc.pid)
            if hwnd:
                self.hwnd = hwnd
                self.t_window_ms = (time.perf_counter() - t0) * 1000.0
                return hwnd
            if self.proc.poll() is not None:
                raise RuntimeError(f"viewer exited early with {self.proc.returncode}")
            time.sleep(0.002)
        raise TimeoutError(f"window not found for pid {self.proc.pid} (idle={idle_ok})")

    def events(self) -> list[tuple[float, str]]:
        if not self.log_path.exists():
            return []
        out = []
        for line in self.log_path.read_text(encoding="utf-8", errors="replace").splitlines():
            parts = line.split(" ", 1)
            if len(parts) == 2:
                try:
                    out.append((float(parts[0]) * 1000.0, parts[1]))
                except ValueError:
                    pass
        return out

    def wait_event(self, predicate, timeout_s=8.0, after_count=0) -> tuple[float, str]:
        deadline = time.perf_counter() + timeout_s
        while time.perf_counter() < deadline:
            ev = self.events()
            for idx in range(after_count, len(ev)):
                ms, label = ev[idx]
                if predicate(label):
                    return ms, label
            if self.proc.poll() is not None:
                raise RuntimeError(f"viewer exited while waiting for event; events={ev}")
            time.sleep(0.01)
        raise TimeoutError(f"event not seen; events={self.events()}")

    def wait_title(self, predicate, timeout_s=6.0) -> str:
        deadline = time.perf_counter() + timeout_s
        last = ""
        while time.perf_counter() < deadline:
            if self.hwnd:
                last = get_title(self.hwnd)
                if predicate(last):
                    return last
            time.sleep(0.01)
        raise TimeoutError(f"title condition not met; last={last!r}")

    def key(self, vk: int):
        user32.PostMessageW(self.hwnd, WM_KEYDOWN, vk, 0)
        user32.PostMessageW(self.hwnd, WM_KEYUP, vk, 0xC0000001)

    def close(self, timeout_s=4.0) -> int:
        if self.proc.poll() is None and self.hwnd:
            user32.PostMessageW(self.hwnd, WM_CLOSE, 0, 0)
        try:
            return self.proc.wait(timeout=timeout_s)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=2)
            return -999


def click_client(hwnd, x, y):
    lp = ((y & 0xFFFF) << 16) | (x & 0xFFFF)
    user32.PostMessageW(hwnd, 0x0201, 1, lp)  # WM_LBUTTONDOWN MK_LBUTTON
    time.sleep(0.05)
    user32.PostMessageW(hwnd, 0x0202, 0, lp)  # WM_LBUTTONUP


def make_drop_handle(path: Path) -> int:
    wide = str(path).encode("utf-16le") + b"\x00\x00"
    header_size = 20
    total = header_size + len(wide)
    h = kernel32.GlobalAlloc(0x0042, total)  # GHND
    ptr = kernel32.GlobalLock(h)
    ctypes.memset(ptr, 0, header_size)
    ctypes.c_uint32.from_address(ptr).value = header_size  # pFiles
    ctypes.c_int32.from_address(ptr + 16).value = 1  # fWide
    ctypes.memmove(ptr + header_size, wide, len(wide))
    kernel32.GlobalUnlock(h)
    return h


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", default=str(BIN_DEFAULT))
    ap.add_argument("--no-build", action="store_true")
    args = ap.parse_args()
    binary = Path(args.binary)
    results = []

    def check(cond, msg):
        results.append((bool(cond), msg))
        print(("PASS " if cond else "FAIL ") + msg)
        return cond

    if not args.no_build:
        for cmd in (["cargo", "test", "--release"], ["cargo", "build", "--release"]):
            print("+", " ".join(cmd))
            r = subprocess.run(cmd, cwd=ROOT)
            if r.returncode != 0:
                print("FAIL cargo command failed")
                return 1
    if not binary.exists():
        print(f"FAIL binary missing: {binary}")
        return 1

    baseline = TESTDATA / "sample_baseline.jpg"
    sorted_files = sorted(
        [p.name for p in TESTDATA.iterdir() if p.suffix.lower() in (".jpg", ".jpeg", ".png", ".tif", ".tiff", ".bmp", ".webp", ".gif", ".ico", ".svg")],
        key=lambda n: n.lower(),
    )
    print("testdata sorted:", sorted_files)
    wa = work_area()
    print("primary work area:", wa)

    # 1. Fullscreen GPU default + navigation + slideshow crossfade + F11 window toggle
    run = Run(binary, baseline)
    try:
        hwnd = run.wait_window()
        mb, backend = run.wait_event(lambda s: s in ("gpu_ready", "gpu_failed", "gpu_disabled_by_flag"))
        title = run.wait_title(lambda t: "GPU" in t or "CPU" in t)
        check(backend == "gpu_ready" and "GPU" in title and "mirsani foto" in title,
              f"GPU by default active with mirsani foto branding (event={backend}, title={title!r})")
        hicon_small = user32.SendMessageW(hwnd, 0x007F, 0, 0)  # WM_GETICON ICON_SMALL
        hicon_big = user32.SendMessageW(hwnd, 0x007F, 1, 0)    # WM_GETICON ICON_BIG
        check(hicon_small != 0 and hicon_big != 0,
              f"window has branded shutter icon handles (small={hicon_small}, big={hicon_big})")
        _, path_label = run.wait_event(lambda s: s.startswith("presentation_path="))
        check(path_label == "presentation_path=dcomp",
              f"GPU primary path presents via DirectComposition swapchain ({path_label})")
        check(get_rect(hwnd) == wa, f"default window is borderless fullscreen work area {get_rect(hwnd)} == {wa}")
        run.wait_event(lambda s: s.startswith("image_full_displayed"))
        check(True, "baseline JPEG full decode displayed")
        _, open_end = run.wait_event(lambda s: s.startswith("open_anim_end"), timeout_s=3)
        open_frames = int(open_end.split("frames=", 1)[1]) if "frames=" in open_end else 0
        check(open_frames >= 10,
              f"image opening spring animation runs over {open_frames} frames (480 ms)")

        # next/prev keys
        cur_idx = sorted_files.index(baseline.name)
        for step in ("next", "prev"):
            before = len(run.events())
            run.key(VK_RIGHT if step == "next" else VK_LEFT)
            want_idx = (cur_idx + 1) % len(sorted_files) if step == "next" else (cur_idx - 1) % len(sorted_files)
            want_name = sorted_files[want_idx]
            title = run.wait_title(lambda t, n=want_name: t.startswith(n + " - mirsani foto"))
            run.wait_event(lambda s: s.startswith("image_full_displayed") or s.startswith("decode_error"), after_count=before)
            check(want_name in title, f"{step} key navigates to {want_name} (title={title!r})")
            cur_idx = want_idx

        # F11 windowed/fullscreen toggle
        run.key(VK_F11)
        time.sleep(0.25)
        r1 = get_rect(hwnd)
        check(r1 != wa and (r1[2] - r1[0]) < (wa[2] - wa[0]), f"F11 switches to centered smaller layered window {r1}")
        run.wait_event(lambda s: s == "window_windowed")
        style, exstyle = window_styles(hwnd)
        check((style & WS_OVERLAPPEDWINDOW) == WS_OVERLAPPEDWINDOW,
              f"windowed mode uses the native overlapped frame (style={hex(style)})")
        check((exstyle & WS_EX_LAYERED) == 0,
              f"windowed mode has an opaque native surface, not WS_EX_LAYERED (exstyle={hex(exstyle)})")
        check(get_title(hwnd) == "sample_baseline.jpg - mirsani foto",
              f"windowed title uses the clean native caption ({get_title(hwnd)!r})")
        run.key(VK_F11)
        time.sleep(0.25)
        r2 = get_rect(hwnd)
        check(r2 == wa, f"second F11 returns to fullscreen work area {r2}")
        run.wait_event(lambda s: s == "window_fullscreen")

        before = len(run.events())
        user32.PostMessageW(hwnd, 0x007E, 0, 0)  # WM_DISPLAYCHANGE (same handler arm as WM_DPICHANGED)
        run.wait_event(lambda s: s == "display_changed", after_count=before)
        time.sleep(0.15)
        check(run.proc.poll() is None and get_rect(hwnd) == wa,
              "WM_DISPLAYCHANGE/WM_DPICHANGED work-area handler keeps fullscreen rect cleanly")

        # Clicking the dim backdrop outside the image leaves fullscreen (windowed), F11 restores.
        before = len(run.events())
        click_client(hwnd, 60, 300)
        run.wait_event(lambda s: s == "window_windowed", after_count=before)
        time.sleep(0.2)
        r_out = get_rect(hwnd)
        check(r_out != wa and (r_out[2] - r_out[0]) < (wa[2] - wa[0]),
              f"click outside image leaves fullscreen to centered windowed mode (rect={r_out})")
        before = len(run.events())
        run.key(VK_F11)
        run.wait_event(lambda s: s == "window_fullscreen", after_count=before)
        time.sleep(0.2)
        check(get_rect(hwnd) == wa, f"F11 restores fullscreen after outside-image click (rect={get_rect(hwnd)})")

        # slideshow auto-advance + crossfade transition
        before_count = len(run.events())
        cur_idx = sorted_files.index(baseline.name)
        slide_target = sorted_files[(cur_idx + 1) % len(sorted_files)]
        run.key(VK_SPACE)
        title = run.wait_title(lambda t: t.startswith(slide_target + " - mirsani foto"), timeout_s=7.0)
        check(slide_target in title, f"slideshow auto-advances to {slide_target}")
        t_start, _ = run.wait_event(lambda s: s.startswith("transition_start") and "kind=Crossfade" in s, timeout_s=4.0, after_count=before_count)
        t_end, _ = run.wait_event(lambda s: s.startswith("transition_end") and "kind=Crossfade" in s, timeout_s=4.0, after_count=before_count)
        check(250.0 <= (t_end - t_start) <= 900.0, f"slideshow crossfade transition ran for {t_end - t_start:.1f} ms")
        run.wait_event(lambda s: s.startswith("image_full_displayed"), timeout_s=4.0, after_count=before_count)
        run.key(VK_SPACE)
        time.sleep(0.2)
        check(any(s == "slideshow_stop" for _, s in run.events()), "slideshow stop logged")
        rc = run.close()
        check(rc == 0, f"clean exit code {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 2. CPU fallback flag + RGBA PNG
    run = Run(binary, TESTDATA / "sample_rgba.png", extra_args=["--cpu"])
    try:
        run.wait_window()
        title = run.wait_title(lambda t: "(CPU)" in t)
        run.wait_event(lambda s: s == "gpu_disabled_by_flag")
        run.wait_event(lambda s: s.startswith("image_full_displayed"))
        check("(CPU)" in title, f"CPU flag forces CPU backend (title={title!r})")
        check(True, "CPU mode decodes RGBA PNG and displays")
        rc = run.close()
        check(rc == 0, f"CPU mode clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 3. Formats
    for name in ["sample_rgb.tiff", "sample_24.bmp", "sample_progressive.jpg", "sample_orient6.jpg", "sample.webp", "sample.gif", "sample.ico", "sample.svg"]:
        run = Run(binary, TESTDATA / name, extra_args=["--cpu"])
        try:
            run.wait_window()
            ms, label = run.wait_event(lambda s: s.startswith("image_full_displayed") or s.startswith("decode_error"))
            ok = any(s.startswith("image_full_displayed") for _, s in run.events())
            check(ok, f"format {name} displayed ({label} at {ms:.1f} ms internal)")
            rc = run.close()
            check(rc == 0, f"format {name} clean exit {rc}")
        finally:
            if run.proc.poll() is None:
                run.proc.kill()

    # 4. Corrupt input
    run = Run(binary, TESTDATA / "corrupt.jpg", extra_args=["--cpu"])
    try:
        run.wait_window()
        title = run.wait_title(lambda t: "Unable to open" in t)
        run.wait_event(lambda s: s == "decode_error")
        check("Unable to open" in title, f"corrupt image shows non-modal error title (title={title!r})")
        check(any(s.startswith("decode_error") for _, s in run.events()), "corrupt image logs decode_error")
        rc = run.close()
        check(rc == 0, f"corrupt image clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 5. Simulated GPU init failure
    run = Run(binary, baseline, env_extra={"PHOTOVIEWER_FORCE_GPU_FAIL": "1"})
    try:
        run.wait_window()
        run.wait_event(lambda s: s.startswith("gpu_failed"))
        title = run.wait_title(lambda t: "(CPU)" in t)
        check("(CPU)" in title, f"simulated GPU failure stays on CPU fallback (title={title!r})")
        check(any(s.startswith("gpu_failed") for _, s in run.events()), "GPU failure logs gpu_failed")
        rc = run.close()
        check(rc == 0, f"GPU fallback clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 6. Directory argument opens first sorted image
    run = Run(binary, TESTDATA, extra_args=["--cpu"])
    try:
        run.wait_window()
        run.wait_event(lambda s: s.startswith("image_displayed") or s.startswith("decode_error"), timeout_s=10)
        first_name = sorted_files[0]
        check(first_name in get_title(run.hwnd), f"directory argument opens first sorted image {first_name}")
        rc = run.close()
        check(rc == 0, f"folder argument clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 7. Single instance
    first = Run(binary, baseline)
    second = None
    try:
        first.wait_window()
        first.wait_event(lambda s: s.startswith("image_full_displayed"))
        second = Run(binary, TESTDATA / "sample_orient6.jpg")
        try:
            rc2 = second.proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            rc2 = None
        check(rc2 == 0, f"second instance exits quickly with code 0 (rc={rc2})")
        check(find_window_for_pid(second.proc.pid) is None, "second instance creates no window")
        check(first.proc.poll() is None, "first instance remains running after second launches")
        rc1 = first.close()
        check(rc1 == 0, f"first instance clean exit {rc1}")
    finally:
        if second and second.proc.poll() is None:
            second.proc.kill()
        if first.proc.poll() is None:
            first.proc.kill()

    # 7b. Favorite persistence across restarts (own settings file override)
    fav_settings = TMP / f"fav_settings_{os.getpid()}_{time.time_ns()}.conf"
    run = Run(binary, baseline, extra_args=["--cpu"], env_extra={"PHOTOVIEWER_SETTINGS_PATH": str(fav_settings)})
    try:
        hwnd = run.wait_window()
        run.wait_event(lambda s: s.startswith("image_full_displayed"))
        before = len(run.events())
        run.key(ord("F"))  # F / Ctrl+F toggles favorite without a toolbar button
        run.wait_event(lambda s: s == "favorite_on", after_count=before)
        check(fav_settings.exists() and "favorite=" in fav_settings.read_text(encoding="utf-8", errors="replace"),
              "Favorite writes path to own settings file")
        rc = run.close()
        check(rc == 0, f"favorite-on run clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()
    run = Run(binary, baseline, extra_args=["--cpu"], env_extra={"PHOTOVIEWER_SETTINGS_PATH": str(fav_settings)})
    try:
        hwnd = run.wait_window()
        run.wait_event(lambda s: s == "favorite_restored=true")
        run.wait_event(lambda s: s.startswith("image_full_displayed"))
        check(any(s == "favorite_restored=true" for _, s in run.events()), "Favorite state restores after restart")
        # toggle it back off so the settings entry does not matter for later isolated runs
        before = len(run.events())
        run.key(ord("F"))
        run.wait_event(lambda s: s == "favorite_off", after_count=before)
        rc = run.close()
        check(rc == 0, f"favorite-off restart clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 7c. Cycles through all three transitions and runs a live non-crossfade slideshow
    run = Run(binary, baseline, extra_args=["--cpu"], env_extra={"PHOTOVIEWER_SLIDESHOW_MS": "800"})
    try:
        hwnd = run.wait_window()
        run.wait_event(lambda s: s.startswith("image_full_displayed"))
        before = len(run.events())
        run.key(ord("T"))
        run.wait_event(lambda s: s == "transition_kind=SlideLeft", after_count=before)
        before = len(run.events())
        run.key(ord("T"))
        run.wait_event(lambda s: s == "transition_kind=ZoomFade", after_count=before)
        before = len(run.events())
        run.key(ord("T"))
        run.wait_event(lambda s: s == "transition_kind=Crossfade", after_count=before)
        before = len(run.events())
        run.key(ord("T"))  # set SlideLeft for live non-crossfade slideshow
        run.wait_event(lambda s: s == "transition_kind=SlideLeft", after_count=before)
        before = len(run.events())
        run.key(VK_SPACE)
        t_start, _ = run.wait_event(lambda s: s.startswith("transition_start") and "kind=SlideLeft" in s, timeout_s=4.0, after_count=before)
        t_end, _ = run.wait_event(lambda s: s.startswith("transition_end") and "kind=SlideLeft" in s, timeout_s=4.0, after_count=before)
        check(250.0 <= (t_end - t_start) <= 900.0, f"live SlideLeft slideshow transition ran for {t_end - t_start:.1f} ms")
        run.key(VK_SPACE)
        time.sleep(0.15)
        rc = run.close()
        check(rc == 0, f"transition cycle run clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 7d. Live GPU render failure triggers CPU fallback mid-session
    run = Run(binary, baseline, env_extra={"PHOTOVIEWER_FORCE_RENDER_FAIL": "1"})
    try:
        hwnd = run.wait_window()
        run.wait_event(lambda s: s == "gpu_ready")
        run.wait_event(lambda s: s.startswith("gpu_render_error: simulated"))
        run.wait_event(lambda s: s == "fallback_to_cpu")
        title = run.wait_title(lambda t: "(CPU)" in t)
        run.wait_event(lambda s: s.startswith("image_full_displayed"))
        check("(CPU)" in title, f"live simulated GPU render failure switches app to CPU fallback (title={title!r})")
        check(any(s == "fallback_to_cpu" for _, s in run.events()), "live fallback_to_cpu logged")
        rc = run.close()
        check(rc == 0, f"live GPU fallback run clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 7e. Simulated multi-monitor layout (second monitor left of primary, cursor on it)
    # plus simulated hot-unplug via a layout file re-read on WM_DISPLAYCHANGE.
    layout = "mon=0,0,1920,1080;work=0,0,1920,1040|mon=-1280,0,0,1080;work=-1280,0,0,1040"
    hotplug_file = TMP / f"hotplug_layout_{os.getpid()}_{time.time_ns()}.txt"
    hotplug_file.write_text(layout, encoding="utf-8")
    run = Run(binary, baseline, extra_args=["--cpu"], env_extra={
        "PHOTOVIEWER_TEST_MONITOR_LAYOUT": layout,
        "PHOTOVIEWER_TEST_CURSOR": "-100,100",
        "PHOTOVIEWER_TEST_HOTPLUG_LAYOUT_FILE": str(hotplug_file),
    })
    try:
        hwnd = run.wait_window()
        run.wait_event(lambda s: s.startswith("image_full_displayed"))
        r0 = get_rect(hwnd)
        check(r0 == (-1280, 0, 0, 1040), f"multi-monitor simulation selects monitor under cursor work area (rect={r0})")
        run.key(VK_F11)
        time.sleep(0.25)
        r1 = get_rect(hwnd)
        check(r1 == (-1088, 156, -192, 884), f"windowed mode centers on simulated second monitor (rect={r1})")
        style, exstyle = window_styles(hwnd)
        check((style & WS_OVERLAPPEDWINDOW) == WS_OVERLAPPEDWINDOW
              and (exstyle & (WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP)) == 0,
              f"CPU windowed mode uses a clean native frame (style={hex(style)}, exstyle={hex(exstyle)})")
        run.key(VK_F11)
        time.sleep(0.25)
        check(get_rect(hwnd) == (-1280, 0, 0, 1040), "fullscreen returns to simulated second-monitor work area")
        # Simulate unplugging the left monitor: WM_DISPLAYCHANGE re-reads the layout
        # file, finds the window's monitor gone, and moves it to the remaining primary.
        before = len(run.events())
        hotplug_file.write_text("mon=0,0,1920,1080;work=0,0,1920,1040", encoding="utf-8")
        user32.PostMessageW(hwnd, 0x007E, 0, 0)  # WM_DISPLAYCHANGE
        run.wait_event(lambda s: s.startswith("display_layout_changed"), after_count=before)
        run.wait_event(lambda s: s == "display_changed", after_count=before)
        time.sleep(0.25)
        r_unplug = get_rect(hwnd)
        check(r_unplug == (0, 0, 1920, 1040),
              f"simulated monitor hot-unplug moves fullscreen window to primary work area (rect={r_unplug})")
        check(run.proc.poll() is None, "viewer remains alive after simulated display hot-unplug")
        rc = run.close()
        check(rc == 0, f"simulated multi-monitor run clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 8. Drag-and-drop (real WM_DROPFILES using GlobalAlloc'd DROPFILES)
    run = Run(binary, baseline, extra_args=["--cpu"])
    try:
        hwnd = run.wait_window()
        run.wait_event(lambda s: s.startswith("image_full_displayed"))
        dropped = TESTDATA / "sample_rgba.png"
        hdrop = make_drop_handle(dropped)
        before = len(run.events())
        user32.PostMessageW(hwnd, WM_DROPFILES, hdrop, 0)
        title = run.wait_title(lambda t: t.startswith("sample_rgba.png - mirsani foto"), timeout_s=5)
        check("sample_rgba.png" in title, f"WM_DROPFILES switches to dropped image (title={title!r})")
        run.wait_event(lambda s: s.startswith("image_full_displayed"), after_count=before)
        check(True, "dropped image decoded and displayed")
        rc = run.close()
        check(rc == 0, f"drag-drop run clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 9. Open dialog code path via startup hook, then cancel the real dialog
    run = Run(binary, baseline, extra_args=["--cpu"], env_extra={"PHOTOVIEWER_OPEN_DIALOG_ON_START": "1"})
    try:
        hwnd = run.wait_window()
        run.wait_event(lambda s: s == "open_dialog_requested", timeout_s=4)
        dialog = None
        deadline = time.time() + 4.0
        while time.time() < deadline:
            dialog = find_dialog_for_pid(run.proc.pid)
            if dialog:
                break
            time.sleep(0.03)
        check(dialog is not None, f"open-file dialog is created (hwnd={dialog})")
        if dialog:
            user32.PostMessageW(dialog, WM_CLOSE, 0, 0)
            time.sleep(0.4)
            check(find_dialog_for_pid(run.proc.pid) is None, "open dialog closes/cancels cleanly")
        check(run.proc.poll() is None, "viewer remains responsive after cancelling open dialog")
        check("sample_baseline.jpg" in get_title(hwnd), "viewer title unchanged after cancelling open dialog")
        rc = run.close()
        check(rc == 0, f"open-dialog run clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 9b. Decoder isolation: fault-injected hard abort (simulating third-party
    # allocator OOM) kills only the child worker; UI stays alive, surfaces an error
    # for that image, and later images decode normally in fresh child workers.
    marker = TMP / f"decoder_abort_marker_{os.getpid()}_{time.time_ns()}.txt"
    marker.write_text("armed", encoding="utf-8")
    run = Run(binary, TESTDATA / "sample_rgba.png", extra_args=["--cpu"], env_extra={
        "PHOTOVIEWER_DECODER_ABORT_KIND": "full",
        "PHOTOVIEWER_DECODER_ABORT_MARKER": str(marker),
    })
    try:
        hwnd = run.wait_window()
        run.wait_event(lambda s: s == "decode_error", timeout_s=8)
        title = run.wait_title(lambda t: "Unable to open" in t)
        check(not marker.exists(), "fault-injected decoder abort ran and was consumed in child worker")
        check(run.proc.poll() is None, "viewer UI survives decoder child process abort")
        check("Unable to open sample_rgba.png" in title, f"aborted full decode surfaces non-modal error ({title!r})")
        before = len(run.events())
        run.key(VK_RIGHT)
        title2 = run.wait_title(lambda t: t.startswith("big_12mp.jpg - mirsani foto"), timeout_s=10)
        run.wait_event(lambda s: s.startswith("image_full_displayed"), timeout_s=10, after_count=before)
        check("big_12mp.jpg" in title2, f"subsequent image decodes normally in fresh worker ({title2!r})")
        check(run.proc.poll() is None, "viewer still alive after recovery decode")
        rc = run.close()
        check(rc == 0, f"decoder full-abort isolation run clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 9c. Preview worker abort is isolated too: full decode still displays the image.
    marker2 = TMP / f"decoder_preview_abort_marker_{os.getpid()}_{time.time_ns()}.txt"
    marker2.write_text("armed", encoding="utf-8")
    run = Run(binary, baseline, extra_args=["--cpu"], env_extra={
        "PHOTOVIEWER_DECODER_ABORT_KIND": "preview",
        "PHOTOVIEWER_DECODER_ABORT_MARKER": str(marker2),
    })
    try:
        hwnd = run.wait_window()
        run.wait_event(lambda s: s.startswith("image_full_displayed"), timeout_s=10)
        check(not marker2.exists(), "fault-injected preview worker abort ran in child process")
        check(run.proc.poll() is None, "viewer survives preview worker abort and displays full image")
        rc = run.close()
        check(rc == 0, f"decoder preview-abort isolation run clean exit {rc}")
    finally:
        if run.proc.poll() is None:
            run.proc.kill()

    # 10. Preview-first timing on noisy 12 MP JPEG (GPU and CPU)
    noisy = TESTDATA / "big_noisy_12mp.jpg"
    for mode, extra in [("GPU", []), ("CPU", ["--cpu"])]:
        r = Run(binary, noisy, extra_args=extra)
        try:
            r.wait_window()
            r.wait_event(lambda s: s.startswith("image_displayed"), timeout_s=15)
            r.wait_event(lambda s: s.startswith("image_full_displayed"), timeout_s=15)
            ev = r.events()
            t_req = next((m for m, l in ev if l == "decode_requested"), None)
            t_prev = next((m for m, l in ev if l.startswith("preview_displayed")), None)
            t_full = next((m for m, l in ev if l.startswith("image_full_displayed")), None)
            ok = t_prev is not None and t_full is not None and t_prev <= t_full and t_full - (t_req or 0) < 3000
            check(ok,
                  f"noisy 12MP preview-first ({mode}): preview {t_prev and round(t_prev,1)} ms, full {t_full and round(t_full,1)} ms (request {t_req and round(t_req,1)})")
            rc = r.close()
            check(rc == 0, f"noisy 12MP {mode} clean exit {rc}")
        finally:
            if r.proc.poll() is None:
                r.proc.kill()

    # 11. Warm startup timings (fullscreen layered GPU default vs CPU flag)
    for mode, extra in [("GPU", []), ("CPU", ["--cpu"])]:
        samples = []
        for i in range(4):
            r = Run(binary, baseline, extra_args=extra)
            try:
                r.wait_window()
                r.wait_event(lambda s: s in ("gpu_ready", "gpu_failed", "gpu_disabled_by_flag"))
                r.wait_title(lambda t: "GPU" in t or "CPU" in t)
                r.wait_event(lambda s: s.startswith("image_displayed"), timeout_s=8)
                ev = r.events()
                t_first = next((m for m, l in ev if l == "first_paint"), None)
                t_ready = next((m for m, l in ev if l == "gpu_ready"), None)
                t_img = next((m for m, l in ev if l.startswith("image_displayed")), None)
                t_full = next((m for m, l in ev if l.startswith("image_full_displayed")), None)
                if i > 0:
                    samples.append({
                        "idle_ms": round(r.t_idle_ms or -1, 1),
                        "window_ms": round(r.t_window_ms or -1, 1),
                        "first_paint_ms": round(t_first, 1) if t_first is not None else None,
                        "gpu_ready_ms": round(t_ready, 1) if t_ready is not None else None,
                        "image_displayed_ms": round(t_img, 1) if t_img is not None else None,
                        "image_full_ms": round(t_full, 1) if t_full is not None else None,
                    })
                rc = r.close()
                if rc != 0:
                    check(False, f"{mode} timing run exit {rc}")
            finally:
                if r.proc.poll() is None:
                    r.proc.kill()
            time.sleep(0.25)
        print(f"{mode} warm startup samples:", json.dumps(samples))
        if samples:
            idle_med = sorted(s["idle_ms"] for s in samples)[len(samples) // 2]
            img_med = sorted(s["image_displayed_ms"] for s in samples if s["image_displayed_ms"] is not None)[len(samples) // 2]
            check(idle_med < 300, f"{mode} warm window+idle median {idle_med} ms < 300 ms")
            check(img_med < 500, f"{mode} image displayed internal median {img_med} ms < 500 ms")
        (TMP / f"timing_{mode}.json").write_text(json.dumps(samples, indent=2), encoding="utf-8")

    passed = sum(1 for ok, _ in results if ok)
    failed = len(results) - passed
    print(f"\nSUMMARY: {passed} passed, {failed} failed")
    summary = {"passed": passed, "failed": failed, "results": [{"ok": ok, "msg": m} for ok, m in results]}
    (TMP / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
