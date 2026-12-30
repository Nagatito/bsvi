//! VISE Menu Extension ABI v1.2 (`vise-menu.asi` -> `vise_menu_get_ext_v1`).
//!
//! Dynamically attaches a "BetterSettings VI" submenu inside VISE's in-game menu
//! (`F5` -> Extensions & Custom Menus), allowing quick wallpaper/ringtone switching,
//! 3D phone overlay toggling, folder reloads, and live diagnostics alongside the 3D phone app.
//! Gracefully optional if `vise-menu.asi` is not installed.

use std::collections::VecDeque;
use std::ffi::{CString, c_char, c_void};
use std::mem::{offset_of, size_of};
use std::sync::Mutex;

use crate::vise::ViseStatus;

pub const VISE_MENU_EXT_ABI_MAJOR: u16 = 1;
pub type ViseMenuExtHandle = u64;

pub type ViseMenuActionFn = unsafe extern "C" fn(user: *mut c_void);
pub type ViseMenuToggleFn = unsafe extern "C" fn(user: *mut c_void, enabled: i32);
pub type ViseMenuIntFn = unsafe extern "C" fn(user: *mut c_void, value: i32);
pub type ViseMenuFloatFn = unsafe extern "C" fn(user: *mut c_void, value: f32);

/// Exact x64 layout of `vise_menu_ext_v1` from VISE SDK `custom_menu_plugin.cpp` (ABI 1.2).
#[repr(C)]
pub struct ViseMenuExtV1 {
    pub size: u32,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub register_submenu: Option<
        unsafe extern "C" fn(
            *const c_char,
            *const c_char,
            *const c_char,
            *mut ViseMenuExtHandle,
        ) -> ViseStatus,
    >,
    pub unregister_submenu: Option<unsafe extern "C" fn(ViseMenuExtHandle) -> ViseStatus>,
    pub register_action: Option<
        unsafe extern "C" fn(
            *const c_char,
            *const c_char,
            *const c_char,
            ViseMenuActionFn,
            *mut c_void,
            *mut ViseMenuExtHandle,
        ) -> ViseStatus,
    >,
    pub register_toggle: Option<
        unsafe extern "C" fn(
            *const c_char,
            *const c_char,
            *const c_char,
            i32,
            ViseMenuToggleFn,
            *mut c_void,
            *mut ViseMenuExtHandle,
        ) -> ViseStatus,
    >,
    pub unregister_item: Option<unsafe extern "C" fn(ViseMenuExtHandle) -> ViseStatus>,
    pub set_toggle_state: Option<unsafe extern "C" fn(ViseMenuExtHandle, i32) -> ViseStatus>,
    // ABI 1.1
    pub is_menu_open: Option<unsafe extern "C" fn() -> i32>,
    // ABI 1.2
    pub register_int: Option<
        unsafe extern "C" fn(
            *const c_char,
            *const c_char,
            *const c_char,
            i32,
            i32,
            i32,
            i32,
            ViseMenuIntFn,
            *mut c_void,
            *mut ViseMenuExtHandle,
        ) -> ViseStatus,
    >,
    pub register_float: Option<
        unsafe extern "C" fn(
            *const c_char,
            *const c_char,
            *const c_char,
            f32,
            f32,
            f32,
            f32,
            ViseMenuFloatFn,
            *mut c_void,
            *mut ViseMenuExtHandle,
        ) -> ViseStatus,
    >,
    pub register_list: Option<
        unsafe extern "C" fn(
            *const c_char,
            *const c_char,
            *const c_char,
            *const *const c_char,
            u32,
            i32,
            ViseMenuIntFn,
            *mut c_void,
            *mut ViseMenuExtHandle,
        ) -> ViseStatus,
    >,
    pub register_header: Option<
        unsafe extern "C" fn(*const c_char, *const c_char, *mut ViseMenuExtHandle) -> ViseStatus,
    >,
    pub set_int: Option<unsafe extern "C" fn(ViseMenuExtHandle, i32) -> ViseStatus>,
    pub set_float: Option<unsafe extern "C" fn(ViseMenuExtHandle, f32) -> ViseStatus>,
    pub set_list_index: Option<unsafe extern "C" fn(ViseMenuExtHandle, i32) -> ViseStatus>,
    pub register_info: Option<
        unsafe extern "C" fn(
            *const c_char,
            *const c_char,
            *const c_char,
            *mut ViseMenuExtHandle,
        ) -> ViseStatus,
    >,
    pub set_info_text:
        Option<unsafe extern "C" fn(ViseMenuExtHandle, *const c_char) -> ViseStatus>,
    pub set_label: Option<unsafe extern "C" fn(ViseMenuExtHandle, *const c_char) -> ViseStatus>,
    pub set_description:
        Option<unsafe extern "C" fn(ViseMenuExtHandle, *const c_char) -> ViseStatus>,
    pub set_visible: Option<unsafe extern "C" fn(ViseMenuExtHandle, i32) -> ViseStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    NextWallpaper,
    PrevWallpaper,
    ResetWallpaper,
    ReloadWallpapers,
    ToggleWallpapers(bool),
    ToggleAnimations(bool),
    NextRingtone,
    ResetRingtone,
    TogglePhoneApp,
    OpenWallpapersFolder,
    SelectGameFolder,
    CheckUpdates,
}

static COMMANDS: Mutex<VecDeque<MenuCommand>> = Mutex::new(VecDeque::new());

fn push_command(cmd: MenuCommand) {
    COMMANDS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push_back(cmd);
}

pub fn drain_commands() -> Vec<MenuCommand> {
    let mut guard = COMMANDS.lock().unwrap_or_else(|e| e.into_inner());
    guard.drain(..).collect()
}

struct MenuState {
    ext: *const ViseMenuExtV1,
    submenu: ViseMenuExtHandle,
    items: Vec<ViseMenuExtHandle>,
    status_info: ViseMenuExtHandle,
    wallpaper_info: ViseMenuExtHandle,
    ringtone_info: ViseMenuExtHandle,
    ringtone_service_info: ViseMenuExtHandle,
    wallpapers_toggle: ViseMenuExtHandle,
    animations_toggle: ViseMenuExtHandle,
}

// SAFETY: `vise-menu.asi` exports a static table valid while loaded; all calls are serialized by `MENU`.
unsafe impl Send for MenuState {}

static MENU: Mutex<Option<MenuState>> = Mutex::new(None);

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> *const c_void;
}

type GetMenuExtFn = unsafe extern "C" fn() -> *const ViseMenuExtV1;

const PAGE_ID: &str = "bsvi_settings";

unsafe extern "C" fn on_next_wallpaper(_: *mut c_void) {
    push_command(MenuCommand::NextWallpaper);
}
unsafe extern "C" fn on_prev_wallpaper(_: *mut c_void) {
    push_command(MenuCommand::PrevWallpaper);
}
unsafe extern "C" fn on_reset_wallpaper(_: *mut c_void) {
    push_command(MenuCommand::ResetWallpaper);
}
unsafe extern "C" fn on_reload_wallpapers(_: *mut c_void) {
    push_command(MenuCommand::ReloadWallpapers);
}
unsafe extern "C" fn on_toggle_wallpapers(_: *mut c_void, enabled: i32) {
    push_command(MenuCommand::ToggleWallpapers(enabled != 0));
}
unsafe extern "C" fn on_toggle_animations(_: *mut c_void, enabled: i32) {
    push_command(MenuCommand::ToggleAnimations(enabled != 0));
}
unsafe extern "C" fn on_next_ringtone(_: *mut c_void) {
    push_command(MenuCommand::NextRingtone);
}
unsafe extern "C" fn on_reset_ringtone(_: *mut c_void) {
    push_command(MenuCommand::ResetRingtone);
}
unsafe extern "C" fn on_toggle_phone_app(_: *mut c_void) {
    push_command(MenuCommand::TogglePhoneApp);
}
unsafe extern "C" fn on_open_folder(_: *mut c_void) {
    push_command(MenuCommand::OpenWallpapersFolder);
}
unsafe extern "C" fn on_select_game_folder(_: *mut c_void) {
    push_command(MenuCommand::SelectGameFolder);
}
unsafe extern "C" fn on_check_updates(_: *mut c_void) {
    push_command(MenuCommand::CheckUpdates);
}

#[cfg(windows)]
fn resolve_ext() -> Option<*const ViseMenuExtV1> {
    let wide_name: Vec<u16> = "vise-menu.asi\0".encode_utf16().collect();
    // SAFETY: Null-terminated UTF-16 module name.
    let module = unsafe { GetModuleHandleW(wide_name.as_ptr()) };
    if module.is_null() {
        return None;
    }
    // SAFETY: Null-terminated ASCII export name from `custom_menu_plugin.cpp`.
    let proc = unsafe {
        GetProcAddress(
            module,
            b"vise_menu_get_ext_v1\0".as_ptr().cast::<c_char>(),
        )
    };
    if proc.is_null() {
        return None;
    }
    // SAFETY: Export matches `const vise_menu_ext_v1* (VISE_CALL *)(void)`.
    let get_ext: GetMenuExtFn = unsafe { std::mem::transmute(proc) };
    let ext = unsafe { get_ext() };
    if ext.is_null() {
        return None;
    }
    // SAFETY: Non-null pointer returned by `vise-menu.asi`.
    let table = unsafe { &*ext };
    if (table.size as usize) < offset_of!(ViseMenuExtV1, is_menu_open)
        || table.abi_major != VISE_MENU_EXT_ABI_MAJOR
    {
        return None;
    }
    if table.register_submenu.is_none()
        || table.unregister_submenu.is_none()
        || table.register_action.is_none()
        || table.register_toggle.is_none()
        || table.unregister_item.is_none()
    {
        return None;
    }
    Some(ext)
}

#[cfg(not(windows))]
fn resolve_ext() -> Option<*const ViseMenuExtV1> {
    None
}

fn has_info_api(table: &ViseMenuExtV1) -> bool {
    (table.size as usize) >= offset_of!(ViseMenuExtV1, set_info_text) + size_of::<usize>()
        && table.register_info.is_some()
        && table.set_info_text.is_some()
}

/// Lazily registers the "BetterSettings VI" submenu once `vise-menu.asi` is loaded.
/// Safe to poll repeatedly (returns `true` once attached).
pub fn ensure_registered(wallpapers_enabled: bool, animations_enabled: bool) -> bool {
    let mut guard = MENU.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_some() {
        return true;
    }
    let Some(ext_ptr) = resolve_ext() else {
        return false;
    };
    // SAFETY: Validated `vise_menu_ext_v1` pointer.
    let ext = unsafe { &*ext_ptr };

    let c_page = CString::new(PAGE_ID).unwrap();
    let c_title = CString::new("BetterSettings VI").unwrap();
    let c_desc = CString::new(
        "Custom 3D phone wallpapers (PNG/JPEG/GIF/WebP), Opus ringtones, and updater.",
    )
    .unwrap();

    let mut submenu = 0u64;
    let status = unsafe {
        (ext.register_submenu.unwrap())(
            c_page.as_ptr(),
            c_title.as_ptr(),
            c_desc.as_ptr(),
            &mut submenu,
        )
    };
    if status != ViseStatus::Ok || submenu == 0 {
        return false;
    }

    let mut items = Vec::new();
    let mut status_info = 0u64;
    let mut wallpaper_info = 0u64;
    let mut ringtone_info = 0u64;
    let mut ringtone_service_info = 0u64;

    if has_info_api(ext) {
        let register_info = ext.register_info.unwrap();
        for (slot, label, initial) in [
            (
                &mut status_info,
                "Status",
                concat!("v", env!("BSVI_INSTALLED_VERSION"), " | VISE GameUI"),
            ),
            (&mut wallpaper_info, "Active Wallpaper", "Stock"),
            (&mut ringtone_info, "Active Ringtone", "Stock"),
            (&mut ringtone_service_info, "Ringtone Service", "Checking audio.rpf..."),
        ] {
            let c_label = CString::new(label).unwrap();
            let c_val = CString::new(initial).unwrap();
            let mut h = 0u64;
            if unsafe { register_info(c_page.as_ptr(), c_label.as_ptr(), c_val.as_ptr(), &mut h) }
                == ViseStatus::Ok
                && h != 0
            {
                *slot = h;
                items.push(h);
            }
        }
    }

    let add_action = |label: &str, desc: &str, cb: ViseMenuActionFn, items: &mut Vec<u64>| {
        let c_label = CString::new(label).unwrap();
        let c_desc = CString::new(desc).unwrap();
        let mut h = 0u64;
        if unsafe {
            (ext.register_action.unwrap())(
                c_page.as_ptr(),
                c_label.as_ptr(),
                c_desc.as_ptr(),
                cb,
                std::ptr::null_mut(),
                &mut h,
            )
        } == ViseStatus::Ok
            && h != 0
        {
            items.push(h);
        }
    };

    let add_toggle = |label: &str,
                      desc: &str,
                      initial: bool,
                      cb: ViseMenuToggleFn,
                      items: &mut Vec<u64>|
     -> u64 {
        let c_label = CString::new(label).unwrap();
        let c_desc = CString::new(desc).unwrap();
        let mut h = 0u64;
        if unsafe {
            (ext.register_toggle.unwrap())(
                c_page.as_ptr(),
                c_label.as_ptr(),
                c_desc.as_ptr(),
                i32::from(initial),
                cb,
                std::ptr::null_mut(),
                &mut h,
            )
        } == ViseStatus::Ok
            && h != 0
        {
            items.push(h);
            h
        } else {
            0
        }
    };

    add_action(
        "Toggle 3D Phone App Overlay",
        "Open or close the BetterSettings 3D phone screen while the phone is up.",
        on_toggle_phone_app,
        &mut items,
    );
    let wallpapers_toggle = add_toggle(
        "Custom Wallpapers",
        "Enable or disable custom wallpaper overrides on the 3D phone.",
        wallpapers_enabled,
        on_toggle_wallpapers,
        &mut items,
    );
    let animations_toggle = add_toggle(
        "Animated Wallpapers (GIF/WebP)",
        "Play animated wallpaper frames live on the 3D phone.",
        animations_enabled,
        on_toggle_animations,
        &mut items,
    );
    add_action(
        "Next Wallpaper",
        "Switch to the next image/GIF/WebP in BSVI\\Wallpapers.",
        on_next_wallpaper,
        &mut items,
    );
    add_action(
        "Previous Wallpaper",
        "Switch to the previous image/GIF/WebP in BSVI\\Wallpapers.",
        on_prev_wallpaper,
        &mut items,
    );
    add_action(
        "Restore Stock Wallpaper",
        "Clear custom wallpaper override and restore the default GTA VI background.",
        on_reset_wallpaper,
        &mut items,
    );
    add_action(
        "Reload Wallpapers Folder",
        "Rescan BSVI\\Wallpapers for newly added images or animations.",
        on_reload_wallpapers,
        &mut items,
    );
    add_action(
        "Next Custom Ringtone",
        "Cycle through custom MP3/WAV ringtones in BSVI\\Ringtones.",
        on_next_ringtone,
        &mut items,
    );
    add_action(
        "Restore Stock Ringtone",
        "Revert the current protagonist's ringtone to the stock GTA VI sound.",
        on_reset_ringtone,
        &mut items,
    );
    add_action(
        "Select GTA VI Game Folder (audio.rpf)...",
        "Choose the folder containing GTA VI's audio.rpf to enable custom ringtones without restarting.",
        on_select_game_folder,
        &mut items,
    );
    add_action(
        "Open Wallpapers Folder",
        "Open the BSVI\\Wallpapers folder in Windows Explorer.",
        on_open_folder,
        &mut items,
    );
    add_action(
        "Check for BSVI Updates",
        "Query GitHub Releases for a newer BetterSettings.asi version.",
        on_check_updates,
        &mut items,
    );

    *guard = Some(MenuState {
        ext: ext_ptr,
        submenu,
        items,
        status_info,
        wallpaper_info,
        ringtone_info,
        ringtone_service_info,
        wallpapers_toggle,
        animations_toggle,
    });
    crate::vise::log_info("BSVI: registered submenu in vise-menu.asi (Menu Extension ABI 1.2)");
    true
}

pub fn update_status(
    status_text: &str,
    wallpaper_name: &str,
    ringtone_name: &str,
    ringtone_service: &str,
    wallpapers_enabled: bool,
    animations_enabled: bool,
) {
    let guard = MENU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = guard.as_ref() else {
        return;
    };
    // SAFETY: `state.ext` stays valid until `shutdown` clears `MENU`.
    let ext = unsafe { &*state.ext };
    if has_info_api(ext) {
        let set_info = ext.set_info_text.unwrap();
        for (handle, text) in [
            (state.status_info, status_text),
            (state.wallpaper_info, wallpaper_name),
            (state.ringtone_info, ringtone_name),
            (state.ringtone_service_info, ringtone_service),
        ] {
            if handle != 0 {
                if let Ok(c_text) = CString::new(text) {
                    let _ = unsafe { set_info(handle, c_text.as_ptr()) };
                }
            }
        }
    }
    if let Some(set_toggle) = ext.set_toggle_state {
        if state.wallpapers_toggle != 0 {
            let _ = unsafe { set_toggle(state.wallpapers_toggle, i32::from(wallpapers_enabled)) };
        }
        if state.animations_toggle != 0 {
            let _ = unsafe { set_toggle(state.animations_toggle, i32::from(animations_enabled)) };
        }
    }
}

pub fn is_menu_open() -> bool {
    let guard = MENU.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = guard.as_ref() else {
        return false;
    };
    // SAFETY: `state.ext` stays valid until `shutdown`.
    let ext = unsafe { &*state.ext };
    if (ext.size as usize) >= offset_of!(ViseMenuExtV1, is_menu_open) + size_of::<usize>() {
        if let Some(f) = ext.is_menu_open {
            return unsafe { f() } != 0;
        }
    }
    false
}

pub fn shutdown() {
    let state = MENU.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(state) = state else {
        return;
    };
    // SAFETY: Unregister items and submenu before plugin unload.
    let ext = unsafe { &*state.ext };
    if let Some(unreg_item) = ext.unregister_item {
        for handle in state.items.into_iter().rev() {
            if handle != 0 {
                let _ = unsafe { unreg_item(handle) };
            }
        }
    }
    if let Some(unreg_sub) = ext.unregister_submenu {
        if state.submenu != 0 {
            let _ = unsafe { unreg_sub(state.submenu) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vise_menu_ext_v1_layout_matches_sdk() {
        assert_eq!(offset_of!(ViseMenuExtV1, register_submenu), 8);
        assert_eq!(offset_of!(ViseMenuExtV1, is_menu_open), 56);
        assert_eq!(offset_of!(ViseMenuExtV1, register_int), 64);
        assert_eq!(offset_of!(ViseMenuExtV1, register_info), 120);
        assert_eq!(offset_of!(ViseMenuExtV1, set_info_text), 128);
        assert_eq!(size_of::<ViseMenuExtV1>(), 160);
    }
}
