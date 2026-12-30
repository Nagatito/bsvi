//! Official VISE Developer SDK 1.2.2 GameUI C ABI (`vise/game_ui.hpp`).
//!
//! Acquired dynamically from `vise_core.dll` via `vise_core_get_gameui_api`.
//! Replaces all 10 legacy BSVI phone/picture/text memory hooks with zero-conflict
//! native VISE GameUI calls executed on the VISE cooperative script fiber.

use std::ffi::{CStr, CString, c_char, c_void};
use std::mem::{offset_of, size_of};

use crate::vise::ViseStatus;

pub const VISE_GAMEUI_API_VERSION: u32 = 1;

/// Thread-safe snapshot returned by `vise_gameui_api_v1::phone_screen_state` (128 bytes on x64).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ViseGameUiPhoneStateV1 {
    pub size: u32,
    pub home_active: u32,
    pub home_fill_active: u32,
    pub native_overlay_busy: u32,
    pub focused_app_id: u32,
    pub focused_app_kind: u32,
    pub focused_tile_id: u32,
    pub focused_slot: i32,
    pub home_fill_generation: u64,
    pub home_clear_generation: u64,
    pub home_change_generation: u64,
    pub overlay_token: u32,
    pub reserved: u32,
    pub overlay_label: [u8; 64],
}

impl Default for ViseGameUiPhoneStateV1 {
    fn default() -> Self {
        Self {
            size: size_of::<Self>() as u32,
            home_active: 0,
            home_fill_active: 0,
            native_overlay_busy: 0,
            focused_app_id: 0,
            focused_app_kind: 0,
            focused_tile_id: 0,
            focused_slot: -1,
            home_fill_generation: 0,
            home_clear_generation: 0,
            home_change_generation: 0,
            overlay_token: 0,
            reserved: 0,
            overlay_label: [0u8; 64],
        }
    }
}

/// Exact x64 layout of `vise_gameui_api_v1` from VISE Developer SDK 1.2.2 (`include/vise/game_ui.hpp`).
/// Total size = 952 bytes (16-byte header + `ctx` + 116 function pointer slots).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ViseGameUiApiV1 {
    pub size: u32,
    pub version: u32,
    pub available: u32,
    pub reserved: u32,
    pub ctx: *mut c_void,

    // Slot 0 (offset 24)
    pub status: Option<unsafe extern "C" fn(*mut c_void, *mut *const c_char) -> ViseStatus>,
    // Slots 1..=14 (notice_show..=page_poll)
    pub _reserved_01_14: [*const c_void; 14],

    // Slot 15 (offset 144)
    pub phone_app_add: Option<
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, u64, *mut u32) -> ViseStatus,
    >,
    // Slot 16 (offset 152)
    pub phone_app_remove: Option<unsafe extern "C" fn(*mut c_void, u32) -> ViseStatus>,
    // Slots 17..=19 (phone_reminder_add, phone_message_send, phone_feed_post)
    pub _reserved_17_19: [*const c_void; 3],
    // Slot 20 (offset 184)
    pub phone_wallpaper_set: Option<unsafe extern "C" fn(*mut c_void, u64) -> ViseStatus>,
    // Slots 21..=32 (phone_picture_set..=radio_tile_set)
    pub _reserved_21_32: [*const c_void; 12],

    // Slot 33 (offset 288)
    pub picture_load: Option<
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *mut u64) -> ViseStatus,
    >,
    // Slot 34 (offset 296)
    pub picture_release: Option<unsafe extern "C" fn(*mut c_void, u64) -> ViseStatus>,
    // Slots 35..=38 (picture_bind, game_atlas, texture_set_request, texture_set_release)
    pub _reserved_35_38: [*const c_void; 4],

    // Slot 39 (offset 336)
    pub phone_is_open: Option<unsafe extern "C" fn(*mut c_void, *mut i32) -> ViseStatus>,
    // Slot 40 (offset 344)
    pub phone_screen_rect: Option<
        unsafe extern "C" fn(*mut c_void, *mut f32, *mut f32, *mut f32, *mut f32) -> ViseStatus,
    >,
    // Slots 41..=44 (phone_set_screen_rect, phone_contact_add, remove, poll)
    pub _reserved_41_44: [*const c_void; 4],
    // Slot 45 (offset 384)
    pub phone_app_poll: Option<unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> ViseStatus>,
    // Slots 46..=70 (mission_flag_get..=phone_messages)
    pub _reserved_46_70: [*const c_void; 25],

    // Slot 71 (offset 592)
    pub picture_rgba: Option<
        unsafe extern "C" fn(
            *mut c_void,
            *const c_char,
            u32,
            u32,
            *const u8,
            usize,
            *mut u64,
        ) -> ViseStatus,
    >,
    // Slots 72..=75 (phone_grid_snapshot, map_sprite_swap, text_set, text_clear)
    pub _reserved_72_75: [*const c_void; 4],

    // Slot 76 (offset 632)
    pub phone_screen_state:
        Option<unsafe extern "C" fn(*mut c_void, *mut ViseGameUiPhoneStateV1) -> ViseStatus>,
    // Slot 77 (offset 640)
    pub phone_overlay_set:
        Option<unsafe extern "C" fn(*mut c_void, u32, i32, *const c_char) -> ViseStatus>,
    // Slots 78..=91 (phone_contact_callable_add..=save_data_reset)
    pub _reserved_78_91: [*const c_void; 14],

    // Slot 92 (offset 760)
    pub phone_app_dot: Option<unsafe extern "C" fn(*mut c_void, u32, i32) -> ViseStatus>,
    // Slots 93..=115 (pause_close..=settings_row_needs)
    pub _reserved_93_115: [*const c_void; 23],
}

impl Default for ViseGameUiApiV1 {
    fn default() -> Self {
        // SAFETY: All fields are integers, null pointers, or `Option<extern "C" fn>` where zero is `None`.
        unsafe { std::mem::zeroed() }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> *const c_void;
}

type GetGameUiApiFn = unsafe extern "C" fn(out_api: *mut c_void, api_size: u32) -> i32;

/// Safe Rust wrapper around an acquired `vise_gameui_api_v1` copy.
#[derive(Clone, Copy)]
pub struct GameUi {
    api: ViseGameUiApiV1,
}

impl GameUi {
    /// Probes `vise_core.dll` for `vise_core_get_gameui_api` and returns `Some(GameUi)`
    /// once the core has published a live table (`available != 0`).
    #[cfg(windows)]
    pub fn acquire() -> Option<Self> {
        let wide_name: Vec<u16> = "vise_core.dll\0".encode_utf16().collect();
        // SAFETY: Null-terminated UTF-16 module name.
        let module = unsafe { GetModuleHandleW(wide_name.as_ptr()) };
        if module.is_null() {
            return None;
        }
        // SAFETY: Null-terminated ASCII export name from `vise/core_runtime.h`.
        let proc = unsafe {
            GetProcAddress(module, b"vise_core_get_gameui_api\0".as_ptr().cast::<c_char>())
        };
        if proc.is_null() {
            return None;
        }
        // SAFETY: Export matches `int (VISE_CALL *)(void* out_api, uint32_t api_size)`.
        let get_fn: GetGameUiApiFn = unsafe { std::mem::transmute(proc) };
        let mut api = ViseGameUiApiV1::default();
        let ok = unsafe {
            get_fn(
                (&mut api as *mut ViseGameUiApiV1).cast::<c_void>(),
                size_of::<ViseGameUiApiV1>() as u32,
            )
        };
        if ok == 0
            || api.version != VISE_GAMEUI_API_VERSION
            || api.available == 0
            || api.ctx.is_null()
        {
            return None;
        }
        Some(Self { api })
    }

    #[cfg(not(windows))]
    pub fn acquire() -> Option<Self> {
        None
    }

    fn has_slot(&self, end_offset: usize) -> bool {
        (self.api.size as usize) >= end_offset
    }

    pub fn table_size(&self) -> u32 {
        self.api.size
    }

    pub fn status_text(&self) -> Option<String> {
        if !self.has_slot(offset_of!(ViseGameUiApiV1, status) + size_of::<usize>()) {
            return None;
        }
        let f = self.api.status?;
        let mut ptr: *const c_char = std::ptr::null();
        let st = unsafe { f(self.api.ctx, &mut ptr) };
        if st != ViseStatus::Ok || ptr.is_null() {
            return None;
        }
        // SAFETY: VISE guarantees `status` returns a NUL-terminated UTF-8 string valid for the table's life.
        Some(unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned())
    }

    /// Uploads or replaces a tight RGBA8 texture in GTA VI's `TxdStore` under `name`.
    /// Must be called on the game script thread (VISE script fiber).
    pub fn picture_rgba(
        &self,
        name: &str,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<u64, ViseStatus> {
        if !self.has_slot(offset_of!(ViseGameUiApiV1, picture_rgba) + size_of::<usize>()) {
            return Err(ViseStatus::ErrNotSupported);
        }
        let Some(f) = self.api.picture_rgba else {
            return Err(ViseStatus::ErrNotSupported);
        };
        let expected_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4));
        if expected_len != Some(pixels.len()) {
            return Err(ViseStatus::ErrInvalidArg);
        }
        let Ok(c_name) = CString::new(name) else {
            return Err(ViseStatus::ErrInvalidArg);
        };
        let mut key = 0u64;
        // SAFETY: Valid script-thread context, NUL-terminated name, and tight RGBA8 pixel slice.
        let status = unsafe {
            f(
                self.api.ctx,
                c_name.as_ptr(),
                width,
                height,
                pixels.as_ptr(),
                pixels.len(),
                &mut key,
            )
        };
        if status == ViseStatus::Ok {
            Ok(key)
        } else {
            Err(status)
        }
    }

    pub fn picture_release(&self, key: u64) -> ViseStatus {
        if key == 0 {
            return ViseStatus::Ok;
        }
        if !self.has_slot(offset_of!(ViseGameUiApiV1, picture_release) + size_of::<usize>()) {
            return ViseStatus::ErrNotSupported;
        }
        let Some(f) = self.api.picture_release else {
            return ViseStatus::ErrNotSupported;
        };
        // SAFETY: Valid script-thread context and key previously returned by `picture_rgba`.
        unsafe { f(self.api.ctx, key) }
    }

    /// Registers a custom app tile on the 3D phone home grid.
    /// When the phone is closed, VISE returns `ErrUnavailable` while still writing the queued ID to `out_id`.
    pub fn phone_app_add(
        &self,
        name: &str,
        label: &str,
        icon_key: u64,
    ) -> Result<(u32, bool), ViseStatus> {
        if !self.has_slot(offset_of!(ViseGameUiApiV1, phone_app_add) + size_of::<usize>()) {
            return Err(ViseStatus::ErrNotSupported);
        }
        let Some(f) = self.api.phone_app_add else {
            return Err(ViseStatus::ErrNotSupported);
        };
        let Ok(c_name) = CString::new(name) else {
            return Err(ViseStatus::ErrInvalidArg);
        };
        let Ok(c_label) = CString::new(label) else {
            return Err(ViseStatus::ErrInvalidArg);
        };
        let mut id = 0u32;
        // SAFETY: Valid script-thread context and NUL-terminated strings.
        let status = unsafe { f(self.api.ctx, c_name.as_ptr(), c_label.as_ptr(), icon_key, &mut id) };
        match status {
            ViseStatus::Ok => Ok((id, true)),
            ViseStatus::ErrUnavailable if id != 0 => Ok((id, false)),
            other => Err(other),
        }
    }

    pub fn phone_app_remove(&self, id: u32) -> ViseStatus {
        if id == 0 {
            return ViseStatus::Ok;
        }
        if !self.has_slot(offset_of!(ViseGameUiApiV1, phone_app_remove) + size_of::<usize>()) {
            return ViseStatus::ErrNotSupported;
        }
        let Some(f) = self.api.phone_app_remove else {
            return ViseStatus::ErrNotSupported;
        };
        // SAFETY: Valid script-thread context and registration ID.
        unsafe { f(self.api.ctx, id) }
    }

    /// Consumes one pending launch for `id`. Returns `Ok(true)` when the player clicked our app tile.
    pub fn phone_app_poll(&self, id: u32) -> Result<bool, ViseStatus> {
        if id == 0 {
            return Ok(false);
        }
        if !self.has_slot(offset_of!(ViseGameUiApiV1, phone_app_poll) + size_of::<usize>()) {
            return Err(ViseStatus::ErrNotSupported);
        }
        let Some(f) = self.api.phone_app_poll else {
            return Err(ViseStatus::ErrNotSupported);
        };
        let mut opened_id = 0u32;
        // SAFETY: Valid script-thread context and registration ID.
        let status = unsafe { f(self.api.ctx, id, &mut opened_id) };
        if status == ViseStatus::Ok {
            Ok(opened_id != 0)
        } else {
            Err(status)
        }
    }

    /// Sets the 3D phone wallpaper picture key (0 restores stock or clears override).
    /// VISE automatically re-applies the stored key every time the phone opens.
    pub fn phone_wallpaper_set(&self, picture_key: u64) -> ViseStatus {
        if !self.has_slot(offset_of!(ViseGameUiApiV1, phone_wallpaper_set) + size_of::<usize>()) {
            return ViseStatus::ErrNotSupported;
        }
        let Some(f) = self.api.phone_wallpaper_set else {
            return ViseStatus::ErrNotSupported;
        };
        // SAFETY: Valid script-thread context.
        unsafe { f(self.api.ctx, picture_key) }
    }

    pub fn phone_is_open(&self) -> bool {
        if !self.has_slot(offset_of!(ViseGameUiApiV1, phone_is_open) + size_of::<usize>()) {
            return false;
        }
        let Some(f) = self.api.phone_is_open else {
            return false;
        };
        let mut open = 0i32;
        // SAFETY: Safe on both script and UI threads.
        let status = unsafe { f(self.api.ctx, &mut open) };
        status == ViseStatus::Ok && open != 0
    }

    pub fn phone_screen_state(&self) -> Option<ViseGameUiPhoneStateV1> {
        if !self.has_slot(offset_of!(ViseGameUiApiV1, phone_screen_state) + size_of::<usize>()) {
            return None;
        }
        let f = self.api.phone_screen_state?;
        let mut state = ViseGameUiPhoneStateV1::default();
        // SAFETY: `state.size` initialized to `sizeof(ViseGameUiPhoneStateV1)`.
        let status = unsafe { f(self.api.ctx, &mut state) };
        (status == ViseStatus::Ok).then_some(state)
    }

    /// Claims (`active == true`) or releases (`active == false`) native overlay ownership of the 3D phone screen.
    pub fn phone_overlay_set(&self, token: u32, active: bool, label: &str) -> ViseStatus {
        if !self.has_slot(offset_of!(ViseGameUiApiV1, phone_overlay_set) + size_of::<usize>()) {
            return ViseStatus::ErrNotSupported;
        }
        let Some(f) = self.api.phone_overlay_set else {
            return ViseStatus::ErrNotSupported;
        };
        let c_label = CString::new(label).unwrap_or_default();
        // SAFETY: Safe on script and render threads.
        unsafe { f(self.api.ctx, token, i32::from(active), c_label.as_ptr()) }
    }

    /// Shows or hides the notification dot on our custom app tile (e.g. when an update is available).
    pub fn phone_app_dot(&self, id: u32, visible: bool) -> ViseStatus {
        if id == 0 {
            return ViseStatus::Ok;
        }
        if !self.has_slot(offset_of!(ViseGameUiApiV1, phone_app_dot) + size_of::<usize>()) {
            return ViseStatus::ErrNotSupported;
        }
        let Some(f) = self.api.phone_app_dot else {
            return ViseStatus::ErrNotSupported;
        };
        // SAFETY: Valid script-thread context and registration ID.
        unsafe { f(self.api.ctx, id, i32::from(visible)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vise_gameui_api_v1_layout_matches_sdk_1_2_2() {
        assert_eq!(size_of::<ViseGameUiApiV1>(), 952);
        assert_eq!(size_of::<ViseGameUiPhoneStateV1>(), 128);
        assert_eq!(offset_of!(ViseGameUiApiV1, ctx), 16);
        assert_eq!(offset_of!(ViseGameUiApiV1, status), 24);
        assert_eq!(offset_of!(ViseGameUiApiV1, phone_app_add), 144);
        assert_eq!(offset_of!(ViseGameUiApiV1, phone_app_remove), 152);
        assert_eq!(offset_of!(ViseGameUiApiV1, phone_wallpaper_set), 184);
        assert_eq!(offset_of!(ViseGameUiApiV1, picture_load), 288);
        assert_eq!(offset_of!(ViseGameUiApiV1, picture_release), 296);
        assert_eq!(offset_of!(ViseGameUiApiV1, phone_is_open), 336);
        assert_eq!(offset_of!(ViseGameUiApiV1, phone_screen_rect), 344);
        assert_eq!(offset_of!(ViseGameUiApiV1, phone_app_poll), 384);
        assert_eq!(offset_of!(ViseGameUiApiV1, picture_rgba), 592);
        assert_eq!(offset_of!(ViseGameUiApiV1, phone_screen_state), 632);
        assert_eq!(offset_of!(ViseGameUiApiV1, phone_overlay_set), 640);
        assert_eq!(offset_of!(ViseGameUiApiV1, phone_app_dot), 760);
    }
}
