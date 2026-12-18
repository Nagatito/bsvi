use crate::wallpaper::{self, AnimationFps, ImageQuality, Protagonist};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use super::{
    hooks::HookSpec, observer::cell, pe_scan::read_memory, picture::LABEL_HASH, tile::APP_ID,
};

static UNREGISTER_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static FIELD_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static IMAGE: AtomicUsize = AtomicUsize::new(0);
static PLAYER_GETTER: AtomicUsize = AtomicUsize::new(0);
static LANGUAGE_GETTER: AtomicUsize = AtomicUsize::new(0);
static SWAP_GETTER: AtomicUsize = AtomicUsize::new(0);
static NATIVE_BACKGROUNDS: Mutex<[Option<u64>; 2]> = Mutex::new([None, None]);

// A grid refill can reuse the same registered home object.
static LAST_ROTATION: Mutex<Option<(u64, Protagonist)>> = Mutex::new(None);

fn rotate_for_home(home: u64) {
    let Some(person) = wallpaper::protagonist().filter(|_| !swap_in_progress()) else {
        return;
    };
    let mut last = LAST_ROTATION
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if last.as_ref() != Some(&(home, person)) {
        *last = Some((home, person));
        wallpaper::rotate_on_open();
    }
}

fn verified_target(image: usize, wrapper: usize, target: usize) -> usize {
    let Some(bytes) = read::<128>((image + wrapper) as u64) else {
        return 0;
    };
    // The supported title's native wrapper must actually branch to this getter.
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

fn update_language() -> bool {
    let address = LANGUAGE_GETTER.load(Ordering::Acquire);
    if address == 0 {
        return false;
    }
    // The script wrapper passes an out-pointer to the implementation.
    let get: unsafe extern "system" fn(*mut u32) = unsafe { std::mem::transmute(address) };
    let mut hash = 0;
    unsafe { get(&mut hash) };
    let changed = crate::locale::update(hash);
    if changed {
        super::observer::log_event(&format!("BSVI: game language 0x{hash:08X}"));
    }
    changed
}

fn swap_in_progress() -> bool {
    let swap = SWAP_GETTER.load(Ordering::Acquire);
    if swap == 0 {
        return false;
    }
    let get: unsafe extern "system" fn() -> u8 = unsafe { std::mem::transmute(swap) };
    (unsafe { get() }) != 0
}

fn update_protagonist() -> bool {
    if swap_in_progress() {
        return false;
    }
    let address = PLAYER_GETTER.load(Ordering::Acquire);
    let protagonist = if address == 0 {
        None
    } else {
        let get: unsafe extern "system" fn(u8) -> u32 = unsafe { std::mem::transmute(address) };
        Protagonist::from_hash(unsafe { get(0) })
    };
    let changed = wallpaper::detect(protagonist);
    if changed {
        super::observer::log_event(&format!("BSVI: active protagonist {:?}", protagonist));
    }
    changed
}

#[derive(Clone, Copy, Default)]
struct Session {
    home: u64,
    slot: Option<usize>,
    prior: Option<Labels>,
    open: bool,
    via_shortcut: bool,
    native_app: bool,
}
#[derive(Clone, Copy, PartialEq)]
struct Labels {
    label: u32,
    narration: u32,
    visible: u8,
}
const OURS: Labels = Labels {
    label: LABEL_HASH,
    narration: LABEL_HASH,
    visible: 1,
};
static SESSION: Mutex<Session> = Mutex::new(Session {
    home: 0,
    slot: None,
    prior: None,
    open: false,
    via_shortcut: false,
    native_app: false,
});
fn session() -> MutexGuard<'static, Session> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}
fn labels(home: u64) -> Option<Labels> {
    Some(Labels {
        label: number(home + 0x4c)?,
        narration: number(home + 0x50)?,
        visible: read::<1>(home + 0x98)?[0],
    })
}
pub fn spec(image: usize) -> HookSpec {
    IMAGE.store(image, Ordering::Release);
    let language_wrapper = verified_target(image, 0x03E9_3220, 0x03E9_4010);
    let language = (language_wrapper != 0)
        .then(|| verified_target(image, 0x03E9_4010, 0x0195_FAC0))
        .unwrap_or(0);
    LANGUAGE_GETTER.store(language, Ordering::Release);
    if language == 0 {
        super::observer::log_event("BSVI: game language getter signature not confirmed");
    }
    let player = verified_target(image, 0x0450_0A90, 0x020F_4D80);
    PLAYER_GETTER.store(player, Ordering::Release);
    SWAP_GETTER.store(
        verified_target(image, 0x03E8_6CF0, 0x03EB_0740),
        Ordering::Release,
    );
    if player == 0 {
        super::observer::log_event("BSVI: protagonist getter signature not confirmed");
    }
    HookSpec {
        name: "phone UI event",
        rva: 0x044C_CBA0,
        stolen: 6,
        expected: &[
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0, 0x48, 0x89, 0xCE, 0x78, 0x35,
        ],
        replacement: peek as *const () as usize,
    }
}

pub fn field_spec() -> HookSpec {
    HookSpec {
        name: "phone binding update",
        rva: 0x044C_C9A0,
        stolen: 6,
        expected: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79],
        replacement: field_changed as *const () as usize,
    }
}

pub fn unregister_spec() -> HookSpec {
    HookSpec {
        name: "phone home unregister",
        rva: 0x044C_E460,
        stolen: 5,
        expected: &[0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10],
        replacement: unregister as *const () as usize,
    }
}

pub fn publish_unregister(address: usize) {
    UNREGISTER_ORIGINAL.store(address, Ordering::Release);
}

pub fn track(home: u64, slot: Option<usize>) {
    super::shortcut_probe::track(home);
    let old = {
        let mut current = session();
        let old = *current;
        *current = Session {
            home,
            slot,
            native_app: old.home == home && old.native_app,
            ..Default::default()
        };
        old
    };
    if old.open {
        crate::frame::close();
    }
    if home != 0 {
        update_language();
        update_protagonist();
        rotate_for_home(home);
        if let Err(error) = sync_wallpaper(home, slot) {
            super::observer::log_event(&format!("BSVI: could not restore wallpaper ({error})"));
        }
    }
}
pub fn before_clear(home: u64) {
    let was_open = {
        let mut current = session();
        if home == 0 || current.home != home {
            return;
        }
        std::mem::take(&mut *current).open
    };
    if was_open {
        crate::frame::close()
    }
    super::shortcut_probe::track(0);
}
unsafe extern "system" fn unregister(context: usize) {
    let original: unsafe extern "system" fn(usize) =
        unsafe { std::mem::transmute(UNREGISTER_ORIGINAL.load(Ordering::Acquire)) };
    if let Some(object) = cell(context as u64).and_then(cell) {
        let home = session().home;
        super::ringtone_trace::unregister(object);
        super::shortcut_probe::unregister(object);
        super::observer::cancel_pending(object);
        let mut last = LAST_ROTATION
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if last.is_some_and(|(last_home, _)| object == last_home || object == last_home + 8) {
            *last = None;
        }
        drop(last);
        if object == home || object == home + 8 {
            before_clear(home);
        }
    }
    unsafe { original(context) }
}
pub fn publish_field(address: usize) {
    FIELD_ORIGINAL.store(address, Ordering::Release);
}

unsafe extern "system" fn field_changed(context: usize) {
    let original: unsafe extern "system" fn(usize) =
        unsafe { std::mem::transmute(FIELD_ORIGINAL.load(Ordering::Acquire)) };
    let field = cell(context as u64).and_then(cell);
    unsafe { original(context) };

    super::ringtone_trace::field(field);
    super::shortcut_probe::field(field);
    let state = *session();
    let home = state.home;
    if home == 0 {
        return;
    }
    if field == Some(home + WALLPAPER_FIELD) {
        if WRITING_WALLPAPER.get() {
            return;
        }
        update_protagonist();
        rotate_for_home(home);
        let _ = sync_wallpaper(home, state.slot);
        return;
    }
    if field == Some(home + HOME_INPUTS_FIELD) {
        match read::<1>(home + HOME_INPUTS_FIELD) {
            Some([0]) if state.prior.is_some() => release(home),
            Some([1]) => set_native_app(home, false),
            _ => {}
        }
        return;
    }
    if state.prior.is_none() {
        return;
    }
    if !matches!(field,Some(f) if f==home+0x4c || f==home+0x50 || f==home+0x98) {
        return;
    }
    if active_tile(home, state.slot).is_none() {
        return;
    }
    let Some(now) = labels(home) else { return };
    if now == OURS {
        return;
    }
    {
        let mut current = session();
        if current.home != home {
            return;
        }
        let Some(saved) = current.prior.as_mut() else {
            return;
        };
        if now.label != OURS.label {
            saved.label = now.label
        }
        if now.narration != OURS.narration {
            saved.narration = now.narration
        }
        if now.visible != OURS.visible {
            saved.visible = now.visible
        }
    }
    unsafe { show(home, OURS) }
}
fn release(home: u64) {
    let (prior, open) = {
        let mut state = session();
        if state.home != home {
            return;
        }
        (state.prior.take(), std::mem::take(&mut state.open))
    };
    if open {
        crate::frame::close()
    }
    if let Some(mut saved) = prior {
        let Some(now) = labels(home) else { return };
        if now.label != OURS.label {
            saved.label = now.label
        }
        if now.narration != OURS.narration {
            saved.narration = now.narration
        }
        if now.visible != OURS.visible {
            saved.visible = now.visible
        }
        if saved != now {
            unsafe { show(home, saved) }
        }
    }
}
pub fn publish(address: usize) {
    ORIGINAL.store(address, Ordering::Release);
}

fn read<const N: usize>(address: u64) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    read_memory(address as usize, &mut bytes).then_some(bytes)
}

fn number(address: u64) -> Option<u32> {
    read(address).map(u32::from_le_bytes)
}

fn home_tile(home: u64, index: usize) -> Option<u64> {
    let class = cell(home)?;
    if number(class + 0x18)? != 0x910D_6A0F {
        return None;
    }
    let list = cell(home + 0x30)?;
    if number(list + 0x10)? as usize <= index {
        return None;
    }
    let storage = cell(list + 8)?;
    let wrapper = cell(storage + 0x28 + index as u64 * 8)?;
    cell(wrapper + 8).filter(|&item| item != 0)
}

fn active_tile(home: u64, index: Option<usize>) -> Option<()> {
    let item = home_tile(home, index?)?;
    (number(item + 8)? == APP_ID && number(item + 12)? == LABEL_HASH).then_some(())
}

const HOME_INPUTS_FIELD: u64 = 0x48;
const WALLPAPER_FIELD: u64 = 0x58;
thread_local! {
    static WRITING_WALLPAPER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn set_native_app(home: u64, open: bool) {
    let mut state = session();
    if state.home == home {
        state.native_app = open;
    }
}

fn home_accepts_animation(state: Session) -> bool {
    state.home != 0
        && !state.open
        && !state.native_app
        && read::<1>(state.home + HOME_INPUTS_FIELD) == Some([1])
}

fn sync_wallpaper(home: u64, slot: Option<usize>) -> Result<(), &'static str> {
    if swap_in_progress() {
        return Ok(());
    }
    let selection = wallpaper::selected();
    let settings = wallpaper::settings();
    let state = *session();
    if settings.animation_fps == AnimationFps::Off {
        *GIF_PLAYBACK.lock().unwrap_or_else(|e| e.into_inner()) = GifPlayback::default();
    }
    if let Some(item) = selection.as_ref().filter(|item| {
        settings.animation_fps != AnimationFps::Off
            && item.animation(settings.quality).is_some()
            && state.home == home
            && home_accepts_animation(state)
    }) {
        let variant = (home, item.id, settings.blur, settings.quality);
        let frame = {
            let playback = GIF_PLAYBACK.lock().unwrap_or_else(|e| e.into_inner());
            (playback.variant == Some(variant) && !playback.stopped).then_some(playback.frame)
        };
        if let Some(frame) = frame {
            return set_wallpaper_frame(home, slot, selection.as_ref(), Some(frame));
        }
    }
    set_wallpaper(home, slot, selection.as_ref())
}

fn set_wallpaper(
    home: u64,
    slot: Option<usize>,
    selection: Option<&std::sync::Arc<crate::wallpaper::Wallpaper>>,
) -> Result<(), &'static str> {
    set_wallpaper_frame(home, slot, selection, None)
}

fn set_wallpaper_frame(
    home: u64,
    slot: Option<usize>,
    selection: Option<&std::sync::Arc<crate::wallpaper::Wallpaper>>,
    frame: Option<usize>,
) -> Result<(), &'static str> {
    let image = IMAGE.load(Ordering::Acquire);
    let field = home + WALLPAPER_FIELD;
    let settings = wallpaper::settings();
    let (blur, quality) = (settings.blur, settings.quality);
    if let Some(item) = selection.filter(|_| frame.is_none()) {
        item.pixels_for(blur, quality)?;
        if settings.animation_fps != AnimationFps::Off {
            item.prepare_animation(quality);
        }
    }
    // The same home object owns the grid and wallpaper binding. Validate it
    // under the game's UI lock before touching the live binding.
    unsafe {
        let lock: unsafe extern "system" fn(usize) = std::mem::transmute(image + 0x4B40);
        let unlock: unsafe extern "system" fn(usize) = std::mem::transmute(image + 0x04D9_DAB0);
        let notify: unsafe extern "system" fn(u64) = std::mem::transmute(image + 0x0151_7F10);
        let ui_lock = image + 0x0AAD_44E0;
        lock(ui_lock);
        let result = (|| {
            if frame.is_some() {
                let state = *session();
                if state.home != home || !home_accepts_animation(state) {
                    return Ok(());
                }
            }
            if slot.is_some() {
                active_tile(home, slot).ok_or("phone home is no longer active")?;
            } else if cell(home).and_then(|class| number(class + 0x18)) != Some(0x910D_6A0F) {
                return Err("phone home is no longer active");
            }
            let previous = cell(field).ok_or("wallpaper binding unavailable")?;
            let Some(person) = wallpaper::protagonist() else {
                return Ok(());
            };
            let mut stock = NATIVE_BACKGROUNDS.lock().unwrap_or_else(|e| e.into_inner());
            if previous != 0 && !super::picture::is_bsvi_wallpaper(previous) {
                stock[person.index()] = Some(previous);
            }
            let native = stock[person.index()];
            drop(stock);
            let key = if let Some(selection) = selection {
                // Capture a usable native key before taking over a freshly created home screen.
                if native.is_none() {
                    return Err("native wallpaper binding is not ready");
                }
                if let Some(frame) = frame {
                    super::picture::register_gif_frame(
                        image, selection, frame, blur, quality, previous,
                    )?
                } else {
                    super::picture::register_wallpaper(image, selection, blur, quality)?
                }
            } else if super::picture::is_bsvi_wallpaper(previous) {
                native.ok_or("native wallpaper key unavailable")?
            } else {
                return Ok(());
            };
            if previous != key {
                (field as *mut u64).write_unaligned(key);
                WRITING_WALLPAPER.set(true);
                notify(field);
                WRITING_WALLPAPER.set(false);
            }
            Ok(())
        })();
        unlock(ui_lock);
        result
    }
}

#[derive(Default)]
struct GifPlayback {
    variant: Option<(u64, usize, u8, ImageQuality)>,
    started: Option<std::time::Instant>,
    frame: usize,
    stopped: bool,
}
static GIF_PLAYBACK: Mutex<GifPlayback> = Mutex::new(GifPlayback {
    variant: None,
    started: None,
    frame: 0,
    stopped: false,
});
static GIF_TICK: Mutex<Option<(AnimationFps, std::time::Instant)>> = Mutex::new(None);

fn tick_gif() {
    use std::time::Instant;
    let now = Instant::now();
    // Hold this gate through publication so overlapping callbacks cannot advance twice.
    let Ok(mut poll) = GIF_TICK.try_lock() else {
        return;
    };
    let settings = wallpaper::settings();
    let fps = settings.animation_fps;
    let deadline = poll
        .filter(|(previous, _)| *previous == fps)
        .map_or(now, |(_, next)| next);
    if now < deadline {
        return;
    }
    // Keep polling random wallpaper changes while GIF animation is disabled.
    let interval = fps
        .interval()
        .unwrap_or(std::time::Duration::from_millis(100));
    *poll = Some((
        fps,
        crate::import_image::next_gif_tick(now, deadline, interval),
    ));
    let state = *session();
    if home_accepts_animation(state)
        && !swap_in_progress()
        && wallpaper::take_rotation_ready()
        && let Err(error) = sync_wallpaper(state.home, state.slot)
    {
        super::observer::log_event(&format!(
            "BSVI: random wallpaper could not be bound ({error})"
        ));
    }
    let selection = if home_accepts_animation(state) && settings.animation_fps != AnimationFps::Off
    {
        wallpaper::selected()
    } else {
        None
    };
    let frames = selection
        .as_ref()
        .and_then(|item| item.animation(settings.quality));
    let frame = {
        let mut playback = GIF_PLAYBACK.lock().unwrap_or_else(|e| e.into_inner());
        let (Some(item), Some(frames)) = (selection.as_ref(), frames.as_ref()) else {
            playback.started = None;
            return;
        };
        let variant = (state.home, item.id, settings.blur, settings.quality);
        if playback.variant != Some(variant) {
            *playback = GifPlayback {
                variant: Some(variant),
                ..Default::default()
            };
        }
        if playback.stopped {
            return;
        }
        let elapsed = playback
            .started
            .map_or(0, |start| (now - start).as_millis() as u64);
        let frame = crate::import_image::gif_frame_at(frames, elapsed);
        if playback.started.is_some() && frame == playback.frame {
            return;
        }
        frame
    };
    let item = selection.as_ref().unwrap();
    match set_wallpaper_frame(state.home, state.slot, Some(item), Some(frame)) {
        Ok(()) => {
            let mut playback = GIF_PLAYBACK.lock().unwrap_or_else(|e| e.into_inner());
            playback.frame = frame;
            playback.started.get_or_insert(now);
        }
        Err(super::picture::TEXTURES_BUSY) => {}
        Err(error) => {
            GIF_PLAYBACK
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .stopped = true;
            let _ = set_wallpaper(state.home, state.slot, Some(item));
            super::observer::log_event(&format!(
                "BSVI: animated wallpaper playback paused ({error})"
            ));
        }
    }
}

unsafe fn show(home: u64, value: Labels) {
    let label = home + 0x4c;
    let visible = home + 0x98;
    unsafe {
        let image = IMAGE.load(Ordering::Acquire);
        let lock: unsafe extern "system" fn(usize) = std::mem::transmute(image + 0x4B40);
        let unlock: unsafe extern "system" fn(usize) = std::mem::transmute(image + 0x04D9_DAB0);
        let ui_lock = image + 0x0AAD_44E0;
        lock(ui_lock);
        let notify: unsafe extern "system" fn(u64) =
            std::mem::transmute(IMAGE.load(Ordering::Acquire) + 0x0151_7F10);
        (label as *mut u32).write_unaligned(value.label);
        (visible as *mut u8).write(value.visible);
        ((home + 0x50) as *mut u32).write_unaligned(value.narration);
        notify(label);
        notify(home + 0x50);
        notify(visible);
        unlock(ui_lock);
    }
}

unsafe extern "system" fn peek(context: usize) {
    let original: unsafe extern "system" fn(usize) =
        unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
    let argc = number(context as u64 + 16).unwrap_or(0) as i32;
    let args = cell(context as u64).filter(|address| *address != 0);
    let result = cell(context as u64 + 8).filter(|address| *address != 0);
    let record = args.filter(|_| argc >= 2).and_then(|address| {
        (number(address)? == 0xC44A_10D7).then_some(())?;
        cell(address + 8).filter(|record| *record != 0)
    });
    unsafe { original(context) };
    if let Some(record) =
        record.filter(|_| result.and_then(read::<1>).is_some_and(|[value]| value != 0))
    {
        handle_phone_event(record);
    }
    tick_gif();
}

fn close_app(home: u64, state: Session) {
    {
        let mut current = session();
        current.open = false;
        current.via_shortcut = false;
    }
    crate::frame::close();
    if state.via_shortcut {
        super::shortcut_probe::resumed();
        super::observer::log_event("BSVI shortcut: returned to Settings");
    } else if active_tile(home, state.slot).is_some() {
        unsafe { show(home, OURS) }
    }
}

fn handle_phone_event(record: u64) {
    let (Some(kind), Some(index), Some(id)) =
        (number(record), number(record + 4), number(record + 8))
    else {
        return;
    };

    super::ringtone_trace::phone_event(kind, index, id);

    const FOCUS: u32 = 0x9847_50E7;
    const LOST: u32 = 0xDA4D_50F6;
    const SELECT: u32 = 0xB841_988C;
    const LAUNCH: u32 = 0xE15D_E0A1;
    const EXIT: u32 = 0xDE4D_21CB;
    let state = *session();
    let home = state.home;
    if home == 0 {
        return;
    }
    let consume = || unsafe { (record as *mut u32).write_unaligned(0) };
    if !state.open {
        if super::shortcut_probe::accept(kind, index, id) {
            consume();
            if crate::frame::open() {
                update_protagonist();
                let mut current = session();
                current.open = true;
                current.via_shortcut = true;
                super::observer::log_event("BSVI shortcut: opened BetterSettings");
            }
            return;
        }
        super::shortcut_probe::event(kind, index, id);
    }
    if update_protagonist() {
        rotate_for_home(home);
        let _ = sync_wallpaper(home, state.slot);
        if state.open {
            crate::frame::refresh_screen();
        }
    }
    if (state.open || state.prior.is_some())
        && kind == SELECT
        && id == LAUNCH
        && update_language()
        && state.open
    {
        crate::frame::refresh_screen();
    }
    if state.open {
        if id == EXIT || (state.via_shortcut && kind == SELECT && id == 0x728E_4B44) {
            consume();
            if crate::frame::back() {
                return;
            }
            close_app(home, state);
        } else if kind == SELECT && (id == LAUNCH || state.via_shortcut) {
            consume();
            if crate::frame::confirms_return_to_game() {
                close_app(home, state);
            } else if let Some(setting) = crate::frame::settings_selected() {
                match wallpaper::change_setting(setting) {
                    Ok(()) => {
                        if let Err(error) = sync_wallpaper(home, state.slot) {
                            super::observer::log_event(&format!(
                                "BSVI: setting saved; phone update pending ({error})"
                            ));
                        }
                    }
                    Err(error) => super::observer::log_event(&format!(
                        "BSVI: setting could not be saved ({error})"
                    )),
                }
                crate::frame::refresh_screen();
            } else if let Some(selection) = crate::frame::gallery_selection() {
                if let Some(person) = wallpaper::protagonist().filter(|_| !swap_in_progress()) {
                    let result = if wallpaper::enabled() {
                        set_wallpaper(home, state.slot, Some(&selection))
                    } else {
                        selection
                            .pixels_for(0, wallpaper::settings().quality)
                            .map(|_| ())
                    };
                    match result {
                        Ok(()) => {
                            wallpaper::applied(person, &selection);
                            crate::frame::refresh_gallery();
                        }
                        Err(error) => {
                            super::observer::log_event(&format!(
                                "BSVI: wallpaper could not be applied ({error})"
                            ));
                            crate::frame::gallery_apply_failed();
                        }
                    }
                }
            } else {
                crate::frame::confirm();
                if crate::frame::take_wallpaper_deleted() {
                    if let Err(error) = sync_wallpaper(home, state.slot) {
                        super::observer::log_event(&format!(
                            "BSVI: wallpaper update pending ({error})"
                        ));
                    }
                }
            }
        } else if matches!(kind, FOCUS | LOST | SELECT) {
            consume()
        }
        return;
    }
    if id == EXIT || (kind == LOST && id == APP_ID) {
        release(home);
        return;
    }
    if kind == FOCUS {
        if home_tile(home, index as usize).and_then(|item| number(item + 8)) == Some(id) {
            set_native_app(home, false);
        }
        super::observer::log_focus(index, id, state.slot);
        if id != APP_ID {
            release(home);
            return;
        }
        if active_tile(home, state.slot).is_none() {
            return;
        }
        let Some(previous) = labels(home) else { return };
        consume();
        session().prior.get_or_insert(previous);
        unsafe { show(home, OURS) }
        super::observer::log_event("Wallpapers selected");
    } else if kind == SELECT && id == LAUNCH {
        if state.prior.is_some() {
            consume();
            if active_tile(home, state.slot).is_some() && crate::frame::open() {
                session().open = true;
            }
        } else {
            set_native_app(home, true);
        }
    }
}
