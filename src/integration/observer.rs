use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::{hooks, pe_scan, tile};

static GAME: AtomicUsize = AtomicUsize::new(0);
static CLEAR: AtomicUsize = AtomicUsize::new(0);
static TEXT: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static LOG: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn log_event(message: &str) {
    if let Some(path) = LOG.get() {
        crate::append_log(path, message);
    }
}

pub(super) fn log_focus(index: u32, id: u32, expected: Option<usize>) {
    static EVENTS: AtomicUsize = AtomicUsize::new(0);
    if EVENTS.fetch_add(1, Ordering::Relaxed) < 24 {
        log_event(&format!(
            "Phone focus: index={index} id={id:#010X} bsvi_index={expected:?}"
        ));
    }
}

static PENDING: AtomicU64 = AtomicU64::new(0);

pub(super) fn cancel_pending(object: u64) {
    let pending = PENDING.load(Ordering::Acquire);
    if pending != 0 && (object == pending || object == pending + 8) {
        let _ = PENDING.compare_exchange(pending, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

pub(super) fn cell(address: u64) -> Option<u64> {
    let mut bytes = [0; 8];
    pe_scan::read_memory(usize::try_from(address).ok()?, &mut bytes)
        .then(|| u64::from_le_bytes(bytes))
}

pub(super) fn arguments(context: usize, limit: usize) -> [Option<u64>; 3] {
    let Some(args) = cell(context as u64) else {
        return [None; 3];
    };
    let count = cell(context as u64 + 16).unwrap_or(0) as u32 as i32;
    std::array::from_fn(|index| {
        if args != 0 && index < limit && (index as i32) < count {
            args.checked_add(index as u64 * 8).and_then(cell)
        } else {
            None
        }
    })
}

unsafe fn forward(original: &AtomicUsize, context: usize) {
    let handler: unsafe extern "system" fn(usize) =
        unsafe { std::mem::transmute(original.load(Ordering::Acquire)) };
    unsafe { handler(context) };
}

unsafe extern "system" fn clear(context: usize) {
    let [field, _, _] = arguments(context, 1);
    if ACTIVE.load(Ordering::Acquire) {
        if let Some(home) = field.and_then(|field| field.checked_sub(0x30)) {
            super::focus::before_clear(home);
        }
    }
    unsafe { forward(&CLEAR, context) };
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let Some(home) = field.and_then(|field| field.checked_sub(0x30)) else {
        return;
    };
    let Some(class) = cell(home) else { return };
    let mut hash = [0; 4];
    if class
        .checked_add(0x18)
        .and_then(|address| usize::try_from(address).ok())
        .is_some_and(|address| pe_scan::read_memory(address, &mut hash))
        && u32::from_le_bytes(hash) == 0x910D_6A0F
    {
        super::focus::track(0, None);
        PENDING.store(home, Ordering::Release);
    }
}

unsafe extern "system" fn text(context: usize) {
    let args = arguments(context, 3);
    unsafe { forward(&TEXT, context) };
    if !ACTIVE.load(Ordering::Acquire)
        || !args
            .into_iter()
            .flatten()
            .any(|value| matches!(value as u32, 0xCC80_8DDD | 0xB779_D600 | 0xA785_3678))
    {
        return;
    }
    let home = PENDING.swap(0, Ordering::AcqRel);
    let Some(log) = LOG.get().filter(|_| home != 0) else {
        return;
    };
    match tile::inspect_grid(home, |address, bytes| {
        usize::try_from(address)
            .ok()
            .is_some_and(|address| pe_scan::read_memory(address, bytes))
    }) {
        Some(plan) => {
            let label = plan.label;
            match unsafe { super::grid_write::append(GAME.load(Ordering::Acquire), home, plan) } {
                Ok(index) => {
                    super::focus::track(home, Some(index));
                    crate::frame::prepare();
                    crate::append_log(
                        log,
                        &format!("Phone tile: {label} inserted at index={index}"),
                    );
                }
                Err(error) => crate::append_log(log, &format!("Phone tile: {error}")),
            }
        }
        None => crate::append_log(log, "Phone observer: no valid append slot"),
    }
}

pub fn install(image: usize, log: PathBuf) -> Result<(), String> {
    LOG.set(log.clone())
        .map_err(|_| "observer already initialized")?;
    crate::wallpaper::load(&log);
    crate::locale::load();
    super::ringtone_preview::load_volume();
    GAME.store(image, Ordering::Release);
    let mut specs = vec![
        hooks::HookSpec {
            name: "grid clear",
            rva: 0x044C_C860,
            stolen: 6,
            expected: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79],
            replacement: clear as *const () as usize,
        },
        hooks::HookSpec {
            name: "notification text",
            rva: 0x0375_89B0,
            stolen: 7,
            expected: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x83],
            replacement: text as *const () as usize,
        },
    ];
    specs.extend(super::picture::specs(image));
    specs.push(super::focus::spec(image));
    specs.push(super::focus::field_spec());
    specs.push(super::focus::unregister_spec());
    hooks::install_many(image, &specs, |originals| {
        CLEAR.store(originals[0], Ordering::Release);
        TEXT.store(originals[1], Ordering::Release);
        super::picture::publish(&originals[2..6]);
        super::focus::publish(originals[6]);
        super::focus::publish_field(originals[7]);
        super::focus::publish_unregister(originals[8]);
    })?;
    ACTIVE.store(true, Ordering::Release);
    super::ringtone_trace::install();
    super::shortcut_probe::install(image);
    super::ringtone_native::prepare(image);
    Ok(())
}
