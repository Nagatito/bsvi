//! VISE (VI Script Extender) C ABI 1.11 bindings and host session bridge.
//!
//! Layout and calling conventions mirror `letilav0/VISE` Developer SDK 1.2.2
//! (`sdk/include/vise.h`). On Windows x64, `extern "C"` matches `__cdecl` (`VISE_CALL`).

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

pub const VISE_ABI_MAJOR: u16 = 1;
/// Minimum host minor version needed for cooperative script fibers (`register_script` / `script_wait`, ABI 1.4).
/// Compatible with VISE ABI 1.4 through 1.11+.
pub const VISE_PLUGIN_MIN_MINOR: u16 = 4;
pub const VISE_HOOKS_ABI_MINOR: u16 = 6;
#[allow(dead_code)]
pub const VISE_LATEST_KNOWN_MINOR: u16 = 11;
pub const VISE_NATIVE_MAX_ARGS: usize = 32;
pub const VISE_NATIVE_MAX_RETURNS: usize = 4;
/// Fallback 1.0.2.1 native hash for `PAD::DISABLE_CONTROL_ACTION` (`profiles/natives.1.0.2.1.json`).
const DEFAULT_DISABLE_CONTROL_ACTION_HASH: u64 = 0xF863_0943_0166_4992;

/// Exact x64 layout of `vise_native_ctx_v1` from VISE Developer SDK 1.2.2 (`sdk/include/vise.h`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ViseNativeCtxV1 {
    pub size: u32,
    pub arg_count: u32,
    pub return_count: u32,
    pub flags: u32,
    pub args: [u64; VISE_NATIVE_MAX_ARGS],
    pub returns: [u64; VISE_NATIVE_MAX_RETURNS],
}

impl Default for ViseNativeCtxV1 {
    fn default() -> Self {
        Self {
            size: size_of::<Self>() as u32,
            arg_count: 0,
            return_count: 0,
            flags: 0,
            args: [0u64; VISE_NATIVE_MAX_ARGS],
            returns: [0u64; VISE_NATIVE_MAX_RETURNS],
        }
    }
}

/// ASCII-lowercased Jenkins one-at-a-time 32-bit hash matching VISE's `natives::joaat32`.
pub const fn joaat32(text: &str) -> u32 {
    let bytes = text.as_bytes();
    let mut h = 0u32;
    let mut i = 0usize;
    while i < bytes.len() {
        let mut ch = bytes[i];
        if ch >= b'A' && ch <= b'Z' {
            ch += b'a' - b'A';
        }
        h = h.wrapping_add(ch as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h = h.wrapping_add(h << 15);
    h
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViseStatus {
    Ok = 0,
    ErrInvalidArg = 1,
    ErrAbiMismatch = 2,
    ErrNotSupported = 3,
    ErrAlreadyRegistered = 4,
    ErrOutOfMemory = 5,
    ErrNotFound = 6,
    ErrUnavailable = 7,
    ErrInternal = 8,
}

#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ViseLogLevel {
    Trace = 0,
    Debug = 1,
    Info = 2,
    Warn = 3,
    Error = 4,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ViseStrView {
    pub data: *const u8,
    pub len: usize,
}

impl ViseStrView {
    pub const fn from_static(text: &'static str) -> Self {
        Self {
            data: text.as_ptr(),
            len: text.len(),
        }
    }

    pub fn from_borrowed(text: &str) -> Self {
        Self {
            data: if text.is_empty() {
                std::ptr::null()
            } else {
                text.as_ptr()
            },
            len: text.len(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViseHandle {
    pub id: u32,
    pub generation: u32,
}

impl ViseHandle {
    pub const fn is_valid(self) -> bool {
        self.id != 0
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ViseTargetImageInfoV1 {
    pub size: u32,
    pub coff_timestamp: u32,
    pub base_address: u64,
    pub image_size: u64,
    pub build: ViseStrView,
}

impl Default for ViseTargetImageInfoV1 {
    fn default() -> Self {
        Self {
            size: size_of::<Self>() as u32,
            coff_timestamp: 0,
            base_address: 0,
            image_size: 0,
            build: ViseStrView {
                data: std::ptr::null(),
                len: 0,
            },
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ViseHookDescV1 {
    pub size: u32,
    pub flags: u32,
    pub target_rva: u64,
    pub detour: *mut c_void,
    pub original: *mut *mut c_void,
    pub expected: *const u8,
    pub expected_len: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct VisePluginInfoV1 {
    pub size: u32,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub name: ViseStrView,
    pub version: ViseStrView,
    pub author: ViseStrView,
}

pub type ViseTickFn = unsafe extern "C" fn(user: *mut c_void, dt_seconds: f64);
pub type ViseUiFn = unsafe extern "C" fn(user: *mut c_void);
pub type ViseScriptFn = unsafe extern "C" fn(user: *mut c_void);

/// Full VISE host vtable through ABI 1.7–1.11 (`sdk/include/vise.h`).
/// Every slot past `abi_minor` is guarded by checking both `host.abi_minor` and `host.size`.
#[repr(C)]
pub struct ViseHostApiV1 {
    pub size: u32,
    pub abi_major: u16,
    pub abi_minor: u16,
    pub ctx: *mut c_void,

    // ABI 1.0
    pub log: Option<unsafe extern "C" fn(*mut c_void, ViseLogLevel, ViseStrView)>,
    pub register_tick: Option<
        unsafe extern "C" fn(*mut c_void, ViseTickFn, *mut c_void, *mut ViseHandle) -> ViseStatus,
    >,
    pub unregister_tick: Option<unsafe extern "C" fn(*mut c_void, ViseHandle) -> ViseStatus>,
    pub query_capability:
        Option<unsafe extern "C" fn(*mut c_void, ViseStrView, *mut i32) -> ViseStatus>,
    pub register_ui: Option<
        unsafe extern "C" fn(
            *mut c_void,
            ViseStrView,
            ViseUiFn,
            *mut c_void,
            *mut ViseHandle,
        ) -> ViseStatus,
    >,
    pub unregister_ui: Option<unsafe extern "C" fn(*mut c_void, ViseHandle) -> ViseStatus>,

    // ABI 1.1
    pub invoke_native: Option<unsafe extern "C" fn(*mut c_void, u64, *mut c_void) -> ViseStatus>,
    pub invoke_interface:
        Option<unsafe extern "C" fn(*mut c_void, u32, u32, *mut c_void) -> ViseStatus>,
    pub resolve_native_name:
        Option<unsafe extern "C" fn(*mut c_void, ViseStrView, *mut u64) -> ViseStatus>,

    // ABI 1.2
    pub is_menu_open: Option<unsafe extern "C" fn(*mut c_void, *mut i32) -> ViseStatus>,
    pub target_image:
        Option<unsafe extern "C" fn(*mut c_void, *mut ViseTargetImageInfoV1) -> ViseStatus>,

    // ABI 1.3
    pub subscribe_event: Option<
        unsafe extern "C" fn(
            *mut c_void,
            ViseStrView,
            *const c_void,
            *mut c_void,
            *mut ViseHandle,
        ) -> ViseStatus,
    >,
    pub unsubscribe_event: Option<unsafe extern "C" fn(*mut c_void, ViseHandle) -> ViseStatus>,
    pub emit_event:
        Option<unsafe extern "C" fn(*mut c_void, ViseStrView, ViseStrView, u32) -> ViseStatus>,

    // ABI 1.4
    pub register_script: Option<
        unsafe extern "C" fn(*mut c_void, ViseScriptFn, *mut c_void, *mut ViseHandle) -> ViseStatus,
    >,
    pub unregister_script: Option<unsafe extern "C" fn(*mut c_void, ViseHandle) -> ViseStatus>,
    pub script_wait: Option<unsafe extern "C" fn(*mut c_void, f64) -> ViseStatus>,
    pub register_hud: Option<
        unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void, *mut ViseHandle) -> ViseStatus,
    >,
    pub unregister_hud: Option<unsafe extern "C" fn(*mut c_void, ViseHandle) -> ViseStatus>,
    pub register_key: Option<
        unsafe extern "C" fn(*mut c_void, *const c_void, *mut c_void, *mut ViseHandle) -> ViseStatus,
    >,
    pub unregister_key: Option<unsafe extern "C" fn(*mut c_void, ViseHandle) -> ViseStatus>,

    // ABI 1.5
    pub register_pause_entry: Option<
        unsafe extern "C" fn(*mut c_void, *const c_void, *mut ViseHandle) -> ViseStatus,
    >,
    pub unregister_pause_entry:
        Option<unsafe extern "C" fn(*mut c_void, ViseHandle) -> ViseStatus>,
    pub set_pause_page_active:
        Option<unsafe extern "C" fn(*mut c_void, ViseHandle, i32) -> ViseStatus>,
    pub return_to_pause_entry:
        Option<unsafe extern "C" fn(*mut c_void, ViseHandle) -> ViseStatus>,

    // ABI 1.6
    pub register_hook: Option<
        unsafe extern "C" fn(*mut c_void, *const ViseHookDescV1, *mut ViseHandle) -> ViseStatus,
    >,
    pub unregister_hook: Option<unsafe extern "C" fn(*mut c_void, ViseHandle) -> ViseStatus>,

    // ABI 1.7 - 1.11
    pub read_log: Option<
        unsafe extern "C" fn(*mut c_void, u64, *const c_void, *mut c_void, *mut u64) -> ViseStatus,
    >,
}

/// Byte size of `ViseHostApiV1` up through the ABI 1.2 `target_image` slot.
pub const ABI_1_2_MIN_SIZE: usize = offset_of!(ViseHostApiV1, subscribe_event);
/// Byte size of `ViseHostApiV1` up through the ABI 1.4 `unregister_key` slot.
pub const ABI_1_4_MIN_SIZE: usize = offset_of!(ViseHostApiV1, register_pause_entry);
/// Byte size of `ViseHostApiV1` up through the ABI 1.6 `unregister_hook` slot.
pub const ABI_1_6_MIN_SIZE: usize = offset_of!(ViseHostApiV1, read_log);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetImage {
    pub base_address: usize,
    pub image_size: u32,
    pub coff_timestamp: u32,
}

static EARLY_BASE: AtomicU64 = AtomicU64::new(0);
static EARLY_SIZE: AtomicU32 = AtomicU32::new(0);
static EARLY_TIMESTAMP: AtomicU32 = AtomicU32::new(0);
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
static DISABLE_CONTROL_HASH: AtomicU64 = AtomicU64::new(0);

struct HostSession {
    host: *const ViseHostApiV1,
    abi_minor: u16,
    table_size: usize,
    script_handle: ViseHandle,
    tick_handle: ViseHandle,
}

// SAFETY: VISE guarantees the `vise_host_api_v1` table remains valid for the entire
// plugin lifecycle from `vise_plugin_init` through `vise_plugin_shutdown`, and its
// host API slots are thread-safe as documented in `vise.h`.
unsafe impl Send for HostSession {}

static SESSION: Mutex<Option<HostSession>> = Mutex::new(None);

/// Records the target image discovered during `vise_plugin_start_early`.
/// Keeps the early callback lock-free and allocation-free as required by VISE.
pub unsafe fn record_early_image(image: *const ViseTargetImageInfoV1) {
    if image.is_null() {
        return;
    }
    // SAFETY: VISE guarantees `image` is readable for the duration of `vise_plugin_start_early`.
    let info = unsafe { &*image };
    if (info.size as usize) < offset_of!(ViseTargetImageInfoV1, build) {
        return;
    }
    if info.base_address == 0 || info.image_size == 0 {
        return;
    }
    if let Ok(size) = u32::try_from(info.image_size) {
        EARLY_SIZE.store(size, Ordering::Release);
        EARLY_TIMESTAMP.store(info.coff_timestamp, Ordering::Release);
        EARLY_BASE.store(info.base_address, Ordering::Release);
    }
}

pub fn early_target_image() -> Option<TargetImage> {
    let base = EARLY_BASE.load(Ordering::Acquire);
    let size = EARLY_SIZE.load(Ordering::Acquire);
    let timestamp = EARLY_TIMESTAMP.load(Ordering::Acquire);
    if base == 0 || size == 0 {
        return None;
    }
    Some(TargetImage {
        base_address: usize::try_from(base).ok()?,
        image_size: size,
        coff_timestamp: timestamp,
    })
}

/// Validates host compatibility against ABI 1.4+ (up through ABI 1.11+).
pub unsafe fn validate_host(host: *const ViseHostApiV1) -> Result<(u16, usize), ViseStatus> {
    if host.is_null() {
        return Err(ViseStatus::ErrInvalidArg);
    }
    // SAFETY: Non-null host pointer provided by VISE during `vise_plugin_init`.
    let size = unsafe { (*host).size } as usize;
    if size < ABI_1_4_MIN_SIZE {
        return Err(ViseStatus::ErrAbiMismatch);
    }
    let abi_major = unsafe { (*host).abi_major };
    let abi_minor = unsafe { (*host).abi_minor };
    if abi_major != VISE_ABI_MAJOR || abi_minor < VISE_PLUGIN_MIN_MINOR {
        return Err(ViseStatus::ErrAbiMismatch);
    }
    Ok((abi_minor, size))
}

/// Initializes the active VISE host session.
pub unsafe fn init_session(host: *const ViseHostApiV1) -> Result<(), ViseStatus> {
    let (abi_minor, table_size) = unsafe { validate_host(host)? };
    SHUTTING_DOWN.store(false, Ordering::Release);

    let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(HostSession {
        host,
        abi_minor,
        table_size,
        script_handle: ViseHandle::default(),
        tick_handle: ViseHandle::default(),
    });
    Ok(())
}

pub fn is_shutting_down() -> bool {
    SHUTTING_DOWN.load(Ordering::Acquire)
}

pub fn host_abi_minor() -> Option<u16> {
    SESSION
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|session| session.abi_minor)
}

pub fn has_capability(name: &str) -> bool {
    let (ctx, query_fn) = {
        let guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = guard.as_ref() else {
            return false;
        };
        // SAFETY: Host table stays valid until `shutdown_session` clears `SESSION`.
        let api = unsafe { &*session.host };
        let Some(query_fn) = api.query_capability else {
            return false;
        };
        (api.ctx, query_fn)
    };
    let mut present = 0i32;
    let status = unsafe {
        query_fn(
            ctx,
            ViseStrView::from_borrowed(name),
            &mut present as *mut i32,
        )
    };
    status == ViseStatus::Ok && present != 0
}

pub fn is_vise_menu_open() -> bool {
    let (ctx, menu_fn) = {
        let guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = guard.as_ref() else {
            return false;
        };
        if session.table_size < ABI_1_2_MIN_SIZE {
            return false;
        }
        // SAFETY: Table size validated for ABI 1.2+.
        let api = unsafe { &*session.host };
        let Some(menu_fn) = api.is_menu_open else {
            return false;
        };
        (api.ctx, menu_fn)
    };
    let mut open = 0i32;
    // SAFETY: `ctx` and `menu_fn` belong to the active VISE host.
    let status = unsafe { menu_fn(ctx, &mut open as *mut i32) };
    status == ViseStatus::Ok && open != 0
}

/// Resolves a canonical native name (e.g. `"PAD::DISABLE_CONTROL_ACTION"`) via VISE ABI 1.1.
pub fn resolve_native_name(name: &str) -> Option<u64> {
    let (ctx, resolve_fn) = {
        let guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let session = guard.as_ref()?;
        if session.table_size < ABI_1_2_MIN_SIZE {
            return None;
        }
        // SAFETY: Table size validated for ABI 1.1+ (ABI_1_2_MIN_SIZE covers all ABI 1.1 slots).
        let api = unsafe { &*session.host };
        (api.ctx, api.resolve_native_name?)
    };
    let mut hash = 0u64;
    // SAFETY: `ctx` and `resolve_fn` belong to the active VISE host; `name` lives across the call.
    let status = unsafe { resolve_fn(ctx, ViseStrView::from_borrowed(name), &mut hash) };
    (status == ViseStatus::Ok && hash != 0).then_some(hash)
}

/// Invokes `PAD::DISABLE_CONTROL_ACTION(group, control_hash, disable_related)` on the game script thread
/// for every `(group, control_hash)` pair while acquiring the VISE session lock only once per frame.
pub fn disable_control_actions(groups: &[i32], controls: &[u32], disable_related: bool) {
    if groups.is_empty() || controls.is_empty() {
        return;
    }
    let mut hash = DISABLE_CONTROL_HASH.load(Ordering::Acquire);
    if hash == 0 {
        hash = resolve_native_name("PAD::DISABLE_CONTROL_ACTION")
            .unwrap_or(DEFAULT_DISABLE_CONTROL_ACTION_HASH);
        DISABLE_CONTROL_HASH.store(hash, Ordering::Release);
    }

    let (ctx, invoke_fn) = {
        let guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = guard.as_ref() else {
            return;
        };
        if session.table_size < ABI_1_2_MIN_SIZE {
            return;
        }
        // SAFETY: Table size validated for ABI 1.1+.
        let api = unsafe { &*session.host };
        let Some(invoke_fn) = api.invoke_native else {
            return;
        };
        (api.ctx, invoke_fn)
    };

    let related = u64::from(disable_related);
    for &group in groups {
        let group_arg = (group as u32) as u64;
        for &control_hash in controls {
            let mut call = ViseNativeCtxV1::default();
            call.arg_count = 3;
            call.args[0] = group_arg;
            call.args[1] = control_hash as u64;
            call.args[2] = related;
            // SAFETY: Called from VISE script fiber with a valid size-tagged `ViseNativeCtxV1`.
            let _ = unsafe {
                invoke_fn(ctx, hash, (&mut call as *mut ViseNativeCtxV1).cast::<c_void>())
            };
        }
    }
}

/// Invokes `PAD::DISABLE_CONTROL_ACTION(group, control_hash, disable_related)` on the game script thread.
#[allow(dead_code)]
pub fn disable_control_action(group: i32, control_hash: u32, disable_related: bool) {
    disable_control_actions(&[group], &[control_hash], disable_related);
}

pub fn log(level: ViseLogLevel, message: &str) {
    let (ctx, log_fn) = {
        let guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = guard.as_ref() else {
            return;
        };
        // SAFETY: Host table stays valid until `shutdown_session` clears `SESSION`.
        let api = unsafe { &*session.host };
        (api.ctx, api.log)
    };
    if let Some(log_fn) = log_fn {
        let view = ViseStrView::from_borrowed(message);
        // SAFETY: `ctx` and `log_fn` belong to the active VISE host; `view` lives across the call.
        unsafe { log_fn(ctx, level, view) };
    }
}

pub fn log_info(message: &str) {
    log(ViseLogLevel::Info, message);
}

pub fn log_warn(message: &str) {
    log(ViseLogLevel::Warn, message);
}

pub fn log_error(message: &str) {
    log(ViseLogLevel::Error, message);
}

/// Resolves the target GTA VI image from `vise_plugin_start_early` or `host.target_image`.
pub fn resolve_target_image() -> Option<TargetImage> {
    if let Some(early) = early_target_image() {
        return Some(early);
    }
    let (ctx, target_fn) = {
        let guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let session = guard.as_ref()?;
        if session.table_size < ABI_1_2_MIN_SIZE {
            return None;
        }
        // SAFETY: Table size and minor version were validated for ABI 1.2+.
        let api = unsafe { &*session.host };
        (api.ctx, api.target_image?)
    };

    let mut info = ViseTargetImageInfoV1::default();
    // SAFETY: `info` is properly size-tagged and writable for the duration of the call.
    let status = unsafe { target_fn(ctx, &mut info as *mut ViseTargetImageInfoV1) };
    if status != ViseStatus::Ok || info.base_address == 0 || info.image_size == 0 {
        return None;
    }
    Some(TargetImage {
        base_address: usize::try_from(info.base_address).ok()?,
        image_size: u32::try_from(info.image_size).ok()?,
        coff_timestamp: info.coff_timestamp,
    })
}

/// Spawns a cooperative VISE script fiber running on the game script thread (ABI 1.4+).
pub fn register_script_fiber(cb: ViseScriptFn) -> Result<(), ViseStatus> {
    let (ctx, register_fn, unregister_fn) = {
        let guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = guard.as_ref() else {
            return Err(ViseStatus::ErrUnavailable);
        };
        if session.table_size < ABI_1_4_MIN_SIZE {
            return Err(ViseStatus::ErrNotSupported);
        }
        if session.script_handle.is_valid() {
            return Ok(());
        }
        // SAFETY: Table size validated for ABI 1.4+.
        let api = unsafe { &*session.host };
        let Some(register_fn) = api.register_script else {
            return Err(ViseStatus::ErrNotSupported);
        };
        (api.ctx, register_fn, api.unregister_script)
    };

    let mut handle = ViseHandle::default();
    // SAFETY: `ctx`, `cb`, and `handle` are valid for the duration of `register_script`.
    let status = unsafe { register_fn(ctx, cb, std::ptr::null_mut(), &mut handle) };
    if status != ViseStatus::Ok {
        return Err(status);
    }
    if !handle.is_valid() {
        return Err(ViseStatus::ErrInternal);
    }

    let stale = {
        let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(session) = guard.as_mut() {
            if session.script_handle.is_valid() {
                true
            } else {
                session.script_handle = handle;
                false
            }
        } else {
            true
        }
    };

    if stale {
        if let Some(unregister_fn) = unregister_fn {
            // SAFETY: Valid host context and handle owned by this plugin.
            let _ = unsafe { unregister_fn(ctx, handle) };
        }
        return Err(ViseStatus::ErrAlreadyRegistered);
    }
    Ok(())
}

/// Yields the active VISE script fiber for `ms` milliseconds (`0.0` yields until next tick).
pub fn script_wait_ms(ms: f64) -> ViseStatus {
    let (ctx, wait_fn) = {
        let guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = guard.as_ref() else {
            return ViseStatus::ErrUnavailable;
        };
        if session.table_size < ABI_1_4_MIN_SIZE {
            return ViseStatus::ErrNotSupported;
        }
        // SAFETY: Table size validated for ABI 1.4+.
        let api = unsafe { &*session.host };
        let Some(wait_fn) = api.script_wait else {
            return ViseStatus::ErrNotSupported;
        };
        (api.ctx, wait_fn)
    };
    // SAFETY: Must only be called from inside a VISE script fiber.
    unsafe { wait_fn(ctx, ms.clamp(0.0, 60_000.0)) }
}

pub fn unregister_script_fiber() {
    let (ctx, unregister_fn, handle) = {
        let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = guard.as_mut() else {
            return;
        };
        let handle = std::mem::take(&mut session.script_handle);
        if !handle.is_valid() {
            return;
        }
        // SAFETY: Host table stays valid until `shutdown_session` clears `SESSION`.
        let api = unsafe { &*session.host };
        (api.ctx, api.unregister_script, handle)
    };
    if let Some(unregister_fn) = unregister_fn {
        // SAFETY: Valid host context and handle previously returned by `register_script`.
        let _ = unsafe { unregister_fn(ctx, handle) };
    }
}

/// Registers a fallback VISE tick callback when script fibers are unavailable (e.g. offline host).
pub fn register_tick_fallback(cb: ViseTickFn) -> bool {
    let (ctx, register_fn, unregister_fn) = {
        let guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = guard.as_ref() else {
            return false;
        };
        if session.tick_handle.is_valid() {
            return true;
        }
        // SAFETY: Host table stays valid until `shutdown_session` clears `SESSION`.
        let api = unsafe { &*session.host };
        let Some(register_fn) = api.register_tick else {
            return false;
        };
        (api.ctx, register_fn, api.unregister_tick)
    };

    let mut handle = ViseHandle::default();
    // SAFETY: `ctx` and `register_fn` belong to the active VISE host; `handle` is writable.
    let status = unsafe { register_fn(ctx, cb, std::ptr::null_mut(), &mut handle) };
    if status != ViseStatus::Ok || !handle.is_valid() {
        return false;
    }

    let stale = {
        let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(session) = guard.as_mut() {
            if session.tick_handle.is_valid() {
                true
            } else {
                session.tick_handle = handle;
                false
            }
        } else {
            true
        }
    };

    if stale {
        if let Some(unregister_fn) = unregister_fn {
            // SAFETY: Valid host context and handle owned by this plugin.
            let _ = unsafe { unregister_fn(ctx, handle) };
        }
        return false;
    }
    true
}

pub fn unregister_tick_fallback() {
    let (ctx, unregister_fn, handle) = {
        let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = guard.as_mut() else {
            return;
        };
        let handle = std::mem::take(&mut session.tick_handle);
        if !handle.is_valid() {
            return;
        }
        // SAFETY: Host table stays valid until `shutdown_session` clears `SESSION`.
        let api = unsafe { &*session.host };
        (api.ctx, api.unregister_tick, handle)
    };
    if let Some(unregister_fn) = unregister_fn {
        // SAFETY: Valid host context and handle previously returned by `register_tick`.
        let _ = unsafe { unregister_fn(ctx, handle) };
    }
}

/// Signals shutdown and tears down the VISE host session during `vise_plugin_shutdown`.
pub fn begin_shutdown() {
    SHUTTING_DOWN.store(true, Ordering::Release);
}

pub fn shutdown_session() {
    SHUTTING_DOWN.store(true, Ordering::Release);
    unregister_tick_fallback();
    unregister_script_fiber();
    let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    *guard = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vise_abi_struct_layouts_match_vise_h_x64() {
        assert_eq!(size_of::<ViseStrView>(), 16);
        assert_eq!(size_of::<ViseHandle>(), 8);
        assert_eq!(size_of::<ViseTargetImageInfoV1>(), 40);
        assert_eq!(offset_of!(ViseTargetImageInfoV1, base_address), 8);
        assert_eq!(offset_of!(ViseTargetImageInfoV1, build), 24);

        assert_eq!(size_of::<ViseHookDescV1>(), 48);
        assert_eq!(offset_of!(ViseHookDescV1, target_rva), 8);
        assert_eq!(offset_of!(ViseHookDescV1, detour), 16);
        assert_eq!(offset_of!(ViseHookDescV1, original), 24);
        assert_eq!(offset_of!(ViseHookDescV1, expected), 32);
        assert_eq!(offset_of!(ViseHookDescV1, expected_len), 40);

        assert_eq!(size_of::<VisePluginInfoV1>(), 56);
        assert_eq!(offset_of!(VisePluginInfoV1, name), 8);
        assert_eq!(offset_of!(VisePluginInfoV1, version), 24);
        assert_eq!(offset_of!(VisePluginInfoV1, author), 40);

        // ViseHostApiV1: 16-byte header + 28 function pointers = 240 bytes on x64
        assert_eq!(size_of::<ViseHostApiV1>(), 240);
        assert_eq!(ABI_1_2_MIN_SIZE, 104);
        assert_eq!(offset_of!(ViseHostApiV1, register_script), 128);
        assert_eq!(offset_of!(ViseHostApiV1, script_wait), 144);
        assert_eq!(ABI_1_4_MIN_SIZE, 184);
        assert_eq!(offset_of!(ViseHostApiV1, register_hook), 216);
        assert_eq!(offset_of!(ViseHostApiV1, unregister_hook), 224);
        assert_eq!(ABI_1_6_MIN_SIZE, 232);

        // ViseNativeCtxV1: 16-byte header + 32*8 args + 4*8 returns = 304 bytes
        assert_eq!(size_of::<ViseNativeCtxV1>(), 304);
        assert_eq!(offset_of!(ViseNativeCtxV1, args), 16);
        assert_eq!(offset_of!(ViseNativeCtxV1, returns), 272);
        assert_eq!(joaat32("INPUT_CELLPHONE_CANCEL"), joaat32("input_cellphone_cancel"));
    }

    #[test]
    fn early_image_recording_stores_valid_descriptor() {
        let info = ViseTargetImageInfoV1 {
            size: size_of::<ViseTargetImageInfoV1>() as u32,
            coff_timestamp: 0x6AF7_83D4,
            base_address: 0x14000_0000,
            image_size: 184_995_840,
            build: ViseStrView::from_static("1.0.2.1"),
        };
        unsafe { record_early_image(&info) };
        let recorded = early_target_image().expect("early image recorded");
        assert_eq!(recorded.base_address, 0x14000_0000);
        assert_eq!(recorded.image_size, 184_995_840);
        assert_eq!(recorded.coff_timestamp, 0x6AF7_83D4);
    }

    #[test]
    fn zero_initialized_plugin_info_can_be_populated() {
        // Mirrors VISE's `vise_plugin_info_v1 info = {};` before calling `vise_plugin_init`.
        // SAFETY: All-zero bit pattern is valid for POD C struct `VisePluginInfoV1`.
        let mut info: VisePluginInfoV1 = unsafe { std::mem::zeroed() };
        assert_eq!(info.size, 0);
        info = VisePluginInfoV1 {
            size: size_of::<VisePluginInfoV1>() as u32,
            abi_major: VISE_ABI_MAJOR,
            abi_minor: VISE_PLUGIN_MIN_MINOR,
            name: ViseStrView::from_static("BetterSettings VI"),
            version: ViseStrView::from_static("0.4.0"),
            author: ViseStrView::from_static("Nagatito (VISE Native)"),
        };
        assert_eq!(info.size as usize, size_of::<VisePluginInfoV1>());
        assert_eq!(info.abi_major, VISE_ABI_MAJOR);
        assert_eq!(info.abi_minor, VISE_PLUGIN_MIN_MINOR);
        assert!(!info.name.data.is_null() && info.name.len > 0);
    }
}
