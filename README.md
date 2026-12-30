# BetterSettings VI (BSVI)

![BetterSettings VI logo beside the wallpaper gallery and ringtone list](assets/readme/banner.png)

**Customize the in-game GTA VI phone with your own static or animated wallpapers and custom ringtones.**

BetterSettings VI adds a native 3D phone app for managing wallpapers, ringtones, and per-character phone preferences. Starting after **v0.4.0**, BetterSettings VI is built natively for **[VISE (VI Script Extender)](https://github.com/letilav0/VISE)** as a Rust `.asi` plugin using the official VISE GameUI SDK.

> [!IMPORTANT]
> **Looking for the legacy standalone DLL (`mods/BetterSettings.dll`)?**
> Version **[v0.4.0](https://github.com/Nagatito/bsvi/releases/tag/v0.4.0)** was the final standalone native `.dll` release (without VISE). It remains available on the Releases page, **but is no longer maintained and will not receive future updates**. All new releases require **VISE** and install as `plugins/BetterSettings.asi`.

---

## Features

![Wallpapers with GIF and HTTPS import support, ringtone previews and trimming, separate settings for Jason and Lucia, and EN and PT-BR support](assets/readme/features.png)

- **Static & Animated Wallpapers:** Supports PNG, JPEG, GIF, and WebP (including animated GIF/WebP playback on the phone home screen). Import files locally or directly from an HTTPS image URL.
- **In-Game Customization:** Crop wallpapers in-game, adjust blur from `0%` to `100%` (saved instantly and applied live without closing and reopening the phone), choose image quality (`Standard` / `High`), cap animation FPS (`10`–`25 FPS` or `Disabled`), and shuffle wallpapers (`All`, `Favorites`, or `Live only`) on phone open.
- **Wallpaper Collections:** Browse collections with on-demand thumbnails, tabs (`All`, `Favorites`, `Live`), and quick folder reload from the gallery header.
- **Custom Ringtones:** Use MP3 or WAV files, preview and trim clips up to `19.68s` in-game, and configure preview volume independently from call volume.
- **Per-Character Profiles:** Wallpaper, blur, quality, rotation, FPS, and ringtone preferences are saved separately for **Jason** and **Lucia**.
- **Settings File:** All preferences are stored in a single `%LOCALAPPDATA%\BetterSettings\settings.ini` file with automatic migration from older versions.
- **Optional VISE Menu Integration:** When `vise-menu.asi` is present, quick toggles and shortcuts appear inside the VISE Menu (`F5`).
- **In-App Updater & Localization:** View release notes and install stable `.asi` updates from inside BSVI Settings. Available in **English**, **Português (Brasil)**, or **Automatic** (follows game language).

---

## Compatibility

| Environment | Tested Version | Status |
|---|---|---|
| **VISE** | 1.2.2 | Required. Uses native VISE GameUI (`phone_app_add`, `phone_wallpaper_set`, `picture_rgba`) on a cooperative script fiber — zero phone memory hook collisions. |
| **Suspect Native** | 3.2.0 | Fully supported and tested by myself |
| **LarpMoreBetter** | 0.8.1+ | Supported, tested by @jamiecross1477 |
| **Other VISE Runners** | GTA VI 1.0.2.1 builds | Compatible wherever VISE GameUI is available. |
| **Standalone DLL (Legacy)** | **v0.4.0** | Discontinued. Available in [v0.4.0 release](https://github.com/Nagatito/bsvi/releases/tag/v0.4.0); no further updates or bug fixes. |

> Compatibility can vary across game builds and forks. Always include your runner, VISE, and game versions when reporting an issue.

---

## Installation (VISE)

1. Make sure **[VISE](https://github.com/letilav0/VISE)** is installed and working with your runner.
2. Close the game.
3. Download **`BetterSettings.asi`** from the [latest release](https://github.com/Nagatito/bsvi/releases/latest).
4. Place `BetterSettings.asi` inside your VISE `plugins` folder (typically `<runner>\plugins\` or `<runner>\vise\plugins\`).
5. Launch the game, open the phone, and open the **BetterSettings** app from the home screen.

### Upgrading from Legacy v0.4.0 (`mods/BetterSettings.dll`)

> [!NOTE]
> The built-in updater inside v0.4.0 cannot migrate from `mods/BetterSettings.dll` to VISE `plugins/BetterSettings.asi`. Please migrate manually once:

1. Remove `BetterSettings.dll` from your old `mods\` folder so two copies do not conflict.
2. Install VISE and place `BetterSettings.asi` into your VISE `plugins\` folder.
3. Launch the game once — BSVI will automatically:
   - Copy your existing wallpapers and ringtones from `mods\BSVI\` into `plugins\BSVI\` (without overwriting).
   - Migrate all legacy `.txt` files from `%LOCALAPPDATA%\BetterSettings\` into a single `settings.ini` and clean up the old files.

### In-App Updates (VISE editions)

Once running the `.asi` version, open **Settings** in the BetterSettings phone app whenever an update badge appears to view release notes and install new stable releases automatically. The new `BetterSettings.asi` is verified via SHA-256 and swapped into `plugins\` safely after you close the game.

---

## Using Wallpapers

Place PNG, JPEG, GIF, or WebP files in:

```text
<plugins>\BSVI\Wallpapers\
```

- Open the **⋯** menu in the gallery header to **Open folder** or **Reload files**, or select the **+** tile to import directly from an HTTPS image URL.
- **Navigation & Controls:**
  - **Tabs (`All` / `Favorites` / `Live`):** `LB / RB` (controller) or `Q / Tab` (keyboard)
  - **Apply:** `A` (controller) or `Enter` / `Space` (keyboard)
  - **Options (`Adjust crop`, `Favorite`, `Delete`):** `X` (controller) or `B` (keyboard)
- **Settings → Wallpapers:**
  - **Blur (`0%` – `100%`):** Saves as you move the slider and refreshes the phone wallpaper live as soon as you exit BetterSettings.
  - **Image quality:** `Standard` (`256×512` still / `128×256` animated) or `High` (`512×1024` still / `256×512` animated).
  - **Animation FPS:** `Disabled`, `10`, `15` *(default)*, `20`, or `25 FPS`.
  - **Random:** `Disabled`, `All wallpapers`, `Favorites only`, or `Live only`.

> Animated GIF/WebP files support up to 240 source frames, 4,194,304 canvas pixels, and 32 MiB per file (playback samples up to 48 frames). Non-vertical images show a yellow warning triangle for cropping; high-memory animated images show a red warning triangle.

---

## Using Ringtones

Place MP3 or WAV files in:

```text
<plugins>\BSVI\Ringtones\
```

1. Open **Ringtones** in BetterSettings and press **A** / **Enter** to apply and preview a track.
2. Press **X** / **B** to **Adjust clip** (up to `19.68s`) or **Delete**.
3. In GTA VI's native phone sound settings, select **Dreamy** (**Onírico** in PT-BR) so incoming calls use your custom ringtone. Choose **Original ringtone** inside BSVI to restore stock audio.
4. Preview volume can be adjusted separately under **Settings → Ringtones → Preview volume**; incoming calls follow the game's volume.

If BSVI cannot auto-detect `audio.rpf`, select your GTA VI folder directly under **Settings → Ringtones → Game folder** (or set the `BSVI_GAME_DIR` environment variable).

---

## Settings & Logs

All configuration and logs are stored outside the game folder so they survive updates and reinstalls:

```text
%LOCALAPPDATA%\BetterSettings\settings.ini
%LOCALAPPDATA%\BetterSettings\logs\bsvi.log
```

Media files stay in `<plugins>\BSVI\Wallpapers\` and `<plugins>\BSVI\Ringtones\`.

---

## Troubleshooting

- **BetterSettings tile does not appear on the phone:** Confirm VISE is loading plugins and that `BetterSettings.asi` is inside the active VISE `plugins\` folder (and no old `mods\BetterSettings.dll` remains).
- **Custom wallpapers or ringtones do not show up:** Verify files are inside `<plugins>\BSVI\Wallpapers\` (PNG/JPEG/GIF/WebP) or `<plugins>\BSVI\Ringtones\` (MP3/WAV) and use **Reload files** in the gallery menu.
- **Ringtone previews play, but calls still use the default tone:** Make sure **Dreamy** (*Onírico*) is selected in the game's native ringtone settings, and verify **Game folder** (`audio.rpf`) is set in **Settings → Ringtones**.
- **Reporting a bug:** Attach `%LOCALAPPDATA%\BetterSettings\logs\bsvi.log` along with your runner, VISE, and game versions. Remove any personal paths or Windows usernames from the log before sharing.

---

## Building from Source

Requires Windows x64, Rust stable (`x86_64-pc-windows-msvc`), Visual Studio C++ x64 build tools, Python 3, and Pillow:

```powershell
rustup target add x86_64-pc-windows-msvc
python -m pip install Pillow
.\scripts\build.ps1
```

The compiled `BetterSettings.asi` is staged under `builds\`.

---

## How It Works

BetterSettings VI is a native Rust `cdylib` compiled as a VISE `.asi` plugin:

- **Phone UI & Wallpapers:** Registers its app tile and manages static/animated phone wallpapers through VISE's official GameUI C ABI on a cooperative script fiber, while drawing the 512×1024 in-app interface directly to the 3D phone screen via D3D12.
- **Ringtones:** Encodes your selected MP3/WAV clip to Opus in memory and swaps audio packets dynamically along the game's **Dreamy** ringtone path without modifying `audio.rpf`.

---

## Credits & License

BetterSettings VI is licensed under **GPL-3.0-or-later**. See [LICENSE](LICENSE) for details.

- The D3D12 phone-screen renderer (`src/phonescreen.rs`) is adapted from PandaMart's `crates/phonemod-hle/src/phonescreen.rs` under GPL-3.0-or-later ([`licenses/PandaMart-GPL-3.0.txt`](licenses/PandaMart-GPL-3.0.txt)).
- The `opus-pure` dependency and its attribution are included under [`vendor/opus-pure/`](vendor/opus-pure/).
- Built for [VISE (VI Script Extender)](https://github.com/letilav0/VISE).

portwatch-verify-mxgjgj2lfusu
