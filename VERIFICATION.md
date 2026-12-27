# mirsani foto — verification report (limit-completion + branding loop)

Date: 2026-12-27
Workspace: `D:\Documents\Projects\picasa\mirsani-foto`

## 1. Branding & source compliance

- Product identity: **mirsani foto** everywhere visible — window title
  `<file> - mirsani foto (GPU/CPU)`, error title `Unable to open <file> - mirsani foto (...)`,
  caption `Welcome to mirsani foto`, window class `MirsaniFotoWindow`, single-instance mutex
  `Local\MirsaniFotoMutex_v1`, settings directory `%LOCALAPPDATA%\MirsaniFoto`, crate/binary
  `mirsani_foto` / `mirsani_foto.exe`, worker thread name `mirsani-tile-upload`.
- Logo: the supplied six-blade shutter SVG is stored as `assets/mirsani_foto_logo.svg`
  (geometry/colours unchanged, branded title), rasterized to `assets/logo_20.png` (caption
  mark), `assets/logo_256.png` (docs), and multi-size `assets/mirsani_foto.ico`
  (16/24/32/48/64/128/256). `build.rs` compiles `assets/mirsani_foto.rc` with Windows `rc.exe`
  to embed the icon group + version metadata (`ProductName = mirsani foto`,
  `OriginalFilename = mirsani_foto.exe`) in the viewer executable; main loads the icon group
  and sets `ICON_BIG`/`ICON_SMALL` (`WM_SETICON`) on the overlay window, and the caption
  composites the embedded 20 px PNG with a soft shadow beside the text.
- No reverse-engineering artifacts or original binary are used by the implementation.
- Source/shaders/Cargo.toml scan: no legacy project-name or reference-brand strings.
- Edit/Upload actions are omitted. Icons are procedural in `src/ui.rs` plus the branded
  shutter mark. Text uses OS GDI fonts loaded at runtime (`Segoe UI`/Arial fallback) — no font
  files bundled/copied; built-in 5×7 bitmap fallback remains.
- `fontdue` removed from Cargo.toml after switching to GDI. Fixtures/testdata are synthetic.

## 2. Build / test results

Toolchain: `rustc 1.99.1`, `cargo 1.99.1`, `stable-x86_64-pc-windows-msvc`.
Release profile: `opt-level=3`, `lto="fat"`, `codegen-units=1`, **`panic="unwind"`**, `strip=true`.

| Check | Command | Result |
| --- | --- | --- |
| Library tests | `cargo test --release --lib` | **126 passed, 0 failed, 1 ignored** |
| Hidden GPU smoke | `cargo test --release --lib hidden_window_gpu_smoke -- --ignored --nocapture` | **1 passed** (~0.21 s) |
| Release build | `cargo build --release` | OK, viewer ~1.90 MB, fuzz bin ~1.37 MB |
| Inno installer | `ISCC.exe installer\mirsani_foto.iss` | OK, `dist\mirsani-foto-setup-0.1.3.exe` (~2.46 MB) |
| Live integration | `python tools/verify_integration.py --no-build` | **80 passed, 0 failed** |
| Live visual/interaction | `python tools/verify_visual.py` | **71 passed, 0 failed** |
| Latest fuzz re-run | `fuzz_decoder.exe` seeds (see below) | **21,080 cases + 1,254 preview cases, 0 aborts** |
| Earlier broad fuzz | subagent campaign (`evidence/fuzz_campaign.md`) | 92,600 cases + 5,448 previews, 0 aborts |
| Combined fuzz evidence | both reports | **113,680 mutation cases, 6,702 previews, 0 aborts** |

Run GUI harnesses sequentially (single-instance mutex). Tests isolate settings via
`PHOTOVIEWER_SETTINGS_PATH`; visual harness uses the teal known background window behind the
viewer to prove transparent desktop show-through on both DirectComposition and CPU/layered paths.

## 3. What was implemented/fixed in this loop (and how it was verified)

### 3.1 Smooth animated zoom (replaces flat instant snapping)

- `ViewerState` (`src/viewer.rs`) now drives a fixed **220 ms** eased zoom/pan animation:
  geometric scale interpolation `start * (target/start)^e` with ease-out cubic
  `e = 1 - (1 - t)^3` (strictly monotonic, no overshoot, exact endpoints, clamped bounds).
  Wheel notches accumulate on the animation target; `Some(anchor)` keeps the image point under
  the cursor fixed at every tick; `1:1` (keyboard, toolbar, menu, double-click), fit, `+`/`-`,
  and mouse wheel all animate; dragging or direct view changes cancel the animation from the
  current frame.
- Main (`src/main.rs`) runs the animation on a 15 ms timer (`TIMER_ZOOM`), feeds measured frame
  deltas to `advance_zoom_animation`, redraws each tick, and traces `zoom_anim_start` /
  `zoom_anim_end frames=N`; animations are stopped/cancelled on navigation, resize, drag, and
  fallback.
- **Verified:**
  - `viewer::` unit tests: 23 passed (endpoints/curve/monotonicity, clamped bounds, anchored
    invariance across ticks/anchors/safe area, accumulating notches, fit/actual-size targets,
    cancellation semantics, invalid inputs).
  - Visual harness: toolbar 1:1 animation ran 14 frames; real OS mouse wheel over an
    off-center image point captured live screen widths mid-animation
    `1136 → 1305 (109 ms) → 1380 (142 ms) → 1406 (176 ms) → 1417 (275 ms) → 1420` over
    `zoom_anim_end frames=12` (latest run; earlier runs 14–15 frames with the same curve),
    proving smooth eased on-screen scaling rather than a jump. Final `1.25×` width `1420`
    matches baseline `1136`.

### 3.2 DirectComposition primary GPU path + transparent presentation

- `src/render/gpu_dcomp.rs`: `CreateSwapChainForComposition` (premultiplied B8G8R8A8 UNORM,
  `FLIP_SEQUENTIAL`, 2 buffers) + `DCompositionCreateDevice` → `CreateTargetForHwnd(true)` →
  `CreateVisual` → `SetContent(swapchain)` → `SetRoot` → `Commit`; full-frame clear/draw into
  the swapchain backbuffer and `Present(0, 0)`, with `ResizeBuffers` handling and complete
  device-removal error classification.
- Window integration: main now creates the overlay with
  `WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP`. CPU first paint still uses
  `UpdateLayeredWindowIndirect` on that layered window. When D3D11 initializes, DComp removes
  `WS_EX_LAYERED`; **root-cause finding from live screenshots**: changing the style of a
  visible layered window leaves DWM compositing the DComp window opaque (transparent pixels
  black), so `WindowStyleBackup` now hides the window across the style change and shows it
  again once the DComp visual has committed a transparent frame. Restoring on fallback/drop
  re-adds the layered style under the same hide/show protection.
- If DComp cannot be created, the GPU stays on the existing layered offscreen/readback path;
  if D3D11 device/shader/worker init fails, main falls back to CPU. `Renderer::uses_direct_composition()`
  reports the active path (`presentation_path=dcomp|layered` trace).
- **Verified:**
  - Hidden smoke: DComp primary path active, style flags asserted (`WS_EX_NOREDIRECTIONBITMAP`
    set, `WS_EX_LAYERED` cleared), render/resize/zero/restore, previous/opacity/overlay/tiled
    image frames, render and poll fault injection → CPU layered fallback with original style
    restored, layered-only GPU fallback window. Test passed.
  - Integration: `presentation_path=dcomp` logged on default GPU startup; clean exit.
  - Visual (real DWM desktop): GPU run presents via DirectComposition AND screenshots over the
    teal background window show transparent background pixels `(13,177,99)` at
    `(0,0,0,150)` dim backdrop over the teal desktop => `(5,73,41)` at `(10,10)`, `(1910,120)`,
    `(960,8)`, with fit image bbox `1136×852` (4:3), quadrants/colors, caption/logo/close
    button/toolbar/filmstrip/hover/zoom/rotate all verified. CPU run uses the same dimmed
    layered backdrop; GPU vs CPU baseline mean diff 0.00.

### 3.3 Asynchronous/non-blocking tile + mip upload and VRAM-aware caches

- `src/render/gpu_upload.rs`: on cache miss, `render` copies visible tile rows into a bounded
  `UploadRequest` (max 64 pending), queues it to a background worker owning a D3D11 deferred
  context, draws a neutral placeholder SRV, and returns `RenderOutcome::Pending` without
  waiting. The worker creates each tile texture (mip levels, `GENERATE_MIPS`), records mip0
  `UpdateSubresource` + `GenerateMips` in a deferred command list, and returns
  texture/SRV/command list. `poll_present()` drains completed results,
  `ExecuteCommandList(..., true)` on the immediate context, and publishes to the byte-bounded
  LRU cache; canceled/stale keys are dropped safely; worker death is surfaced as an error.
- Main re-renders once after uploads settle: `Renderer::needs_upload_recompose()` is true when
  pending uploads or placeholder tiles were drawn; on `Pending → Presented` main emits
  `upload_recompose` and calls `redraw()` to replace placeholders with published tiles.
- VRAM budget: GPU creation queries `IDXGIAdapter3::QueryVideoMemoryInfo(0, LOCAL, ...)` and
  clamps `ByteLruCache` budgets via `clamp_cache_budgets`: image ≤ `min(128 MiB, budget/4)`,
  overlay ≤ `min(32 MiB, budget/8)`, falling back to 128 MiB/32 MiB when unavailable.
- Sampling now uses `D3D11_FILTER_ANISOTROPIC` with `MaxAnisotropy = 8` and trilinear mip
  blending (clamp addressing, `MipLODBias=0`).
- **Verified:** `render::` 39 passed + hidden smoke: held-upload test proves
  `render` returns Pending without blocking, `poll_present` stays Pending while held, publishes
  after release, re-render shows uploaded pixels and zero pending uploads; large 4200×400 tiled
  image settles across polls; VRAM budget clamp unit tests; anisotropic sampler desc asserted and
  a heavily minified red/blue alternating pattern averages to purple (mips/anisotropy active,
  not base-mip saturated). Integration noisy 12 MP GPU preview/full displays correctly with
  async tile path and clean exit.

### 3.4 TDR / device-removal classification + fault injection

- `src/render/gpu_error.rs`: all D3D11/DXGI/DComp failures route through
  `classify_gpu_error`/`classify_gpu_hr`; `DXGI_ERROR_DEVICE_REMOVED`, `DEVICE_RESET`,
  `DEVICE_HUNG`, `DRIVER_INTERNAL_ERROR` return `"GPU device removed/reset: ..."` including
  `ID3D11Device::GetDeviceRemovedReason()`; worker errors carry HRESULT/detail to the main
  thread where the device reason is queried.
- Hidden smoke fault injection (`debug_set_gpu_fault(1)` at render, `(2)` at poll_present):
  returns classified device-removed error, then main-style `fallback_to_cpu` restores window
  style and renders via CPU layered path; both modes pass. Live integration
  `PHOTOVIEWER_FORCE_RENDER_FAIL=1` exercises the same error → CPU fallback branch mid-session
  (logs `gpu_render_error: simulated`, `fallback_to_cpu`, title switches to `(CPU)`, image
  displays, clean exit).

### 3.5 Decoder OOM/abort isolation via child processes

- `src/decode_worker.rs`: production decode jobs run in a short-lived child process of the
  same executable (`--decode-worker --decode-kind ... --decode-path ...`, dispatched at the
  very start of `main()` before the single-instance mutex). Framed binary protocol magic
  `PVDW` v1 carries kind, status, metadata, premultiplied BGRA8 bytes; errors are length-prefixed
  strings; parent validates dimensions/lengths and bounds.
- `src/pipeline.rs`: the 3 pipeline workers call `decode_worker::invoke_worker` for every
  preview/full/thumbnail job. A child that panics, aborts, or hits a third-party allocator OOM
  exits with a non-success status; the parent receives `Err("decoder worker aborted/failed ...")`.
  Failed preview workers are skipped (full decode still runs in its own fresh child); full
  decode failure surfaces non-modal error UI when no image is displayed; thumbnail failure
  clears its pending marker. Library unit tests (`cfg!(test)`) keep the in-process guarded
  decode because the cargo test harness exe cannot act as `--decode-worker`; every production
  and app-level test run uses real child workers.
- Test fault hook: `PHOTOVIEWER_DECODER_ABORT_KIND=full|preview|thumbnail|any` plus a marker
  file `PHOTOVIEWER_DECODER_ABORT_MARKER`; the first matching child removes the marker and
  calls `std::process::abort()` to simulate a hard third-party OOM abort.
- **Verified (integration):**
  - Full-decode abort run (`sample_rgba.png`, marker armed): marker consumed and removed by
    child; viewer process stays alive; title becomes
    `Unable to open sample_rgba.png - mirsani foto (CPU)` and `decode_error` logged; pressing
    Right decodes `big_12mp.jpg` normally in a fresh worker (`image_full_displayed`), viewer
    still alive, clean exit 0.
  - Preview-worker abort run: marker consumed; full decode still displays the image; viewer
    survives and exits 0.
  - `decode_worker::` protocol round-trip/error/malformed unit tests pass (module/binary names
    are branded `mirsani_foto`; child invocation uses `mirsani_foto.exe --decode-worker ...`).
- Cost measured on this host: one-shot worker process startup ~20.6–21.9 ms warm
  (`--decode-worker full` on 320×240 fixture); reflected in warm timings below and still well
  under original warm window+idle ~124–127 ms.
- Shutdown hygiene: `ImagePipeline::drop` closes the job queue and joins in-flight worker
  threads (bounded 1.5 s wait) so any child spawn/decode completes and exits before the parent
  process terminates; this fixed lingering suspended thumbnail workers observed when the viewer
  exited during active thumbnail spawns. Final integration and visual runs both ended with
  `leftover_viewer_processes=0`.

### 3.6 Dirty-rect layered presentation (CPU + layered GPU fallback)

- `UpdateLayeredWindowIndirect` with `prcDirty`; CPU buffer and layered GPU offscreen target
  persist across frames; dirty frames clip clear/draw to the damage rect and copy/present only
  that region. `Frame.dirty` is set by main for toolbar/filmstrip changes; full frame for image/
  view/resize/animation changes. DirectComposition primary presentation ignores `dirty` and
  recomposes full-frame each Present (flip backbuffer semantics), while main still logs
  `dirty_presented` when a dirty-requested repaint completes.
- **Verified:** CPU/layered renderer unit tests + hidden layered-only smoke pixel checks;
  visual hover filmstrip shows dirty-request presentation event and correct pixels with the
  rest of the frame unchanged.

### 3.7 Non-blocking layered GPU readback

- Layered GPU fallback: offscreen render → scissored/dirty copy into ring staging slots →
  `Flush` → `Map(READ, DO_NOT_WAIT)`; returns `Pending` until ready; main 1 ms `TIMER_PRESENT`
  polls `poll_present()`. CPU returns `Presented` directly. DComp Present is a GPU composition
  swapchain present; `poll_present()` drains pending async tile uploads and reports `Pending`
  until none remain.
- **Verified:** hidden smoke drains Pending; live logs show `render_deferred` then
  `render_polled_presented` / `upload_recompose`, with correct pixels and responsive UI.

### 3.8 GPU mipmaps, tiled uploads, byte-bounded caches

- Tile textures include full mip chains (`GENERATE_MIPS`), 1-texel halo across edges, visible
  tile planning, overlay cache keyed by dimensions + content fingerprint, byte-bounded LRU
  caches with VRAM-aware budgets (see 3.3); oversized images (>4096) tiled.
- **Verified:** renderer tile/byte-LRU/render tests + hidden smoke large tiled image and
  anisotropic minification check; 125 lib tests pass.

### 3.9 Panic-unwind and remaining decoder hardening

- Release `panic="unwind"`; guarded decode wrappers and `qcms` internal `catch_unwind` active;
  unit test `panic_unwind_is_catchable_in_release_profile` proves release unwind works; fallible
  `try_reserve_exact` in EXIF orientation; child-process isolation now covers real allocator
  OOM/abort in third-party decoder crates for production decodes.
- **Verified:** latest fuzz re-run `fuzz_decoder.exe --iters 500` = 19,000 cases / 1,130
  preview; big noisy 12MP seed 40 cases/3 preview; big 12MP seed 40/3; ICC multichunk 2000/118;
  total **21,080 cases + 1,254 preview cases, 0 panics/aborts**; combined with earlier broad
  campaign **113,680 cases + 6,702 previews, 0 aborts**. `panic_aborted:false` in all runs.

### 3.10 Multi-monitor, simulated hot-plug, and GPU fallback live paths

- `src/monitor.rs`: pure nearest-monitor selection (contains/nearest distance), windowed 70%
  rect per work area, nearest monitor for window rect on hot-plug; 5 unit tests.
- Main enumerates monitors (`EnumDisplayMonitors` + `GetMonitorInfoW`), selects via
  `monitor::select_monitor`, refreshes via `monitor_nearest_rect` on
  `WM_DPICHANGED`/`WM_DISPLAYCHANGE`; fullscreen repositions to the resolved work area;
  windowed mode recenters on the new work area when it changed. Simulated layout env
  (`PHOTOVIEWER_TEST_MONITOR_LAYOUT` + `PHOTOVIEWER_TEST_CURSOR`) covers hardware-less tests;
  `PHOTOVIEWER_TEST_HOTPLUG_LAYOUT_FILE` provides a writable layout re-read on
  `WM_DISPLAYCHANGE` for hot-plug simulation.
- **Verified (integration):**
  - Simulated second monitor left of primary selected by cursor → fullscreen
    `(-1280,0,0,1040)`; F11 windowed `(-1088,156,-192,884)` centered there; F11 back to
    fullscreen work area.
  - Simulated **hot-unplug**: layout file rewritten to primary only, `WM_DISPLAYCHANGE` posted;
    trace `display_layout_changed` + `display_changed`; window moves to `(0,0,1920,1040)`;
    viewer stays alive and exits 0.
  - Real single-monitor `WM_DISPLAYCHANGE` keeps fullscreen rect cleanly.
  - Live GPU render failure (`PHOTOVIEWER_FORCE_RENDER_FAIL=1`) triggers error → CPU fallback
    with title `(CPU)` and clean exit.

### 3.11 Smooth text without startup regression

- OS GDI offscreen rendering into 32bpp DIB masks (Segoe UI, `ANTIALIASED_QUALITY`, Arial
  fallback), cached once; RAII GDI cleanup; bitmap fallback intact. Caption first call
  440–484 µs; action bar first call ~1.92 ms. Startup regression from fontdue parsing removed
  (previously ~117 ms → ~88 ms GPU at that stage; latest measured ~98.6 ms GPU idle with
  subprocess decode and DComp).
- **Verified:** UI antialias/fallback/tint tests; live visual screenshot smooth caption/`1:1`.

### 3.12 Favorite persistence + three transitions

- Favorite stored in own settings file with case-insensitive path identity; saved on toggle;
  restored on show. Verified integration: press `F` → settings contains `favorite=`;
  restart restores `favorite_restored=true`; toggle off works.
- `src/transition.rs`: `Crossfade`, `SlideLeft`, `ZoomFade` with 5 unit tests; `T`/menu cycles;
  live integration runs default Crossfade ~421.5 ms and SlideLeft ~429.7 ms.

### 3.13 Real OS mouse input fix (kept verified with real input)

- Earlier root cause: `point_in_content` compared screen offsets × scale against logical image
  half-size instead of displayed screen half-size, making most of the image `HTTRANSPARENT`.
  Fixed to `|u| <= logical_w*0.5*scale`, `|v| <= logical_h*0.5*scale`.
- **Re-verified with real OS input after DComp switch:** `WM_NCHITTEST` returns `HTCLIENT`
  `[1,1,1,1]` at all image quadrants and `HTCLIENT` `1` over the dim backdrop outside the
  image; real wheel over
  off-center image zooms (and animates widths above); real left-button drag pans (mean diff
  26.7); real toolbar 1:1 click logs `action_OneToOne`, animates and changes the render
  (mean diff 53.1). Cursor is
  parked outside the work area for clean screenshots.

### 3.14 Branding: mirsani foto + shutter logo

- Identity: all visible and internal product strings/identifiers migrated to **mirsani foto**
  (window/error titles `... - mirsani foto (...)`, caption `Welcome to mirsani foto`, crate and
  binary `mirsani_foto`, window class `MirsaniFotoWindow`, mutex
  `Local\MirsaniFotoMutex_v1`, settings `%LOCALAPPDATA%\MirsaniFoto\settings.conf`, worker
  thread `mirsani-tile-upload`, branded test window/background class names).
- Logo assets: user-supplied six-blade shutter SVG copied as `assets/mirsani_foto_logo.svg`
  (title updated, geometry/colors unchanged), rasterized with the logo-design renderer to
  `assets/logo_20.png`, `assets/logo_256.png`, and a multi-size transparent
  `assets/mirsani_foto.ico` (16/24/32/48/64/128/256). `build.rs` compiles
  `assets/mirsani_foto.rc` (icon group ID 1 + VERSIONINFO with `ProductName = mirsani foto`,
  `OriginalFilename = mirsani_foto.exe`) using Windows SDK `rc.exe` and links it into
  `mirsani_foto.exe`.
- In-app logo: `src/ui.rs` decodes embedded `assets/logo_20.png` (PNG → premultiplied BGRA),
  composites it with a soft drop shadow left of the caption text in both the smooth GDI and
  5×7 bitmap caption patches; caption width grows by 20+6 px while slot height stays 24 px.
  Main loads icon resource ID 1 at `SM_CXICON`/`SM_CXSMICON` and sets `WM_SETICON` big/small
  handles on the overlay window.
- **Verified:**
  - `ui` caption unit test asserts embedded logo decodes and >60 saturated logo pixels appear
    in the rendered caption patch while text/shadow/centering/opacity/border checks pass;
    bitmap fallback width updated to 310 px (284 text patch + 26 logo area); all **125** lib
    tests pass.
  - Hidden GPU smoke passes.
  - Integration: title starts `sample_baseline.jpg - mirsani foto (GPU (D3D11))`; `WM_GETICON`
    returns non-zero small and big handles; corrupt/abort error titles use `mirsani foto`;
    **80 passed, 0 failed**, zero leftover processes.
  - Visual: screenshot caption check reports 470 bright text pixels + 76 orange/red/purple
    shutter logo pixels in the caption band; `evidence/branding_caption.png` shows the zoomed
    caption `[shutter] Welcome to mirsani foto`; compact monochrome toolbar checks and
    four-button clicks pass; **71 passed, 0 failed**.
  - Executable metadata: `VersionInfo` reports `ProductName: mirsani foto`,
    `FileDescription: mirsani foto - photo viewer`, `OriginalFilename: mirsani_foto.exe`;
    `ExtractAssociatedIcon` returns the 32×32 shutter icon
    (`evidence/branding_exe_icon.png`, same mark as `assets/logo_256.png`).

### 3.15 Inno Setup installer & default photo viewer registration

- `installer/mirsani_foto.iss` (Inno Setup 6) + branded `installer/wizard.bmp` (164×314) and
  `installer/wizard_small.bmp` (55×55) built with the six-blade shutter mark; setup icon uses
  `assets/mirsani_foto.ico`. Per-user install (`PrivilegesRequired=lowest`,
  `DefaultDirName={autopf}\MirsaniFoto`, `MinVersion=10.0`, x64), `ChangesAssociations=yes`,
  LZMA2/ultra64, modern wizard style, version metadata `mirsani foto 0.1.3`.
- Installs `mirsani_foto.exe` plus Start Menu shortcuts **mirsani foto** and
  **mirsani foto - set as default** (Desktop shortcut optional task unchecked by default).
- Registers under HKCU (`HKA` auto-root):
  `Software\MirsaniFoto\Capabilities` (`ApplicationName`, `ApplicationDescription`,
  `ApplicationIcon`, `FileAssociations` for `.jpg .jpeg .png .tif .tiff .bmp` →
  `MirsaniFoto.Image`), `Software\RegisteredApplications` value `mirsani foto`, ProgID
  `Software\Classes\MirsaniFoto.Image` (`DefaultIcon`, `shell\open\command`),
  `Software\Classes\Applications\mirsani_foto.exe` (`FriendlyAppName`, `ApplicationIcon`,
  `shell\open\command`, `SupportedTypes`), and per-extension `OpenWithProgids` values. It
  does not write the user's existing default or Windows' protected `UserChoice` hash.
- Finish page post-install checkbox (checked by default) opens
  `ms-settings:defaultapps?registeredAppUser=mirsani%20foto`; the Start Menu shortcut opens
  the same page, where Windows 10/11 requires the user to choose mirsani foto as the default
  for the image extensions. Optional unchecked launch-app checkbox also present.
- **Verified (`evidence/installer_test.md`):**
  - `ISCC.exe installer\mirsani_foto.iss` → `Successful compile`, output
    `dist\mirsani-foto-setup-0.1.3.exe` (2,462,804 bytes, SHA-256 `f2eb73d2eb048ea9ae7095b4307d9f16958b390d674713b00ee1c32585582931`); setup `VersionInfo`
    (`ProductName: mirsani foto`, `FileDescription: mirsani foto setup`,
    `ProductVersion: 0.1.3`, `CompanyName: mirsani foto`) and extracted setup icon is the
    shutter mark.
  - Silent install to isolated dir exit 0; installed exe present; all HKCU capability,
    RegisteredApplications, ProgID, Applications, SupportedTypes and OpenWithProgids entries
    queried and confirmed; pre-existing other-app OpenWithProgids entries preserved; both
    Start Menu shortcuts created.
  - Silent uninstall exit 0; install dir and shortcuts removed; all owned registry keys/values
    removed; other apps' OpenWithProgids entries preserved.
  - `ms-settings` URL protocol handler present (`HKCR\ms-settings`).

### 3.16 Toolbar redesign: only 1:1, rotate left, play, rotate right (iOS 18 monochrome)

- `src/ui.rs` `Action` enum and `ACTION_BAR_ORDER` reduced to exactly four actions in order:
  `OneToOne`, `RotateCcw`, `Slideshow`, `RotateCw`; removed toolbar actions ZoomIn/ZoomOut/
  Favorite/Menu and their icon drawing code (and unused star/polygon helpers).
- Geometry: compact `228×58` capsule (`TOOLBAR_WIDTH=228`, `TOOLBAR_HEIGHT=58`,
  `TOOLBAR_BOTTOM_MARGIN=12`, full-pill radius 29, side padding 8) with four equal `44×44`
  circular button hit rects separated by 12 px gaps (`TOOLBAR_SIDE_PADDING=8`,
  `BUTTON_SIZE=44`, `BUTTON_GAP=12`). Caption/filmstrip stack still totals exactly 150 px
  (`STACK_BELOW_CAPTION=126` + 24 caption), preserving the safe image area.
- iOS 18 monochrome style: neutral translucent glass capsule (`premul([34,34,34],196)` →
  `[18,18,18],214`, 1 px light border), dark translucent circular buttons with subtle
  gradient/border and white glyphs; hover lightens neutral gray, press darkens; active
  slideshow inverts only the play button to a light neutral circle with dark pause bars. All
  RGB channels are equal (strict monochrome; no blue/gold accent hues).
- Icons rescaled/recentred for the 44 px circle: smooth/bitmap `1:1` label offset to circle
  center, rotation arc radius 8.2/thickness 2.5 with direction arrowheads, play triangle and
  pause bars centered at (22,22).
- UI interactions preserved without buttons: zoom via wheel / `+` / `-` / keyboard and `1:1`
  button; favorite persists via `F` (Ctrl+F also) key; right-click (`WM_RBUTTONUP`) opens the
  existing context menu (Open…, Fullscreen/Windowed, Cycle Transition, Exit) at the cursor;
  keyboard shortcuts unchanged.
- **Verified:**
  - `ui` tests: `action_order_hit_test_covers_every_button_and_omits_edit_upload` checks exact
    4-action order, 44×44 rects, corners/edges/gaps, no overlaps, no other hit targets;
    `toolbar_layout_is_centered_bottom_and_ordered`, `toolbar_requires_minimum_window_size`
    (228×70), `action_bar_render_geometry_pixels_and_opacity` (monochrome assertion on every
    pixel, capsule/circle probes, opacity), `hover_and_pressed_change_only_the_target_button`
    (neutral lighten/darken, zero leakage outside target), `slideshow_active_state_inverts_
    play_button_monochrome` (light circle, dark pause bars, active hover/press), `1:1` label
    and bitmap fallback tests, filmstrip/safe-rect geometry updated; **126 passed, 0 failed,
    1 ignored**.
  - Hidden GPU smoke passed.
  - Integration: **80 passed, 0 failed** (favorite persistence now toggled via `F` key;
    titles/icons/abort isolation/fallback unchanged; opening spring animation 20 frames; outside
    click windowed + F11 restore); zero leftover processes.
  - Visual: **71 passed, 0 failed** — `compact monochrome toolbar drawn with dark circles and
    white icons (bright=344, dark=11690)`; toolbar capsule `228×58` checked from screenshot;
    only four button centers clicked: 1:1 (animated 15 frames, actual-size bbox/diff 53.1),
    rotate right/left (diff 62.9 → restored 0.0), play active monochrome inversion (1564 px
    changed); real OS mouse click on 1:1 (diff 53.1); wheel/drag/zoom/rotate/search unchanged.
    Layout screenshot `evidence/v2_gpu_baseline.png` and zoomed toolbar crop
    `evidence/branding_toolbar.png` show the final dark capsule with four circular buttons.

### 3.17 Spring "haptic" image-open animation

- `src/transition.rs` adds `OPEN_ANIMATION_MS = 480.0`, `OpenPose { scale, opacity,
  offset_y }`, `OpenPose::START` (`scale=0.86`, `opacity=0`, `offset_y=12`),
  `OpenPose::SETTLED` (`1.0, 1.0, 0.0`) and `open_animation(elapsed_ms)`.
- Curve: underdamped harmonic oscillator for scale (`zeta=0.56`, `omega=19 rad/s`, `x(t) =
  e^{-zeta omega t}(cos(wd t) + (zeta omega / wd) sin(wd t))`, `scale = 1 - 0.14 x`), giving
  an 86% start, a soft ~1.7% overshoot past 100%, and settle by 480 ms. The image also glides
  upward from `+12 px` to 0 with a tiny negative counter-bounce on the overshoot; opacity fades
  with ease-out cubic over the first 45% (~216 ms). Invalid/negative time returns the start
  pose; time >= 480 ms returns exact settled pose.
- Main (`src/main.rs`): when `show_image` sees first visible image (`current` was None) and no
  slideshow transition is active, it starts `open_anim_start = Instant::now()`, emits
  `open_anim_start`, and drives `TIMER_ANIM` (16 ms) until `open_anim_end frames=N`; every
  `render_now` applies the pose to the image transform (`scale *= pose.scale`,
  `pan[1] += pose.offset_y`, `current_opacity *= pose.opacity`). Preview→full replacement keeps
  the same running animation (no restart/jump). Navigation/Open resets the pose; slideshow
  transitions retain their own motion.
- **Verified:**
  - Unit test `transition::tests::open_animation_springs_overshoots_and_settles` checks start/
    settled endpoints, invalid inputs, opacity monotonicity, scale grows then overshoots
    `1.005 < max < 1.035`, offset passes below 0 with tiny counter-bounce, and exact settle.
    **126 passed, 0 failed, 1 ignored**; hidden GPU smoke passed.
  - Integration: default startup logs `open_anim_end frames=19` over 480 ms — **80 passed,
    0 failed**, zero leftover processes.
  - Visual dedicated CPU run: trace `open_anim_end frames=17`; raw screen captures show live
    image widths `998 (100 ms) → 1044 (150 ms) → 1094 (183 ms) → 1132 (211 ms) → 1152
    (243 ms; overshoot above settled 1136) → 1152 → 1146 → 1142 → ... → 1136`, proving the
    scale-in, spring overshoot, and settle on screen; mid-animation frame saved as
    `evidence/opening_mid.png`; visual run **71 passed, 0 failed**. All other visual baselines
    wait for `open_anim_end` before screenshotting settled frames.

### 3.18 Dim backdrop, click-outside leaves fullscreen, top-right close button

- **Dim backdrop**: `render_now` now clears with `background = [0, 0, 0, DIM_BACKDROP_ALPHA]`
  where `DIM_BACKDROP_ALPHA = 150` (59% black, premultiplied). The desktop remains visible
  through both DirectComposition and CPU/layered paths but is darkened — over the teal test
  desktop `(13,177,99)` the screenshot background is stable at `(5,73,41)`. The CPU first frame
  already shows the dimmed screen + caption/logo/toolbar/close button before the image springs
  in, matching the “dim screen, then photo” feel.
- **Click outside image leaves fullscreen**: the dim backdrop is interactive
  (`point_in_content` returns true; `WM_NCHITTEST` → `HTCLIENT` across the window instead of
  the old `HTTRANSPARENT` desktop areas). New `point_in_image` computes the rotated/zoomed
  displayed image bounds and is used for drag/double-click starts. In fullscreen, `WM_LBUTTONDOWN`
  on the dim area outside the photo (not over toolbar, close button, or bottom caption/filmstrip
  band) calls `toggle_window_mode()` → centered windowed layout; `F11` returns to fullscreen.
- **Top-right close button**: `ui::close_button_rect/close_button_hit/render_close_button`
  places a 44×44 monochrome glass circular button at an 18 px margin from the top-right corner
  (`x = client_w - 18 - 44`, `y = 18`), with the same neutral monochrome gradients/border as
  the toolbar buttons and an antialiased white X (distance-to-diagonal-stroke coverage). Main
  tracks `close_hover`/`close_pressed`, redraws only the close dirty rect on hover/press, and
  on click-up inside the button calls `DestroyWindow` for a clean exit. Hidden when the window
  is smaller than 44+2×18 px.
- **Verified:**
  - Unit test `ui::tests::close_button_top_right_hit_render_and_monochrome` checks rect at `(1024-62, 18)`, all
    edges, small-window None, premultiplied monochrome pixels, >25 bright X pixels, hover
    lighten, press darken, and 0.5 opacity scaling. **126 passed, 0 failed, 1 ignored**;
    hidden GPU smoke passed.
  - Integration **80 passed, 0 failed**: clicking `(60,300)` outside the image in fullscreen
    logs `window_windowed` and moves the window to `(288,157,1632,889)`; `F11` restores
    fullscreen `(0,0,1920,1046)`.
  - Visual **71 passed, 0 failed**: dim background `(5,73,41)` verified on GPU and CPU
    screenshots; `WM_NCHITTEST` at `(10,10)` now `HTCLIENT` `1`; top-right close button visible
    (88 bright X pixels); real OS click outside image at `(60,300)` leaves fullscreen to
    `(288,157,1632,889)`; F11 restores; real OS click on close button exits viewer with
    code 0 and window gone. Evidence screenshot `evidence/v2_gpu_baseline.png` shows dimmed
    teal desktop, vivid centered photo, close button, caption/logo, four-button toolbar;
    `evidence/branding_close.png` is the top-right crop.

## 4. Startup benchmarks after final changes (warm median of 3)

| Mode | External window+idle | First CPU paint (internal) | GPU ready | Image displayed | Full image |
| --- | ---: | ---: | ---: | ---: | ---: |
| GPU default (DComp + subprocess decode + branding + iOS18 toolbar + open spring + dim/close) | **97.9 ms** (92.5, 100.3, 97.9) | **7.8 ms** (7.7, 8.4, 7.8) | **79.3 ms** (74.7, 80.7, 79.3) | **181.1 ms** (181.1, 186.1, 84.5) | **181.0 ms** |
| CPU flag (subprocess decode + branding + iOS18 toolbar + open spring + dim/close) | **40.6 ms** (40.3, 42.6, 40.6) | **7.5 ms** (7.1, 8.4, 7.5) | — | **70.3 ms** (70.3, 77.3, 62.1) | **70.2 ms** |

Original reference warm window+idle ~124–127 ms on same host. Noisy 12 MP preview-first final
runs: integration preview 185.6 ms (GPU) / 164.9 ms (CPU), full 299.0 ms (GPU) / 273.1 ms
(CPU); visual preview 237.4 ms / 176.2 ms, full 334.6 ms / 289.5 ms; screenshots
`v2_big_noisy_GPU.png` / `_CPU.png`. (GPU image/full timing now trails GPU ready because tiles
are uploaded asynchronously after the swapchain first presents; the main window is already
interactive on CPU first paint at ~7–8 ms.)

## 5. Remaining limits after fixes

- DirectComposition path recomposes full frames on every Present; dirty-region optimization is
  only on CPU/layered fallback. DComp availability was verified end-to-end on this host
  including real transparency; fallback paths are hidden-smoke tested.
- Tile/mip GPU uploads are off-thread but tile row packing is still a CPU copy on render call;
  placeholder tiles can show briefly before the automatic recompose; decoders still decode into
  full in-memory buffers (no file-streamed tiling). VRAM budget is a heuristic fraction of the
  reported local budget; anisotropy fixed at 8× with 1-texel mip halo (possible slight seam on
  extreme minification across internal tile edges).
- Decoder child-process isolation adds ~20 ms per job (one short-lived child per preview/full/
  thumbnail job). Normal exits close the queue and join in-flight workers (bounded 1.5 s) so
  decoder children are reaped; an abrupt external kill of the parent can still leave a child
  briefly. Unit-test harness uses in-process fallback.
- Physical multi-monitor hot-plug and real hardware TDR/device-removal cannot be physically
  induced on this single-monitor host: logic is unit-tested, monitor layout + hot-unplug are
  app-level simulated, and device removal is verified via hidden-smoke fault injection plus
  live `PHOTOVIEWER_FORCE_RENDER_FAIL=1` fallback-path injection.
- OS GDI font appearance varies by installed fonts (bitmap fallback); the caption shutter mark
  is a 20 px raster decoded from embedded PNG (SVG master kept in `assets/`); filmstrip has no
  per-tile hover; only three transitions; favorites are keyboard-only (`F`/Ctrl+F) now that the
  toolbar is limited to the four requested buttons; context menu is right-click only.
- Windows 10/11 protects default-app associations (`UserChoice` hash); the installer registers
  mirsani foto in Capabilities/Default Apps and opens the Default Apps settings page, but the
  final "set as default" click must be made by the user in Windows Settings.

## 6. Evidence

- `evidence/integration.log`, `evidence/summary.json` — **80 passed, 0 failed** latest integration run
  (includes `mirsani foto` title + branded `WM_GETICON` icon-handle checks).
- `evidence/visual.log`, `evidence/visual_summary.json` — **71 passed, 0 failed** latest visual run
  (dim backdrop, top-right close button real click, click-outside fullscreen exit, spring open
  animation intermediate widths + overshoot, four-button iOS 18 monochrome toolbar, shutter
  caption logo pixels, DComp transparency, real OS wheel/drag/toolbar click, animated zoom
  intermediate widths).
- `evidence/branding_caption.png`, `evidence/branding_exe_icon.png`,
  `evidence/branding_toolbar.png`, `evidence/branding_close.png` — zoomed caption with shutter
  mark + `mirsani foto`; extracted executable shutter icon; 3× zoomed four-button monochrome
  toolbar crop; 3× zoomed top-right close button crop.
- `evidence/installer_test.md` — Inno Setup build, registry/shortcut install verification and
  clean uninstall verification.
- `installer/mirsani_foto.iss`, `installer/wizard.bmp`, `installer/wizard_small.bmp` —
  installer script and branded wizard imagery; `dist\mirsani-foto-setup-0.1.3.exe` is the
  built setup (release artifact, gitignored).
- `assets/mirsani_foto_logo.svg`, `assets/mirsani_foto.ico`, `assets/logo_20.png`,
  `assets/logo_256.png`, `assets/mirsani_foto.rc`, `build.rs` — brand asset masters/resource.
- `evidence/timing_GPU.json`, `evidence/timing_CPU.json` — latest warm startup samples.
- `evidence/v2_*.png` — latest fullscreen DComp/cpu UI screenshots (teal background show-through),
  smooth caption/compact monochrome toolbar, hover filmstrip, 1:1/wheel/pan/rotate/play
  states, real OS wheel/drag/toolbar-1:1-click, EXIF orientation, ICC tagged/untagged, noisy
  12 MP GPU & CPU.
- `evidence/branding_toolbar.png` — 3× zoomed crop of the final four-circle iOS 18 monochrome
  toolbar capsule (1:1, rotate left, play, rotate right).
- `evidence/fuzz_campaign.md` — 92,600-case broad campaign report.
- `evidence/fuzz_campaign_post_fix.md` — panic-unwind/child-isolation re-run report.
- Unit tests: **126 pass, 0 fail, 1 ignored**; hidden GPU smoke **1 pass**.
- `evidence/opening_mid.png` — captured mid-open-animation frame (intermediate scaled image).
- `evidence/branding_close.png` — 3× zoomed top-right close button crop from the dimmed baseline.
