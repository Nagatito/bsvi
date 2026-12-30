# BetterSettings VI (BSVI)

![BetterSettings VI logo beside the wallpaper gallery and ringtone list](assets/readme/banner.png)

**Customize the in-game phone with your own wallpapers and ringtones.**

BetterSettings VI adds a native phone app for managing wallpapers, ringtone
files, and a small set of phone settings. This edition is natively adapted for
**VISE (VI Script Extender)** as a Rust `.asi` plugin (C ABI 1.2–1.11).

**Current version: v0.4.0 (VISE)** · [VISE](https://github.com/letilav0/VISE) · [Compatibility](#port-compatibility)

## Features

![Wallpapers with GIF and HTTPS import support, ringtone previews and trimming, separate settings for Jason and Lucia, and EN and PT-BR support](assets/readme/features.png)

- Use PNG, JPEG, GIF, and WebP wallpapers, with animation support for GIF and WebP. Import files from the mod
  folder or directly from an HTTPS image link.
- Browse collections larger than 32 wallpapers with on-demand thumbnails. Filter
  by favorites or animated wallpapers and manage the folder from the gallery header.
- Crop wallpapers in-game, adjust blur from 0% to 100%, or pick a random
  wallpaper from all images or only favorites each time the phone opens.
- Save wallpaper settings and ringtone choices separately for Jason and Lucia.
- Use MP3 or WAV ringtones, trim longer tracks in the app, and adjust the
  preview volume separately from call volume.
- View release notes and install eligible updates directly from the app.
- Choose English, Brazilian Portuguese, or the game's language from the
  language selector in BSVI Settings.
- Open BSVI from its home-screen app or the native **Third-party plugins**
  button in the phone's Settings screen.

## Port compatibility

| Port / environment | Version tested | Status |
|---|---:|---|
| VISE | ABI 1.6 – 1.11 | Native `.asi` lifecycle (`start_early`, `init`, `shutdown`), `vise.log` output, and VISE-managed hooks with automatic trampoline fallback. |
| VISE (legacy) | ABI 1.2 – 1.5 | Supported using VISE `target_image` with BSVI inline trampolines. |
| VODKA / Clancy / Ignition | VISE-supported builds | App, animated GIF/WebP wallpapers, and native Opus ringtone replacement preserved. |

These results do not guarantee compatibility with every game build or every
fork. Include the VISE, runner, and game versions when reporting a problem.

## Download and install (VISE)

Download `BetterSettings-VISE-v0.4.0-win64.zip` or standalone `BetterSettings.asi`
from your release or GitHub Actions build artifacts.

1. Close the game.
2. Place `BetterSettings.asi` in your VISE `plugins` folder (typically `<runner>\plugins\` or `<runner>\vise\plugins\`).
3. Start the game with VISE active, open the phone, and launch **BSVI** or use the shortcut in the phone's Settings screen.

On first launch, BSVI creates `<plugins>\BSVI` with `Wallpapers` and `Ringtones`
subfolders. If you previously used standalone `mods\BSVI`, existing wallpapers
and ringtones are copied automatically without overwriting.

When an update is available, open **Settings** to read the release notes and
start the download. In-app installation downloads `BetterSettings.asi` (or falls
back to a compatible standalone DLL) and applies safely after you close the game.

The home screen groups **Wallpapers** and **Ringtones** under **Personalization**
and shows the active items below their names. The installed version is in the footer.

## Add wallpapers

Copy PNG, JPEG, GIF or WebP images into `mods/BSVI/Wallpapers`. Select the three-dot
button in the gallery header for **Open folder** and **Reload files**. The
**All**, **Favorites**, and **Live** tabs use **LB/RB** on a controller or
**Q/Tab** on a keyboard. Apply the selected wallpaper with **A** on a controller
or the usual confirm key. Press **X** on a controller or **B** on a keyboard for
**Adjust crop**, **Add to favorites** or **Remove from favorites**, and **Delete**.
Use the **+** tile to import an image from a direct HTTPS URL. The image is
saved in the wallpaper folder.

Animated wallpapers loop while the phone home screen is active,
pause inside apps, and preview in the wallpaper gallery while focused. A yellow
triangle marks images that need cropping. The crop editor uses the first frame. Under **Random**, choose **Live only** to
shuffle just animated wallpapers.
Under **Settings → Wallpapers**, use **Animation FPS** to select **10**, **15**,
**20**, or **25 FPS**, or **Disabled** to show only the first frame. **15 FPS**
is the default. The selected rate caps updates to the phone wallpaper and
gallery preview while keeping the source animation's timing.

**Image quality** sets the texture resolution. **Standard** uses 256 × 512 for
still wallpapers and 128 × 256 for animated frames. **High** uses 512 × 1024 and
256 × 512, respectively. The FPS and quality settings are saved per character.

Animated GIF and WebP files support up to 240 source frames, 4,194,304 canvas
pixels, and 32 MiB per file. Playback samples up to 48 frames. The 64 MiB texture cache
reclaims frames from previously used wallpapers, crops, blur levels and quality settings.
A red triangle marks wallpapers whose decoded frames and retained texture
pixels can together exceed 32 MiB at the selected image quality.

BSVI scales and crops supported images to fit the
phone screen. Non-vertical images are marked with a warning because cropping
may remove more of the image. Changes apply to the protagonist currently selected
in-game.

## Add and select ringtones

Copy MP3 or WAV files into `mods/BSVI/Ringtones`, then open **Ringtones** in
BSVI. Apply the selected ringtone and hear a preview with **A** on a controller
or the usual confirm key. Press **X** on a controller or **B** on a keyboard for
**Adjust clip** or **Delete**. Deleting a custom ringtone removes its file and restores
the original ringtone for any protagonist who was using it. The clip editor lets you choose and
preview a section up to 19.68 seconds long. The selected file and clip are
saved separately for each protagonist. Adjust **Settings → Ringtones → Preview
volume** to change previews in both the list and clip editor. Incoming calls
follow the game's volume.

To hear the custom ringtone in normal gameplay, select **Dreamy** (shown as
**Onírico** in Brazilian Portuguese) in the game's native ringtone settings.
Choose **Original ringtone** in BSVI to restore the game's sound.

## Settings and saved data

BSVI settings and logs are stored under:

```text
%LOCALAPPDATA%\BetterSettings\
```

This folder is separate from the mod installation, so settings are retained
when the DLL is updated or removed. Wallpaper and ringtone files remain in
`mods/BSVI/` and are not bundled with the mod.

Under **Settings → Language**, confirm to open the list, move up or down to
highlight a language, then confirm again to apply it. Back closes the list.
The language setting is app-wide. Wallpaper, blur, random selection, and
ringtone choices are stored per protagonist where applicable.

## Troubleshooting

- **The app or shortcut is missing:** confirm `BetterSettings.dll` is in the
  active loader's `mods` folder and that only one BSVI DLL is enabled.
- **Custom files are not listed:** check that the files are in the exact
  `mods/BSVI/Wallpapers` or `mods/BSVI/Ringtones` folder and use PNG/JPEG/GIF/WebP for
  wallpapers or MP3/WAV for ringtones. Reopen the relevant gallery to refresh.
- **The game build or loader differs:** check the tested versions in
  [Port compatibility](#port-compatibility). VISE is not required.
- **Ringtone service unavailable:** previews can still play while calls use the
  game's ringtone. Check the log for `stock audio retained`. If the log says
  `audio.rpf` could not be found, set `BSVI_GAME_DIR` to the folder containing
  the original archive before launching the port.
- **Reporting a problem:** attach `%LOCALAPPDATA%\BetterSettings\logs\bsvi.log`
  and include the loader and game versions. Review the log first and remove
  personal information, such as Windows account names or local file paths.

## Building from source

The build targets Windows x64 with the MSVC toolchain. Install Rust stable, the
`x86_64-pc-windows-msvc` target, Visual Studio C++ x64 build tools, Python, and
Pillow. Then run from PowerShell:

```powershell
rustup target add x86_64-pc-windows-msvc
python -m pip install Pillow
.\scripts\build.ps1
```

The script compiles the Rust `cdylib` and stages `BetterSettings.asi` under
`builds/v0.4.0-vise/`. You can also trigger `.github/workflows/build-vise-asi.yml`
in GitHub Actions to build, test, verify exports (`dumpbin /exports`), and
download a ready-to-drop VISE ZIP package automatically.

## How it works

BSVI is a native Rust DLL. It registers and draws its app within the game's
phone interface, reads custom image and audio files from its own `mods/BSVI`
folder, and stores preferences under the user's local application data. The
wallpaper crop editor and ringtone clip editor work in-game; no separate
conversion utility is required.

The ringtone replacement uses the game's built-in **Dreamy** ringtone path.
BSVI prepares the chosen audio in memory and supplies replacement audio to the
game's existing audio decoder. It does not replace the game's audio archive.

## Credits and license

BetterSettings VI is licensed under **GPL-3.0-or-later**. See the
[LICENSE](LICENSE) file. This lets users run, study, modify, and redistribute
the mod under the terms of the GPL. If you distribute a built DLL, provide
the corresponding source for that version under the same license.

The phone-screen renderer in `src/phonescreen.rs` is adapted from PandaMart's
`crates/phonemod-hle/src/phonescreen.rs`. That code is licensed under
GPL-3.0-or-later; the license text is included at
[`licenses/PandaMart-GPL-3.0.txt`](licenses/PandaMart-GPL-3.0.txt). The
`opus-pure` dependency and its license and attribution are included under
`vendor/opus-pure/`.

portwatch-verify-mxgjgj2lfusu
