# Changelog

## v0.1.1

- Reduced animated wallpaper updates to about 15 FPS and paused playback while a phone app is open.
- Added animated previews for the focused wallpaper in the gallery.
- Used yellow warning triangles for wallpapers that need cropping and red triangles for animated wallpapers.

## v0.1.0

- Added animated GIF wallpapers and direct HTTPS import for PNG, JPEG and GIF.
- Added wallpaper cropping, adjustable blur and random wallpaper selection.
- Added custom MP3 and WAV ringtones with previews and an in-game clip editor.
- Added per-protagonist wallpaper settings and ringtone preferences.
- Added an English and Brazilian Portuguese language selector with an automatic mode.
- Added access through the phone app grid and the native Settings shortcut.

## v0.0.44-dev

- Added owner-reported compatibility with VODKA 0.7.5 alongside Clancy 1.9.0; LARP-based forks are expected to work but remain individually unverified.
- Renamed the wallpaper random-selection option in the English and Brazilian Portuguese settings screens.
- Reduced the maximum wallpaper blur radius from 24 px to 12 px; 50% now uses a 6 px radius.
- Declared the project license as GPL-3.0-or-later and include it in staged builds.

## v0.0.2-dev preflight

- Added a read-only GTA VI PE identity and phone-signature scanner for the locally verified 1.0.2.1 image.
- Logs whether the six expected signatures match; no game hooks or memory writes are performed.
- Staged the development DLL under `builds/v0.0.2-preflight/` for Clancy validation.
- Validated the preflight in Clancy 1.9.0: the owner opened the in-game phone without a crash, and the log recorded the expected image and six matching signatures.

## v0.0.1 — 2026-12-14

- Created the Rust `cdylib` plugin foundation for Windows x64.
- Added a loader entry point, diagnostic version export, and best-effort startup log.
- Added build and guarded VODKA install-preparation scripts.
- Added initial project documentation and reference snapshots.
- Confirmed v0.0.1 initialization through Clancy 1.9.0; the owner reached gameplay without a crash and supplied the module startup log. VODKA validation remains pending.
- Selected Clancy 1.9.0 as the active development runner; defer VODKA compatibility validation until later.
