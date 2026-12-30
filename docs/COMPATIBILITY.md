# BetterSettings VI (BSVI) — VISE Compatibility (SDK 1.2.2)

## Target Environment

- **Game Build**: Grand Theft Auto VI `1.0.2.1` (COFF timestamp `0x6AF783D4`)
- **Script Extender**: [letilav0/VISE](https://github.com/letilav0/VISE) **v1.2.2+** (`C ABI 1.4–1.11`, `vise_core_get_gameui_api`, optional `vise-menu.asi` Extension ABI 1.2)
- **Plugin Binary**: `BetterSettings.asi` placed in `<runner>\plugins\` (never in `mods\`)

## Why Legacy Phone Hooks Were Retired

All 10 original BSVI phone/picture/text hooks (`0x044CC860`, `0x037589B0`, `0x04037A10`, `0x013B8A20`, `0x015BE960`, `0x037580D0`, `0x044CCBA0`/`0x044D1130`, `0x044CC9A0`, `0x044CE460`, `0x044CCEE0`) are owned and patched by `vise_core.dll` during VISE startup.

To eliminate 100% of prologue collisions and coexist cleanly with other VISE phone apps and scripts, BSVI now integrates directly through VISE's official C ABI:

- **`vise_plugin_init` / `vise_plugin_shutdown` / `vise_plugin_start_early`**: Deterministic lifecycle with zero threads or I/O in `DllMain`, proper population of zero-initialized `vise_plugin_info_v1`, and `.vise-hot` shadow-copy path normalization.
- **Cooperative Script Fiber (`register_script` / `script_wait`)**: Runs on the game script thread to satisfy VISE GameUI threading rules and cleanly releases tile/picture handles before unload.
- **Official GameUI API (`vise_core.dll` → `vise_core_get_gameui_api`)**:
  - `picture_rgba` uploads BSVI's 512×512 app icon and alternating (`bsvi_wp_a`/`bsvi_wp_b`) static or animated GIF/WebP wallpaper frames.
  - `phone_app_add`, `phone_app_poll`, and `phone_app_dot` register the **BetterSettings** tile on the 3D phone home grid with automatic overflow paging and update badge support.
  - `phone_wallpaper_set` applies and persists wallpapers across phone openings and restores stock Jason/Lucia keys when disabled.
  - `phone_screen_state` and `phone_overlay_set` coordinate BSVI's 512×1024 D3D12 3D phone screen (`phonescreen.rs`) with VISE's home grid.
- **VISE Menu Control Panel (`vise-menu.asi` → `vise_menu_get_ext_v1`)**: Lazily registers a **BetterSettings VI** submenu inside VISE's `F5` menu for quick wallpaper/ringtone switching, folder reload, animation toggle, 3D phone overlay toggle, and live diagnostics.
- **Audio & Media**: Native Opus ringtone replacement (`opus-pure` + XAudio2), HTTPS URL wallpaper import, i18n, and `.asi` in-game auto-updater remain fully intact.
