#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const DLL_PROCESS_ATTACH: u32 = 1;
const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;
const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: u32 = 0x0000_0002;

static MODULE_HANDLE: AtomicUsize = AtomicUsize::new(0);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleExW(flags: u32, address: *const u16, result: *mut *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, filename: *mut u16, size: u32) -> u32;
}

/// Windows loader entry point.
///
/// Under VISE, `DllMain` never spawns worker threads or performs filesystem I/O
/// under loader lock; it only records the module handle so `vise_plugin_init`
/// can resolve the `.asi` directory deterministically.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
    module: *mut c_void,
    reason: u32,
    _reserved: *mut c_void,
) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        MODULE_HANDLE.store(module as usize, Ordering::Release);
    }
    1
}

/// Stable diagnostic export for smoke checks and compatibility probing.
#[unsafe(no_mangle)]
pub extern "system" fn bsvi_version() -> u32 {
    0x0000_2C00
}

/// Optional VISE early-boot callback (Windows).
///
/// Invoked by VISE as soon as GTA VI is matched in memory (seconds before
/// `vise_plugin_init`). Must remain short and allocation-free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_plugin_start_early(image: *const vise::ViseTargetImageInfoV1) {
    // SAFETY: `image` is provided by VISE and valid for the duration of this call.
    unsafe { vise::record_early_image(image) };
}

/// Primary VISE plugin entry point (Developer SDK 1.2.2 / C ABI 1.4–1.11).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_plugin_init(
    host: *const vise::ViseHostApiV1,
    info: *mut vise::VisePluginInfoV1,
) -> vise::ViseStatus {
    if host.is_null() || info.is_null() {
        return vise::ViseStatus::ErrInvalidArg;
    }

    // SAFETY: `host` is validated for ABI major/minor and table size inside `init_session`.
    if let Err(status) = unsafe { vise::init_session(host) } {
        return status;
    }

    // VISE zero-initializes `info` (`info->size == 0`) before calling `vise_plugin_init`;
    // the plugin must populate `size`, `abi_major`, `abi_minor`, and `'static` metadata views.
    // SAFETY: `info` is non-null and writable for `sizeof(VisePluginInfoV1)` per VISE C ABI.
    let info_ref = unsafe { &mut *info };
    *info_ref = vise::VisePluginInfoV1 {
        size: std::mem::size_of::<vise::VisePluginInfoV1>() as u32,
        abi_major: vise::VISE_ABI_MAJOR,
        abi_minor: vise::VISE_PLUGIN_MIN_MINOR,
        name: vise::ViseStrView::from_static("BetterSettings VI"),
        version: vise::ViseStrView::from_static(env!("BSVI_INSTALLED_VERSION")),
        author: vise::ViseStrView::from_static("Nagatito (VISE Native)"),
    };

    initialize_plugin();
    vise::ViseStatus::Ok
}

/// Optional VISE plugin shutdown callback.
///
/// Called once after a successful `vise_plugin_init` when VISE tears down or
/// unloads plugins. Stops the GameUI script fiber, menu extension, and audio hooks.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vise_plugin_shutdown(_host: *const vise::ViseHostApiV1) {
    vise::log_info("BSVI: shutting down plugin");
    integration::shutdown_observer();
    vise::shutdown_session();
}

fn initialize_plugin() {
    let plugin_path = resolve_module_path();
    update::set_dll_path(plugin_path.clone());
    wallpaper::set_directory(&plugin_path);
    integration::ringtone_trace::set_directory(&plugin_path);
    integration::ringtone_native::set_directory(&plugin_path);

    let log_path = log_path(&plugin_path);
    let log_path = if write_startup_record(&log_path, &plugin_path).is_ok() {
        log_path
    } else if let Some(parent) = std::env::var_os("LOCALAPPDATA") {
        let fallback = PathBuf::from(parent)
            .join("BetterSettings")
            .join("logs")
            .join("bsvi.log");
        let _ = write_startup_record(&fallback, &plugin_path);
        fallback
    } else {
        log_path
    };

    let abi_minor = vise::host_abi_minor().unwrap_or(0);
    let has_script_tick = vise::has_capability("script_tick");
    let startup_msg = format!(
        "BSVI v{} initialized under VISE ABI 1.{abi_minor} (native SDK 1.2.2 GameUI mode, script_tick={has_script_tick}); module={}",
        env!("BSVI_INSTALLED_VERSION"),
        plugin_path.display()
    );
    vise::log_info(&startup_msg);
    append_log(&log_path, &startup_msg);

    if std::env::var_os("BSVI_PHONE_TILE")
        .or_else(|| std::env::var_os("CWVI_PHONE_TILE"))
        .as_deref()
        == Some(std::ffi::OsStr::new("0"))
    {
        let msg = "BSVI: phone integration disabled via BSVI_PHONE_TILE=0";
        vise::log_info(msg);
        append_log(&log_path, msg);
        return;
    }

    let image_base = resolve_game_image_base(&log_path);

    match integration::install_observer(image_base, log_path.clone()) {
        Ok(()) => {
            let msg = "BSVI: VISE GameUI cooperative fiber active (zero game-memory phone hooks)";
            vise::log_info(msg);
            append_log(&log_path, msg);
            if !cfg!(feature = "simulate-update") {
                update::note_updated_startup(&plugin_path);
                if let Err(error) = update::cleanup_backups(&plugin_path) {
                    let msg = format!("Update backup cleanup: {error}");
                    vise::log_warn(&msg);
                    append_log(&log_path, &msg);
                }
            }
        }
        Err(error) => {
            let msg = format!("BSVI: observer init failed ({error})");
            vise::log_error(&msg);
            append_log(&log_path, &msg);
        }
    }
}

fn resolve_game_image_base(log_path: &Path) -> usize {
    let scan_result = match vise::resolve_target_image() {
        Some(target) => {
            let msg = format!(
                "Target image supplied by VISE at {:#X} (timestamp={:#010X}, size={})",
                target.base_address, target.coff_timestamp, target.image_size
            );
            vise::log_info(&msg);
            append_log(log_path, &msg);
            integration::verify_target_image(
                target.base_address,
                target.image_size,
                target.coff_timestamp,
            )
            .or_else(integration::scan_loaded_target)
        }
        None => integration::scan_loaded_target(),
    };

    match scan_result {
        Some(result) => {
            let summary = result.log_line();
            vise::log_info(&summary);
            append_log(log_path, &summary);
            match result {
                integration::ScanResult::Supported { image_base, .. } => image_base,
                _ => 0,
            }
        }
        None => {
            let msg = "BSVI: GTA VI image not yet mapped during init; proceeding via VISE GameUI fiber";
            vise::log_info(msg);
            append_log(log_path, msg);
            0
        }
    }
}

fn resolve_module_path() -> PathBuf {
    let mut module = MODULE_HANDLE.load(Ordering::Acquire) as *mut c_void;
    if module.is_null() {
        let address = vise_plugin_init as *const () as *const u16;
        // SAFETY: `address` resides inside this plugin image; UNCHANGED_REFCOUNT avoids leaking a ref.
        let _ = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                address,
                &mut module,
            )
        };
    }
    if module.is_null() {
        return PathBuf::new();
    }
    let raw = module_path(module);
    // When VISE's `enable_plugin_watch` is active, plugins execute from a shadow copy
    // inside `plugins\.vise-hot\BetterSettings.<gen>.<pid>.asi`. Normalize back to
    // `plugins\BetterSettings.asi` so BSVI data folders and updates stay in `plugins\`.
    if let Some(parent) = raw.parent() {
        if parent
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(".vise-hot"))
        {
            if let Some(plugins_dir) = parent.parent() {
                return plugins_dir.join("BetterSettings.asi");
            }
        }
    }
    raw
}

fn append_log(path: &Path, line: &str) {
    if let Ok(mut log) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(log, "{line}");
        let _ = log.flush();
    }
}

fn module_path(module: *mut c_void) -> PathBuf {
    let mut buffer = vec![0u16; 32_768];
    // SAFETY: The output buffer is writable for its declared capacity and the
    // module handle came from the Windows loader.
    let length =
        unsafe { GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return PathBuf::new();
    }
    buffer.truncate(length);
    PathBuf::from(String::from_utf16_lossy(&buffer))
}

fn log_path(plugin_path: &Path) -> PathBuf {
    if let Some(path) =
        std::env::var_os("BSVI_LOG_PATH").or_else(|| std::env::var_os("CWVI_LOG_PATH"))
    {
        return PathBuf::from(path);
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local_app_data)
            .join("BetterSettings")
            .join("logs")
            .join("bsvi.log");
    }
    plugin_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("bsvi.log")
}

fn write_startup_record(path: &Path, plugin_path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if path.exists() {
        let prev = path.with_extension("prev.log");
        let _ = fs::remove_file(&prev);
        let _ = fs::rename(path, &prev);
    }
    let mut log = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)?;
    writeln!(
        log,
        "BSVI v{}: VISE plugin attached (SDK 1.2.2 GameUI)",
        env!("BSVI_INSTALLED_VERSION")
    )?;
    writeln!(log, "Module: {}", plugin_path.display())?;
    log.flush()
}

mod config;
mod frame;
mod import_image;
mod integration;
mod locale;
mod phonescreen;
mod title;
mod unicode_text;
mod update;
mod url_import;
mod vise;
mod vise_gameui;
mod vise_menu;
mod wallpaper;
