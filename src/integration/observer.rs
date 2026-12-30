//! Native VISE Developer SDK 1.2.2 integration engine for BetterSettings VI.
//!
//! Replaces all 10 legacy BSVI phone/picture/text memory hooks with VISE's official
//! `vise_core_get_gameui_api` (`vise_gameui_api_v1`) executed inside a cooperative
//! VISE script fiber (`register_script` / `script_wait`), paired with the `vise-menu.asi`
//! Extension ABI 1.2 control panel and BSVI's 512x1024 D3D12 3D phone renderer.

use std::borrow::Cow;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::pe_scan::read_memory;
use crate::import_image::{GifFrame, gif_frame_at, next_gif_tick};
use crate::vise::{ViseStatus, disable_control_actions, joaat32};
use crate::vise_gameui::GameUi;
use crate::vise_menu::{self, MenuCommand};
use crate::wallpaper::{self, AnimationFps, ImageQuality, Protagonist, Setting, Wallpaper};

/// Embedded 512x512 RGBA8 BetterSettings app tile icon compiled by `build.rs`.
const BSVI_ICON_RGBA: &[u8; 512 * 512 * 4] = include_bytes!(concat!(env!("OUT_DIR"), "/bsvi.rgba"));

/// Stock GTA VI 1.0.2.1 phone wallpaper keys documented by VISE (`docs/ui/pictures.md`).
const STOCK_WALLPAPER_JASON: u64 = 0xC58E_8A5D_4654_2B25;
const STOCK_WALLPAPER_LUCIA: u64 = 0x54F1_60E4_511C_F7A3;

/// Debounce after clicking the 3D phone tile so the launch press does not immediately confirm row 0.
const LAUNCH_INPUT_DEBOUNCE: Duration = Duration::from_millis(240);

/// Grace period after closing BetterSettings from its Home tab so releasing B/Back
/// returns cleanly to the GTA VI phone home screen instead of closing the phone.
const CLOSE_INPUT_GRACE: Duration = Duration::from_millis(280);

/// Grace delay before calling `picture_release` on superseded wallpaper keys so
/// VISE's 30-frame GPU retirement window passes cleanly.
const TEXTURE_RELEASE_DELAY: Duration = Duration::from_millis(1200);
const TEXTURE_RELEASE_RETRY: Duration = Duration::from_millis(500);

/// Maximum animated frames pre-uploaded into VISE's TxdStore per fiber tick
/// to keep frame pacing smooth with zero stutter.
const ANIM_UPLOAD_BUDGET_PER_TICK: usize = 2;

/// Maximum resident static `(wallpaper, blur, quality)` texture keys kept in VISE's
/// TxdStore so changing blur/quality/wallpapers allocates fresh guest VRAM addresses
/// instead of freeing and reusing an earlier address whose host GPU cache still holds
/// stale pixels in Suspect Native / LarpMoreBetter.
const MAX_STATIC_WP_CACHE: usize = 24;

/// Soft VRAM budget (~96 MiB) for cached static wallpaper variants across quality tiers.
const MAX_STATIC_WP_BYTES: usize = 96 * 1024 * 1024;

/// Fiber ticks to wait after `phone_overlay_set(false)` before applying a queued
/// wallpaper change so GTA VI's home screen is visibly restored when `phone_wallpaper_set`
/// triggers `phone_notify_field`.
const POST_CLOSE_SYNC_TICKS: u8 = 2;

/// GTA VI PAD control action hashes disabled every frame while the BetterSettings
/// 3D phone screen is open (and briefly after closing) so pressing B/Back navigates
/// back one tab instead of closing the entire phone, and D-Pad/A never leak to the
/// underlying phone home grid.
const PHONE_SUPPRESSED_CONTROLS: &[u32] = &[
    joaat32("INPUT_CELLPHONE_UP"),
    joaat32("INPUT_CELLPHONE_DOWN"),
    joaat32("INPUT_CELLPHONE_LEFT"),
    joaat32("INPUT_CELLPHONE_RIGHT"),
    joaat32("INPUT_CELLPHONE_SELECT"),
    joaat32("INPUT_CELLPHONE_CANCEL"),
    joaat32("INPUT_CELLPHONE_OPTION"),
    joaat32("INPUT_CELLPHONE_EXTRA_OPTION"),
    joaat32("INPUT_CELLPHONE_SCROLL_FORWARD"),
    joaat32("INPUT_CELLPHONE_SCROLL_BACKWARD"),
    joaat32("INPUT_PHONE"),
    joaat32("INPUT_PHONE_CANCEL"),
    joaat32("INPUT_PHONE_ACCEPT"),
    joaat32("INPUT_PHONE_UP"),
    joaat32("INPUT_PHONE_DOWN"),
    joaat32("INPUT_PHONE_LEFT"),
    joaat32("INPUT_PHONE_RIGHT"),
    joaat32("INPUT_FRONTEND_UP"),
    joaat32("INPUT_FRONTEND_DOWN"),
    joaat32("INPUT_FRONTEND_LEFT"),
    joaat32("INPUT_FRONTEND_RIGHT"),
    joaat32("INPUT_FRONTEND_ACCEPT"),
    joaat32("INPUT_FRONTEND_CANCEL"),
    joaat32("INPUT_FRONTEND_X"),
    joaat32("INPUT_FRONTEND_Y"),
    joaat32("INPUT_FRONTEND_LB"),
    joaat32("INPUT_FRONTEND_RB"),
    joaat32("INPUT_FRONTEND_LT"),
    joaat32("INPUT_FRONTEND_RT"),
    joaat32("INPUT_FRONTEND_LS"),
    joaat32("INPUT_FRONTEND_RS"),
    joaat32("INPUT_FRONTEND_PAUSE"),
    joaat32("INPUT_FRONTEND_PAUSE_ALTERNATE"),
    joaat32("INPUT_GAME_MENU_UP"),
    joaat32("INPUT_GAME_MENU_DOWN"),
    joaat32("INPUT_GAME_MENU_LEFT"),
    joaat32("INPUT_GAME_MENU_RIGHT"),
    joaat32("INPUT_GAME_MENU_ACCEPT"),
    joaat32("INPUT_GAME_MENU_CANCEL"),
    joaat32("INPUT_GAME_MENU_OPTION"),
    joaat32("INPUT_GAME_MENU_EXTRA_OPTION"),
    joaat32("INPUT_GAME_MENU_TAB_LEFT"),
    joaat32("INPUT_GAME_MENU_TAB_RIGHT"),
    joaat32("INPUT_UI_ACCEPT"),
    joaat32("INPUT_UI_CANCEL"),
    joaat32("INPUT_UI_UP"),
    joaat32("INPUT_UI_DOWN"),
    joaat32("INPUT_UI_LEFT"),
    joaat32("INPUT_UI_RIGHT"),
    joaat32("INPUT_CONTEXT"),
    joaat32("INPUT_CONTEXT_SECONDARY"),
    joaat32("INPUT_RELOAD"),
    joaat32("INPUT_MELEE_ATTACK_LIGHT"),
    joaat32("INPUT_VEH_CIN_CAM"),
];

static LOG: OnceLock<PathBuf> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static FIBER_EXITED: AtomicBool = AtomicBool::new(true);

static PLAYER_GETTER: AtomicUsize = AtomicUsize::new(0);
static LANGUAGE_GETTER: AtomicUsize = AtomicUsize::new(0);
static SWAP_GETTER: AtomicUsize = AtomicUsize::new(0);

type DecodedAnimation = (usize, ImageQuality, Option<Arc<[GifFrame]>>);
static ANIM_RESULT: Mutex<Option<DecodedAnimation>> = Mutex::new(None);
static ANIM_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

fn mean_rgb_delta(a: &[u8], b: &[u8]) -> u32 {
    let mut sum = 0u64;
    let mut count = 0u64;
    for (pa, pb) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        sum += u64::from(pa[0].abs_diff(pb[0]))
            + u64::from(pa[1].abs_diff(pb[1]))
            + u64::from(pa[2].abs_diff(pb[2]));
        count += 3;
    }
    if count == 0 {
        0
    } else {
        (sum / count) as u32
    }
}

pub(crate) fn log_event(message: &str) {
    crate::vise::log_info(message);
    if let Some(path) = LOG.get() {
        crate::append_log(path, message);
    }
}

fn suppress_phone_controls() {
    disable_control_actions(&[0, 2], PHONE_SUPPRESSED_CONTROLS, true);
}

fn stock_wallpaper_key(person: Option<Protagonist>) -> u64 {
    match person {
        Some(Protagonist::Lucia) => STOCK_WALLPAPER_LUCIA,
        _ => STOCK_WALLPAPER_JASON,
    }
}

pub(super) fn cell(address: u64) -> Option<u64> {
    let mut bytes = [0u8; 8];
    read_memory(usize::try_from(address).ok()?, &mut bytes).then(|| u64::from_le_bytes(bytes))
}

fn read_fixed<const N: usize>(address: u64) -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    read_memory(usize::try_from(address).ok()?, &mut bytes).then_some(bytes)
}

fn verified_target(image: usize, wrapper: usize, target: usize) -> usize {
    if image == 0 {
        return 0;
    }
    let Some(bytes) = read_fixed::<128>((image + wrapper) as u64) else {
        return 0;
    };
    bytes
        .windows(5)
        .enumerate()
        .any(|(i, insn)| {
            if !matches!(insn[0], 0xe8 | 0xe9) {
                return false;
            }
            let rel = i32::from_le_bytes(insn[1..].try_into().unwrap()) as isize;
            (wrapper + i + 5).wrapping_add_signed(rel) == target
        })
        .then_some(image + target)
        .unwrap_or(0)
}

fn probe_readonly_getters(image: usize) {
    if image == 0 {
        return;
    }
    let language_wrapper = verified_target(image, 0x03E9_3220, 0x03E9_4010);
    let language = (language_wrapper != 0)
        .then(|| verified_target(image, 0x03E9_4010, 0x0195_FAC0))
        .unwrap_or(0);
    LANGUAGE_GETTER.store(language, Ordering::Release);
    if language == 0 {
        log_event("BSVI: game language getter signature not confirmed (using saved/default locale)");
    }

    let player = verified_target(image, 0x0450_0A90, 0x020F_4D80);
    PLAYER_GETTER.store(player, Ordering::Release);
    SWAP_GETTER.store(
        verified_target(image, 0x03E8_6CF0, 0x03EB_0740),
        Ordering::Release,
    );
    if player == 0 {
        log_event("BSVI: protagonist getter signature not confirmed (defaulting to Jason profile)");
    }
}

fn swap_in_progress() -> bool {
    let swap = SWAP_GETTER.load(Ordering::Acquire);
    if swap == 0 {
        return false;
    }
    // SAFETY: Verified 1.0.2.1 read-only getter called on the game script thread.
    let get: unsafe extern "system" fn() -> u8 = unsafe { std::mem::transmute(swap) };
    (unsafe { get() }) != 0
}

fn update_protagonist() -> bool {
    if swap_in_progress() {
        return false;
    }
    let address = PLAYER_GETTER.load(Ordering::Acquire);
    let protagonist = if address == 0 {
        wallpaper::protagonist().or(Some(Protagonist::Jason))
    } else {
        // SAFETY: Verified 1.0.2.1 read-only getter called on the game script thread.
        let get: unsafe extern "system" fn(u8) -> u32 = unsafe { std::mem::transmute(address) };
        Protagonist::from_hash(unsafe { get(0) })
    };
    let changed = wallpaper::detect(protagonist);
    if changed {
        log_event(&format!("BSVI: active protagonist {:?}", protagonist));
    }
    changed
}

fn update_language() -> bool {
    let address = LANGUAGE_GETTER.load(Ordering::Acquire);
    if address == 0 {
        return false;
    }
    // SAFETY: Verified 1.0.2.1 read-only getter called on the game script thread.
    let get: unsafe extern "system" fn(*mut u32) = unsafe { std::mem::transmute(address) };
    let mut hash = 0u32;
    unsafe { get(&mut hash) };
    let changed = crate::locale::update(hash);
    if changed {
        log_event(&format!("BSVI: game language 0x{hash:08X}"));
    }
    changed
}

#[cfg(windows)]
mod input {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Gamepad {
        buttons: u16,
        left_trigger: u8,
        right_trigger: u8,
        left_x: i16,
        left_y: i16,
        right_x: i16,
        right_y: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct XInputState {
        packet_number: u32,
        gamepad: Gamepad,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
        fn GetAsyncKeyState(vkey: i32) -> i16;
    }

    #[link(name = "xinput")]
    unsafe extern "system" {
        fn XInputGetState(user_index: u32, state: *mut XInputState) -> u32;
    }

    const VK_RBUTTON: i32 = 0x02;
    const VK_BACK: i32 = 0x08;
    const VK_RETURN: i32 = 0x0D;
    const VK_ESCAPE: i32 = 0x1B;
    const VK_SPACE: i32 = 0x20;
    const XINPUT_GAMEPAD_A: u16 = 0x1000;
    const XINPUT_GAMEPAD_B: u16 = 0x2000;

    fn is_game_foreground() -> bool {
        // SAFETY: Standard Win32 window queries.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        pid == std::process::id()
    }

    pub fn poll_confirm_back(typing_text: bool) -> (bool, bool) {
        if !is_game_foreground() {
            return (false, false);
        }
        let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } < 0;
        let mut confirm = down(VK_RETURN) || (!typing_text && down(VK_SPACE));
        let mut back = down(VK_ESCAPE) || (!typing_text && (down(VK_BACK) || down(VK_RBUTTON)));

        for index in 0..4 {
            let mut state = XInputState::default();
            // SAFETY: Valid output buffer for XInputGetState.
            if unsafe { XInputGetState(index, &mut state) } == 0 {
                if state.gamepad.buttons & XINPUT_GAMEPAD_A != 0 {
                    confirm = true;
                }
                if state.gamepad.buttons & XINPUT_GAMEPAD_B != 0 {
                    back = true;
                }
                break;
            }
        }
        (confirm, back)
    }
}

#[cfg(not(windows))]
mod input {
    pub fn poll_confirm_back(_typing_text: bool) -> (bool, bool) {
        (false, false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AppliedSig {
    wallpaper_id: Option<usize>,
    blur: u8,
    quality: ImageQuality,
    animation_fps: AnimationFps,
    enabled: bool,
    protagonist: Option<Protagonist>,
}

struct StaticWpEntry {
    cache_key: (usize, u8, ImageQuality),
    pic_key: u64,
    bytes: usize,
}

struct FiberState {
    ui: Option<GameUi>,
    icon_key: u64,
    app_id: u32,
    app_open: bool,
    opened_at: Option<Instant>,
    logged_first_open_tick: bool,
    suppress_phone_until: Option<Instant>,
    prev_confirm: bool,
    prev_back: bool,
    last_home_active: bool,
    last_fill_gen: u64,

    // Static wallpaper state (resident LRU cache prevents guest VRAM address reuse)
    wp_generation: u64,
    active_wp_key: u64,
    active_static_key: u64,
    static_wp_cache: Vec<StaticWpEntry>,
    applied_sig: Option<AppliedSig>,
    wallpaper_dirty: bool,
    last_settings_rev: u64,
    post_close_sync_ticks: u8,
    pending_releases: Vec<(u64, Instant)>,

    // Animated wallpaper state (pre-uploaded frame keys + exact GIF/WebP delay_ms clock)
    anim_item: Option<(usize, u8, ImageQuality)>,
    anim_source: Option<Arc<Wallpaper>>,
    anim_frames: Option<Arc<[GifFrame]>>,
    anim_keys: Vec<u64>,
    deferred_anim_releases: Vec<u64>,
    anim_gen: u64,
    anim_started: Option<Instant>,
    anim_next_tick: Option<Instant>,
    anim_last_frame: Option<usize>,
    anim_logged_ready: bool,
    anim_first_delta: u32,
    anim_last_delta: u32,
    anim_logged_set_err: bool,

    last_update_dot: bool,
    retry_cooldown: u32,
    menu_probe_ticks: u32,
    last_menu_sig: String,
}

impl FiberState {
    fn new() -> Self {
        Self {
            ui: None,
            icon_key: 0,
            app_id: 0,
            app_open: false,
            opened_at: None,
            logged_first_open_tick: false,
            suppress_phone_until: None,
            prev_confirm: false,
            prev_back: false,
            last_home_active: false,
            last_fill_gen: 0,
            wp_generation: 1,
            active_wp_key: 0,
            active_static_key: 0,
            static_wp_cache: Vec::new(),
            applied_sig: None,
            wallpaper_dirty: true,
            last_settings_rev: wallpaper::settings_revision(),
            post_close_sync_ticks: 0,
            pending_releases: Vec::new(),
            anim_item: None,
            anim_source: None,
            anim_frames: None,
            anim_keys: Vec::new(),
            deferred_anim_releases: Vec::new(),
            anim_gen: 1,
            anim_started: None,
            anim_next_tick: None,
            anim_last_frame: None,
            anim_logged_ready: false,
            anim_first_delta: 0,
            anim_last_delta: 0,
            anim_logged_set_err: false,
            last_update_dot: false,
            retry_cooldown: 0,
            menu_probe_ticks: 0,
            last_menu_sig: String::new(),
        }
    }

    fn current_sig(selection: Option<&Arc<Wallpaper>>) -> AppliedSig {
        let settings = wallpaper::settings();
        AppliedSig {
            wallpaper_id: selection.map(|w| w.id),
            blur: settings.blur,
            quality: settings.quality,
            animation_fps: settings.animation_fps,
            enabled: settings.enabled,
            protagonist: wallpaper::protagonist(),
        }
    }

    fn is_key_pinned(&self, key: u64) -> bool {
        key == 0
            || key == self.icon_key
            || key == self.active_wp_key
            || key == self.active_static_key
            || self.anim_keys.contains(&key)
            || self.deferred_anim_releases.contains(&key)
            || self.static_wp_cache.iter().any(|entry| entry.pic_key == key)
    }

    fn retire_key(&mut self, key: u64) {
        if self.is_key_pinned(key) {
            return;
        }
        if !self.pending_releases.iter().any(|(existing, _)| *existing == key) {
            self.pending_releases
                .push((key, Instant::now() + TEXTURE_RELEASE_DELAY));
        }
    }

    fn flush_deferred_anim_releases(&mut self) {
        let old = std::mem::take(&mut self.deferred_anim_releases);
        for key in old {
            self.retire_key(key);
        }
    }

    fn static_cache_bytes(&self) -> usize {
        self.static_wp_cache.iter().map(|entry| entry.bytes).sum()
    }

    fn evict_oldest_static_cache(&mut self) -> bool {
        let Some(idx) = self
            .static_wp_cache
            .iter()
            .position(|entry| {
                entry.pic_key != self.active_wp_key && entry.pic_key != self.active_static_key
            })
        else {
            return false;
        };
        let evicted = self.static_wp_cache.remove(idx);
        self.retire_key(evicted.pic_key);
        true
    }

    fn enforce_static_cache_budget(&mut self) {
        while self.static_wp_cache.len() > MAX_STATIC_WP_CACHE
            || self.static_cache_bytes() > MAX_STATIC_WP_BYTES
        {
            if !self.evict_oldest_static_cache() {
                break;
            }
        }
    }

    fn reclaim_txd_slots(&mut self, ui: &GameUi) {
        self.flush_deferred_anim_releases();
        for _ in 0..4 {
            if !self.evict_oldest_static_cache() {
                break;
            }
        }
        self.drain_pending_releases(ui);
    }

    fn drain_pending_releases(&mut self, ui: &GameUi) {
        if self.pending_releases.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut released_this_tick = 0usize;
        let mut i = 0usize;
        while i < self.pending_releases.len() && released_this_tick < 8 {
            let (key, ready_at) = self.pending_releases[i];
            if self.is_key_pinned(key) {
                self.pending_releases.swap_remove(i);
                continue;
            }
            if now < ready_at {
                i += 1;
                continue;
            }
            released_this_tick += 1;
            match ui.picture_release(key) {
                ViseStatus::ErrUnavailable => {
                    // VISE's 30-frame GPU retirement window is still active; retry shortly.
                    self.pending_releases[i].1 = now + TEXTURE_RELEASE_RETRY;
                    i += 1;
                }
                _ => {
                    self.pending_releases.swap_remove(i);
                }
            }
        }
    }

    fn clear_animation(&mut self, defer_release: bool) {
        self.anim_item = None;
        self.anim_source = None;
        self.anim_frames = None;
        self.anim_started = None;
        self.anim_next_tick = None;
        self.anim_last_frame = None;
        self.anim_logged_ready = false;
        self.anim_first_delta = 0;
        self.anim_last_delta = 0;
        self.anim_logged_set_err = false;
        let old_keys = std::mem::take(&mut self.anim_keys);
        if defer_release {
            // Keep old animation VRAM blocks occupied until the replacement animation
            // finishes uploading so newly blurred frames land at fresh guest addresses.
            for key in old_keys {
                if key != 0 && !self.deferred_anim_releases.contains(&key) {
                    self.deferred_anim_releases.push(key);
                }
            }
        } else {
            for key in old_keys {
                self.retire_key(key);
            }
            self.flush_deferred_anim_releases();
        }
    }

    /// Uploads or reuses a cached static RGBA8 wallpaper texture under a unique monotonic
    /// name (`bsvi_wp_<gen>`). Keeping recent variants resident prevents guest VRAM address
    /// reuse so host GPU texture caches never display stale pre-blur pixels.
    fn upload_and_apply_static(
        &mut self,
        ui: &GameUi,
        cache_key: (usize, u8, ImageQuality),
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<(u64, bool), String> {
        if let Some(pos) = self
            .static_wp_cache
            .iter()
            .position(|entry| entry.cache_key == cache_key)
        {
            let entry = self.static_wp_cache.remove(pos);
            let key = entry.pic_key;
            self.static_wp_cache.push(entry);
            let status = ui.phone_wallpaper_set(key);
            if status != ViseStatus::Ok {
                return Err(format!("phone_wallpaper_set({key:#018X}) failed: {status:?}"));
            }
            let prev_active = self.active_wp_key;
            self.active_wp_key = key;
            self.active_static_key = key;
            self.retire_key(prev_active);
            return Ok((key, true));
        }

        // Free any ready non-cached retired textures before allocating a new slot.
        self.drain_pending_releases(ui);

        let generation = self.wp_generation;
        self.wp_generation = self.wp_generation.wrapping_add(1).max(1);
        let name = format!("bsvi_wp_{generation}");

        let key = match ui.picture_rgba(&name, width, height, pixels) {
            Ok(key) => key,
            Err(ViseStatus::ErrOutOfMemory) => {
                self.reclaim_txd_slots(ui);
                ui.picture_rgba(&name, width, height, pixels)
                    .map_err(|st| format!("picture_rgba({name}) failed: {st:?}"))?
            }
            Err(st) => return Err(format!("picture_rgba({name}) failed: {st:?}")),
        };
        let status = ui.phone_wallpaper_set(key);
        if status != ViseStatus::Ok {
            let _ = ui.picture_release(key);
            return Err(format!("phone_wallpaper_set({key:#018X}) failed: {status:?}"));
        }

        let prev_active = self.active_wp_key;
        self.active_wp_key = key;
        self.active_static_key = key;
        self.static_wp_cache.push(StaticWpEntry {
            cache_key,
            pic_key: key,
            bytes: pixels.len(),
        });
        self.enforce_static_cache_budget();
        self.retire_key(prev_active);
        Ok((key, false))
    }

    fn apply_wallpaper(
        &mut self,
        ui: &GameUi,
        selection: Option<&Arc<Wallpaper>>,
    ) -> Result<(), String> {
        let settings = wallpaper::settings();
        let sig = Self::current_sig(selection);
        let will_animate = selection.is_some_and(|item| {
            settings.enabled && item.is_animated() && settings.animation_fps != AnimationFps::Off
        });
        self.clear_animation(will_animate);

        let Some(item) = selection.filter(|_| settings.enabled) else {
            let stock_key = stock_wallpaper_key(wallpaper::protagonist());
            let st = ui.phone_wallpaper_set(stock_key);
            if st != ViseStatus::Ok {
                return Err(format!("restore stock wallpaper failed: {st:?}"));
            }
            let prev_active = self.active_wp_key;
            self.active_wp_key = 0;
            self.active_static_key = 0;
            self.retire_key(prev_active);
            self.applied_sig = Some(sig);
            self.wallpaper_dirty = false;
            log_event(&format!(
                "BSVI: restored stock wallpaper (key={stock_key:#018X}, home_active={})",
                self.last_home_active
            ));
            return Ok(());
        };

        let pixels = item
            .pixels_for(settings.blur, settings.quality)
            .map_err(|err| err.to_string())?;
        let [w, h] = settings.quality.still_size();
        let (key, cached) = self.upload_and_apply_static(
            ui,
            (item.id, settings.blur, settings.quality),
            u32::from(w),
            u32::from(h),
            pixels,
        )?;
        log_event(&format!(
            "BSVI: applied wallpaper '{}' ({w}x{h}, blur={}%, key={key:#018X}, cached={cached}, home_active={})",
            item.name, settings.blur, self.last_home_active
        ));
        self.applied_sig = Some(sig);
        self.wallpaper_dirty = false;

        if will_animate {
            self.begin_animation(Arc::clone(item), settings.blur, settings.quality);
        }
        Ok(())
    }

    fn sync_current_wallpaper(&mut self, ui: &GameUi) {
        let selected = wallpaper::selected();
        if let Err(err) = self.apply_wallpaper(ui, selected.as_ref()) {
            log_event(&format!("BSVI: wallpaper sync pending ({err})"));
            self.wallpaper_dirty = true;
        }
    }

    fn begin_animation(&mut self, item: Arc<Wallpaper>, blur: u8, quality: ImageQuality) {
        self.clear_animation(true);
        self.anim_item = Some((item.id, blur, quality));
        self.anim_source = Some(Arc::clone(&item));
        self.anim_gen = self.anim_gen.wrapping_add(1).max(1);

        if let Some(frames) = item.animation(quality) {
            if frames.len() > 1 {
                self.anim_frames = Some(frames);
                self.anim_source = None;
            }
            return;
        }
        Self::try_spawn_animation_decode(item, quality);
    }

    fn try_spawn_animation_decode(item: Arc<Wallpaper>, quality: ImageQuality) {
        if ANIM_IN_FLIGHT
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        std::thread::spawn(move || {
            let frames = item.prepare_animation(quality);
            *ANIM_RESULT.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((item.id, quality, frames));
            ANIM_IN_FLIGHT.store(false, Ordering::Release);
        });
    }

    fn tick_animation(&mut self, ui: &GameUi) {
        if let Some((id, quality, frames)) =
            ANIM_RESULT.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            if self
                .anim_item
                .is_some_and(|(anim_id, _, anim_quality)| anim_id == id && anim_quality == quality)
            {
                self.anim_source = None;
                if let Some(frames) = frames.filter(|f| f.len() > 1) {
                    self.anim_frames = Some(frames);
                    self.anim_started = None;
                    self.anim_next_tick = None;
                    self.anim_last_frame = None;
                    self.anim_logged_ready = false;
                }
            }
        }

        if self.app_open {
            return;
        }

        let settings = wallpaper::settings();
        if !settings.enabled || settings.animation_fps == AnimationFps::Off {
            if self.anim_item.is_some() {
                self.clear_animation(false);
            }
            return;
        }
        let Some((anim_id, blur, quality)) = self.anim_item else {
            return;
        };
        let selected_id = wallpaper::selected().map(|w| w.id);
        if Some(anim_id) != selected_id || blur != settings.blur || quality != settings.quality {
            self.clear_animation(true);
            self.wallpaper_dirty = true;
            return;
        }
        if self.anim_frames.is_none() {
            if let Some(source) = self.anim_source.as_ref() {
                if !ANIM_IN_FLIGHT.load(Ordering::Acquire) {
                    Self::try_spawn_animation_decode(Arc::clone(source), quality);
                }
            }
            return;
        }
        let Some(frames) = self.anim_frames.clone() else {
            return;
        };
        if frames.len() <= 1 {
            return;
        }

        // Phase 1: Incrementally pre-upload every frame into unique VISE TxdStore keys
        // (<= 48 frames, well inside VISE's 256-slot table) so live playback never calls
        // `picture_rgba` or fights GPU texture retirement.
        if self.anim_keys.len() < frames.len() {
            let [w, h] = quality.gif_size();
            let width_u32 = u32::from(w);
            let height_u32 = u32::from(h);
            let width_usize = usize::from(w);
            let height_usize = usize::from(h);
            let radius = wallpaper::blur_radius(blur, width_usize);

            for _ in 0..ANIM_UPLOAD_BUDGET_PER_TICK {
                let idx = self.anim_keys.len();
                if idx >= frames.len() {
                    break;
                }
                let raw: &[u8] = &frames[idx].0;
                let pixels: Cow<'_, [u8]> = if radius > 0 {
                    Cow::Owned(
                        wallpaper::blur_image(raw, width_usize, height_usize, radius).into_vec(),
                    )
                } else {
                    Cow::Borrowed(raw)
                };
                if radius > 0 {
                    if idx == 0 {
                        self.anim_first_delta = mean_rgb_delta(raw, &pixels);
                    }
                    if idx + 1 == frames.len() {
                        self.anim_last_delta = mean_rgb_delta(raw, &pixels);
                    }
                }
                let name = format!("bsvi_a{}_b{blur}_{idx:02}", self.anim_gen);
                match ui.picture_rgba(&name, width_u32, height_u32, &pixels) {
                    Ok(key) => {
                        self.anim_keys.push(key);
                    }
                    Err(ViseStatus::ErrOutOfMemory) => {
                        // Reclaim deferred/evicted TxdStore slots and retry on subsequent ticks.
                        self.reclaim_txd_slots(ui);
                        break;
                    }
                    Err(st) => {
                        log_event(&format!(
                            "BSVI: animated wallpaper frame {idx} upload deferred ({st:?})"
                        ));
                        break;
                    }
                }
            }

            if self.anim_keys.len() < frames.len() {
                return;
            }
            // All replacement frames now occupy fresh guest VRAM addresses; it is safe
            // to retire any superseded animation frames from earlier blur/quality states.
            self.flush_deferred_anim_releases();
            if !self.anim_logged_ready {
                self.anim_logged_ready = true;
                let first_key = self.anim_keys.first().copied().unwrap_or(0);
                let last_key = self.anim_keys.last().copied().unwrap_or(0);
                log_event(&format!(
                    "BSVI: cached {} animated wallpaper frames ({w}x{h}, blur={blur}%, r={radius}, delta={}/{}, keys={first_key:#018X}..{last_key:#018X})",
                    self.anim_keys.len(),
                    self.anim_first_delta,
                    self.anim_last_delta,
                ));
            }
        }

        // Phase 2: Drive smooth playback on the visible phone home screen using exact
        // per-frame GIF/WebP `delay_ms` (`gif_frame_at`) capped by `settings.animation_fps`.
        if self.app_open || !self.last_home_active {
            self.anim_started = None;
            self.anim_next_tick = None;
            self.anim_last_frame = None;
            return;
        }
        let Some(interval) = settings.animation_fps.interval() else {
            return;
        };
        let now = Instant::now();
        if let Some(deadline) = self.anim_next_tick {
            if now < deadline {
                return;
            }
            self.anim_next_tick = Some(next_gif_tick(now, deadline, interval));
        } else {
            self.anim_next_tick = Some(now + interval);
        }

        let started = *self.anim_started.get_or_insert(now);
        let elapsed_ms = now.saturating_duration_since(started).as_millis() as u64;
        let target = gif_frame_at(&frames, elapsed_ms);
        if self.anim_last_frame == Some(target) {
            return;
        }

        let key = self.anim_keys[target];
        let status = ui.phone_wallpaper_set(key);
        if status == ViseStatus::Ok {
            self.active_wp_key = key;
            self.anim_last_frame = Some(target);
            if self.active_static_key != 0 && self.active_static_key != key {
                let old_static = self.active_static_key;
                self.active_static_key = 0;
                self.retire_key(old_static);
            }
        } else if !self.anim_logged_set_err {
            self.anim_logged_set_err = true;
            log_event(&format!(
                "BSVI: animated wallpaper frame {target} set failed ({status:?}, key={key:#018X})"
            ));
        }
    }

    fn open_app(&mut self, ui: &GameUi) {
        if self.app_open {
            return;
        }
        if !crate::frame::open() {
            log_event("BSVI: frame::open() could not initialize 3D phone screen surface");
            return;
        }
        self.app_open = true;
        self.opened_at = Some(Instant::now());
        self.logged_first_open_tick = false;
        self.suppress_phone_until = None;
        let (confirm, back) = input::poll_confirm_back(false);
        self.prev_confirm = confirm;
        self.prev_back = back;
        if self.app_id != 0 {
            let st = ui.phone_overlay_set(self.app_id, true, "BetterSettings");
            if st != ViseStatus::Ok {
                log_event(&format!("BSVI: phone_overlay_set(active=1) returned {st:?}"));
            }
        }
        suppress_phone_controls();
        log_event("BSVI: opened BetterSettings 3D phone app");
    }

    fn close_app(&mut self, ui: &GameUi, keep_phone_open_grace: bool) {
        if !self.app_open {
            return;
        }
        self.app_open = false;
        self.opened_at = None;
        if keep_phone_open_grace {
            self.suppress_phone_until = Some(Instant::now() + CLOSE_INPUT_GRACE);
            suppress_phone_controls();
        }
        crate::frame::close();
        if self.app_id != 0 {
            let _ = ui.phone_overlay_set(self.app_id, false, "");
        }
        let selected = wallpaper::selected();
        if self.wallpaper_dirty || self.applied_sig != Some(Self::current_sig(selected.as_ref())) {
            self.wallpaper_dirty = true;
            self.post_close_sync_ticks = POST_CLOSE_SYNC_TICKS;
        }
        log_event("BSVI: closed BetterSettings 3D phone app");
        super::ringtone_native::log_diagnostics();
    }

    fn is_suppressing_phone_input(&self) -> bool {
        self.app_open
            || self
                .suppress_phone_until
                .is_some_and(|until| Instant::now() < until)
    }

    fn handle_open_app_input(&mut self, ui: &GameUi) {
        if !self.app_open {
            return;
        }
        if crate::vise::is_vise_menu_open() || vise_menu::is_menu_open() {
            return;
        }
        let typing = crate::frame::accepts_text_input();
        let (confirm_now, back_now) = input::poll_confirm_back(typing);
        let confirm_edge = confirm_now && !self.prev_confirm;
        let back_edge = back_now && !self.prev_back;
        self.prev_confirm = confirm_now;
        self.prev_back = back_now;

        if self
            .opened_at
            .is_some_and(|t| t.elapsed() < LAUNCH_INPUT_DEBOUNCE)
        {
            return;
        }

        if back_edge {
            if !crate::frame::back() {
                self.close_app(ui, true);
            }
            return;
        }

        if confirm_edge {
            if crate::frame::confirms_return_to_game() {
                self.close_app(ui, true);
            } else if let Some(setting) = crate::frame::settings_selected() {
                match wallpaper::change_setting(setting) {
                    Ok(()) => {
                        self.last_settings_rev = wallpaper::settings_revision();
                        self.wallpaper_dirty = true;
                    }
                    Err(error) => log_event(&format!("BSVI: setting could not be saved ({error})")),
                }
                crate::frame::refresh_screen();
            } else if let Some(selection) = crate::frame::gallery_selection() {
                let person = wallpaper::protagonist().unwrap_or(Protagonist::Jason);
                let settings = wallpaper::settings();
                let blur = if settings.enabled { settings.blur } else { 0 };
                match selection.pixels_for(blur, settings.quality) {
                    Ok(_) => {
                        wallpaper::applied(person, &selection);
                        self.wallpaper_dirty = true;
                        crate::frame::refresh_gallery();
                    }
                    Err(error) => {
                        log_event(&format!("BSVI: wallpaper could not be applied ({error})"));
                        crate::frame::gallery_apply_failed();
                    }
                }
            } else {
                crate::frame::confirm();
                if crate::frame::take_wallpaper_deleted() {
                    self.wallpaper_dirty = true;
                }
            }
        }
    }

    fn handle_menu_commands(&mut self, ui: Option<&GameUi>) {
        let cmds = vise_menu::drain_commands();
        if cmds.is_empty() {
            return;
        }
        let person = wallpaper::protagonist().unwrap_or(Protagonist::Jason);
        for cmd in cmds {
            match cmd {
                MenuCommand::NextWallpaper | MenuCommand::PrevWallpaper => {
                    let (files, current_pref) = wallpaper::snapshot();
                    if files.is_empty() {
                        log_event("BSVI menu: no wallpapers found in BSVI\\Wallpapers");
                        continue;
                    }
                    let current_idx = current_pref
                        .as_deref()
                        .and_then(|pref| files.iter().position(|w| w.preference == pref));
                    let next_idx = match (current_idx, cmd) {
                        (Some(i), MenuCommand::NextWallpaper) => (i + 1) % files.len(),
                        (Some(i), MenuCommand::PrevWallpaper) => (i + files.len() - 1) % files.len(),
                        (None, _) => 0,
                        _ => 0,
                    };
                    let chosen = Arc::clone(&files[next_idx]);
                    if !wallpaper::enabled() {
                        let _ = wallpaper::change_setting(Setting::Wallpapers);
                    }
                    wallpaper::applied(person, &chosen);
                    if let Some(ui) = ui.filter(|_| !self.app_open) {
                        let _ = self.apply_wallpaper(ui, Some(&chosen));
                    } else {
                        self.wallpaper_dirty = true;
                    }
                    if self.app_open {
                        crate::frame::refresh_gallery();
                    }
                }
                MenuCommand::ResetWallpaper => {
                    if wallpaper::enabled() {
                        let _ = wallpaper::change_setting(Setting::Wallpapers);
                    }
                    if let Some(ui) = ui.filter(|_| !self.app_open) {
                        let _ = self.apply_wallpaper(ui, None);
                    } else {
                        self.wallpaper_dirty = true;
                    }
                    if self.app_open {
                        crate::frame::refresh_screen();
                    }
                }
                MenuCommand::ReloadWallpapers => {
                    std::thread::spawn(|| {
                        wallpaper::refresh_catalog();
                    });
                    log_event("BSVI menu: refreshing BSVI\\Wallpapers catalog");
                }
                MenuCommand::ToggleWallpapers(want) => {
                    if wallpaper::enabled() != want {
                        let _ = wallpaper::change_setting(Setting::Wallpapers);
                        if let Some(ui) = ui.filter(|_| !self.app_open) {
                            self.sync_current_wallpaper(ui);
                        } else {
                            self.wallpaper_dirty = true;
                        }
                        if self.app_open {
                            crate::frame::refresh_screen();
                        }
                    }
                }
                MenuCommand::ToggleAnimations(want) => {
                    let target = if want {
                        AnimationFps::Fps15
                    } else {
                        AnimationFps::Off
                    };
                    if (wallpaper::settings().animation_fps != AnimationFps::Off) != want {
                        let _ = wallpaper::change_setting(Setting::AnimationFps(target));
                        if let Some(ui) = ui.filter(|_| !self.app_open) {
                            self.sync_current_wallpaper(ui);
                        } else {
                            self.wallpaper_dirty = true;
                        }
                        if self.app_open {
                            crate::frame::refresh_screen();
                        }
                    }
                }
                MenuCommand::NextRingtone => match super::ringtone_native::catalog() {
                    Ok(list) if !list.is_empty() => {
                        let current = super::ringtone_native::active_name(person);
                        let next_idx = current
                            .as_deref()
                            .and_then(|name| list.iter().position(|entry| entry == name))
                            .map(|i| (i + 1) % list.len())
                            .unwrap_or(0);
                        let next_name = list[next_idx].clone();
                        let clip = super::ringtone_native::saved_clip(person, &next_name);
                        let _ = super::ringtone_native::select(person, Some(next_name.clone()), clip);
                        log_event(&format!("BSVI menu: selected ringtone '{next_name}'"));
                    }
                    _ => log_event("BSVI menu: no custom ringtones found in BSVI\\Ringtones"),
                },
                MenuCommand::ResetRingtone => {
                    let _ = super::ringtone_native::select(person, None, None);
                    log_event("BSVI menu: restored stock ringtone");
                }
                MenuCommand::TogglePhoneApp => {
                    if let Some(ui) = ui {
                        if self.app_open {
                            self.close_app(ui, true);
                        } else {
                            self.open_app(ui);
                        }
                    }
                }
                MenuCommand::OpenWallpapersFolder => {
                    wallpaper::open_folder();
                }
                MenuCommand::SelectGameFolder => {
                    super::ringtone_native::pick_game_folder_async();
                }
                MenuCommand::CheckUpdates => {
                    crate::update::refresh();
                    log_event("BSVI menu: checking GitHub Releases for updates");
                }
            }
        }
    }

    fn refresh_menu_status(&mut self) {
        let settings = wallpaper::settings();
        let person = wallpaper::protagonist().unwrap_or(Protagonist::Jason);
        let wp_name = if !settings.enabled {
            "Stock (Disabled)".to_string()
        } else {
            wallpaper::selected()
                .map(|w| {
                    if w.is_animated() {
                        format!("{} (Animated)", w.name)
                    } else {
                        w.name.clone()
                    }
                })
                .unwrap_or_else(|| "Stock".to_string())
        };
        let rt_name = super::ringtone_native::active_name(person)
            .unwrap_or_else(|| "Stock".to_string());
        let rt_service = super::ringtone_native::status_label();
        let status_text = if self.app_id != 0 {
            format!(
                "v{} | Tile #{} | {}",
                env!("BSVI_INSTALLED_VERSION"),
                self.app_id,
                person.name()
            )
        } else if self.ui.is_some() {
            format!("v{} | Waiting for phone grid", env!("BSVI_INSTALLED_VERSION"))
        } else {
            format!("v{} | Waiting for GameUI", env!("BSVI_INSTALLED_VERSION"))
        };
        let animations_on = settings.animation_fps != AnimationFps::Off;
        let sig = format!(
            "{status_text}|{wp_name}|{rt_name}|{rt_service}|{}|{}",
            settings.enabled, animations_on
        );
        if sig != self.last_menu_sig {
            self.last_menu_sig = sig;
            vise_menu::update_status(
                &status_text,
                &wp_name,
                &rt_name,
                &rt_service,
                settings.enabled,
                animations_on,
            );
        }
    }

    fn teardown(&mut self) {
        if let Some(ui) = self.ui {
            self.close_app(&ui, false);
            if self.app_id != 0 {
                let _ = ui.phone_app_remove(self.app_id);
                self.app_id = 0;
            }
            let mut to_release = Vec::new();
            let mut push_unique = |key: u64| {
                if key != 0 && !to_release.contains(&key) {
                    to_release.push(key);
                }
            };
            for key in std::mem::take(&mut self.anim_keys) {
                push_unique(key);
            }
            for key in std::mem::take(&mut self.deferred_anim_releases) {
                push_unique(key);
            }
            for entry in std::mem::take(&mut self.static_wp_cache) {
                push_unique(entry.pic_key);
            }
            for (key, _) in std::mem::take(&mut self.pending_releases) {
                push_unique(key);
            }
            push_unique(std::mem::take(&mut self.active_static_key));
            push_unique(std::mem::take(&mut self.active_wp_key));
            push_unique(std::mem::take(&mut self.icon_key));
            for key in to_release {
                let _ = ui.picture_release(key);
            }
            log_event("BSVI: released VISE GameUI phone tile and textures on script thread");
        } else {
            crate::frame::close();
        }
    }
}

unsafe extern "C" fn script_fiber_entry(_user: *mut c_void) {
    FIBER_EXITED.store(false, Ordering::Release);
    log_event("BSVI: cooperative VISE script fiber started (SDK 1.2.2 GameUI mode)");

    let mut state = FiberState::new();

    while ACTIVE.load(Ordering::Acquire) && !crate::vise::is_shutting_down() {
        // Suppress GTA VI phone/menu controls on every frame while BetterSettings is open
        // (and during the short post-close grace window after leaving the Home tab).
        if state.is_suppressing_phone_input() {
            suppress_phone_controls();
        } else {
            state.suppress_phone_until = None;
        }

        // 1. Acquire VISE GameUI API once vise_core.dll has published it.
        if state.ui.is_none() {
            if let Some(ui) = GameUi::acquire() {
                let status = ui.status_text().unwrap_or_else(|| "ready".to_string());
                log_event(&format!(
                    "BSVI: connected to vise_core_get_gameui_api (size={} bytes, status={status})",
                    ui.table_size()
                ));
                state.ui = Some(ui);
                state.retry_cooldown = 0;
            }
        }

        // 2. Lazily attach to vise-menu.asi (handles alphabetical plugin load order).
        if state.menu_probe_ticks == 0 {
            let settings = wallpaper::settings();
            if !vise_menu::ensure_registered(
                settings.enabled,
                settings.animation_fps != AnimationFps::Off,
            ) {
                state.menu_probe_ticks = 30;
            } else {
                state.menu_probe_ticks = u32::MAX;
            }
        } else if state.menu_probe_ticks != u32::MAX {
            state.menu_probe_ticks -= 1;
        }

        // 3. Upload BSVI tile icon and register BetterSettings on the 3D phone grid.
        if let Some(ui) = state.ui {
            state.drain_pending_releases(&ui);

            if state.retry_cooldown > 0 {
                state.retry_cooldown -= 1;
            } else {
                if state.icon_key == 0 {
                    match ui.picture_rgba("bsvi_tile_icon", 512, 512, BSVI_ICON_RGBA) {
                        Ok(key) => {
                            state.icon_key = key;
                            log_event(&format!(
                                "BSVI: uploaded 512x512 phone tile icon via GameUI picture_rgba (key={key:#018X})"
                            ));
                        }
                        Err(st) => {
                            log_event(&format!(
                                "BSVI: waiting to upload phone tile icon ({st:?}); retrying"
                            ));
                            state.retry_cooldown = 30;
                        }
                    }
                }
                if state.icon_key != 0 && state.app_id == 0 {
                    match ui.phone_app_add("bsvi", "BetterSettings", state.icon_key) {
                        Ok((id, active_now)) => {
                            state.app_id = id;
                            log_event(&format!(
                                "BSVI: registered 3D phone tile 'BetterSettings' (app_id={id}, immediate={active_now})"
                            ));
                            state.wallpaper_dirty = true;
                        }
                        Err(st) => {
                            log_event(&format!(
                                "BSVI: waiting to register 3D phone tile ({st:?}); retrying"
                            ));
                            state.retry_cooldown = 30;
                        }
                    }
                }
            }

            // 4. Detect protagonist & game language via verified read-only getters.
            if update_protagonist() {
                wallpaper::rotate_on_open();
                state.wallpaper_dirty = true;
                if state.app_open {
                    crate::frame::refresh_screen();
                }
            }
            if update_language() && state.app_open {
                crate::frame::refresh_screen();
            }

            // 5. Track 3D phone open/close lifecycle & grid rebuilds.
            let phone_state = ui.phone_screen_state();
            let home_active = phone_state
                .map(|s| s.home_active != 0)
                .unwrap_or_else(|| ui.phone_is_open());
            let fill_gen = phone_state.map(|s| s.home_fill_generation).unwrap_or(0);

            let phone_just_opened = home_active && !state.last_home_active;
            let grid_rebuilt = fill_gen != 0 && fill_gen != state.last_fill_gen;
            state.last_home_active = home_active;
            state.last_fill_gen = fill_gen;

            if phone_just_opened || grid_rebuilt {
                wallpaper::rotate_on_open();
                let selected = wallpaper::selected();
                if state.applied_sig != Some(FiberState::current_sig(selected.as_ref())) {
                    state.wallpaper_dirty = true;
                }
            }
            if wallpaper::take_rotation_ready() {
                state.wallpaper_dirty = true;
            }

            if state.app_open && !home_active && !ui.phone_is_open() {
                state.close_app(&ui, false);
            }

            // 6. Poll 3D phone tile click (`phone_app_poll`).
            if state.app_id != 0 {
                if let Ok(true) = ui.phone_app_poll(state.app_id) {
                    state.open_app(&ui);
                }

                let has_update =
                    matches!(crate::update::status(), crate::update::Status::Available(_));
                if has_update != state.last_update_dot {
                    state.last_update_dot = has_update;
                    let _ = ui.phone_app_dot(state.app_id, has_update);
                }
            }

            // 7. Handle 3D phone app Confirm/Back input while BetterSettings is open.
            state.handle_open_app_input(&ui);

            // 8. Handle VISE Menu control panel commands.
            state.handle_menu_commands(Some(&ui));

            // 8b. Watch live settings changes (e.g. instant Blur slider adjustments in frame.rs).
            let settings_rev = wallpaper::settings_revision();
            if settings_rev != state.last_settings_rev {
                state.last_settings_rev = settings_rev;
                let selected = wallpaper::selected();
                if state.applied_sig != Some(FiberState::current_sig(selected.as_ref())) {
                    let cur = wallpaper::settings();
                    if state.anim_item.is_some_and(|(_, b, q)| {
                        !cur.enabled
                            || cur.animation_fps == AnimationFps::Off
                            || b != cur.blur
                            || q != cur.quality
                    }) {
                        let keep_deferred = cur.enabled && cur.animation_fps != AnimationFps::Off;
                        state.clear_animation(keep_deferred);
                    }
                    state.wallpaper_dirty = true;
                }
            }

            // 9. Apply static wallpaper or advance pre-cached animated GIF/WebP frame.
            // Defer GPU uploads while the opaque BetterSettings app covers the phone screen,
            // then apply right after `phone_overlay_set(false)` restores the home screen.
            if !state.app_open {
                if state.post_close_sync_ticks > 0 {
                    state.post_close_sync_ticks -= 1;
                } else if state.wallpaper_dirty && state.app_id != 0 {
                    state.sync_current_wallpaper(&ui);
                }
            }
            state.tick_animation(&ui);
        } else {
            // Even while waiting for GameUI, still serve non-GameUI menu commands (folder/updates/ringtone).
            state.handle_menu_commands(None);
        }

        state.refresh_menu_status();

        // Yield at least 1 ms while suppressing phone controls: still runs every frame
        // on high-FPS PCs while guaranteeing VISE's cooperative fiber scheduler always
        // returns control to the runner's main loop (fixes LarpMoreBetter 0.8.1 hang).
        let wait_ms = if state.is_suppressing_phone_input() {
            1.0
        } else if state.last_home_active && state.anim_item.is_some() {
            8.0
        } else {
            16.0
        };
        let wait_status = crate::vise::script_wait_ms(wait_ms);
        if wait_status != ViseStatus::Ok {
            log_event(&format!(
                "BSVI: script_wait returned {wait_status:?}; exiting cooperative script fiber"
            ));
            break;
        }
        if state.app_open && !state.logged_first_open_tick {
            state.logged_first_open_tick = true;
            log_event(&format!(
                "BSVI: first open-app fiber tick completed (wait_ms={wait_ms}, home_active={})",
                state.last_home_active
            ));
        }
    }

    state.teardown();
    FIBER_EXITED.store(true, Ordering::Release);
}

pub fn install(image: usize, log: PathBuf) -> Result<(), String> {
    let _ = LOG.set(log.clone());
    crate::wallpaper::load(&log);
    crate::locale::load();
    super::ringtone_preview::load_volume();
    probe_readonly_getters(image);
    crate::frame::prepare();

    ACTIVE.store(true, Ordering::Release);
    super::ringtone_trace::install();
    super::ringtone_native::prepare(image);

    match crate::vise::register_script_fiber(script_fiber_entry) {
        Ok(()) => {
            log_event(
                "BSVI: registered cooperative script fiber for VISE GameUI (zero hook collisions)",
            );
            Ok(())
        }
        Err(status) => {
            ACTIVE.store(false, Ordering::Release);
            Err(format!("VISE register_script failed ({status:?})"))
        }
    }
}

pub fn shutdown() {
    ACTIVE.store(false, Ordering::Release);
    crate::vise::begin_shutdown();
    vise_menu::shutdown();
    super::ringtone_trace::stop();
    crate::frame::close();
    super::ringtone_native::log_diagnostics();
    log_event("BSVI: observer, VISE GameUI fiber, and menu extension shut down cleanly");
}
