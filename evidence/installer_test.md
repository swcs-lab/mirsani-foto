# Inno Setup installer test — mirsani foto 0.1.2

Date: 2026-12-27
Script: `installer/mirsani_foto.iss` (Inno Setup 6, `ISCC.exe`)
Build command:

```powershell
cargo build --release
& 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe' installer\mirsani_foto.iss
```

SHA-256: `7e66783b6d80f1ff013ac6301c4ad58e73da45d26794147a5d5bff010711aed9`

Build result: `Successful compile` → `dist\mirsani-foto-setup-0.1.2.exe` (2,461,899 bytes).

Setup metadata (`VersionInfo`): `ProductName: mirsani foto`, `FileDescription: mirsani foto setup`,
`ProductVersion: 0.1.2`, `CompanyName: mirsani foto`; setup icon extracted as the 32×32
six-blade shutter mark from `assets/mirsani_foto.ico`.

## Install test (silent, isolated directory)

```powershell
mirsani-foto-setup-0.1.2.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR="D:\tmp\opencode\mirsani_install_test" /TASKS="" /LOG="D:\tmp\opencode\mirsani_install_012.log"
```

Result: exit code `0`.

Installed files in the test directory:

- `mirsani_foto.exe` (1,895,424 bytes)
- `unins000.exe`, `unins000.dat`

Registry verification (`HKCU`, per-user install):

- `HKCU\Software\MirsaniFoto\Capabilities`
  - `ApplicationName = mirsani foto`
  - `ApplicationDescription = mirsani foto photo viewer`
  - `ApplicationIcon = <dir>\mirsani_foto.exe,0`
- `HKCU\Software\MirsaniFoto\Capabilities\FileAssociations`
  - `.jpg`, `.jpeg`, `.png`, `.tif`, `.tiff`, `.bmp` = `MirsaniFoto.Image`
- `HKCU\Software\RegisteredApplications` value `mirsani foto` =
  `Software\MirsaniFoto\Capabilities`
- `HKCU\Software\Classes\MirsaniFoto.Image`
  - default `mirsani foto image`, `FriendlyTypeName`, `ApplicationCompany`
  - `DefaultIcon = <dir>\mirsani_foto.exe,0`
  - `shell\open\command = "<dir>\mirsani_foto.exe" "%1"`, `FriendlyAppName = mirsani foto`
- `HKCU\Software\Classes\Applications\mirsani_foto.exe`
  - `FriendlyAppName/ApplicationName/ApplicationDescription/ApplicationIcon`
  - `DefaultIcon`, `shell\open\command`, `SupportedTypes` values for all six extensions
- Each supported extension (`HKCU\Software\Classes\.<ext>\OpenWithProgids`) gained value
  `MirsaniFoto.Image` while preserving pre-existing entries (e.g. Chrome, SumatraPDF, AppX).
- Start Menu shortcuts created:
  `...\Start Menu\Programs\mirsani foto.lnk` and
  `...\Start Menu\Programs\mirsani foto - set as default.lnk`.

The installer deliberately does **not** write protected `UserChoice` hashes or silently
overwrite existing defaults. It registers the app in Windows Capabilities + Default Apps /
Open With and opens `ms-settings:defaultapps?registeredAppUser=mirsani%20foto` from the Finish
page (checked by default) or the Start Menu "set as default" shortcut so the user can choose
mirsani foto as the default photo viewer in Windows 10/11.

## Uninstall test

```powershell
<dir>\unins000.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
```

Result: exit code `0`; test install directory removed; Start Menu shortcuts removed;
`HKCU\Software\MirsaniFoto`, `HKCU\Software\Classes\MirsaniFoto.Image`,
`HKCU\Software\Classes\Applications\mirsani_foto.exe`, `RegisteredApplications` value
`mirsani foto`, and `MirsaniFoto.Image` values in all extension `OpenWithProgids` removed;
other apps' OpenWithProgids entries remained intact.
