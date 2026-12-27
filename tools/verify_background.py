#!/usr/bin/env python3
"""Solid-colour background window used by verify_visual.py to prove layered transparency."""
import ctypes
from ctypes import wintypes
import sys

user32 = ctypes.windll.user32
gdi32 = ctypes.windll.gdi32

user32.DefWindowProcW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
user32.DefWindowProcW.restype = ctypes.c_ssize_t
user32.CreateWindowExW.argtypes = [wintypes.DWORD, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.DWORD,
                                   ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int,
                                   wintypes.HWND, wintypes.HMENU, wintypes.HINSTANCE, wintypes.LPVOID]
user32.CreateWindowExW.restype = wintypes.HWND
user32.RegisterClassW.argtypes = [ctypes.c_void_p]
user32.ShowWindow.argtypes = [wintypes.HWND, ctypes.c_int]
user32.GetMessageW.argtypes = [ctypes.c_void_p, wintypes.HWND, wintypes.UINT, wintypes.UINT]
user32.GetMessageW.restype = ctypes.c_int
user32.TranslateMessage.argtypes = [ctypes.c_void_p]
user32.DispatchMessageW.argtypes = [ctypes.c_void_p]
user32.DispatchMessageW.restype = ctypes.c_ssize_t
user32.FillRect.argtypes = [wintypes.HDC, ctypes.POINTER(wintypes.RECT), wintypes.HBRUSH]
user32.BeginPaint.argtypes = [wintypes.HWND, ctypes.c_void_p]
user32.BeginPaint.restype = wintypes.HDC
user32.EndPaint.argtypes = [wintypes.HWND, ctypes.c_void_p]
user32.GetClientRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
user32.PostQuitMessage.argtypes = [ctypes.c_int]
gdi32.CreateSolidBrush.argtypes = [wintypes.DWORD]
gdi32.CreateSolidBrush.restype = wintypes.HBRUSH

COLOR = (13, 177, 99)  # teal-green, distinct from viewer/test image colours
W, H = 1920, 1046

WNDPROC = ctypes.WINFUNCTYPE(ctypes.c_ssize_t, wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM)
BRUSH = None

def wndproc(hwnd, msg, wparam, lparam):
    if msg == 0x000F:  # WM_PAINT
        ps = (ctypes.c_byte * 72)()
        hdc = user32.BeginPaint(hwnd, ps)
        rc = wintypes.RECT()
        user32.GetClientRect(hwnd, ctypes.byref(rc))
        user32.FillRect(hdc, ctypes.byref(rc), BRUSH)
        user32.EndPaint(hwnd, ps)
        return 0
    if msg == 0x0010:  # WM_CLOSE
        user32.DestroyWindow(hwnd) if hasattr(user32, 'DestroyWindow') else None
        return 0
    if msg == 0x0002:  # WM_DESTROY
        user32.PostQuitMessage(0)
        return 0
    return user32.DefWindowProcW(hwnd, msg, wparam, lparam)

class WNDCLASSW(ctypes.Structure):
    _fields_ = [("style", wintypes.UINT), ("lpfnWndProc", WNDPROC), ("cbClsExtra", ctypes.c_int),
                ("cbWndExtra", ctypes.c_int), ("hInstance", wintypes.HINSTANCE), ("hIcon", wintypes.HICON),
                ("hCursor", wintypes.HANDLE), ("hbrBackground", wintypes.HBRUSH),
                ("lpszMenuName", wintypes.LPCWSTR), ("lpszClassName", wintypes.LPCWSTR)]

def main():
    global BRUSH
    try:
        user32.SetProcessDpiAwarenessContext.argtypes = [ctypes.c_void_p]
        user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
    except Exception:
        pass
    BRUSH = gdi32.CreateSolidBrush(COLOR[0] | (COLOR[1] << 8) | (COLOR[2] << 16))
    wc = WNDCLASSW()
    wc.style = 0
    wc.lpfnWndProc = WNDPROC(wndproc)
    wc.hInstance = ctypes.windll.kernel32.GetModuleHandleW(None)
    wc.hbrBackground = BRUSH
    wc.lpszClassName = "MirsaniVerifyBackground"
    user32.RegisterClassW(ctypes.byref(wc))
    hwnd = user32.CreateWindowExW(0, "MirsaniVerifyBackground", "MirsaniVerifyBackground",
                                  0x80000000, 0, 0, W, H, None, None, wc.hInstance, None)
    if not hwnd:
        print("BG_CREATE_FAILED", flush=True)
        return 1
    user32.ShowWindow(hwnd, 5)  # SW_SHOW
    print("READY", flush=True)
    msg = (ctypes.c_byte * 128)()
    while user32.GetMessageW(msg, None, 0, 0) > 0:
        user32.TranslateMessage(msg)
        user32.DispatchMessageW(msg)
    return 0

if __name__ == "__main__":
    sys.exit(main())
