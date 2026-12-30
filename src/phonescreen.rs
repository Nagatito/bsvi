// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted and modified from PandaMart phonemod-hle phonescreen.rs for BSVI.
//! The shop page on the phone's own screen, for the mods-folder DLL
//! (`PHONEMOD_PHONE_SCREEN=1`).
//!
//! The method is larp's (phone-mod\AppInstall.md sections 2 and 5): the
//! phone's screen is one 512 x 1024 render target (format 29, or 28); the
//! page is copied over it in the same command list, just before the title's
//! own barrier takes it out of the render-target layout. larp does this
//! inside its barrier translation (larp-gpu phonescreen); the DLL has no
//! such place, so it wraps the host's `ID3D12GraphicsCommandList7::Barrier`
//! method (the slot in the shared method table of the runtime's command
//! lists, found on a command list of its own) and looks at each texture
//! barrier that leaves the render-target layout. Works where the loader
//! translates the title's barriers into enhanced barriers on the host, as
//! larp does (larp-gpu barriers.rs); elsewhere nothing matches and nothing
//! is drawn.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
    DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use crate::frame as app;

const WIDTH: u32 = 512;
const HEIGHT: u32 = 1024;
const PITCH: u32 = WIDTH * 4;
/// Upload buffers kept alive: a list that copies from one may run a few
/// frames later (larp keeps 12).
const MAX_UPLOADS: usize = 384;
const MAX_PREVIEW_UPLOADS: usize = 128;

/// Method tables whose Barrier slot is ours, and the method each had: the
/// DLL's own list's, and every other table a list handed to
/// ExecuteCommandLists has (run 507: larp's lists never called through the
/// DLL's own list's table). Check the recording table again on Reset.
static TABLES: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];
static ORIGINALS: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];
static RESETS: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];
// Bind the saved method to the callback itself. If the runtime makes a
// private copy of a table, its callbacks must still forward every call,
// even before the queue sees that copy.
const BARRIERS: [Barrier; 8] = [
    barrier::<0>,
    barrier::<1>,
    barrier::<2>,
    barrier::<3>,
    barrier::<4>,
    barrier::<5>,
    barrier::<6>,
    barrier::<7>,
];
const RESETTERS: [Reset; 8] = [
    reset::<0>, reset::<1>, reset::<2>, reset::<3>, reset::<4>, reset::<5>, reset::<6>, reset::<7>,
];
static REOPENED: AtomicU64 = AtomicU64::new(0);
static ECL_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static ECL_CALLS: AtomicU64 = AtomicU64::new(0);
/// Barrier calls through any wrapped table, page wanted or not.
static ALL_CALLS: AtomicU64 = AtomicU64::new(0);
static WANTED: AtomicBool = AtomicBool::new(false);
static COPIES: AtomicU64 = AtomicU64::new(0);
static LOGGED_FIRST_COPY: AtomicBool = AtomicBool::new(false);
static TABLE_INSTALL: Mutex<()> = Mutex::new(());
/// While the page is wanted: Barrier calls seen, texture barriers leaving the
/// target layout, and 512-wide ones among them (run 403 copied nothing).
static CALLS: AtomicU64 = AtomicU64::new(0);
static LEAVING: AtomicU64 = AtomicU64::new(0);
static WIDE: Mutex<Vec<(u64, u32, i32)>> = Mutex::new(Vec::new());
/// While the page is wanted, each 512 x 1024 texture's layout changes:
/// (texture, before, after, list type, count), and the copies made into each
/// (run 508: 143 copies, none on the phone in the frames).
static MOVES: Mutex<Vec<(usize, i32, i32, i32, u64)>> = Mutex::new(Vec::new());
static COPIED: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

/// One line for the log: what the wrap saw while the page was wanted.
pub fn seen() -> String {
    let wide = WIDE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let moves: Vec<String> = MOVES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(t, b, a, k, n)| format!("{t:#x} {b}->{a} list type {k}: {n}"))
        .collect();
    let copied: Vec<String> = COPIED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(t, n)| format!("{t:#x}: {n}"))
        .collect();
    tracing::info!(
        "phone screen: the 512 x 1024 textures' layout changes while the page was wanted: {moves:?}; copies made into: {copied:?}"
    );
    let tables: Vec<String> = TABLES
        .iter()
        .map(|t| t.load(Ordering::Relaxed))
        .filter(|&t| t != 0)
        .map(|t| format!("{t:#x}"))
        .collect();
    format!(
        "{} barrier calls and {} texture barriers out of the target layout while the page was wanted; 512-wide among them (width, height, format): {wide:?}; {} barrier calls in all; {} ExecuteCommandLists calls; {} lists reopened on a different table; tables wrapped {tables:?}",
        CALLS.load(Ordering::Relaxed),
        LEAVING.load(Ordering::Relaxed),
        ALL_CALLS.load(Ordering::Relaxed),
        ECL_CALLS.load(Ordering::Relaxed),
        REOPENED.load(Ordering::Relaxed)
    )
}

/// The module an address lies in, for the log.
fn module_of(at: usize) -> String {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    let mut name = [0u16; 260];
    // SAFETY: a lookup by address; the name buffer is ours.
    unsafe {
        if GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            at as *const u16,
            &mut module,
        ) == 0
        {
            return "no module".into();
        }
        let n = GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) as usize;
        String::from_utf16_lossy(&name[..n])
            .rsplit('\\')
            .next()
            .unwrap_or_default()
            .to_owned()
    }
}

fn registered(table: usize) -> Option<usize> {
    TABLES
        .iter()
        .position(|t| t.load(Ordering::Acquire) == table)
}

/// Wrap the list's methods once. Publish each original before redirecting
/// callers, including another thread already using this shared table.
///
/// # Safety
/// `table` is a command list's method table with a Barrier at `slot`.
unsafe fn wrap_table(table: usize, slot: usize) -> bool {
    let _install = TABLE_INSTALL.lock().unwrap_or_else(|e| e.into_inner());
    if registered(table).is_some() {
        return true;
    }
    let Some(free) = TABLES.iter().position(|t| t.load(Ordering::Acquire) == 0) else {
        return false;
    };
    let barrier_at = table + slot * 8;
    let reset_at = table + std::mem::offset_of!(ID3D12GraphicsCommandList_Vtbl, Reset);
    // SAFETY: a live ID3D12GraphicsCommandList7 also implements its base interface.
    let (was, old_reset) = unsafe { (*(barrier_at as *const usize), *(reset_at as *const usize)) };
    let was = BARRIERS
        .iter()
        .position(|&f| f as usize == was)
        .map_or(was, |i| ORIGINALS[i].load(Ordering::Acquire));
    let old_reset = RESETTERS
        .iter()
        .position(|&f| f as usize == old_reset)
        .map_or(old_reset, |i| RESETS[i].load(Ordering::Acquire));
    if was == 0 || old_reset == 0 {
        return false;
    }
    ORIGINALS[free].store(was, Ordering::Release);
    RESETS[free].store(old_reset, Ordering::Release);
    TABLES[free].store(table, Ordering::Release);
    // SAFETY: by contract. Both callbacks use the signature of their slot.
    if unsafe { crate::title::swap_slot(barrier_at, BARRIERS[free] as usize) }.is_none() {
        TABLES[free].store(0, Ordering::Release);
        return false;
    }
    if unsafe { crate::title::swap_slot(reset_at, RESETTERS[free] as usize) }.is_none() {
        tracing::warn!("phone screen: cannot follow Reset on table {table:#x}");
    }
    tracing::info!(
        "phone screen: Barrier of the method table {table:#x} ({}) wrapped; its method was in {}",
        module_of(table),
        module_of(was)
    );
    true
}

type Reset = unsafe extern "system" fn(
    *mut core::ffi::c_void,
    *mut core::ffi::c_void,
    *mut core::ffi::c_void,
) -> windows::core::HRESULT;

/// ExecuteCommandLists only exposes closed lists. A pooled list can get a
/// different dispatch table when reopened. Catch it before its first draw,
/// while the caller still owns the recording list.
unsafe extern "system" fn reset<const I: usize>(
    this: *mut core::ffi::c_void,
    allocator: *mut core::ffi::c_void,
    state: *mut core::ffi::c_void,
) -> windows::core::HRESULT {
    // SAFETY: a live COM object. Registration precedes the slot swap.
    let table = unsafe { *(this as *const usize) };
    // SAFETY: Reset's saved method, with its original arguments and result.
    let original: Reset = unsafe { std::mem::transmute(RESETS[I].load(Ordering::Acquire)) };
    let result = unsafe { original(this, allocator, state) };
    if result.is_ok() && app::has_surface() {
        // SAFETY: the caller retains this list across Reset.
        let open = unsafe { *(this as *const usize) };
        if open != table {
            REOPENED.fetch_add(1, Ordering::Relaxed);
            // Each pooled list can own a separate recording table. The
            // runtime may refill it even at a previously seen address.
            // Share the callback by original Barrier method, not by table.
            // Only the closed table needs a Reset callback.
            let slot = std::mem::offset_of!(ID3D12GraphicsCommandList7_Vtbl, Barrier) / 8;
            let at = open + slot * 8;
            // SAFETY: same live list7 interface, now recording.
            let was = unsafe { (at as *const usize).read() };
            if was != 0 && !BARRIERS.iter().any(|&f| f as usize == was) {
                let needs_wrap = {
                    let _install = TABLE_INSTALL.lock().unwrap_or_else(|e| e.into_inner());
                    // Re-read under lock so concurrent worker threads never race on VirtualProtect.
                    let current = unsafe { (at as *const usize).read() };
                    if current == 0 || BARRIERS.iter().any(|&f| f as usize == current) {
                        false
                    } else if let Some(i) = ORIGINALS
                        .iter()
                        .position(|f| f.load(Ordering::Acquire) == current)
                    {
                        let _ = unsafe { crate::title::swap_slot(at, BARRIERS[i] as usize) };
                        false
                    } else {
                        true
                    }
                };
                if needs_wrap {
                    let _ = unsafe { wrap_table(open, slot) };
                }
            }
        }
    }
    result
}

type Ecl = unsafe extern "system" fn(*mut core::ffi::c_void, u32, *const *mut core::ffi::c_void);

/// The queues' ExecuteCommandLists: each list's method table is wrapped the
/// first time one comes, so larp's own lists call the Barrier below.
unsafe extern "system" fn execute(
    this: *mut core::ffi::c_void,
    count: u32,
    lists: *const *mut core::ffi::c_void,
) {
    let n = ECL_CALLS.fetch_add(1, Ordering::Relaxed);
    if !lists.is_null() {
        // SAFETY: the caller's array of lists.
        for &list in unsafe { std::slice::from_raw_parts(lists, count as usize) } {
            if list.is_null() {
                continue;
            }
            // SAFETY: a COM object: its first word is its method table.
            let table = unsafe { *(list as *const usize) };
            if registered(table).is_some() {
                continue;
            }
            // SAFETY: a live list handed to the queue.
            let graphics = unsafe { ID3D12CommandList::from_raw_borrowed(&list) }
                .and_then(|l| l.cast::<ID3D12GraphicsCommandList7>().ok());
            if let Some(g) = graphics {
                // SAFETY: as above: the interface's own table.
                let gtable = unsafe { *(g.as_raw() as *const usize) };
                let slot = std::mem::offset_of!(ID3D12GraphicsCommandList7_Vtbl, Barrier) / 8;
                // SAFETY: a command list's table with Barrier at `slot`.
                let ok = unsafe { wrap_table(gtable, slot) };
                if n < 4 || !ok {
                    // SAFETY: a COM object's table.
                    let qtable = unsafe { *(this as *const usize) };
                    tracing::info!(
                        "phone screen: ExecuteCommandLists #{n} on queue table {qtable:#x} ({}): a list of table {table:#x} ({}); wrapped {ok}",
                        module_of(qtable),
                        module_of(table)
                    );
                }
            }
        }
    }
    // SAFETY: the method we replaced.
    let original: Ecl = unsafe { std::mem::transmute(ECL_ORIGINAL.load(Ordering::Acquire)) };
    unsafe { original(this, count, lists) }
}

// Each rendered screen gets an immutable upload buffer on first use.
struct Ring {
    buffers: std::collections::HashMap<u64, ID3D12Resource>,
    previews: std::collections::HashMap<(usize, usize, bool, bool, crate::wallpaper::ImageQuality), ID3D12Resource>,
}

static RING_STATE: Mutex<Option<Ring>> = Mutex::new(None);

/// The page is drawn on the phone while this is true (the shop page is open
/// and the phone is out).
pub fn want(on: bool) {
    if on {
        LOGGED_FIRST_COPY.store(false, Ordering::Release);
    }
    WANTED.store(on, Ordering::Release);
}

/// Wraps the runtime's command-list barrier method. Call once the loader has
/// made its device (after the world began).
pub fn install() -> Result<(), String> {
    // SAFETY: plain D3D12 calls on objects of our own; the device returned is
    // the adapter's device the loader already made.
    unsafe {
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &mut device)
            .map_err(|e| format!("D3D12CreateDevice: {e}"))?;
        let device = device.ok_or("no device")?;
        let allocator: ID3D12CommandAllocator = device
            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
            .map_err(|e| e.to_string())?;
        let list: ID3D12GraphicsCommandList = device
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
            .map_err(|e| e.to_string())?;
        let list7: ID3D12GraphicsCommandList7 = list
            .cast()
            .map_err(|e| format!("no ID3D12GraphicsCommandList7: {e}"))?;
        let table = *(list7.as_raw() as *const usize);
        let slot = std::mem::offset_of!(ID3D12GraphicsCommandList7_Vtbl, Barrier) / 8;
        if !wrap_table(table, slot) {
            return Err("the command lists' table is not writable".into());
        }
        let _ = list.Close();
        // The queues' ExecuteCommandLists, to wrap the tables of the lists
        // the loader itself records.
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
            .map_err(|e| e.to_string())?;
        let qtable = *(queue.as_raw() as *const usize);
        let qslot = std::mem::offset_of!(ID3D12CommandQueue_Vtbl, ExecuteCommandLists) / 8;
        ECL_ORIGINAL.store(*((qtable + qslot * 8) as *const usize), Ordering::Release);
        let was = crate::title::swap_slot(qtable + qslot * 8, execute as *const () as usize)
            .ok_or("the queues' table is not writable")?;
        ECL_ORIGINAL.store(was, Ordering::Release);
        // (The queue and device are kept: their tables must stay mapped.)
        std::mem::forget(queue);
        std::mem::forget(device);
        tracing::info!(
            "phone screen: Barrier (slot {slot}) of the DLL's own list wrapped (table {table:#x}, {}); ExecuteCommandLists (slot {qslot}) of the queues wrapped (table {qtable:#x}, {}); the shop page goes onto the phone's screen while it shows",
            module_of(table),
            module_of(qtable)
        );
    }
    Ok(())
}

type Barrier = unsafe extern "system" fn(*mut core::ffi::c_void, u32, *const D3D12_BARRIER_GROUP);

unsafe extern "system" fn barrier<const I: usize>(
    this: *mut core::ffi::c_void,
    count: u32,
    groups: *const D3D12_BARRIER_GROUP,
) {
    ALL_CALLS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the method we replaced in this list's table.
    let original: Barrier = unsafe { std::mem::transmute(ORIGINALS[I].load(Ordering::Acquire)) };
    if app::has_surface() && app::has_frame() && !groups.is_null() {
        CALLS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller's groups, as the runtime reads them.
        let groups = unsafe { std::slice::from_raw_parts(groups, count as usize) };
        for g in groups
            .iter()
            .filter(|g| g.Type == D3D12_BARRIER_TYPE_TEXTURE && g.NumBarriers > 0)
        {
            // SAFETY: a texture group's array (read only when it has members).
            if unsafe { g.Anonymous.pTextureBarriers }.is_null() {
                continue;
            }
            // SAFETY: as above.
            let barriers = unsafe {
                std::slice::from_raw_parts(g.Anonymous.pTextureBarriers, g.NumBarriers as usize)
            };
            for b in barriers {
                // Out of the target layout (drawn into), or out of the copy
                // destination (the title's own copies of changed parts keep
                // a home screen up to date: phone-mod-app run 228).
                let from = b.LayoutBefore;
                if (from == D3D12_BARRIER_LAYOUT_RENDER_TARGET
                    || from == D3D12_BARRIER_LAYOUT_COPY_DEST)
                    && b.LayoutAfter != from
                {
                    LEAVING.fetch_add(1, Ordering::Relaxed);
                    if let Some(texture) = b.pResource.as_ref() {
                        let d = unsafe { texture.GetDesc() };
                        if d.Width == u64::from(WIDTH) {
                            note_wide_desc(&d);
                            if is_screen_desc(&d) {
                                // SAFETY: `this` is a command list: its type.
                                let list_type = unsafe { ID3D12CommandList::from_raw_borrowed(&this) }
                                    .map(|l| unsafe { l.GetType() });
                                let kind = list_type.map_or(-1, |t| t.0);
                                let key = (
                                    texture.as_raw() as usize,
                                    b.LayoutBefore.0,
                                    b.LayoutAfter.0,
                                    kind,
                                );
                                if let Ok(mut moves) = MOVES.try_lock() {
                                    if let Some(m) =
                                        moves.iter_mut().find(|m| (m.0, m.1, m.2, m.3) == key)
                                    {
                                        m.4 += 1;
                                    } else if moves.len() < 48 {
                                        moves.push((key.0, key.1, key.2, key.3, 1));
                                    }
                                }
                                // (Only on a direct list: the render-target layout and
                                // the copy's barriers are not valid on others.)
                                if list_type == Some(D3D12_COMMAND_LIST_TYPE_DIRECT) {
                                    // SAFETY: `this` is the list being recorded.
                                    unsafe { copy_page(this, texture, d.Format, from, original) };
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    // SAFETY: as above.
    unsafe { original(this, count, groups) }
}

fn note_wide_desc(d: &D3D12_RESOURCE_DESC) {
    if let Ok(mut wide) = WIDE.try_lock() {
        let key = (d.Width, d.Height, d.Format.0);
        if wide.len() < 16 && !wide.contains(&key) {
            wide.push(key);
        }
    }
}

fn is_screen_desc(d: &D3D12_RESOURCE_DESC) -> bool {
    d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && d.Width == u64::from(WIDTH)
        && d.Height == HEIGHT
        && (d.Format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
            || d.Format == DXGI_FORMAT_R8G8B8A8_UNORM
            || d.Format == DXGI_FORMAT_R8G8B8A8_TYPELESS)
}



fn upload(gl: &ID3D12GraphicsCommandList, pixels: &[u8]) -> Option<ID3D12Resource> {
    let mut device: Option<ID3D12Device> = None;
    unsafe { gl.GetDevice(&mut device) }.ok()?;
    let device = device?;
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_UPLOAD,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: pixels.len() as u64,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // The upload is immutable after recording, and the cache owns it for the
    // rest of the session so queued command lists can safely read it.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut buffer,
            )
            .ok()?;
        let buffer = buffer?;
        let mut mapped: *mut core::ffi::c_void = std::ptr::null_mut();
        buffer.Map(0, None, Some(&mut mapped)).ok()?;
        if mapped.is_null() {
            buffer.Unmap(0, None);
            return None;
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), mapped.cast::<u8>(), pixels.len());
        buffer.Unmap(0, None);
        Some(buffer)
    }
}

/// Records, into the list, the page copied over the screen: target layout ->
/// copy destination, the copy, back to the target layout. Then the title's
/// own barrier runs.
///
/// # Safety
/// `list` is the command list being recorded; `texture` is in the
/// render-target layout now.
unsafe fn copy_page(
    list: *mut core::ffi::c_void,
    texture: &ID3D12Resource,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    layout: D3D12_BARRIER_LAYOUT,
    original: Barrier,
) {
    // SAFETY: borrowed for the call; the caller holds the list.
    let Some(gl) = (unsafe { ID3D12GraphicsCommandList::from_raw_borrowed(&list) }) else {
        return;
    };
    let Some((frame, preview_card)) = app::current() else {
        return;
    };
    let active = frame.number;

    // Resolve upload buffers without holding RING_STATE across D3D12 API calls.
    let (cached_frame, frame_cap_reached) = {
        let mut guard = RING_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let ring = guard.get_or_insert_with(|| Ring {
            buffers: std::collections::HashMap::new(),
            previews: std::collections::HashMap::new(),
        });
        (
            ring.buffers.get(&active).cloned(),
            ring.buffers.len() >= MAX_UPLOADS,
        )
    };
    let buffer = if let Some(buf) = cached_frame {
        buf
    } else {
        if frame_cap_reached {
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !WARNED.swap(true, Ordering::Relaxed) {
                crate::integration::observer::log_event(
                    "BSVI: restart the game to free the wallpaper display cache",
                );
            }
            return;
        }
        let Some(new_buf) = upload(gl, &frame.rgba) else {
            return;
        };
        let mut guard = RING_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let ring = guard.get_or_insert_with(|| Ring {
            buffers: std::collections::HashMap::new(),
            previews: std::collections::HashMap::new(),
        });
        ring.buffers.entry(active).or_insert(new_buf).clone()
    };

    let preview = preview_card.as_ref().and_then(|card| {
        let (cached_preview, preview_cap_reached) = {
            let mut guard = RING_STATE.lock().unwrap_or_else(|e| e.into_inner());
            let ring = guard.get_or_insert_with(|| Ring {
                buffers: std::collections::HashMap::new(),
                previews: std::collections::HashMap::new(),
            });
            (
                ring.previews.get(&card.key).cloned(),
                ring.previews.len() >= MAX_PREVIEW_UPLOADS,
            )
        };
        if let Some(buf) = cached_preview {
            Some((card.origin, buf))
        } else if !preview_cap_reached {
            let new_buf = upload(gl, &card.rgba)?;
            let mut guard = RING_STATE.lock().unwrap_or_else(|e| e.into_inner());
            let ring = guard.get_or_insert_with(|| Ring {
                buffers: std::collections::HashMap::new(),
                previews: std::collections::HashMap::new(),
            });
            let buf = ring.previews.entry(card.key).or_insert(new_buf).clone();
            Some((card.origin, buf))
        } else {
            None
        }
    });

    // Zero mip count selects subresource index 0. Use spec-compliant Enhanced Barriers:
    // RENDER_TARGET layout strictly pairs with SYNC_RENDER_TARGET + ACCESS_RENDER_TARGET.
    let range = D3D12_BARRIER_SUBRESOURCE_RANGE::default();
    let step = |sb, sa, ab, aa, lb, la| D3D12_TEXTURE_BARRIER {
        SyncBefore: sb,
        SyncAfter: sa,
        AccessBefore: ab,
        AccessAfter: aa,
        LayoutBefore: lb,
        LayoutAfter: la,
        pResource: std::mem::ManuallyDrop::new(Some(texture.clone())),
        Subresources: range,
        Flags: D3D12_TEXTURE_BARRIER_FLAG_NONE,
    };
    let drawn = layout == D3D12_BARRIER_LAYOUT_RENDER_TARGET;
    let mut to_copy = if drawn {
        step(
            D3D12_BARRIER_SYNC_RENDER_TARGET,
            D3D12_BARRIER_SYNC_COPY,
            D3D12_BARRIER_ACCESS_RENDER_TARGET,
            D3D12_BARRIER_ACCESS_COPY_DEST,
            D3D12_BARRIER_LAYOUT_RENDER_TARGET,
            D3D12_BARRIER_LAYOUT_COPY_DEST,
        )
    } else {
        step(
            D3D12_BARRIER_SYNC_COPY,
            D3D12_BARRIER_SYNC_COPY,
            D3D12_BARRIER_ACCESS_COPY_DEST,
            D3D12_BARRIER_ACCESS_COPY_DEST,
            D3D12_BARRIER_LAYOUT_COPY_DEST,
            D3D12_BARRIER_LAYOUT_COPY_DEST,
        )
    };
    let mut back = step(
        D3D12_BARRIER_SYNC_COPY,
        D3D12_BARRIER_SYNC_RENDER_TARGET,
        D3D12_BARRIER_ACCESS_COPY_DEST,
        D3D12_BARRIER_ACCESS_RENDER_TARGET,
        D3D12_BARRIER_LAYOUT_COPY_DEST,
        D3D12_BARRIER_LAYOUT_RENDER_TARGET,
    );
    let group = |b: &D3D12_TEXTURE_BARRIER| D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_TEXTURE,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 {
            pTextureBarriers: b,
        },
    };
    let to = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let from = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: WIDTH,
                    Height: HEIGHT,
                    Depth: 1,
                    RowPitch: PITCH,
                },
            },
        },
    };
    // SAFETY: recording into the caller's list; our barriers go to the original method.
    unsafe {
        original(list, 1, &group(&to_copy));
        for &[left, top, right, bottom] in frame.regions.iter() {
            let area = D3D12_BOX {
                left,
                top,
                right,
                bottom,
                front: 0,
                back: 1,
            };
            gl.CopyTextureRegion(&to, left, top, 0, &from, Some(&area));
        }
        if let Some(([x, y], preview_buf)) = &preview {
            let mut overlay = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(preview_buf.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: app::PREVIEW_WIDTH,
                            Height: app::PREVIEW_HEIGHT,
                            Depth: 1,
                            RowPitch: app::PREVIEW_PITCH,
                        },
                    },
                },
            };
            // The overlay overlaps the full-page copy. Order the two writes.
            original(
                list,
                1,
                &group(&step(
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_ACCESS_COPY_DEST,
                    D3D12_BARRIER_ACCESS_COPY_DEST,
                    D3D12_BARRIER_LAYOUT_COPY_DEST,
                    D3D12_BARRIER_LAYOUT_COPY_DEST,
                )),
            );
            gl.CopyTextureRegion(&to, *x, *y, 0, &overlay, None);
            std::mem::ManuallyDrop::drop(&mut overlay.pResource);
        }
        app::copied(frame.number);
        if drawn {
            original(list, 1, &group(&back));
        }
        std::mem::ManuallyDrop::drop(&mut to_copy.pResource);
        std::mem::ManuallyDrop::drop(&mut back.pResource);
        let (mut to, mut from) = (to, from);
        std::mem::ManuallyDrop::drop(&mut to.pResource);
        std::mem::ManuallyDrop::drop(&mut from.pResource);
    }
    if let Ok(mut copied) = COPIED.try_lock() {
        let raw = texture.as_raw() as usize;
        if let Some(c) = copied.iter_mut().find(|c| c.0 == raw) {
            c.1 += 1;
        } else if copied.len() < 32 {
            copied.push((raw, 1));
        }
    }
    if !LOGGED_FIRST_COPY.swap(true, Ordering::AcqRel) {
        crate::integration::observer::log_event(&format!(
            "BSVI: phone screen first copy submitted (fmt={}, from_layout={})",
            format.0, layout.0
        ));
    }
    if COPIES.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::info!(
            "phone screen: the first page copied onto the phone's screen ({:?})",
            format
        );
    }
}
