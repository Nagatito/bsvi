//! Observes native phone pages so the shortcut can be bound to Settings' main page.
use super::{
    hooks,
    observer::{arguments, cell, log_event},
    pe_scan::read_memory,
};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

const MAX_OBJECTS: usize = 32;
const MAX_EVENTS: usize = 120;
const MAX_BINDINGS: usize = 80;

#[derive(Clone, Copy)]
struct Binding {
    pointer: u64,
    name: u32,
    class: u32,
}

#[derive(Default)]
struct Probe {
    home: u64,
    objects: Vec<Binding>,
    events: usize,
    bindings: usize,
}

static PROBE: Mutex<Probe> = Mutex::new(Probe {
    home: 0,
    objects: Vec::new(),
    events: 0,
    bindings: 0,
});
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
const SETTINGS_NAME: u32 = 0x5068_E3D9;
const SETTINGS_CLASS: u32 = 0x4503_D726;
static SHORTCUT: Mutex<Shortcut> = Mutex::new(Shortcut {
    object: 0,
    visible: false,
    layout_matches: false,
    returning: false,
    selected: false,
    bottom: None,
    reveal_at: None,
});

#[derive(Default)]
struct Shortcut {
    object: u64,
    visible: bool,
    layout_matches: bool,
    returning: bool,
    selected: bool,
    bottom: Option<std::time::Instant>,
    reveal_at: Option<std::time::Instant>,
}

fn shortcut() -> std::sync::MutexGuard<'static, Shortcut> {
    SHORTCUT.lock().unwrap_or_else(|error| error.into_inner())
}

pub fn presentation() -> Option<bool> {
    let state = shortcut();
    state.ready().then_some(state.selected)
}

pub fn navigation(pressed: u16) {
    if pressed != 2 {
        return;
    }
    let mut state = shortcut();
    if state.ready()
        && !state.selected
        && state
            .bottom
            .is_some_and(|time| time.elapsed().as_millis() >= 100)
    {
        state.selected = true;
        log_event("BSVI shortcut: focused");
    }
}

pub fn accept(kind: u32, row: u32, id: u32) -> bool {
    let state = shortcut();
    state.ready() && state.selected && kind == 0xB841_988C && row == 4 && id == 0x4AA5_2E63
}

pub fn resumed() {
    let mut state = shortcut();
    if state.object != 0 {
        state.visible = true;
        state.selected = true;
        state.wait_for_menu();
    }
}

pub fn install(image: usize) {
    let spec = hooks::HookSpec {
        name: "phone shortcut: binding register",
        rva: 0x044C_CEE0,
        stolen: 5,
        expected: &[
            0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0, 0x48, 0x89, 0xCE, 0x0F, 0x88,
        ],
        replacement: register as *const () as usize,
    };
    match hooks::install_many(image, &[spec], |original| {
        ORIGINAL.store(original[0], Ordering::Release)
    }) {
        Ok(_) => log_event("BSVI shortcut: Settings probe ready"),
        Err(error) => log_event(&format!(
            "BSVI shortcut: Settings probe unavailable ({error})"
        )),
    }
}

pub fn track(home: u64) {
    let mut probe = PROBE.lock().unwrap_or_else(|error| error.into_inner());
    if probe.home != home {
        *probe = Probe {
            home,
            ..Probe::default()
        };
        *shortcut() = Shortcut::default();
    }
}

unsafe extern "system" fn register(context: usize) {
    let [name, object, _] = arguments(context, 2);
    let original: unsafe extern "system" fn(usize) =
        unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
    unsafe { original(context) };
    let (Some(name), Some(object)) = (name, object.filter(|&object| object >= 0x1_0000)) else {
        return;
    };
    let name = name as u32;
    super::ringtone_trace::registered(name, object);
    let mut probe = PROBE.lock().unwrap_or_else(|error| error.into_inner());
    if probe.home == 0 {
        return;
    }
    let Some(class) = cell(object).and_then(|address| address.checked_add(0x18)) else {
        return;
    };
    let mut bytes = [0; 4];
    if !read_memory(class as usize, &mut bytes) {
        return;
    }
    let class = u32::from_le_bytes(bytes);
    if name == SETTINGS_NAME && class == SETTINGS_CLASS {
        let mut state = shortcut();
        *state = Shortcut {
            object,
            visible: true,
            ..Shortcut::default()
        };
        state.refresh_layout();
    }
    if probe.objects.len() >= MAX_OBJECTS || probe.bindings >= MAX_BINDINGS {
        return;
    }
    if let Some(old) = probe.objects.iter_mut().find(|old| old.pointer == object) {
        *old = Binding {
            pointer: object,
            name,
            class,
        };
    } else {
        probe.objects.push(Binding {
            pointer: object,
            name,
            class,
        });
    }
    probe.bindings += 1;
    let read_flags = |offset| {
        let mut flags = [0; 3];
        read_memory((object + offset) as usize, &mut flags)
            .then_some(flags)
            .filter(|flags| flags.iter().all(|&flag| flag <= 1))
    };
    log_event(&format!(
        "BSVI shortcut: register name={name:08X} class={class:08X} flags48={:?} flags50={:?}",
        read_flags(0x48),
        read_flags(0x50)
    ));
}

pub fn unregister(object: u64) {
    let mut probe = PROBE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(index) = probe.objects.iter().position(|binding| {
        object == binding.pointer || binding.pointer.checked_add(8) == Some(object)
    }) {
        let Binding { name, class, .. } = probe.objects.swap_remove(index);
        log_event(&format!(
            "BSVI shortcut: unregister name={name:08X} class={class:08X}"
        ));
    }
    let mut state = shortcut();
    if state.object != 0 && (object == state.object || state.object.checked_add(8) == Some(object))
    {
        *state = Shortcut::default();
    }
}

pub fn field(field: Option<u64>) {
    let Some(field) = field else {
        return;
    };
    let mut probe = PROBE.lock().unwrap_or_else(|error| error.into_inner());
    {
        let mut state = shortcut();
        if state.object != 0 && matches!(field.checked_sub(state.object), Some(0x48..=0x4A)) {
            state.refresh_layout();
        }
    }
    if probe.home == 0 || probe.bindings >= MAX_BINDINGS {
        return;
    }
    // The documented script offsets for the three Settings plug-in flags are
    // 0x48..0x4A. Include the neighboring VM base used by the register callback.
    for binding in &probe.objects {
        let Some(offset) = field.checked_sub(binding.pointer) else {
            continue;
        };
        if !matches!(offset, 0x48..=0x4A | 0x50..=0x52) {
            continue;
        }
        let Binding { name, class, .. } = *binding;
        let mut flags = [0; 3];
        if read_memory((field - (offset & 7)) as usize, &mut flags)
            && flags.iter().all(|&flag| flag <= 1)
        {
            log_event(&format!(
                "BSVI shortcut: flags name={name:08X} class={class:08X} offset={offset:02X} values={flags:?}"
            ));
            probe.bindings += 1;
            break;
        }
    }
}

impl Shortcut {
    fn ready(&self) -> bool {
        self.visible
            && self.layout_matches
            && self
                .reveal_at
                .is_some_and(|time| std::time::Instant::now() >= time)
    }

    fn wait_for_menu(&mut self) {
        self.reveal_at = Some(std::time::Instant::now() + std::time::Duration::from_millis(220));
    }

    fn refresh_layout(&mut self) {
        let mut flags = [0; 3];
        let matched = read_memory((self.object + 0x48) as usize, &mut flags) && flags == [1, 0, 1];
        if matched && !self.layout_matches {
            log_event("BSVI shortcut: Settings layout matched");
        }
        self.layout_matches = matched;
        if !matched {
            self.selected = false;
        }
    }
}

pub fn event(kind: u32, row: u32, id: u32) {
    // Ignore the burst of loss events generated for inactive controls.
    if !matches!(kind, 0x9847_50E7 | 0xB841_988C) && id != 0xDE4D_21CB {
        return;
    }
    let mut probe = PROBE.lock().unwrap_or_else(|error| error.into_inner());
    if probe.home != 0 && probe.events < MAX_EVENTS {
        probe.events += 1;
        log_event(&format!(
            "BSVI shortcut: event type={kind:08X} row={row} id={id:08X}"
        ));
    }
    let mut state = shortcut();
    if state.object == 0 {
        return;
    }
    if kind == 0x9847_50E7 {
        if id != 0 {
            *state = Shortcut::default();
        } else if state.visible || state.returning {
            state.visible = true;
            state.returning = false;
            state.selected = false;
            if state.reveal_at.is_none() {
                state.wait_for_menu();
            }
            state.bottom = (row == 4).then(std::time::Instant::now);
        }
    } else {
        state.returning = !state.visible && id == 0x728E_4B44;
        state.visible = false;
        state.selected = false;
        state.bottom = None;
        state.reveal_at = None;
    }
}
