# Development notes (`mirsani foto`)

Maintained for contributors and agents. User-facing documentation lives in [../README.md](../README.md).

## UI and behavior

- **Borderless fullscreen layered overlay** by default on the monitor under the cursor
  (monitor work area, per-monitor DPI aware) with a **dark dim backdrop** (premultiplied black
  at 59% alpha, alpha 150/255) over the desktop, so the desktop stays visible but dimmed like
  the reference viewer; the CPU first frame already dims the screen before the photo springs
  in. `--windowed` starts centered windowed; `F11` toggles. The dim backdrop is interactive
  (`WM_NCHITTEST` → `HTCLIENT` across the window): clicking the dim area outside the image
  while fullscreen leaves fullscreen into the centered windowed layout (`F11` returns).
  Windowed mode uses the platform-native `WS_OVERLAPPEDWINDOW` frame (caption with clean
  `<image> - mirsani foto` title, minimize/maximize/resize/close, native non-client hit
  testing) with an opaque black client area and the photo fitted edge-to-edge; overlay
  caption/toolbar/filmstrip/custom close are fullscreen-only. CPU/layered fullscreen HWNDs
  carrying `WS_EX_NOREDIRECTIONBITMAP` are recreated as a clean GDI-capable windowed HWND
  in place on transition (that extended style cannot be removed); DirectComposition keeps
  the same HWND and composites under the native frame.
- **Centered fit image** with fullscreen safe area reserving top margin and bottom caption/filmstrip/
  toolbar slots; windowed mode fits to the full client area.
- **Top-right close button**: a 44 px iOS 18 monochrome glass circle with a white X at the
  top-right corner (18 px margin) with hover/press states; clicking it closes the viewer
  cleanly (Esc and the context-menu Exit still work too). Fullscreen-only; windowed uses the
  native caption X.
- **Spring image-open animation**: when an image first appears (startup, Open/drag-drop,
  navigation, cache hit), it unfolds with a 480 ms iOS-style spring: scale from 86% to 100%
  with a soft ~1.7% underdamped overshoot, a 12 px upward glide that settles with a tiny
  counter-bounce, and an ease-out cubic opacity fade over the first ~216 ms. Preview→full
  replacement continues the same spring without restarting it; slideshow transitions keep
  their own motion. Timer-driven at 16 ms with `open_anim_start` / `open_anim_end frames=N`.
- **Smooth caption** `"Welcome to mirsani foto"` with the 20 px shutter logo mark beside the
  text, and smooth `1:1` label rendered at runtime with OS GDI system fonts (Segoe UI/Arial,
  grayscale antialiasing; no TTF parsing/bundled fonts) and cached masks; built-in 5×7 bitmap
  fallback if GDI fails. The logo is decoded from embedded `assets/logo_20.png`.
- **Branded window & executable**: window title uses `mirsani foto` alongside the image name
  and backend in fullscreen; the native windowed caption omits the backend suffix; the
  overlay/taskbar window icons and `.exe` icon/version metadata are the
  compiled shutter logo resource (`build.rs` + `assets/mirsani_foto.rc`).
- **Bottom toolbar (iOS 18 monochrome style)**: a compact translucent neutral glass
  capsule with exactly **four** equal circular buttons, left to right: `1:1`, rotate left
  (CCW), play/pause, rotate right (CW). All glyphs are white monochrome on dark translucent
  circles (press/hover lighten/darken neutrally; active slideshow inverts the play circle to
  light with a dark pause glyph). Zoom in/out, Favorite, and the overflow menu buttons are
  intentionally not shown; zoom stays on wheel / `+` / `-`, favorite on `F`/Ctrl+`F`, and the
  context menu on right-click. No Edit/Upload buttons.
- **Hover filmstrip** above toolbar: up to 8 neighbor thumbnails, selected highlight, dark
  placeholders while loading/unavailable; hides when pointer leaves bottom region.
- **Slideshow**: auto-advance (default 3.5 s, `PHOTOVIEWER_SLIDESHOW_MS` test override) with
  three own transitions cycled via `T` or menu: **Crossfade**, **SlideLeft**, **ZoomFade**
  (~420 ms smoothstep).
- **Favorite persists** in the viewer's own settings file (case-insensitive path identity).
- **Right-click context menu**: Open…, Fullscreen/Windowed, Cycle Transition, Exit (the old
  toolbar dropdown button is removed).
- **Drag-and-drop** (`WM_DROPFILES`), **Ctrl+O** native open dialog, directory argument opens
  first sorted image, **single-instance mutex** fast exit.
- Own settings at `%LOCALAPPDATA%\MirsaniFoto\settings.conf` (or
  `PHOTOVIEWER_SETTINGS_PATH` for tests); no original registry/config formats reused.

## Engine features

- **GPU by default (DirectComposition primary), CPU fallback**: CPU paints the first frame
  (dimmed translucent desktop + caption/toolbar/close) immediately, then D3D11 takes over. The primary GPU
  presentation is a **DirectComposition** DXGI composition swapchain (premultiplied BGRA
  `FLIP_SEQUENTIAL` alpha, `WS_EX_NOREDIRECTIONBITMAP`; the layered flag is hidden/revealed
  across the style switch so DWM keeps compositing transparent pixels over the desktop).
  DirectComposition recomposes the whole frame each Present; standard windowed frames use
  the retained DIB presenter via GDI BitBlt when layered presentation is unavailable. If DComp is unavailable, GPU runs
  on the layered `UpdateLayeredWindowIndirect` fallback; device/init errors fall back to CPU.
  `--cpu`/`PHOTOVIEWER_BACKEND=cpu` forces CPU; `PHOTOVIEWER_FORCE_GPU_FAIL=1` simulates init
  failure; `PHOTOVIEWER_FORCE_RENDER_FAIL=1` simulates a live mid-session render failure and
  verifies CPU fallback.
- **Dirty-rect layered presentation (CPU + layered GPU fallback)**: `UpdateLayeredWindowIndirect`
  with `prcDirty`; UI-only changes (hover, pressed, favorite, slideshow active, filmstrip
  show/hide/thumbnail load) recomposite only the affected toolbar/filmstrip rect on CPU and the
  layered GPU fallback; image/view/transition changes use full-frame updates. The DirectComposition
  swapchain path ignores dirty rects and fully recomposes each presented frame.
- **Non-blocking layered GPU readback**: on the layered GPU fallback, render to an offscreen
  target, partial scissor/dirty update, copy to ring staging textures, `Map(DO_NOT_WAIT)` +
  `Flush`; returns `RenderOutcome::Pending` and main polls `poll_present()` on a 1 ms timer until
  `Presented` (no blocking GPU wait).
- **Asynchronous tile/mip upload + VRAM-aware caches**: missing visible tiles are copied into a
  bounded request queue (max 64 pending) and uploaded by a background worker owning a D3D11
  deferred context: texture creation, mip0 `UpdateSubresource` and `GenerateMips` are recorded
  into a command list, then executed on the immediate context by `poll_present()`. The render
  call draws a neutral placeholder and returns `Pending` without blocking; main re-renders once
  uploads settle (`upload_recompose`). Tiles use a 1-texel halo, trilinear **anisotropic (8×)**
  sampling, and `ByteLruCache` limits **128 MiB** image tiles / **32 MiB** overlays clamped to a
  fraction of `IDXGIAdapter3::QueryVideoMemoryInfo` local budget (image ≤ budget/4, overlay ≤
  budget/8, fallback to constants); oversized images (>4096) are tiled.
- **TDR / device-removal handling**: all D3D11/DXGI/DComposition failures are classified, with
  `DXGI_ERROR_DEVICE_REMOVED`/`RESET`/`HUNG` querying `ID3D11Device::GetDeviceRemovedReason()`
  and returning `GPU device removed/reset: ...`; main logs `gpu_render_error` and switches to CPU
  layered fallback (restoring the layered window style). Hidden smoke exercises simulated
  device-removal faults at render and poll; integration fault-injects the live fallback branch.
- **Panic-unwind + subprocess-isolated decoder workers**: release profile uses `panic="unwind"`;
  decoder/ICC calls are guarded with `catch_unwind`, and in production every decode job runs in a
  short-lived child process of the same executable (`--decode-worker`, framed `PVDW` protocol over
  stdout). A third-party decoder panic, hard abort, or allocator OOM terminates only the child;
  the UI receives a clean error (or skips a failed preview) and keeps running. Fault-injected
  `abort()` tests verify full-decode error UI + recovery on the next image and preview-worker
  abort fallback. Library unit tests fall back to in-process guarded decode because the test
  harness cannot serve as `--decode-worker`.
- **Fast preview first**: JPEGs >1024 px decode a reduced-IDCT preview (`zune-jpeg` `JpegScale`
  up to 1/8 + bilinear fallback) with EXIF orientation/ICC; preview is shown first, full
  resolution replaces pixels without resetting the view.
- **Decoders**: JPEG (baseline/progressive/grayscale, EXIF orientation), PNG, TIFF,
  WebP (lossy/lossless, alpha, EXIF orientation; animated files show the first frame),
  GIF (static and first animation frame, transparency), ICO (largest PNG/BMP entry),
  SVG (rasterized at intrinsic size via resvg/usvg, system text fonts, embedded data-URI
  images; external file references ignored),
  uncompressed 24/32-bit BMP → premultiplied BGRA8 with dimension/pixel guards.
- **ICC**: JPEG APP2 multi-chunk, PNG iCCP, TIFF tag 34675, WebP ICCP → `qcms` conversion to sRGB;
  sRGB-equivalent skip, invalid/unsupported fallback, alpha preserved.
- **Async 3-worker pipeline**: preview/full/thumbnail jobs, stale generation cancellation,
  each job decoded in an isolated child process as above; image LRU cache (160 MiB/4 entries),
  thumbnail cache for filmstrip.
- **Multi-monitor**: pure monitor selection/windowed geometry logic in `src/monitor.rs`
  (unit-tested); main enumerates monitors with `EnumDisplayMonitors`, selects monitor under
  cursor via nearest-monitor helper, and on `WM_DISPLAYCHANGE`/`WM_DPICHANGED` re-resolves the
  nearest monitor/work area and repositions the window (windowed mode recenters on the new work
  area). Test hooks `PHOTOVIEWER_TEST_MONITOR_LAYOUT` + `PHOTOVIEWER_TEST_CURSOR` verify
  second-monitor placement/windowed/fullscreen; `PHOTOVIEWER_TEST_HOTPLUG_LAYOUT_FILE` lets
  integration rewrite the simulated layout and post `WM_DISPLAYCHANGE` to verify a live
  hot-unplug moves the fullscreen window to the remaining monitor.
- **Smooth animated zoom**: zoom actions animate geometrically over **220 ms** with ease-out
  cubic easing (no overshoot): wheel notches accumulate on the target and keep the image point
  under the cursor anchored; Zoom In/Out, `1:1`, fit (`0`), and double-click all animate;
  dragging cancels the animation and continues from the current frame. Main drives it with a
  15 ms timer and emits `zoom_anim_start`/`zoom_anim_end frames=N` trace events.

## CLI

`mirsani_foto.exe [--cpu|--gpu] [--windowed] [image-or-folder]`.

## Installer & default photo viewer

Inno Setup 6 script: `installer\mirsani_foto.iss` (branded setup icon + wizard images).
Build after `cargo build --release`:

```powershell
& 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe' installer\mirsani_foto.iss
# -> dist\mirsani-foto-setup-0.2.0.exe
```

The per-user installer (`PrivilegesRequired=lowest`) installs `mirsani_foto.exe` under
`%LOCALAPPDATA%\Programs\MirsaniFoto`, adds Start Menu shortcuts **mirsani foto** and
**mirsani foto - set as default** (plus optional Desktop shortcut), and registers the viewer
for `.jpg .jpeg .png .tif .tiff .bmp .webp .gif .ico .svg` under `HKCU`:
`Software\MirsaniFoto\Capabilities` + `Software\RegisteredApplications` (Windows Default Apps
capabilities), `MirsaniFoto.Image` ProgID, `Software\Classes\Applications\mirsani_foto.exe`
(Open With / SupportedTypes), and per-extension `OpenWithProgids` values. It does not touch
the user's current default or protected Windows `UserChoice` hash.

On the Finish page, **Open Windows Default Apps settings to make mirsani foto the default
photo viewer** is checked by default; it opens
`ms-settings:defaultapps?registeredAppUser=mirsani%20foto`. Choose **mirsani foto** for the
image extensions there (Windows 10/11 requires this user confirmation and blocks silent
default-app hijacking). The same settings page is available later from the Start Menu
shortcut **mirsani foto - set as default**.

Silent install/uninstall (for testing or deployment):

```powershell
dist\mirsani-foto-setup-0.2.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
# uninstall via Settings > Apps or <install-dir>\unins000.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

## Build / test

```powershell
cargo test --release
cargo build --release
# GUI harnesses must run sequentially (single-instance mutex):
python tools/verify_integration.py --no-build
python tools/verify_visual.py
.\target\release\fuzz_decoder.exe --iters 500
```

Release profile: `opt-level=3`, `lto="fat"`, `codegen-units=1`, **`panic="unwind"`**,
`strip=true`; `#![windows_subsystem = "windows"]`; binary ~5.3 MB (fuzz bin ~4.8 MB).
`build.rs` compiles `assets/mirsani_foto.rc` with Windows SDK `rc.exe` (searched via `RC`,
`PATH`, then Windows Kits) to embed `assets/mirsani_foto.ico` and version metadata; if `rc.exe`
is unavailable the build continues without the embedded executable icon resource.

## Releases

The README install link must point at the asset of the current latest GitHub release in
`swcs-lab/mirsani-foto` (e.g. `v0.2.0` →
`https://github.com/swcs-lab/mirsani-foto/releases/download/v0.2.0/mirsani-foto-setup-0.2.0.exe`).
Update it when cutting a new release.

## Verification summary (see [../VERIFICATION.md](../VERIFICATION.md) and `evidence/`)

- `cargo test --release --lib`: **132 passed, 0 failed, 1 ignored** (dim backdrop + close button
  hit/render, spring image-open curve, WebP lossy/lossless/alpha/orientation/ICC decode,
  GIF static/alpha/animation first frame, ICO multi-entry/PNG/BMP/alpha, SVG shapes/alpha/
  viewBox/BOM/size guard,
  only-four-button iOS 18 monochrome toolbar geometry/styles/icons, smooth animated zoom, GDI smooth text,
  transitions, monitor logic, settings/favorites, dirty CPU/layered paths, async
  uploads/tiles/byte-LRU/VRAM clamp, TDR classification + simulated faults, DComp tests,
  catch-unwind release test, decode-worker protocol, ICC/preview/decoders).
- Hidden-window GPU smoke (`render::tests::hidden_window_gpu_smoke -- --ignored`):
  **passed** (DComp primary path + window-style transition/restore, layered dirty/async
  presentation, async tile upload hold/poll/recompose, mips/tiles + anisotropic sampling,
  crossfade opacity, render/poll device-removal fault injection → CPU fallback, layered-only
  GPU fallback).
- `tools/verify_integration.py`: **92 passed, 0 failed** (WebP/GIF/ICO/SVG formats display, native windowed frame + opaque non-layered surface + clean caption, CPU clean native frame, outside-image click leaves fullscreen + F11 restore,
  branded `mirsani foto` title +
  `WM_GETICON` small/big icon handles, spring open animation 20 frames, DComp presentation
  check, simulated monitor hot-unplug, decoder child-process abort isolation for full + preview
  workers, smooth zoom trace).
- `tools/verify_visual.py`: **75 passed, 0 failed** (dim backdrop color (5,73,41) over teal
  desktop, top-right close button visible + real OS click closes cleanly, real OS click
  outside image leaves fullscreen to centered native-framed windowed mode (caption offset,
  opaque black client, photo filling client), F11 returns; spring open live samples
  `998 → 1044 → 1094 → 1132 → 1152 → 1146 → 1142 → 1136` px width over 17 frames; toolbar
  clicks; shutter logo + caption; real DComp; real OS wheel/drag/1:1 clicks).
- Decoder fuzz: **113,680 mutation cases + 6,702 preview cases across campaigns, 0 aborts**
  (`evidence/fuzz_campaign.md`, `evidence/fuzz_campaign_post_fix.md`; latest re-run under
  panic-unwind = 21,080 + 1,254 preview, plus `abort()` isolation tests in integration).
- Warm startup medians (this host, latest integration run): **GPU ~97.9 ms idle / ~7.8 ms
  first paint / ~79.3 ms GPU ready / ~181.1 ms image shown**; **CPU ~40.6 ms idle / ~7.5 ms
  first paint / ~70.3 ms image shown**. Original reference warm window+idle ~124–127 ms.
- Noisy 12 MP preview-first (latest runs): preview shown ~165–238 ms, full ~273–335 ms;
  EXIF upright and ICC 128→188 verified visually.
- Inno Setup installer built (`dist\mirsani-foto-setup-0.2.0.exe`, ~3.58 MB, app version 0.2.0). The
  per-user registry/Start Menu behavior is the same installer flow tested for 0.1.3:
  installs the app, writes HKCU Default Apps capabilities +
  ProgID + `Applications\mirsani_foto.exe` + `OpenWithProgids` + Start Menu shortcuts, and
  removes only its own registry values on uninstall while preserving other apps' entries
  (`evidence/installer_test.md`).

## Remaining limits / risks

- DirectComposition is verified live on this host (including dimmed desktop show-through
  in screenshots), but it recomposes the whole frame on every Present; dirty-rect optimization
  remains only on the CPU/layered GPU fallback paths. If DComp creation fails, GPU stays on the
  layered fallback automatically.
- Tile/mip GPU upload is asynchronous/off-thread, but tile row packing into the upload request
  is a CPU copy on the render thread, and a placeholder tile can be visible for one or more
  refresh cycles on cache miss before the automatic recompose. Decoders still produce full
  in-memory `ImageBuffer`s (no file-streamed tiling). VRAM budgeting is a heuristic fraction of
  the reported local budget; oversized overlay caches fall back to re-rendering, and anisotropy
  is fixed at 8× with a 1-texel mip halo (very heavy minification across internal tile edges can
  still show a slight seam).
- Decoder OOM/abort/panic is isolated in a child process, but one child is spawned per decode
  job (~20 ms spawn cost on this host; included in the warm timings above). Normal exits close
  the job queue and join in-flight workers (bounded 1.5 s wait) so their decoder children are
  reaped before process exit; an abrupt external kill of the parent can still leave a child
  running briefly.
- Physical multi-monitor hot-plug and real hardware TDR/device-removal cannot be physically
  induced on this single-monitor host: monitor selection/hot-plug logic is unit-tested plus
  app-level simulated layout and simulated hot-unplug; TDR classification and CPU fallback are
  verified with hidden-smoke device-removal fault injection and live
  `PHOTOVIEWER_FORCE_RENDER_FAIL=1` fault injection.
- Caption/text uses OS GDI face (`Segoe UI`/Arial fallback); exact font rendering varies by
  installed OS fonts, bitmap fallback is crisp 5×7; the caption shutter mark is a 20 px
  raster decodable from embedded PNG (source SVG retained in `assets/`); only three
  transitions; favorite state persists per path; no per-tile filmstrip hover.
