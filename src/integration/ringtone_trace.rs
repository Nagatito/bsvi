use super::{
    observer::{cell, log_event},
    pe_scan::read_memory,
};
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const CALL_NAME: u32 = 0xDD43_96C6;
const CALL_CLASS: u32 = 0x15D1_7818;
// VISE's VM offsets begin eight bytes after the registered object pointer.
const ON_CALL: u64 = 0x58;
static CALL: AtomicU64 = AtomicU64::new(0);
static START: OnceLock<Instant> = OnceLock::new();
static EVENT_COUNT: AtomicUsize = AtomicUsize::new(0);
static STOP: AtomicBool = AtomicBool::new(false);

static ROOT: OnceLock<std::path::PathBuf> = OnceLock::new();

pub fn set_directory(dll: &std::path::Path) {
    if let Some(parent) = dll.parent() {
        let _ = ROOT.set(parent.join("BSVI"));
    }
}

pub fn install() {
    let enabled_by_file = ROOT
        .get()
        .is_some_and(|root| root.join("ringtone-trace.enabled").is_file());
    if !enabled_by_file
        && std::env::var_os("BSVI_RINGTONE_TRACE").as_deref() != Some(std::ffi::OsStr::new("1"))
    {
        return;
    }
    let _ = START.set(Instant::now());
    STOP.store(false, Ordering::Release);
    trace("diagnostic ready (F8 marks)");
    let _ = std::thread::Builder::new()
        .name("BSVI ringtone trace".into())
        .spawn(marker_worker);
}

pub fn stop() {
    STOP.store(true, Ordering::Release);
}

fn trace(message: &str) {
    let Some(start) = START.get() else {
        return;
    };
    log_event(&format!(
        "BSVI ringtone +{} ms: {message}",
        start.elapsed().as_millis()
    ));
}

pub(super) fn registered(name: u32, object: u64) {
    if name != CALL_NAME || START.get().is_none() {
        return;
    }
    let Some(klass) = cell(object).filter(|&address| address != 0) else {
        return;
    };
    let mut class = [0; 4];
    if !read_memory((klass + 0x18) as usize, &mut class) || u32::from_le_bytes(class) != CALL_CLASS
    {
        return;
    }
    if CALL.swap(object, Ordering::AcqRel) != object {
        trace(&format!(
            "call screen registered; on_call={:?}",
            on_call(object)
        ));
    }
}

fn on_call(object: u64) -> Option<u8> {
    let mut value = [0];
    if read_memory((object + ON_CALL) as usize, &mut value) && value[0] <= 1 {
        Some(value[0])
    } else {
        None
    }
}

pub fn field(field: Option<u64>) {
    let object = CALL.load(Ordering::Acquire);
    if object != 0 && field == Some(object + ON_CALL) {
        trace(&format!(
            "call binding changed; on_call={:?}",
            on_call(object)
        ));
    }
}

pub fn unregister(object: u64) {
    let current = CALL.load(Ordering::Acquire);
    if current != 0
        && (object == current || object == current + 8)
        && CALL
            .compare_exchange(current, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        trace("call screen unregistered");
    }
}

pub fn phone_event(kind: u32, index: u32, id: u32) {
    if START.get().is_some() && kind != 0 && EVENT_COUNT.fetch_add(1, Ordering::Relaxed) < 256 {
        trace(&format!(
            "phone event type={kind:08X} slot={index} id={id:08X}"
        ));
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> usize;
    fn GetWindowThreadProcessId(window: usize, process: *mut u32) -> u32;
    fn GetAsyncKeyState(key: i32) -> i16;
}

fn marker_worker() {
    let mut was_down = false;
    let mut marker = 0;
    while !STOP.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(35));
        if STOP.load(Ordering::Acquire) {
            break;
        }
        let mut process = 0;
        unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), &mut process);
        }
        let down = process == std::process::id() && unsafe { GetAsyncKeyState(0x77) } < 0;
        if down && !was_down {
            marker += 1;
            EVENT_COUNT.store(0, Ordering::Relaxed);
            trace(&format!("manual marker {marker}"));
        }
        was_down = down;
    }
}
