# mirsani foto

<p><img src="assets/logo_256.png" alt="mirsani foto shutter logo" width="72" align="left" style="margin-right:16px"></p>

Native Rust/Win32 photo viewer. inspired by picasa.

## Install

1. Download the [latest installer](https://github.com/swcs-lab/mirsani-foto/releases/download/v0.2.0/mirsani-foto-setup-0.2.0.exe) (Windows 10/11, 64-bit).
2. Run `mirsani-foto-setup-0.2.0.exe`. No admin rights are needed; it installs under
   `%LOCALAPPDATA%\Programs\MirsaniFoto` and adds Start Menu shortcuts.
3. On the last page, keep **Open Windows Default Apps settings** checked to make
   mirsani foto your default photo viewer. You can also do this later from the Start Menu
   shortcut **mirsani foto - set as default**.

The app opens image files and folders (`.jpg`, `.jpeg`, `.png`, `.tif`, `.tiff`, `.bmp`, `.webp`, `.gif`, `.ico`, `.svg`).
Remove it anytime via Windows **Settings → Apps**.

Fullscreen opens as a borderless overlay with the dim backdrop and photo controls. Press `F11`
(or click the dim area outside the photo) to switch to a standard Windows window with the
native title bar and minimize/maximize/resize/close controls, where the photo fills an opaque
black client area. `--windowed` starts in that mode, and `F11` toggles back to fullscreen.

## Controls

| Input | Action |
| --- | --- |
| Left / Right | Previous / next image (wrap) |
| Mouse wheel, `+` / `-` | Zoom in / out |
| `0` | Fit to screen |
| `R` / Shift+`R` | Rotate CW / CCW |
| Click `1:1` | Actual pixel size |
| Space / center Play | Toggle slideshow |
| `T` | Cycle slideshow transition |
| Left-drag image | Pan when zoomed |
| Double-click image | Toggle fit ↔ 1:1 |
| Click dim area outside image (fullscreen) | Leave fullscreen → centered windowed mode |
| Top-right X button (fullscreen) | Close viewer |
| Ctrl+O / `F` or Ctrl+F | Open image / toggle Favorite |
| F11 / Enter | Toggle fullscreen / windowed |
| Right-click | Context menu |
| Esc | Stop slideshow / close |
| Drag and drop | Open a dropped file or folder |
