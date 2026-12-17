#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DLL_PROCESS_ATTACH: u32 = 1;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateThread(
        thread_attributes: *const c_void,
        stack_size: usize,
        start_address: Option<unsafe extern "system" fn(*mut c_void) -> u32>,
        parameter: *mut c_void,
        creation_flags: u32,
        thread_id: *mut u32,
    ) -> *mut c_void;
    fn GetModuleHandleExW(flags: u32, address: *const u16, result: *mut *mut c_void) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn GetModuleFileNameW(module: *mut c_void, filename: *mut u16, size: u32) -> u32;
}

/// Windows loader entry point. Keep the loader-lock path limited to scheduling
/// initialization; filesystem and Rust standard-library work happens afterward.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
    module: *mut c_void,
    reason: u32,
    _reserved: *mut c_void,
) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        // SAFETY: CreateThread receives a process-lifetime callback and the
        // module handle supplied by Windows. We do not wait for the new thread.
        let thread = unsafe {
            CreateThread(
                std::ptr::null(),
                0,
                Some(initialize_on_worker),
                module,
                0,
                std::ptr::null_mut(),
            )
        };
        if !thread.is_null() {
            // SAFETY: Closing this handle does not stop the worker thread.
            unsafe { CloseHandle(thread) };
        }
    }
    1
}

/// Stable diagnostic export for smoke checks and future compatibility probing.
#[unsafe(no_mangle)]
pub extern "system" fn bsvi_version() -> u32 {
    0x0000_2B00
}

unsafe extern "system" fn initialize_on_worker(module: *mut c_void) -> u32 {
    let dll_path = module_path(module);
    update::set_dll_path(dll_path.clone());
    wallpaper::set_directory(&dll_path);
    integration::ringtone_trace::set_directory(&dll_path);
    integration::ringtone_native::set_directory(&dll_path);
    let log_path = log_path(&dll_path);
    let log_path = if write_startup_record(&log_path, &dll_path).is_ok() {
        log_path
    } else {
        // Logging is best-effort: a read-only install must not prevent loading.
        if let Some(parent) = std::env::var_os("LOCALAPPDATA") {
            let fallback = PathBuf::from(parent)
                .join("BetterSettings")
                .join("logs")
                .join("bsvi.log");
            let _ = write_startup_record(&fallback, &dll_path);
            fallback
        } else {
            log_path
        }
    };

    append_log(
        &log_path,
        "Target scan: checking for GTA VI 1.0.2.1 phone symbols",
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(result) = integration::scan_loaded_target() {
            append_log(&log_path, &result.log_line());
            if let integration::ScanResult::Supported { image_base, .. } = result {
                if std::env::var_os("BSVI_PHONE_TILE")
                    .or_else(|| std::env::var_os("CWVI_PHONE_TILE"))
                    .as_deref()
                    != Some(std::ffi::OsStr::new("0"))
                {
                    let mut pinned = std::ptr::null_mut();
                    let address = DllMain as *const () as *const u16;
                    if unsafe { GetModuleHandleExW(5, address, &mut pinned) } == 0 {
                        append_log(&log_path, "Phone observer: could not pin DLL");
                    } else {
                        match integration::install_observer(image_base, log_path.clone()) {
                            Ok(()) => {
                                append_log(&log_path, "Phone tile: hooks active");
                                if !cfg!(feature = "simulate-update") {
                                    update::note_updated_startup(&dll_path);
                                    if let Err(error) = update::cleanup_backups(&dll_path) {
                                        append_log(
                                            &log_path,
                                            &format!("Update backup cleanup: {error}"),
                                        );
                                    }
                                }
                            }
                            Err(error) => {
                                append_log(&log_path, &format!("Phone observer: {error}"))
                            }
                        }
                    }
                }
            }
            break;
        }
        if Instant::now() >= deadline {
            append_log(
                &log_path,
                "Target scan: supported game image not found; phone integration remains inactive",
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    0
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

fn log_path(dll_path: &Path) -> PathBuf {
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
    dll_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("bsvi.log")
}

fn write_startup_record(path: &Path, dll_path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut log = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(
        log,
        "BSVI v{}: native DLL attached",
        env!("BSVI_INSTALLED_VERSION")
    )?;
    writeln!(log, "Module: {}", dll_path.display())?;
    log.flush()
}

mod frame;
mod integration;
mod phonescreen;
mod title;

mod wallpaper;

mod import_image;

mod update;
mod url_import;

mod locale;

mod unicode_text;
